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
> Early development. Steward is a macOS app that you build from this repository;
> there is no download yet. [`ROADMAP.md`](ROADMAP.md) says what each version has
> to prove.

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

## Install

Requires macOS, Rust and [just](https://just.systems).

```sh
gh auth login       # once, with the GitHub CLI; Steward uses its token
just package        # builds window/target/release/Steward.app
```

Move `Steward.app` to Applications. It keeps its database and `steward.toml` in
`~/Library/Application Support/dev.steward.app`. `GITHUB_TOKEN`, where it is set,
is used in place of the GitHub CLI's token.

## Development

Requires Rust and [just](https://just.systems).

```sh
just dev            # the app; its database is in tmp/data
just check          # format, lint and tests
just db             # a SQLite shell on the development database
```

The app (`window/`) draws its screens with [GPUI](https://www.gpui.rs) and uses the
crates in `crates/`. It has been run only on macOS.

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
