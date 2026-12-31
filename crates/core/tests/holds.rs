//! Tests which tag names are a version, and what lifts a hold.

use std::collections::BTreeMap;

use jiff::{Timestamp, ToSpan};
use quickcheck::quickcheck;
use steward_core::holds::{
    Condition, Evidence, Hold, Lifted, Reaction, Tag, Tagged, Version, lifted, parse_tag,
};
use steward_core::model::{Actor, ActorType, Event, EventKind, ReviewState, SubjectType};
use steward_core::state::WorkflowState;

const VIKRAM: &str = "vikram-s-narayan";

fn version(package: Option<&str>, major: u64, minor: u64, patch: u64) -> Tagged {
    Tagged {
        package: package.map(str::to_owned),
        version: Version {
            major,
            minor,
            patch,
        },
    }
}

#[test]
fn a_stable_tag_names_a_package_and_a_version() {
    for (name, expected) in [
        ("v0.5.0", version(None, 0, 5, 0)),
        ("0.5.0", version(None, 0, 5, 0)),
        ("tokio-1.55.1", version(Some("tokio"), 1, 55, 1)),
        ("tokio-util-0.7.20", version(Some("tokio-util"), 0, 7, 20)),
        ("tokio-util-v0.7.20", version(Some("tokio-util"), 0, 7, 20)),
        ("py3.13-1.0.0", version(Some("py3.13"), 1, 0, 0)),
        ("a--1.0.0", version(Some("a-"), 1, 0, 0)),
    ] {
        assert_eq!(parse_tag(name), Some(expected), "{name}");
    }
}

#[test]
fn a_tag_that_is_not_a_stable_version_is_none() {
    for name in [
        "v1.38.0-rc.1",
        "2026.12.0b7",
        "tokio-0.2.0-alpha.5",
        "v0.6",
        "nightly",
        "",
        "..",
        "0..1",
        "v.6.0",
        "0.+6.0",
        "-0.6.0",
        "vv0.6.0",
        "tokio0.6.0",
        // One more than a `u64` holds.
        "0.0.18446744073709551616",
    ] {
        assert_eq!(parse_tag(name), None, "{name}");
    }
}

quickcheck! {
    fn a_written_tag_reads_back(package: Option<String>, major: u64, minor: u64, patch: u64) -> bool {
        let package = package.filter(|package| !package.is_empty());
        let tagged = version(package.as_deref(), major, minor, patch);
        parse_tag(&tagged.to_string()) == Some(tagged)
    }
}

#[test]
fn versions_order_by_number() {
    let of = |major, minor, patch| version(None, major, minor, patch).version;
    assert!(of(0, 10, 0) > of(0, 9, 0));
    assert!(of(1, 0, 0) > of(0, 99, 99));
}

fn day(day: i64) -> Timestamp {
    "2026-12-01T00:00:00Z"
        .parse::<Timestamp>()
        .expect("a timestamp")
        + ((day - 1) * 24).hours()
}

fn event(kind: EventKind, login: &str, at: Timestamp) -> Event {
    Event {
        subject_type: SubjectType::PullRequest,
        subject_number: 763,
        source_id: format!("{}:{login}:{at}", kind.name()),
        kind,
        occurred_at: at,
        actor: Some(Actor {
            name: login.to_owned(),
            kind: ActorType::User,
        }),
    }
}

fn tag(name: &str, at: Timestamp) -> Tag {
    Tag {
        name: name.to_owned(),
        dated_at: at,
    }
}

fn thumbs_up(login: &str, at: Timestamp) -> Reaction {
    Reaction {
        node_id: format!("REA_{login}_{at}"),
        login: login.to_owned(),
        content: "THUMBS_UP".to_owned(),
        at,
    }
}

/// Everything but the hold itself that `lifted` reads.
#[derive(Default)]
struct Log {
    pulls: BTreeMap<u64, Vec<Event>>,
    tags: Vec<Tag>,
    reactions: Vec<Reaction>,
}

impl Log {
    /// What lifts a hold on #763 placed on the 10th.
    fn lifts(&self, until: Condition) -> Option<Lifted<'_>> {
        let hold = Hold {
            until,
            placed_at: day(10),
        };
        lifted(763, &hold, &self.pulls, &self.tags, &self.reactions)
    }

    fn tagged(tags: Vec<Tag>) -> Self {
        Self {
            tags,
            ..Self::default()
        }
    }

    fn said(events: Vec<Event>) -> Self {
        Self {
            pulls: BTreeMap::from([(763, events)]),
            ..Self::default()
        }
    }
}

fn v0_6_0() -> Condition {
    Condition::Tagged(version(None, 0, 6, 0))
}

fn replied(login: &str) -> Condition {
    Condition::Replied(login.to_owned())
}

#[test]
fn other_tags_do_not_lift_a_hold() {
    for name in ["v0.5.9", "v0.6.0-rc.1", "tokio-0.6.0", "nightly"] {
        assert_eq!(Log::tagged(vec![tag(name, day(1))]).lifts(v0_6_0()), None);
    }
}

#[test]
fn the_earliest_tag_at_or_above_the_version_lifts_a_hold() {
    let log = Log::tagged(vec![
        tag("v0.7.0", day(20)),
        // 0.6.0 itself was skipped.
        tag("v0.6.1", day(10)),
        tag("v0.5.0", day(5)),
    ]);
    let expected = Lifted {
        at: day(10),
        by: Evidence::Tag(&log.tags[1]),
    };
    assert_eq!(log.lifts(v0_6_0()), Some(expected));
}

#[test]
fn only_the_same_package_lifts_a_hold() {
    let until = || Condition::Tagged(version(Some("tokio-util"), 0, 7, 21));
    let mut log = Log::tagged(vec![tag("tokio-1.55.1", day(1))]);
    assert_eq!(log.lifts(until()), None);
    log.tags.push(tag("tokio-util-0.7.21", day(2)));
    assert_eq!(log.lifts(until()).map(|lift| lift.at), Some(day(2)));
}

#[test]
fn a_pull_request_lifts_a_hold_while_it_is_merged_or_closed() {
    let opened = || EventKind::Opened {
        title: "feat!: v0.6.0".to_owned(),
        draft: false,
    };
    let closed = || EventKind::Closed(None);
    for (history, expected) in [
        (vec![], None),
        (vec![(opened(), 1)], None),
        (
            vec![(opened(), 1), (closed(), 2), (EventKind::Merged, 2)],
            Some(WorkflowState::Merged),
        ),
        (
            vec![(opened(), 1), (closed(), 2)],
            Some(WorkflowState::Closed),
        ),
        (
            vec![(opened(), 1), (closed(), 2), (EventKind::Reopened, 3)],
            None,
        ),
    ] {
        let events = history
            .into_iter()
            .map(|(kind, on)| event(kind, "someone", day(on)))
            .collect();
        let log = Log {
            pulls: BTreeMap::from([(784, events)]),
            ..Log::default()
        };
        let expected = expected.map(|state| Lifted {
            at: day(2),
            by: Evidence::Pull(state),
        });
        assert_eq!(log.lifts(Condition::PullClosed(784)), expected);
    }
}

#[test]
fn a_pull_request_missing_from_the_log_lifts_nothing() {
    assert_eq!(Log::default().lifts(Condition::PullClosed(784)), None);
}

#[test]
fn a_comment_or_a_review_is_a_reply() {
    for kind in [
        EventKind::Comment,
        EventKind::Review(ReviewState::Commented),
    ] {
        // Placed on the 10th, so this also checks a reply in the same second.
        let log = Log::said(vec![event(kind, VIKRAM, day(10))]);
        let expected = Lifted {
            at: day(10),
            by: Evidence::Reply(&log.pulls[&763][0]),
        };
        assert_eq!(log.lifts(replied("Vikram-S-Narayan")), Some(expected));
    }
}

#[test]
fn the_earliest_reply_after_the_hold_lifts_it() {
    let mut log = Log::said(vec![
        event(EventKind::Comment, VIKRAM, day(9)),
        event(EventKind::Comment, VIKRAM, day(13)),
    ]);
    log.reactions = vec![thumbs_up(VIKRAM, day(12))];
    let expected = Lifted {
        at: day(12),
        by: Evidence::Reaction(&log.reactions[0]),
    };
    assert_eq!(log.lifts(replied(VIKRAM)), Some(expected));
}

#[test]
fn nothing_else_is_a_reply() {
    let label = EventKind::Labeled {
        name: "bug".to_owned(),
    };
    let mut log = Log::said(vec![
        event(EventKind::Comment, VIKRAM, day(9)),
        event(EventKind::Comment, "vedantvijay", day(11)),
        event(label, VIKRAM, day(11)),
    ]);
    log.pulls
        .insert(784, vec![event(EventKind::Comment, VIKRAM, day(11))]);
    log.reactions = vec![thumbs_up(VIKRAM, day(9)), thumbs_up("vedantvijay", day(11))];
    assert_eq!(log.lifts(replied(VIKRAM)), None);
}
