# Steward roadmap

Steward is a workbench for running an open-source repository. GitHub stays
canonical; Steward keeps a derived, deterministic model of contribution state and
tells a maintainer what is waiting on whom, and why.

Everything here is anchored to an audit of the five repositories in
[`docs/corpus.md`](docs/corpus.md): 1,255 pull requests and 1,190 issues with
full event timelines, measured on 2026-09-21. Where a version's acceptance bar
is a number, that number came from the audit, and the corpus is public, so it
can be re-measured.

## Settled before V0

| decision | choice | note |
|---|---|---|
| V1 surface | pull requests | Chosen over issues-first. The consequence is in *Validation* below. |
| Backend | Python | Start here; swap the engine for something faster if a profile demands it. |
| GitHub API | REST, via `githubkit` | GraphQL was built and removed. REST names the team on a review request, which GraphQL nulls; it costs `willCloseTarget` and an id on cross-references. |
| Store | SQLite | Replaced PostgreSQL on 2026-09-23. See *Why SQLite and a desktop app*. |
| Deployment | desktop app, Tauri | One installer. No CLI and no browser build: syncing, the raw event stream and the debug log live in the app. |
| LLM policy | hard architectural boundary | [`docs/design/0001-llm-boundary.md`](docs/design/0001-llm-boundary.md) |
| Look | OpenWork's surface, GitHub's density | [`docs/design/0002-visual-language.md`](docs/design/0002-visual-language.md) |

### Why SQLite and a desktop app

V0 shipped on Postgres behind `docker compose up`. The desktop app needs what a
compose file cannot give: an install with no Docker, an icon, the OS keychain for
the GitHub token, and a notification when a CI run the maintainer approved
finishes.

Bundling a Postgres server into the app was the alternative. Few shipped desktop
apps do it; the common shapes are a thin client over a hosted server, or SQLite
locally with Postgres as a server option (n8n, Grafana, Gitea). Steward has no
data a user can lose: every event can be fetched from GitHub again, and every
derived table rebuilt by replay. That removes the usual reason to fear a database
file on a user's disk.

What Postgres enforced and SQLite cannot is the role boundary in
[`0001`](docs/design/0001-llm-boundary.md): the engine's login held no grant on
the enrichment schema. That boundary already had a hole, since the process
serving the engine also held the migration credential. It now rests on a process
boundary and the import contract, and `0001` says so.

The invariant carries over unchanged:

    drop every derived table, replay the event log, get byte-identical state

V1 has to keep proving it in CI.

The window talks to the Python backend over loopback HTTP, with a token made
fresh at each launch. A sidecar over stdio would have needed no port and no
token, at the cost of rewriting the API as a dispatcher; PyTauri, Python in the
shell's own process, was unmaintained (no commit since 2025-09-10, a pyo3
security fix unmerged, macOS standalone builds reported broken).

---

## V0 — Ingestion, and nothing else

One job: get GitHub's event stream into Postgres, losslessly, and prove it can be
replayed.

- Project scaffold from the Copier template (uv, ruff, `mypy --strict`, pytest).
- `docker compose up` is the whole install: Postgres, migrations, and the Steward
  container, with the two Postgres roles from `0001` created at bootstrap so the
  engine never has the grants it is not allowed to have. `compose.override.yml`
  mounts the source for development; the committed compose file is what a
  stranger runs.
- REST backfill for one repository, from the issue timeline: commits, reviews,
  review requests and dismissals, ready-for-review and convert-to-draft events,
  label and assignment changes, force pushes, merges, closes and
  cross-references. Seventeen event kinds; anything else is either named as
  carrying no state or is an error.
- An append-only `events` table. Rows are immutable. Nothing else writes to it.
- `steward sync <owner>/<repo>` — resumable, idempotent, safe to interrupt.
- `steward events <pr>` — the raw stream for one PR, oldest first.

**Acceptance.** Sync precogly/precogly twice. The second run adds zero rows.
Truncate every non-event table, replay, and diff: identical. Event counts match
the timeline endpoint's own count per pull request.

**Explicitly not here.** No state machine, no UI, no metrics. If ingestion is
wrong everything above it is wrong, and it is much cheaper to find out now.

---

## V1 — State, policy, and the inbox

The premise, shipped. A maintainer opens Steward and sees what is waiting on
them, with the evidence that put it there.

### The fold

Events in, `(workflow_state, blocked_on)` out, as a pure function. Given the same
events and the same config it returns the same answer, forever, with no network
call and no model in the path.

    OPENED ──draft──> DRAFT ──ready──> REVIEW_WAIT ──approved──> APPROVED
                        ^                  │                        │
                        │        changes requested                  │ commit
                        │                  v                        v
                        └──── AUTHOR_WORK ────commit────> RE_REVIEW_WAIT
                                                                    │
                                        CHECKS_FAILED, CONFLICTED ──┤
                                                                    v
                                                          MERGED / CLOSED

    A PR opened as a draft emits no event saying so. The first of its
    ReadyForReview / ConvertToDraft events says how it opened. With neither, its
    draft state never changed, so the current `draft` flag does. Checked against
    GH Archive's `opened` events for 500 PRs opened in one hour of June 2025,
    half of them drafts: 64 could no longer be read, and the rule was right on
    all 436 others.

Three things the audit says this has to handle from day one:

- **Draft intervals** reconstructed from events. `isDraft` says only whether a PR
  is a draft now, so reading it alone produced the one wrong `UNKNOWN` in the
  drafted design.
- **`COMMENTED` reviews create no obligation.** GitHub records neither a request
  nor an approval, so neither does Steward. Precogly PR #382 merged this way and
  any engine that infers "changes were requested" from a comment gets it wrong.
- **Bots are their own cohort.** 13 of Precogly's 15 open PRs are bots. They get
  a `BOT_PR` state, never a human reviewer obligation, and their own queue.

### The policy layer

Without it the engine says `UNKNOWN` for 87% of Precogly's open PRs. With one
rule every repository in the corpus reaches 100%.

`steward.toml`, beside `steward.db` on the machine that runs Steward, read as
configuration and never inferred:

```toml
["precogly/precogly".review]
# With no review request on the PR, who is a non-draft open PR waiting for?
unrequested_open = "reviewer"   # or "nobody"; leave it out to keep UNKNOWN

["precogly/precogly".bots]
unrequested_open = "nobody"
# Bots GitHub types as ordinary users. The ones it types as bots need no entry.
logins = ["k8s-triage-robot"]
```

A local file works for repositories the maintainer cannot commit to, which is
four of the five in the corpus. Reading one from the repository as well, so that
its maintainers share their rules, can be added later.

Every state carries its derivation class, and the UI never blurs them:

| class | source |
|---|---|
| `EVENT` | an authoritative GitHub event, alone |
| `POLICY` | an event plus a rule the maintainer wrote down |
| `UNKNOWN` | neither — shown as unknown, never guessed |

### Surfaces

All in the app; every rendered claim links to the event behind it.

- Repo switcher, and sync with progress and cancel.
- Inbox — open pull requests grouped by who holds them, longest wait first.
  The ones waiting on a review are split by the last maintainer reply (author
  active since, nothing since, never answered), unless the token cannot list
  the repository's maintainers. A comment, including a review that only
  comments, does not end the wait for a review.
- Holds — a maintainer sets a pull request aside until a version is tagged,
  another pull request closes, or a named person replies. It leaves the other
  inbox groups until a sync finds that has happened.
- PR detail — state, the timeline that produced it, and the evidence for the
  current state.
- Derivation — one line per event, each pointing at the GitHub object it came
  from.
- Raw events — the stream for one PR, oldest first, as stored.

**Acceptance.** Run against all five corpus repositories through the normal
sync path:

| repo | deterministic coverage of open PRs, with policy |
|---|---|
| astral-sh/ruff | 100% |
| home-assistant/core | 100% |
| kubernetes/kubernetes | 100% |
| tokio-rs/tokio | 100% |
| precogly/precogly | 100% |

Bare coverage — no policy rule — must also be reported per repo and must not
regress below the audit's measurement. Every `UNKNOWN` is enumerated in the test
output with its PR number; a coverage number with no list of what it excluded is
not evidence.

Plus, against the recordings rather than against GitHub now: #382's history
never enters `CHANGES_REQUESTED`, and #322 shows a draft interval from Aug 15 to
Aug 29. The first draft of this bar also named #551 as `CHANGES_REQUESTED` and
#491 as `RE_REVIEW_WAIT`; both were true when the audit ran and #551 has since
moved on, which is what pinning a bar to a live pull request does.

---

## V1.5 — Flow

Where the repository's time goes. Deterministic aggregation over V1's intervals;
no new data required.

- Time to first review, re-review latency, time approved-but-unmerged, time in
  checks, review cycles per PR.
- Lifetime attribution: the share of merged-PR wall-clock spent in each state,
  the table the audit produced by hand.
- The funnel: opened, reached review, changes requested, returned, merged, with
  the drop-off at each step.
- Review load by person and by area.
- The bot queue as its own view: age, grouping, what a batch would contain.

**Acceptance.** Reproduces the audit's per-repo attribution table within
rounding. Every metric names its population in the UI — "173 merged PRs,
2026-09-07 to 09-21" — because a number whose denominator is invisible ends
arguments it should not.

---

## V2 — Issues, through the reply window

The audit found deterministic ground here that the drafted plan assumed was
absent.

- Issue ingestion: comments, labels, assignment, cross-references, close reasons.
- **Reply-window calibration.** Per repository, the cumulative distribution of
  first-reply latency. In all four repositories measured, ~90% of first replies
  that ever arrive have arrived by day seven.
- **The window inbox.** Open issues with no reply from anyone but their author,
  split by whether they are still inside the repository's window. Precogly has
  103 unanswered issues; the useful surface is the handful still in the window,
  not the pile outside it.
- Deterministic duplicate *candidates*: identical stack frames, error strings,
  file paths, linked commits. Candidates are shown as evidence and joined; they
  are never merged or closed by Steward.
- Issue state stays coarse on purpose. "Needs reproduction" is not derivable from
  events and Steward will not pretend otherwise.

**Acceptance.** Reproduces the audit's survival table per repo. The window inbox
for Precogly is small enough to work to zero in one sitting; if it is not, the
window is calibrated wrong and that is the finding.

---

## V2.5 — People

The original problem: maintainers exist in the repository already and nobody has
the bandwidth to notice them.

- Contribution surface per person: areas authored, areas reviewed, areas
  discussed, over a stated window.
- Review reciprocity: who reviews whom, and where a single person is the only
  reviewer for an area.
- Emergent ownership as evidence, never as a score. `sidd190` wrote 45 of
  Precogly's 75 external PRs; the UI shows the 45 and says nothing else.
- Requires per-PR file paths, which V0's ingestion does not pull. That is the
  schema change this version carries.

**Explicitly not here.** No ranking, no readiness percentage, no promotion
suggestion. The maintainer looks at the evidence and decides.

---

## V3 — Repository memory, and the first audition

Sketched, not settled. V3 is the first version where a language model is
permitted to exist at all, so it gets designed after V0 through V2 have shipped
and there is something real to argue against. What follows is the shape, and the
audition table in `0001` is the part to argue with.

- Deterministic retrieval first: full-text and trigram search over historical
  PR and issue discussion, filtered by area, decision-bearing events, and
  outcome. This ships and is useful with no model at all.
- **Then** the audition, run as written in `docs/design/0001-llm-boundary.md`:
  summarising a 200-comment thread whose candidates deterministic retrieval
  already found. It ships only if the deterministic version demonstrably fails at
  something a maintainer needs, and the failure is recorded in the audition
  record alongside it.
- Enrichment renders in its own register, is off by default, and cannot be an
  input to any state transition.

**Acceptance.** Uninstalling every model dependency leaves Steward fully
functional, with one feature visibly absent and no state changed. This is a test,
run in CI, not a principle in a README.

---

## V4 — Live

- GitHub App with webhooks; sync stops being a poll.
- Multiple maintainers against one Steward instance, with per-person inboxes.
- Organisation view across repositories.

Deferred to here deliberately: webhooks are an ingestion optimisation, and
optimising ingestion before the thing it feeds is proven is how this project
would end up as another dashboard.

---

## Validation

Steward is tested by being used. There is no fixture loader and no hand-written
event JSON: tests drive the sync and then assert on what a maintainer would
see. Five repositories are the test suite, each admitted because it fails
differently from the others — ruff presses every button, tokio presses almost
none, kubernetes keeps its state in bot labels, home-assistant runs an enormous
contributor funnel, Precogly self-merges in two minutes. Which repositories, what
each one catches, and what the corpus still has no example of are in
[`docs/corpus.md`](docs/corpus.md).

The one concession to CI: HTTP is recorded and replayed at the socket, so runs
are hermetic and offline. The normalizer's tests already work this way, through
`httpx.MockTransport`; what is missing is the sync recording its own.
Everything above the socket — pagination, normalisation, the fold, the policy
layer, the queries — is the production path.
Cassettes are refreshed on a schedule, and a refresh that changes a coverage
number is a finding to read, not a number to update.

## Non-goals

- Steward never acts on its own. Nothing is merged, closed, labelled or
  commented on unless a maintainer asked for that action, and nothing runs on a
  schedule or on a rule.
- No contributor scores, health scores, or quality ratings.

Whether Steward writes to GitHub at all is open. Read-only keeps a property
worth something: the token can be read-only, so a stranger can check that
Steward cannot damage a repository before pointing it at one. Against that, a
workbench that can only watch leaves the maintainer switching tabs to act.

No longer a non-goal: replacing parts of GitHub's UI. Reviewing code is the
obvious candidate; [`docs/design/0003-facts-and-deltas.md`](docs/design/0003-facts-and-deltas.md)
records a design for it, unscheduled.
