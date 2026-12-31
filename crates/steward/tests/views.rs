//! Tests what the screens show, on the recorded precogly pull requests.

#[path = "../../core/tests/common/mod.rs"]
mod common;

use std::collections::{BTreeMap, BTreeSet};

use common::{event, recorded};
use jiff::Timestamp;
use steward::sync::Progress;
use steward::views::{
    Error, Held, Standing, Until, Which, clear_hold, place_hold, pull_request, queue, repositories,
};
use steward_core::holds::{Reaction, Tag};
use steward_core::model::{Event, EventKind};
use steward_core::policy::Policy;
use steward_core::state::WorkflowState;
use steward_store::{RepositoryId, Store};
use tempfile::TempDir;

struct Precogly {
    store: Store,
    id: RepositoryId,
    _directory: TempDir,
}

/// The recorded repository, with two maintainers and one tag.
fn precogly() -> Precogly {
    let directory = tempfile::tempdir().expect("a directory");
    let mut store = Store::open(&directory.path().join("steward.db")).expect("a database");
    let id = store
        .add_repository("precogly", "precogly", "R_1")
        .expect("a write");
    let events: Vec<Event> = recorded().iter().map(event).collect();
    store.write_events(id, &events).expect("a write");
    let logins = ["AlvinKuruvilla", "vikram-s-narayan"].map(str::to_owned);
    store
        .replace_maintainers(id, Some(&BTreeSet::from(logins)))
        .expect("a write");
    let mut precogly = Precogly {
        store,
        id,
        _directory: directory,
    };
    precogly.tag(&[("v0.5.0", "2026-12-05T00:00:00Z")]);
    precogly
}

impl Precogly {
    fn tag(&mut self, tags: &[(&str, &str)]) {
        let tags: Vec<Tag> = tags
            .iter()
            .map(|(name, dated_at)| Tag {
                name: (*name).to_owned(),
                dated_at: time(dated_at),
            })
            .collect();
        self.store.replace_tags(self.id, &tags).expect("a write");
    }

    fn queue(&self, which: Which) -> Vec<Standing> {
        queue(
            &self.store,
            &Policy::default(),
            "precogly",
            "precogly",
            which,
        )
        .expect("a queue")
    }

    fn first(&self, state: WorkflowState) -> u64 {
        let all = self.queue(Which::All);
        let found = all.iter().find(|standing| standing.state == state);
        found.expect("a pull request in the state").number
    }

    fn hold(&self, number: u64, until: &Until) -> Result<Held, Error> {
        place_hold(&self.store, "precogly", "precogly", number, until)
    }

    /// The hold in the queue, checked to be the one on the pull request's page.
    fn shown(&self, number: u64) -> Option<Held> {
        let rules = Policy::default();
        let page = pull_request(&self.store, &rules, "precogly", "precogly", number);
        let queue = self.queue(Which::Open);
        let row = queue.into_iter().find(|row| row.number == number);
        let row = row.expect("an open pull request");
        assert_eq!(row, page.expect("a page").standing);
        row.hold
    }

    /// Adds an event by a maintainer, after every recorded one.
    fn happens(&mut self, number: u64, kind: EventKind) {
        let first = self.store.pull_request(self.id, number).expect("a read");
        let event = Event {
            source_id: format!("later:{number}"),
            occurred_at: time("2100-01-01T00:00:00Z"),
            actor: Some(steward_core::model::Actor {
                name: "vikram-s-narayan".to_owned(),
                kind: steward_core::model::ActorType::User,
            }),
            kind,
            ..first[0].clone()
        };
        self.store.write_events(self.id, &[event]).expect("a write");
    }
}

fn time(text: &str) -> Timestamp {
    text.parse().expect("a time")
}

fn version(version: &str) -> Until {
    Until::Version {
        version: version.to_owned(),
    }
}

fn reply(login: &str) -> Until {
    Until::Reply {
        login: login.to_owned(),
    }
}

#[test]
fn the_queue_lists_open_pull_requests_with_the_longest_wait_first() {
    let precogly = precogly();
    let open = precogly.queue(Which::Open);
    assert!(open.is_sorted_by_key(|standing| standing.since));
    assert!(open.iter().all(|standing| !standing.state.is_finished()));
    assert_eq!(precogly.queue(Which::All).len(), 26);
    assert!(open.len() < 26);
}

#[test]
fn a_page_has_every_event_and_ends_in_the_state_the_queue_shows() {
    let precogly = precogly();
    let rules = Policy::default();
    let page = pull_request(&precogly.store, &rules, "precogly", "precogly", 554).expect("a page");
    let stored = precogly
        .store
        .pull_request(precogly.id, 554)
        .expect("a read");
    assert_eq!(page.events.len(), stored.len());
    assert!(page.events.iter().any(|event| event.actor_is_maintainer));
    let last = page.episodes.last().expect("an episode");
    assert_eq!((last.state, last.end), (page.standing.state, None));
}

#[test]
fn what_was_never_synced_is_an_error() {
    let precogly = precogly();
    let rules = Policy::default();
    let error = queue(&precogly.store, &rules, "ada", "engine", Which::Open).expect_err("none");
    assert_eq!(error.to_string(), "ada/engine has no events; sync it first");
    let error = pull_request(&precogly.store, &rules, "precogly", "precogly", 999_999);
    assert_eq!(
        error.expect_err("none").to_string(),
        "no events for precogly/precogly#999999"
    );
}

#[test]
fn a_version_hold_lifts_when_it_is_tagged() {
    let mut precogly = precogly();
    let number = precogly.queue(Which::Open)[0].number;
    assert_eq!(precogly.shown(number), None);

    let placed = precogly.hold(number, &version("v0.6.0")).expect("a hold");
    assert_eq!(placed.until, version("0.6.0"));
    assert_eq!((placed.lifted_at, &placed.lifted_by), (None, &None));
    assert_eq!(precogly.shown(number), Some(placed));

    let later = "2100-01-01T00:00:00Z";
    precogly.tag(&[("v0.5.0", "2026-12-05T00:00:00Z"), ("v0.6.1", later)]);
    let held = precogly.shown(number).expect("a hold");
    assert_eq!(held.lifted_at, Some(time(later)));
    assert_eq!(held.lifted_by.as_deref(), Some("v0.6.1"));
}

#[test]
fn a_pull_request_hold_lifts_when_the_other_closes() {
    let mut precogly = precogly();
    let open = precogly.queue(Which::Open);
    let (number, other) = (open[0].number, open[1].number);
    precogly
        .hold(number, &Until::Pull { number: other })
        .expect("a hold");
    assert_eq!(precogly.shown(number).expect("a hold").lifted_at, None);

    precogly.happens(other, EventKind::Closed(None));
    let held = precogly.shown(number).expect("a hold");
    assert_eq!(held.lifted_by.as_deref(), Some("CLOSED"));
}

#[test]
fn a_reply_hold_lifts_on_a_comment_or_a_reaction() {
    let mut precogly = precogly();
    let open = precogly.queue(Which::Open);
    let (commented, reacted) = (open[0].number, open[1].number);
    for number in [commented, reacted] {
        let placed = precogly.hold(number, &reply("Vikram-S-Narayan"));
        // Stored as GitHub spells it.
        assert_eq!(placed.expect("a hold").until, reply("vikram-s-narayan"));
        assert_eq!(precogly.shown(number).expect("a hold").lifted_at, None);
    }

    precogly.happens(commented, EventKind::Comment);
    let reaction = Reaction {
        node_id: "REA_1".to_owned(),
        login: "vikram-s-narayan".to_owned(),
        content: "THUMBS_UP".to_owned(),
        at: time("2100-01-01T00:00:00Z"),
    };
    let reactions = BTreeMap::from([(reacted, vec![reaction])]);
    precogly
        .store
        .replace_reactions(precogly.id, &reactions)
        .expect("a write");
    let by = |number| precogly.shown(number).expect("a hold").lifted_by;
    assert_eq!(by(commented).as_deref(), Some("comment"));
    assert_eq!(by(reacted).as_deref(), Some("THUMBS_UP"));
}

#[test]
fn a_hold_that_cannot_work_is_refused() {
    let precogly = precogly();
    let number = precogly.queue(Which::Open)[0].number;
    let merged = precogly.first(WorkflowState::Merged);
    let pull = |number| Until::Pull { number };
    for (until, message) in [
        (
            version("v0.6"),
            "'v0.6' is not a version. Write it as 0.6.0 or name-0.6.0".to_owned(),
        ),
        (
            version("docs-0.6.0"),
            "no tag here is named like 'docs-0.6.0'. Tag prefixes: no prefix".to_owned(),
        ),
        (
            version("0.4.9"),
            "v0.5.0 is already tagged, at or above 0.4.9".to_owned(),
        ),
        (
            pull(999_999),
            "no pull request #999999 has been read. Read again if it is new".to_owned(),
        ),
        (pull(number), format!("#{number} cannot wait for itself")),
        (pull(merged), format!("#{merged} is already merged")),
        (
            reply("vikram-s-naryan"),
            "'vikram-s-naryan' has not taken part in any pull request here".to_owned(),
        ),
    ] {
        let refused = precogly.hold(number, &until).expect_err("a refusal");
        assert_eq!(refused.to_string(), message);
        assert_eq!(precogly.shown(number), None);
    }
    let refused = precogly
        .hold(merged, &version("0.6.0"))
        .expect_err("merged");
    assert_eq!(refused.to_string(), format!("#{merged} is already merged"));
}

#[test]
fn any_prefix_is_accepted_before_the_first_tag() {
    let mut precogly = precogly();
    precogly.tag(&[]);
    let number = precogly.queue(Which::Open)[0].number;
    precogly
        .hold(number, &version("docs-0.1.0"))
        .expect("a hold");
}

#[test]
fn a_cleared_hold_is_gone() {
    let precogly = precogly();
    let number = precogly.queue(Which::Open)[0].number;
    precogly.hold(number, &version("0.6.0")).expect("a hold");
    // The second finds nothing to remove.
    for _ in 0..2 {
        clear_hold(&precogly.store, "precogly", "precogly", number).expect("a write");
    }
    assert_eq!(precogly.shown(number), None);
}

#[test]
fn a_repository_is_listed_during_its_first_sync_and_after() {
    let precogly = precogly();
    precogly.store.record_sync(precogly.id).expect("a write");
    let sync = |owner: &str, name: &str| Progress {
        owner: owner.to_owned(),
        name: name.to_owned(),
        started_at: time("2026-12-30T00:00:00Z"),
        pull_requests: 3,
        new: 9,
        existing: 0,
        finished_at: None,
        error: None,
    };
    let syncs = vec![sync("precogly", "precogly"), sync("ada", "engine")];
    let rows = repositories(&precogly.store, syncs).expect("a read");
    let [engine, known] = &rows[..] else {
        panic!("{rows:?}");
    };
    assert_eq!((engine.owner.as_str(), engine.last_sync), ("ada", None));
    assert!(known.last_sync.is_some());
    for row in [engine, known] {
        assert!(row.syncing);
        assert_eq!(row.pull_requests_read, 3);
    }
}
