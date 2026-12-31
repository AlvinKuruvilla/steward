//! Tests what the event log's types accept, and that they read the recorded events.

mod common;

use common::{Row, event, recorded};
use quickcheck::quickcheck;
use serde_json::{Value, json};
use steward_core::model::{
    Actor, ActorType, Event, EventKind, IssueStateReason, ReviewState, SubjectType,
};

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
    let rows = recorded();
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
