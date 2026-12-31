# 0005 — How the Rust code is split into crates

Status: accepted, 2026-12-30.

As of 2026-12-30 `steward-core` and `steward-store` are written. CI checks that
`steward-core` builds without the standard library. `steward` can read a
repository from GitHub but does not write one to the database yet.
`src-tauri` uses none of these crates yet.

Steward's Python backend is being ported to Rust. The state rules and the database
each get a crate without an HTTP client, for the boundary in
[`0001`](0001-llm-boundary.md). Enrichment, when it is built, gets its own crate
too, and so does the window. All other separation is by module.

## The crates

`steward-core` holds the state and policy rules, `steward-store` holds the
database, `steward` reads GitHub and joins the other two, and the window draws the
screens.

```text
 crates/core       crates/store      crates/steward             src-tauri, later GPUI
 steward-core      steward-store     steward                    the window
 ------------      -------------     -------                    ------------
 model             connection        github  fetch, normalize
 state      <----  migrations  <---- sync                 <---- screens
 policy            queries           views   what a screen shows
 holds

 An arrow points from a crate to one it depends on. steward also depends on
 steward-core directly. steward-core depends on no other crate in the workspace.
```

| crate | network | files | clock |
|---|---|---|---|
| `steward-core` | none: code that tries fails to compile | none: code that tries fails to compile | none: code that tries fails to compile |
| `steward-store` | no HTTP client in its `Cargo.toml`; only review catches use of the standard library's sockets | `steward.db` | yes |
| `steward` | GitHub's API | `steward.toml` | yes |
| the window | avatars, and images in pull request text | none | yes |

`normalize` is in `steward` because it reads GitHub's response types. The core
takes its own types: `Event`, `Tag`, `Reaction` and maintainers' logins.

`views` holds what `api.py` computes for a screen: a pull request's standing, its
intervals and its hold. Tauri commands and GPUI screens both call it, so the two
windows show the same answers.

## What keeps the core offline

Leaving an HTTP client out of `Cargo.toml` is not enough, because Rust's standard
library opens sockets by itself. `steward-core` is `#![no_std]`, which leaves out
the network, files, processes and the clock.

One line, `extern crate std`, would bring them back. CI therefore also checks the
crate for `wasm32v1-none`, a target that has no standard library. The check covers
dependencies too, so one that needs the standard library fails the build.

A probe crate with `jiff`, `serde`, `serde_json` and `toml` passed that check. With
`extern crate std` added, the probe still compiled for macOS but failed the check.

In Python, `policy` reads a file and `holds` matches a regular expression. In the
core, `policy` parses text that `steward` has read, and `holds` parses a tag name
by hand.

## Enrichment

When V3 needs it, `steward-enrich` is a separate crate and a separate process with
its own database file.

- None of the other three library crates depends on it. Its output type is defined
  there, so no function in them can accept one.
- The window starts it behind a Cargo feature that is off by default. A build
  without the feature contains no model code.
- `steward-store` keeps the SQLite authorizer that denies `ATTACH`. `rusqlite` supports
  one through its `hooks` feature.

## The interface

The GPUI window looks the same as the web interface: the same screens, layout,
spacing, type and colours, in both themes. [`0002`](0002-visual-language.md) and the
running web interface are the reference. The first trial of GPUI is to render one
long pull request conversation and compare it side by side with screenshots of the
web version.

## Trade-offs

- **`steward` can still cross the boundary.** It has an HTTP client and hands
  events to `steward-store`, so code in it could call a model and store the answer.
  Splitting it further would not stop that, because the crate that talks to GitHub
  has to produce events. Only review catches that.
- **`no_std` costs convenience.** The core uses `BTreeMap` where most Rust code
  uses `HashMap`, and imports `String` and `Vec` from `alloc`.
- **The database gets its own crate.** Keeping it in `steward` would save a manifest
  and a public interface, but the database connection would then share a crate with
  an HTTP client.
