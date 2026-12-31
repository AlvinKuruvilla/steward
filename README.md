<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/steward-dark.svg">
  <img src="assets/steward.svg" alt="" width="40" height="40">
</picture>

# Steward

[![CI](https://github.com/AlvinKuruvilla/steward/actions/workflows/ci.yml/badge.svg)](https://github.com/AlvinKuruvilla/steward/actions/workflows/ci.yml)
[![License](https://img.shields.io/github/license/AlvinKuruvilla/steward?color=blue)](LICENSE)

A workbench for running an open-source repository. Steward reads GitHub's event
stream and tells a maintainer what is waiting on whom, with the events that say
so.

> [!NOTE]
> Early development. Steward is a desktop app that runs from this repository
> with `just dev`; there is no packaged build yet. [`ROADMAP.md`](ROADMAP.md)
> says what each version has to prove.

## Why

GitHub answers "what needs me today" with a list sorted by update time, and its
current fields cannot do better. `isDraft` says whether a pull request is a draft
now, not how long it was one; a review that only commented looks like one that
asked for changes.

The event stream answers both exactly. Folding it classified every open pull
request across the five repositories in [`docs/corpus.md`](docs/corpus.md),
1,255 in all, once one policy rule was supplied.

## How it works

GitHub stays canonical. Steward keeps an append-only log of the events GitHub
reported and folds it into `(workflow_state, blocked_on)` at read time, so the
same events always give the same answer and every claim links to the event
behind it.

Each answer says where it came from: `EVENT` when the events alone decide it,
`POLICY` when a rule from `steward.toml` was needed, `UNKNOWN` when neither.

## Non-goals

- No autonomous action. Nothing is merged, closed, labelled or commented on
  unless a maintainer asked for it. Nothing runs on a schedule or on a rule.
- No contributor scores, rankings or promotion suggestions.
- No language model anywhere near canonical state. See
  [`docs/design/0001-llm-boundary.md`](docs/design/0001-llm-boundary.md).

## Development

Requires Rust, pnpm and [just](https://just.systems).

```sh
just dev            # the app, with hot reload; its database is in tmp/data
just check          # types in TypeScript; format, lint and tests in Rust
just db             # a SQLite shell on the development database
```

The app is a Tauri window (`src-tauri/`) around the interface (`web/`). The
interface calls the commands in `src-tauri/src/main.rs`, which use the crates in
`crates/`.

Tests use recorded data, and the GitHub client's tests serve it from a local
server, so they need no internet connection and no token. Each one gets its own
database file, so `just test` never touches the one you have synced into.

## Documentation

- [`ROADMAP.md`](ROADMAP.md) — the versions, and the acceptance bar for each.
- [`docs/corpus.md`](docs/corpus.md) — the test repositories, what each one
  catches, and what the corpus still has no example of.
- [`docs/design/0001-llm-boundary.md`](docs/design/0001-llm-boundary.md) — where a
  model is allowed to be.
- [`docs/design/0002-visual-language.md`](docs/design/0002-visual-language.md) —
  the interface, with token values.
- [`docs/design/0003-facts-and-deltas.md`](docs/design/0003-facts-and-deltas.md) —
  facts rather than verdicts, the proposed delta view, and a parked code review
  design.
- [`docs/design/0004-event-log.md`](docs/design/0004-event-log.md) — why the event
  log reads REST, keeps only normalized events, and uses one flat event type.
- [`docs/design/0005-rust-crates.md`](docs/design/0005-rust-crates.md) — the Rust
  crates, and what keeps two of them offline.

## License

Apache-2.0. See [`LICENSE`](LICENSE).
