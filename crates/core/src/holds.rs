//! What a held pull request waits for, and whether that has happened.
//!
//! A hold sets a pull request aside until a version is tagged, another pull
//! request is merged or closed, or a named person replies.

use alloc::borrow::ToOwned;
use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

use jiff::Timestamp;

use crate::model::{Event, EventKind};
use crate::policy::Policy;
use crate::state::{WorkflowState, current};

/// A stable version. A prerelease has none.
// The derived order compares these fields as numbers, first to last, so 0.10.0 is
// above 0.9.0 and 1.0.0 is above 0.99.99.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
}

/// A package at a version.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tagged {
    /// The tag's prefix, for a repository that versions several packages:
    /// `tokio-util` in `tokio-util-0.7.20`.
    pub package: Option<String>,
    pub version: Version,
}

/// Writes the tag name without a `v`, which [`parse_tag`] reads back.
impl fmt::Display for Tagged {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(package) = &self.package {
            write!(f, "{package}-")?;
        }
        let Version {
            major,
            minor,
            patch,
        } = self.version;
        write!(f, "{major}.{minor}.{patch}")
    }
}

/// What lifts a hold.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Condition {
    /// The same package tagged at this version or above.
    Tagged(Tagged),
    /// Another pull request in the same repository, by number, merged or closed.
    PullClosed(u64),
    /// A comment, review or reaction on the held pull request from this login.
    Replied(String),
}

/// A pull request set aside until its condition is met.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hold {
    pub until: Condition,
    pub placed_at: Timestamp,
}

/// A git tag, named as GitHub sends it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tag {
    pub name: String,
    /// The tagger's date for an annotated tag, the commit's for a lightweight one.
    pub dated_at: Timestamp,
}

/// An emoji left on a pull request's description, comments or reviews.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reaction {
    pub node_id: String,
    pub login: String,
    /// GitHub's name for it, such as `THUMBS_UP`.
    pub content: String,
    pub at: Timestamp,
}

/// When a condition was met, and by what.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Lifted<'a> {
    pub at: Timestamp,
    pub by: Evidence<'a>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Evidence<'a> {
    Tag(&'a Tag),
    /// Whether the other pull request was merged or closed.
    Pull(WorkflowState),
    /// A comment or a review.
    Reply(&'a Event),
    Reaction(&'a Reaction),
}

/// Reads the package and version a tag names, or `None` if it names no stable
/// version.
///
/// `v0.6.0` and `0.6.0` are the same version.
#[must_use]
pub fn parse_tag(name: &str) -> Option<Tagged> {
    // From the right, because a package name can hold dots, digits and hyphens.
    // Text after the patch number fails the parse, so `v0.6.0-rc.1` does not lift
    // a hold on 0.6.0 while only the release candidate is out.
    let (rest, patch) = name.rsplit_once('.')?;
    let (rest, minor) = rest.rsplit_once('.')?;
    let prefix = rest.trim_end_matches(|c: char| c.is_ascii_digit());
    let major = &rest[prefix.len()..];

    let prefix = prefix.strip_suffix('v').unwrap_or(prefix);
    let package = match prefix.strip_suffix('-') {
        Some(package) if !package.is_empty() => Some(package.to_owned()),
        None if prefix.is_empty() => None,
        _ => return None,
    };
    Some(Tagged {
        package,
        version: Version {
            major: number(major)?,
            minor: number(minor)?,
            patch: number(patch)?,
        },
    })
}

/// Reads ASCII digits. `str::parse` alone would also accept `+6`.
fn number(digits: &str) -> Option<u64> {
    if digits.bytes().all(|byte| byte.is_ascii_digit()) {
        digits.parse().ok()
    } else {
        None
    }
}

/// How the hold on pull request `number` lifted, or `None` while it stands.
///
/// `pulls` is the event log by pull request number, and `reactions` are the ones on
/// `number`. A pull request missing from `pulls` counts as still open.
#[must_use]
pub fn lifted<'a>(
    number: u64,
    hold: &Hold,
    pulls: &'a BTreeMap<u64, Vec<Event>>,
    tags: &'a [Tag],
    reactions: &'a [Reaction],
) -> Option<Lifted<'a>> {
    let events = |number| pulls.get(number).map_or(&[][..], Vec::as_slice);
    match &hold.until {
        Condition::Tagged(until) => tagged(until, tags),
        Condition::PullClosed(other) => closed(events(other)),
        Condition::Replied(login) => replied(login, hold.placed_at, events(&number), reactions),
    }
}

fn closed(events: &[Event]) -> Option<Lifted<'static>> {
    // Read from the pull request's current state, so reopening it puts the hold
    // back. Rules and maintainers do not affect whether it is merged or closed.
    let now = current(events, &Policy::default(), None)?;
    let state = now.standing.state;
    state.is_finished().then_some(Lifted {
        at: now.start,
        by: Evidence::Pull(state),
    })
}

fn tagged<'a>(until: &Tagged, tags: &'a [Tag]) -> Option<Lifted<'a>> {
    // At or above, so that a version the project skips does not hold forever:
    // 0.6.1 lifts a hold on 0.6.0.
    tags.iter()
        .filter(|tag| {
            parse_tag(&tag.name).is_some_and(|named| {
                named.package == until.package && named.version >= until.version
            })
        })
        .min_by_key(|tag| tag.dated_at)
        .map(|tag| Lifted {
            at: tag.dated_at,
            by: Evidence::Tag(tag),
        })
}

fn replied<'a>(
    login: &str,
    since: Timestamp,
    events: &'a [Event],
    reactions: &'a [Reaction],
) -> Option<Lifted<'a>> {
    // GitHub ignores case in a login.
    let wrote = |event: &&Event| {
        matches!(event.kind, EventKind::Comment | EventKind::Review(_))
            && event
                .actor
                .as_ref()
                .is_some_and(|actor| actor.name.eq_ignore_ascii_case(login))
    };
    let events = events.iter().filter(wrote).map(|event| Lifted {
        at: event.occurred_at,
        by: Evidence::Reply(event),
    });
    let reactions = reactions
        .iter()
        .filter(|reaction| reaction.login.eq_ignore_ascii_case(login))
        .map(|reaction| Lifted {
            at: reaction.at,
            by: Evidence::Reaction(reaction),
        });
    // `>=`, because times are whole seconds: a reply in the same second as the
    // hold may have come after it.
    events
        .chain(reactions)
        .filter(|reply| reply.at >= since)
        .min_by_key(|reply| reply.at)
}
