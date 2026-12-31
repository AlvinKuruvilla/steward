//! Tests what the event log's types accept, and that they read what Python wrote.

use jiff::Timestamp;
use quickcheck::quickcheck;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use steward_core::model::{
    Actor, ActorType, Event, EventKind, IssueStateReason, ReviewState, SubjectType,
};

/// The events of the recorded pull requests, as Python normalizes them.
/// `tests/test_shared_events.py` fails if the file is out of date.
const RECORDED: &str = include_str!(
    "../../../tests/__snapshots__/test_shared_events/test_events_match_the_shared_file.jsonl"
);

/// One line of the file. Its fields are the columns of the `events` table, less
/// `id`, `repo_id` and `ingested_at`.
#[derive(Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Row {
    subject_type: SubjectType,
    subject_number: u64,
    kind: String,
    occurred_at: String,
    source_id: String,
    actor: Option<String>,
    actor_type: Option<ActorType>,
    payload: Map<String, Value>,
}

fn event(row: &Row) -> Event {
    Event {
        subject_type: row.subject_type,
        subject_number: row.subject_number,
        kind: EventKind::decode(&row.kind, row.payload.clone())
            .unwrap_or_else(|err| panic!("{}: {err}", row.source_id)),
        occurred_at: row.occurred_at.parse::<Timestamp>().expect("a timestamp"),
        source_id: row.source_id.clone(),
        actor: match (row.actor.clone(), row.actor_type) {
            (Some(name), Some(kind)) => Some(Actor { name, kind }),
            (None, None) => None,
            half => panic!("{}: half an actor, {half:?}", row.source_id),
        },
    }
}

fn row(event: &Event) -> Row {
    Row {
        subject_type: event.subject_type,
        subject_number: event.subject_number,
        kind: event.kind.name().to_owned(),
        occurred_at: event.occurred_at.to_string(),
        source_id: event.source_id.clone(),
        actor: event.actor.as_ref().map(|actor| actor.name.clone()),
        actor_type: event.actor.as_ref().map(|actor| actor.kind),
        payload: event.kind.payload(),
    }
}

#[test]
fn every_recorded_event_reads_back_unchanged() {
    let rows: Vec<Row> = RECORDED
        .lines()
        .map(|line| serde_json::from_str(line).expect("a row"))
        .collect();
    // An empty or truncated file would pass the loop below. 200 is an arbitrary
    // floor: raising it past the number of recorded events fails the test, and
    // lowering it lets a shorter file pass.
    assert!(rows.len() > 200, "only {} rows", rows.len());
    for expected in rows {
        assert_eq!(row(&event(&expected)), expected);
    }
}

fn every_kind(text: &str, number: u64, flag: bool) -> Vec<EventKind> {
    let text = || text.to_owned();
    let actor = |kind| Actor { name: text(), kind };
    let mut kinds = vec![
        EventKind::Opened {
            title: text(),
            draft: flag,
        },
        EventKind::Renamed {
            before: text(),
            after: text(),
        },
        EventKind::ReadyForReview,
        EventKind::ConvertToDraft,
        EventKind::Reopened,
        EventKind::Closed(None),
        EventKind::Merged,
        EventKind::Commit { oid: text() },
        EventKind::ForcePushed,
        EventKind::ReviewRequested(None),
        EventKind::ReviewRequestRemoved(None),
        EventKind::ReviewRequestRemoved(Some(actor(ActorType::Team))),
        EventKind::Assigned(actor(ActorType::User)),
        EventKind::Unassigned(actor(ActorType::User)),
        EventKind::Labeled { name: text() },
        EventKind::Unlabeled { name: text() },
        EventKind::Comment,
    ];
    kinds.extend(
        [
            IssueStateReason::Completed,
            IssueStateReason::NotPlanned,
            IssueStateReason::Duplicate,
            IssueStateReason::Reopened,
        ]
        .map(|reason| EventKind::Closed(Some(reason))),
    );
    kinds.extend(
        [
            ActorType::User,
            ActorType::Bot,
            ActorType::Organization,
            ActorType::Mannequin,
            ActorType::Team,
        ]
        .map(|kind| EventKind::ReviewRequested(Some(actor(kind)))),
    );
    for state in [
        ReviewState::Pending,
        ReviewState::Commented,
        ReviewState::Approved,
        ReviewState::ChangesRequested,
        ReviewState::Dismissed,
    ] {
        kinds.push(EventKind::Review(state));
        kinds.push(EventKind::ReviewDismissed {
            previous_state: state,
            review_id: text(),
        });
    }
    kinds.extend(
        [SubjectType::PullRequest, SubjectType::Issue].map(|source_type| {
            EventKind::CrossReferenced {
                source_type,
                source_number: number,
            }
        }),
    );
    kinds
}

quickcheck! {
    fn every_kind_reads_back_from_its_json(text: String, number: u64, flag: bool) -> bool {
        every_kind(&text, number, flag).into_iter().all(|kind| {
            // Through text, because that is what the column holds.
            let stored = Value::Object(kind.payload()).to_string();
            let payload = serde_json::from_str(&stored).expect("an object");
            EventKind::decode(kind.name(), payload).expect("a payload it wrote") == kind
        })
    }
}

fn refusal(kind: &str, payload: Value) -> String {
    let Value::Object(payload) = payload else {
        panic!("{payload} is not an object");
    };
    EventKind::decode(kind, payload)
        .expect_err("should be refused")
        .to_string()
}

#[test]
fn a_missing_field_is_named() {
    let refused = refusal("review_dismissed", json!({"previous_state": "APPROVED"}));
    assert!(refused.contains("review_id"), "{refused}");
}

#[test]
fn a_value_outside_the_enum_is_refused() {
    let refused = refusal("review", json!({"state": "APPROVEED"}));
    assert!(refused.contains("APPROVEED"), "{refused}");
}

#[test]
fn a_boolean_is_not_a_number() {
    refusal(
        "cross_referenced",
        json!({"source_type": "issue", "source_number": true}),
    );
}

#[test]
fn a_kind_that_always_carries_a_payload_needs_one() {
    for kind in ["opened", "commit", "review", "assigned", "labeled"] {
        refusal(kind, json!({}));
    }
}

#[test]
fn a_payload_on_a_kind_that_carries_none_is_refused() {
    let refused = refusal("merged", json!({"name": "lgtm"}));
    assert!(refused.contains("merged carries no payload"), "{refused}");
}

#[test]
fn an_unknown_kind_is_refused() {
    let refused = refusal("stale", json!({}));
    assert!(refused.contains("stale"), "{refused}");
}
