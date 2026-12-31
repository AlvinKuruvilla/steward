//! Tests that what is written to the database reads back.

#[path = "../../core/tests/common/mod.rs"]
mod common;

use std::collections::{BTreeMap, BTreeSet};

use common::{event, recorded};
use jiff::Timestamp;
use rusqlite::Connection;
use steward_core::holds::{Condition, Reaction, Tag, Tagged, Version};
use steward_core::model::Event;
use steward_store::{Error, RepositoryId, Store, Written};
use tempfile::TempDir;

/// A new database with one repository in it.
struct Database {
    directory: TempDir,
    store: Store,
    precogly: RepositoryId,
}

impl Database {
    fn new() -> Self {
        let directory = tempfile::tempdir().expect("a directory");
        let store = Store::open(&directory.path().join("steward.db")).expect("a database");
        let precogly = store
            .add_repository("precogly", "precogly", "R_kgDOabc")
            .expect("a repository");
        Self {
            directory,
            store,
            precogly,
        }
    }

    /// Runs SQL that `Store` has no method for.
    fn execute(&self, sql: &str) {
        Connection::open(self.directory.path().join("steward.db"))
            .and_then(|conn| conn.execute_batch(sql))
            .expect("valid SQL");
    }
}

fn at(text: &str) -> Timestamp {
    text.parse().expect("a timestamp")
}

fn recorded_events() -> Vec<Event> {
    recorded().iter().map(event).collect()
}

#[test]
fn a_second_sync_adds_nothing() {
    let mut db = Database::new();
    let events = recorded_events();
    let all = events.len();
    let first = db
        .store
        .write_events(db.precogly, &events)
        .expect("a write");
    let second = db
        .store
        .write_events(db.precogly, &events)
        .expect("a write");
    assert_eq!(
        first,
        Written {
            new: all,
            existing: 0
        }
    );
    assert_eq!(
        second,
        Written {
            new: 0,
            existing: all
        }
    );
}

#[test]
fn events_read_back_in_time_order() {
    let mut db = Database::new();
    let events = recorded_events();
    db.store
        .write_events(db.precogly, &events)
        .expect("a write");

    let mut expected: BTreeMap<u64, Vec<Event>> = BTreeMap::new();
    for event in events {
        expected
            .entry(event.subject_number)
            .or_default()
            .push(event);
    }
    for events in expected.values_mut() {
        // Stable, so events that share a second stay in the order written.
        events.sort_by_key(|event| event.occurred_at);
    }
    assert_eq!(
        db.store.pull_requests(db.precogly).expect("a read"),
        expected
    );
    for (&number, events) in &expected {
        let one = db.store.pull_request(db.precogly, number).expect("a read");
        assert_eq!(one, *events);
    }
    assert!(
        db.store
            .pull_request(db.precogly, 999_999)
            .expect("a read")
            .is_empty()
    );
}

#[test]
fn a_fraction_of_a_second_is_refused_and_writes_nothing() {
    let mut db = Database::new();
    let mut events = recorded_events();
    events.last_mut().expect("an event").occurred_at = at("2026-09-21T18:58:49.5Z");
    db.store
        .write_events(db.precogly, &events)
        .expect_err("should be refused");
    assert!(
        db.store
            .pull_requests(db.precogly)
            .expect("a read")
            .is_empty()
    );
}

#[test]
fn a_row_that_does_not_decode_is_named() {
    for columns in [
        "'stale', 'ada', 'User', '{}'",
        "'labeled', 'ada', 'User', '{}'",
        "'comment', 'ada', 'EnterpriseTeam', '{}'",
        "'comment', 'ada', NULL, '{}'",
    ] {
        let db = Database::new();
        db.execute(&format!(
            "INSERT INTO events (repo_id, subject_type, subject_number, occurred_at, \
                                 source_id, kind, actor, actor_type, payload) \
             VALUES (1, 'pull_request', 5, '2026-09-21T18:58:49Z', 'IC_1', {columns})"
        ));
        let refused = db
            .store
            .pull_requests(db.precogly)
            .expect_err("should be refused");
        assert!(
            matches!(&refused, Error::Event { source_id, .. } if source_id == "IC_1"),
            "{refused}"
        );
    }
}

#[test]
fn a_repository_is_added_once_and_found_by_name() {
    let db = Database::new();
    let again = db
        .store
        .add_repository("precogly", "precogly", "R_kgDOnew")
        .expect("a repository");
    assert_eq!(again, db.precogly);
    db.store
        .add_repository("astral-sh", "ruff", "R_ruff")
        .expect("a repository");

    let names: Vec<String> = db
        .store
        .repositories()
        .expect("a read")
        .into_iter()
        .map(|repository| repository.owner)
        .collect();
    assert_eq!(names, ["astral-sh", "precogly"]);
    assert_eq!(
        db.store.repository("tokio-rs", "tokio").expect("a read"),
        None
    );
}

#[test]
fn a_finished_sync_is_dated() {
    let db = Database::new();
    let last_sync = || {
        db.store
            .repository("precogly", "precogly")
            .expect("a read")
            .expect("a repository")
            .last_sync
    };
    assert_eq!(last_sync(), None);
    db.store.record_sync(db.precogly).expect("a write");
    assert!(last_sync().is_some());
}

#[test]
fn an_unread_maintainer_list_is_not_an_empty_one() {
    let mut db = Database::new();
    let logins = |names: &[&str]| -> BTreeSet<String> {
        names.iter().map(|&name| name.to_owned()).collect()
    };
    assert_eq!(db.store.maintainers(db.precogly).expect("a read"), None);
    for list in [
        Some(logins(&["ada", "grace"])),
        Some(logins(&["grace"])),
        Some(logins(&[])),
        None,
    ] {
        db.store
            .replace_maintainers(db.precogly, list.as_ref())
            .expect("a write");
        assert_eq!(db.store.maintainers(db.precogly).expect("a read"), list);
    }
}

fn v0_6_0(package: Option<&str>) -> Condition {
    Condition::Tagged(Tagged {
        package: package.map(str::to_owned),
        version: Version {
            major: 0,
            minor: 6,
            patch: 0,
        },
    })
}

#[test]
fn a_hold_reads_back() {
    let db = Database::new();
    for until in [
        v0_6_0(None),
        v0_6_0(Some("tokio-util")),
        Condition::PullClosed(784),
        Condition::Replied("vikram-s-narayan".to_owned()),
    ] {
        db.store
            .place_hold(db.precogly, 763, &until)
            .expect("a write");
        let holds = db.store.holds(db.precogly).expect("a read");
        assert_eq!(holds.len(), 1);
        assert_eq!(holds[&763].until, until);
    }
}

#[test]
fn a_changed_hold_is_dated_from_the_change() {
    let db = Database::new();
    db.store
        .place_hold(db.precogly, 763, &v0_6_0(None))
        .expect("a write");
    db.execute("UPDATE holds SET placed_at = '2020-01-01T00:00:00Z'");
    db.store
        .place_hold(db.precogly, 763, &Condition::PullClosed(784))
        .expect("a write");
    let holds = db.store.holds(db.precogly).expect("a read");
    assert!(holds[&763].placed_at > at("2020-01-01T00:00:00Z"));
}

#[test]
fn a_hold_on_its_own_pull_request_is_refused() {
    let db = Database::new();
    db.store
        .place_hold(db.precogly, 763, &Condition::PullClosed(763))
        .expect_err("should be refused");
}

#[test]
fn clearing_a_hold_leaves_the_others() {
    let db = Database::new();
    let docs = db
        .store
        .add_repository("precogly", "docs", "R_docs")
        .expect("a repository");
    for (repository, number) in [(db.precogly, 763), (db.precogly, 760), (docs, 763)] {
        db.store
            .place_hold(repository, number, &v0_6_0(None))
            .expect("a write");
    }
    db.store.clear_hold(db.precogly, 763).expect("a write");

    let held = |repository| -> Vec<u64> {
        let holds = db.store.holds(repository).expect("a read");
        holds.into_keys().collect()
    };
    assert_eq!(held(db.precogly), [760]);
    assert_eq!(held(docs), [763]);
}

#[test]
fn replacing_the_tags_drops_a_deleted_one() {
    let mut db = Database::new();
    let tag = |name: &str| Tag {
        name: name.to_owned(),
        dated_at: at("2026-12-05T05:08:18Z"),
    };
    let both = [tag("v0.5.0"), tag("v0.5.1")];
    for tags in [&both[..], &both[..1]] {
        db.store.replace_tags(db.precogly, tags).expect("a write");
        assert_eq!(db.store.tags(db.precogly).expect("a read"), tags);
    }
}

#[test]
fn replacing_the_reactions_drops_a_removed_one() {
    let mut db = Database::new();
    let reaction = |node_id: &str| Reaction {
        node_id: node_id.to_owned(),
        login: "vikram-s-narayan".to_owned(),
        content: "THUMBS_UP".to_owned(),
        at: at("2026-12-11T00:00:00Z"),
    };
    let both = BTreeMap::from([
        (760, vec![reaction("REA_2")]),
        (763, vec![reaction("REA_1")]),
    ]);
    let one = BTreeMap::from([(763, vec![reaction("REA_1")])]);
    for reactions in [both, one] {
        db.store
            .replace_reactions(db.precogly, &reactions)
            .expect("a write");
        assert_eq!(db.store.reactions(db.precogly).expect("a read"), reactions);
    }
}

#[test]
fn a_snapshot_does_not_see_a_write_made_during_it() {
    let directory = tempfile::tempdir().expect("a directory");
    let path = directory.path().join("steward.db");
    let reader = Store::open(&path).expect("a database");
    let writer = Store::open(&path).expect("a database");
    let count = |store: &Store| store.repositories().expect("a read").len();
    reader
        .snapshot(|reader| {
            assert_eq!(count(reader), 0);
            writer.add_repository("ada", "engine", "R_1")?;
            assert_eq!(count(reader), 0);
            Ok::<_, Error>(())
        })
        .expect("a snapshot");
    assert_eq!(count(&reader), 1);
}
