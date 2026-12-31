//! The event log. Rows are only ever added.

use std::collections::BTreeMap;

use rusqlite::{Params, Row};
use steward_core::model::{Actor, Event, EventKind, SubjectType};

use crate::{Error, RepositoryId, Store, from_text, text, timestamp};

/// How many events a write added, and how many were already in the log.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Written {
    pub new: usize,
    pub existing: usize,
}

/// The columns of an event, before they are decoded.
struct Stored {
    subject_type: String,
    subject_number: u64,
    kind: String,
    occurred_at: jiff::Timestamp,
    source_id: String,
    actor: Option<String>,
    actor_type: Option<String>,
    payload: String,
}

impl Stored {
    fn read(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            subject_type: row.get("subject_type")?,
            subject_number: row.get("subject_number")?,
            kind: row.get("kind")?,
            occurred_at: timestamp(row, "occurred_at")?,
            source_id: row.get("source_id")?,
            actor: row.get("actor")?,
            actor_type: row.get("actor_type")?,
            payload: row.get("payload")?,
        })
    }

    fn decode(self) -> Result<Event, Error> {
        let source_id = self.source_id.clone();
        self.try_decode()
            .map_err(|source| Error::Event { source_id, source })
    }

    fn try_decode(self) -> Result<Event, Box<dyn std::error::Error + Send + Sync>> {
        let actor = match (self.actor, self.actor_type) {
            (Some(name), Some(kind)) => Some(Actor {
                name,
                kind: from_text(kind)?,
            }),
            (None, None) => None,
            (Some(_), None) => return Err("it has an actor without a type".into()),
            (None, Some(_)) => return Err("it has an actor type without an actor".into()),
        };
        Ok(Event {
            subject_type: from_text(self.subject_type)?,
            subject_number: self.subject_number,
            kind: EventKind::decode(&self.kind, serde_json::from_str(&self.payload)?)?,
            occurred_at: self.occurred_at,
            source_id: self.source_id,
            actor,
        })
    }
}

impl Store {
    /// Adds the events that the log does not have yet, all of them or none.
    ///
    /// # Errors
    ///
    /// If a write fails. The schema refuses an event whose time has a fraction of a
    /// second, because GitHub reports whole seconds.
    pub fn write_events(
        &mut self,
        repository: RepositoryId,
        events: &[Event],
    ) -> Result<Written, Error> {
        let transaction = self.conn.transaction()?;
        let mut new = 0;
        for event in events {
            new += transaction
                .prepare_cached(
                    "INSERT INTO events ( \
                         repo_id, subject_type, subject_number, kind, occurred_at, \
                         actor, actor_type, payload, source_id \
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9) \
                     ON CONFLICT (repo_id, subject_type, subject_number, source_id) \
                     DO NOTHING",
                )?
                .execute((
                    repository.0,
                    text(&event.subject_type),
                    event.subject_number,
                    event.kind.name(),
                    event.occurred_at.to_string(),
                    event.actor.as_ref().map(|actor| &actor.name),
                    event.actor.as_ref().map(|actor| text(&actor.kind)),
                    serde_json::Value::Object(event.kind.payload()).to_string(),
                    &event.source_id,
                ))?;
        }
        transaction.commit()?;
        Ok(Written {
            new,
            existing: events.len() - new,
        })
    }

    /// The events of every pull request in the repository, by its number.
    ///
    /// Each list is in time order. Events that share a second are in the order they
    /// were written.
    ///
    /// # Errors
    ///
    /// If the query fails, or if a row does not decode.
    pub fn pull_requests(
        &self,
        repository: RepositoryId,
    ) -> Result<BTreeMap<u64, Vec<Event>>, Error> {
        let events = self.read_events(
            "WHERE repo_id = ?1 AND subject_type = ?2",
            (repository.0, text(&SubjectType::PullRequest)),
        )?;
        let mut by_number: BTreeMap<u64, Vec<Event>> = BTreeMap::new();
        for event in events {
            by_number
                .entry(event.subject_number)
                .or_default()
                .push(event);
        }
        Ok(by_number)
    }

    /// One pull request's events, in the order [`Store::pull_requests`] gives them.
    /// The list is empty if the log has none.
    ///
    /// # Errors
    ///
    /// If the query fails, or if a row does not decode.
    pub fn pull_request(&self, repository: RepositoryId, number: u64) -> Result<Vec<Event>, Error> {
        self.read_events(
            "WHERE repo_id = ?1 AND subject_type = ?2 AND subject_number = ?3",
            (repository.0, text(&SubjectType::PullRequest), number),
        )
    }

    fn read_events(&self, filter: &'static str, params: impl Params) -> Result<Vec<Event>, Error> {
        // `events_subject_idx` is already in this order, so SQLite sorts nothing.
        self.conn
            .prepare(&format!(
                "SELECT subject_type, subject_number, kind, occurred_at, source_id, \
                        actor, actor_type, payload \
                 FROM events {filter} ORDER BY subject_number, occurred_at, id"
            ))?
            .query_map(params, Stored::read)?
            .map(|stored| stored?.decode())
            .collect()
    }
}
