//! The recorded events, which both `model.rs` and `state.rs` read.

use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use steward_core::model::{Actor, ActorType, Event, EventKind, SubjectType};

/// The events of the recorded pull requests, as Python normalizes them.
/// `tests/test_shared_events.py` fails if the file is out of date.
const RECORDED: &str = include_str!(
    "../../../../tests/__snapshots__/test_shared_events/test_events_match_the_shared_file.jsonl"
);

/// One line of the file. Its fields are the columns of the `events` table, less
/// `id`, `repo_id` and `ingested_at`.
#[derive(Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Row {
    pub subject_type: SubjectType,
    pub subject_number: u64,
    pub kind: String,
    pub occurred_at: String,
    pub source_id: String,
    pub actor: Option<String>,
    pub actor_type: Option<ActorType>,
    pub payload: Map<String, Value>,
}

pub fn event(row: &Row) -> Event {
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

pub fn recorded() -> Vec<Row> {
    RECORDED
        .lines()
        .map(|line| serde_json::from_str(line).expect("a row"))
        .collect()
}
