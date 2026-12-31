# 0004 — What the event log stores, and where it comes from

Status: accepted, 2026-09-21. Written down 2026-12-30.

Three decisions shape the event log: it reads GitHub over REST, it keeps
normalized events and not GitHub's responses, and every event is one flat
`Event` type.

## REST, not GraphQL

Both APIs were run on 2026-09-21 over pull requests from the
[corpus](../corpus.md). The review requests come from 125 pull requests, 25 from
each of its five repositories. Which pull requests the 19 cross-references came
from was not recorded. Each API lacks fields the other has:

| missing from | what | how often |
|---|---|---|
| GraphQL | the team on a review request | null for 12 of 109 review requests |
| REST | whether merging a cross-reference's source closes this pull request (`willCloseTarget`) | always |
| REST | any id on a cross-reference | all 19 checked |

Everything else the log stores is in both, including the state a review held
before it was dismissed.

REST was chosen because the missing team is a fact the engine needs: without it,
a pull request waits on a reviewer Steward cannot name. The two REST gaps cost
less. Nothing reads `willCloseTarget`, so the model leaves it out. A
cross-reference's key is built from the event's own fields, in
`cross_reference_id`.

The price is requests. REST takes at least one per pull request, against a limit
of 5,000 an hour, where GraphQL read 25 pull requests for 1 rate-limit point. A
first read of 10,000 pull requests takes about two hours instead of minutes.

GraphQL is still used where REST has no good answer. REST lists tags without
dates, so `GitHub::tags` uses GraphQL. `GitHub::reactions` uses it too, because one
query returns the reactions on a pull request's description, comments and
reviews, where REST needs separate requests. Their queries are in `queries/`.

## Normalized events only

The alternative was two tiers: store every timeline item verbatim, and derive
`events` from it. It was rejected because GitHub already holds the raw data, so a
field the model turns out to need can be fetched again.

That argument was priced when ingestion used GraphQL: about 400 of an hour's
5,000 points for a 10,000-pull-request repository. Over REST the same re-sync is
at least 10,000 requests, or about two hours. The decision has not been priced
again since. Re-syncing a small repository is still cheap: when precogly had 259
pull requests, a sync read them in 28 seconds over REST.

Single-tier accepts two limits:

- **A re-sync reads GitHub as it is now.** GitHub overwrites some objects in
  place, such as a review's state when it is dismissed. The dismissal event
  records the earlier state, but an object with no such event is lost.
- **Nothing checks the normalizer afterwards.** `events` is written and not
  derived, so an event mapped wrong is stored wrong. The compiler checks only that
  a payload has its kind's shape. An event type the normalizer does not know
  fails the sync.

Adding a field to an existing kind needs the database rebuilt, because rows are
immutable and a re-sync skips the ones already stored.

## One flat `Event`

`Event` holds what every kind has: a subject, a time, an actor and a source id. Its
`kind` is an `EventKind`, an enum whose variants carry the payload. 13 of the 19
kinds can carry one.

- **In code**, a payload's typed fields are reached by matching its variant, so a
  branch cannot read another kind's. A kind with the wrong payload does not
  compile.
- **In the database**, `kind` and `payload` are separate columns, so a row can hold
  a mismatch. `EventKind::decode` refuses a missing field, a field of the wrong
  type, and any payload on a kind that carries none. It ignores extra fields.

## When to revisit

- **Two tiers**: if fields are added to the model often enough that rebuilding
  large repositories hurts.
- **GraphQL for timelines**: if it starts returning the team on a review request.
