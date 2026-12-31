//! Tests which events a GitHub timeline becomes.

#[path = "../../core/tests/common/mod.rs"]
mod common;

use std::collections::BTreeMap;

use common::{event, recorded};
use serde::Deserialize;
use serde_json::{Value, json};
use steward::github::normalize::{NormalizeError, PullRequest, events};
use steward_core::model::{Actor, ActorType, Event, EventKind, ReviewState};

/// GitHub's responses for some of precogly's pull requests.
const RESPONSES: &str = include_str!("../../../tests/data/precogly_rest_timeline.json");

#[derive(Deserialize)]
struct Responses {
    pulls: Vec<PullRequest>,
    timelines: BTreeMap<u64, Vec<Value>>,
}

#[test]
fn the_recorded_responses_become_pythons_events() {
    let Responses {
        pulls,
        mut timelines,
    } = serde_json::from_str(RESPONSES).expect("the responses");
    let actual: Vec<Event> = pulls
        .iter()
        .flat_map(|pull| {
            let timeline = timelines.remove(&pull.number).expect("a timeline");
            events(pull, timeline).expect("a timeline Steward can read")
        })
        .collect();
    let expected: Vec<Event> = recorded().iter().map(event).collect();
    assert_eq!(actual, expected);
}

/// Pull request #5, opened by ada and never closed.
fn pull() -> PullRequest {
    pull_with(json!({}))
}

fn pull_with(changes: Value) -> PullRequest {
    let mut pull = json!({
        "number": 5,
        "title": "a pull request",
        "draft": false,
        "user": user("ada"),
        "created_at": "2026-09-01T12:00:00Z",
        "closed_at": null,
        "merged_at": null,
    });
    merge(&mut pull, changes);
    serde_json::from_value(pull).expect("a pull request")
}

fn user(login: &str) -> Value {
    json!({"login": login, "type": "User"})
}

/// A timeline item by grace, a minute after the opening.
fn item(name: &str, fields: Value) -> Value {
    let mut item = json!({
        "event": name,
        "node_id": "N_1",
        "actor": user("grace"),
        "created_at": "2026-09-01T12:01:00Z",
    });
    merge(&mut item, fields);
    item
}

fn merge(into: &mut Value, fields: Value) {
    let (Value::Object(into), Value::Object(fields)) = (into, fields) else {
        panic!("not objects");
    };
    into.extend(fields);
}

/// The kind that a timeline of one item becomes.
fn kind(item: Value) -> EventKind {
    let events = events(&pull(), vec![item]).expect("a timeline Steward can read");
    let [_opened, event] = <[Event; 2]>::try_from(events).expect("two events");
    event.kind
}

fn refusal(pull: &PullRequest, timeline: Vec<Value>) -> NormalizeError {
    events(pull, timeline).expect_err("should be refused")
}

fn linus() -> Actor {
    Actor {
        name: "linus".to_owned(),
        kind: ActorType::User,
    }
}

#[test]
fn assignments_name_the_assignee() {
    let assignee = json!({"assignee": user("linus")});
    assert_eq!(
        kind(item("assigned", assignee.clone())),
        EventKind::Assigned(linus())
    );
    assert_eq!(
        kind(item("unassigned", assignee)),
        EventKind::Unassigned(linus())
    );
}

#[test]
fn an_assignment_that_names_nobody_is_refused() {
    for fields in [json!({}), json!({"assignee": null})] {
        refusal(&pull(), vec![item("assigned", fields)]);
    }
}

#[test]
fn a_review_request_names_a_user_a_team_or_nobody() {
    let core = Actor {
        name: "core".to_owned(),
        kind: ActorType::Team,
    };
    for (fields, asked) in [
        (json!({"requested_reviewer": user("linus")}), Some(linus())),
        (
            json!({"requested_team": {"slug": "core", "name": "Core"}}),
            Some(core),
        ),
        (json!({"requested_reviewer": null}), None),
        (json!({}), None),
    ] {
        assert_eq!(
            kind(item("review_requested", fields.clone())),
            EventKind::ReviewRequested(asked.clone())
        );
        assert_eq!(
            kind(item("review_request_removed", fields)),
            EventKind::ReviewRequestRemoved(asked)
        );
    }
}

#[test]
fn a_dismissal_keeps_the_state_the_review_held() {
    let review = json!({"dismissed_review": {"state": "changes_requested", "review_id": 77}});
    assert_eq!(
        kind(item("review_dismissed", review)),
        EventKind::ReviewDismissed {
            previous_state: ReviewState::ChangesRequested,
            review_id: "77".to_owned(),
        }
    );
}

#[test]
fn a_review_that_was_never_submitted_is_refused() {
    let review = json!({"user": user("ada"), "state": "pending"});
    let refused = refusal(&pull(), vec![item("reviewed", review)]).to_string();
    assert!(refused.contains("submitted_at"), "{refused}");
}

#[test]
fn a_deleted_account_leaves_no_actor() {
    let comment = item("commented", json!({"user": null}));
    let events = events(&pull(), vec![comment]).expect("a timeline Steward can read");
    assert_eq!(events[1].actor, None);
}

#[test]
fn an_event_steward_does_not_know_is_refused_by_name() {
    let refused = refusal(&pull(), vec![item("teleported", json!({}))]).to_string();
    assert!(
        refused.contains("\"teleported\" event N_1 on #5"),
        "{refused}"
    );
}

#[test]
fn an_ignored_event_is_left_out() {
    let events = events(&pull(), vec![item("subscribed", json!({}))]);
    assert_eq!(events.expect("a timeline Steward can read").len(), 1);
}

#[test]
fn the_first_draft_event_says_how_it_opened() {
    let ready = || item("ready_for_review", json!({}));
    let convert = || item("convert_to_draft", json!({}));
    for (flag, timeline, expected) in [
        (json!(false), vec![ready(), convert(), ready()], true),
        (json!(true), vec![convert()], false),
        (json!(true), vec![], true),
        (json!(false), vec![], false),
    ] {
        let events = events(&pull_with(json!({"draft": flag})), timeline);
        let opened = &events.expect("a timeline Steward can read")[0];
        assert!(
            matches!(opened.kind, EventKind::Opened { draft, .. } if draft == expected),
            "{opened:?}"
        );
    }
    let refused = refusal(&pull_with(json!({"draft": null})), vec![]);
    assert!(matches!(refused, NormalizeError::NoDraftFlag { number: 5 }));
}

#[test]
fn the_first_rename_says_what_it_was_opened_as() {
    let rename =
        |from: &str, to: &str| item("renamed", json!({"rename": {"from": from, "to": to}}));
    let renames = vec![
        rename("first", "second"),
        rename("second", "a pull request"),
    ];
    let events = events(&pull(), renames).expect("a timeline Steward can read");
    assert!(
        matches!(&events[0].kind, EventKind::Opened { title, .. } if title == "first"),
        "{:?}",
        events[0]
    );
}

#[test]
fn an_ending_the_timeline_leaves_out_is_taken_from_the_pull_request() {
    let closed_at = "2026-09-01T12:09:00Z";
    for (merged_at, kind) in [
        (Value::Null, EventKind::Closed(None)),
        (json!(closed_at), EventKind::Merged),
    ] {
        let pull = pull_with(json!({"closed_at": closed_at, "merged_at": merged_at}));
        // It was closed and reopened before, which does not report this ending.
        let earlier = vec![item("closed", json!({})), item("reopened", json!({}))];
        let events = events(&pull, earlier).expect("a timeline Steward can read");
        assert_eq!(events.len(), 4);
        let ending = events.last().expect("an event");
        assert_eq!(ending.kind, kind);
        assert_eq!(
            ending.source_id,
            format!("pr:5:{}:2026-09-01T12:09:00+00:00", kind.name())
        );

        let reported = item("closed", json!({"created_at": closed_at}));
        let events = steward::github::normalize::events(&pull, vec![reported]);
        assert_eq!(events.expect("a timeline Steward can read").len(), 2);
    }
}
