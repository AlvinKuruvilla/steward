# 0003 — Facts, deltas, and a parked review surface

Status: accepted, 2026-10-14, except where a section says proposed.

Three ideas taken from Crux, a design for a code review tool that was not
pursued: report facts rather than verdicts, show what moved as well as what
stands, and two analyses a code review surface could be built on. Crux's design
document was deleted with it, so the passages this record relies on are quoted
here.

## Facts over verdicts

Crux put it as:

> emit **facts about capability change**, not verdicts. A fact ("this PR's
> changed code now calls `subprocess`, which it didn't before") cannot be a false
> positive. The reviewer supplies the judgment; Crux guarantees they can't miss
> the fact.

Steward already works this way for state. `(workflow_state, blocked_on)` is a
statement about events, its derivation class names the events and rules that
produced it, and `UNKNOWN` is what Crux called proof-or-silence: an answer ships
with its derivation or does not ship.

This record extends the rule to everything else Steward says about a pull
request or issue. A fact is something the event log or the API states, with its
number if it has one: "review requested 17 days ago, no review since". A
verdict is a word computed from a fact by a threshold: "stale", "at risk",
"neglected", "healthy". Steward shows facts and not verdicts, which applies the
non-goal "no health scores" to a single row.

Seventeen days is long for tokio and ordinary for kubernetes, so a "stale" label
carries either a per-repository number nobody chose or a global one that is
wrong for most repositories. The maintainer then reads the label and not the
seventeen days, and the label is wrong on some rows without saying which.

- A threshold may filter or sort a list when the maintainer typed the number:
  "waiting longer than 14 days" is a query, not a property of the row.
- A threshold written in `steward.toml` is policy, and what it produces is marked
  `POLICY`, the same as a review rule.
- No colour, badge or word in the interface encodes a verdict the data does not
  state. In [`0002`](0002-visual-language.md), every colour means something;
  here, what it means is a fact.

## Delta, not inventory

Status: proposed.

> Never re-report the standing backlog. Only what this change introduces or
> widens.

The inbox is inventory by design: everything waiting on you now, oldest first.
That stays the default. It does not show a maintainer back from a weekend away
what moved. Today that means remembering last week's list.

A delta view is the difference between two folds: the fold over events up to a
cursor, and the fold over all of them. A row appears when its state or
`blocked_on` differs between the two. The fold itself does not change, and the
delta is as deterministic as the fold is, given the cursor.

Open:

- **Where the cursor lives.** It would be the first thing Steward holds that
  cannot be fetched from GitHub again. The case for SQLite in
  [`ROADMAP.md`](../../ROADMAP.md) rests on Steward having no data a user can
  lose. Losing a cursor is cheap, since the delta view shows everything once,
  but it is a table replay does not rebuild, and the replay invariant has to
  exclude it by name.
- **What counts as looking.** Opening the app, opening the inbox, or an explicit
  "mark seen". The first two move the cursor when the maintainer glanced and
  closed the window.
- **Which changes show.** A comment on a pull request whose state did not
  change: leaving it out keeps the view short; including it is closer to GitHub
  notifications, which the inbox is meant to replace.

## Parked: a code review surface

[`ROADMAP.md`](../../ROADMAP.md) no longer counts replacing GitHub's code review
as a non-goal. Crux designed one. None of it is scheduled; it is recorded so the
design does not have to be redone.

**Semantic diff collapse.** Parse both sides with tree-sitter and classify each
change as renamed, moved unchanged, signature changed, behaviour changed, or
cosmetic. Show behaviour changes in full and collapse each mechanical change to
one instance to verify:

> This PR is a rename across 30 files + a function moved unchanged + 40 lines
> of real logic — here are the 40 lines; verify the rename once, the other 29
> sites are mechanical.

**Capability delta.** Facts, in the sense above, about what the changed code can
do that it could not before: it now reaches the network, the filesystem,
`os.environ`, or a subprocess. Two harder relatives are trust-boundary crossings
(a new route, deserialization point, or fetch of a caller-supplied URL) and
removed guards (a deleted permission check that used to gate a path). A flow
claim such as "request input reaches this query" ships with a concrete
source-to-sink path or is downgraded to a capability fact.

Crux's build order put the AST diff first, over one language, and treated
dataflow as a stretch. Node matching, heuristic or GumTree-style tree
differencing, was never settled.

Building it inside Steward would need:

- **Code, not only events.** Steward stores events. File contents at both refs
  come from a clone or the contents API, and need a cache that the replay
  invariant either covers or excludes.
- **Pinned parsers.** "Same events, same answer" has to become "same commits,
  same classification", so tree-sitter and each grammar are pinned and bumping
  one is a migration.
- **One language first,** chosen against the corpus in
  [`corpus.md`](../corpus.md): ruff and tokio are Rust, home-assistant is
  Python.
- **[`0001`](0001-llm-boundary.md) as it stands.** Crux reached the same rule on
  its own: a model may explain a classification and never produce one.

Crux left its input and output open. In Steward the input is a synced pull
request and the output is the PR detail view.

## Not adopted

**Attention budget.** Crux capped findings per pull request: "40 notes on one PR
= the feature has failed, regardless of correctness." For review findings that
may hold. For the inbox it does not: forty pull requests waiting on a maintainer
is the true state, and hiding some of them is the plausible wrong answer
[`0001`](0001-llm-boundary.md) exists to prevent. If the review surface is ever
built, the cap is a question for it then.

## Trade-offs

**Rows take longer to read.** A list of durations and event counts is slower to
scan than one with "stale" in red, and the maintainer does on every visit the
judging a badge would have done for them.

**The delta view adds state Steward can lose.** One small table, but the first.

**The parked section is untested.** It restates Crux's design under Steward's
constraints, and none of it was built or measured.
