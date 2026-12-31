//! Tests of fetching and syncing from GitHub, against a local server in its place.

mod conversation;
mod fetch;
mod server;
mod sync;

/// GitHub's responses for some of precogly's pull requests.
const RESPONSES: &str = include_str!("../../../../tests/data/precogly_rest_timeline.json");
