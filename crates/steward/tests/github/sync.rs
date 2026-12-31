//! Tests copying a repository from GitHub into the database.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use steward::github::GitHub;
use steward::sync::{Progress, Syncs, run};
use steward_core::holds::{Condition, Tagged, Version};
use steward_store::Store;
use tempfile::TempDir;

use crate::RESPONSES;
use crate::server::{Log, Received, Reply, asked, serve};

/// Answers for precogly as it was recorded, with one tag, one maintainer, and one
/// reaction by grace on every pull request.
fn precogly(can_push: bool) -> impl Fn(&Received, usize) -> Reply + Send + 'static {
    let recorded: Value = serde_json::from_str(RESPONSES).expect("the responses");
    move |request, _| {
        let path = request.url.split('?').next().expect("a path");
        if path == "/graphql" {
            return Reply::Json(if request.body["variables"]["number"].is_null() {
                json!({"data": {"repository": {"refs": {
                    "pageInfo": {"hasNextPage": false, "endCursor": null},
                    "nodes": [{"name": "v1.0.0", "target": {"committedDate": "2026-12-01T00:00:00Z"}}],
                }}}})
            } else {
                json!({"data": {"repository": {"pullRequest": {
                    "reactions": {"nodes": [{
                        "id": "RE_1",
                        "content": "HEART",
                        "createdAt": "2026-12-01T00:00:00Z",
                        "user": {"login": "grace"},
                    }]},
                    "comments": {"nodes": []},
                    "reviews": null,
                }}}})
            });
        }
        let rest = path
            .strip_prefix("/repos/precogly/precogly")
            .expect("precogly");
        Reply::Json(match rest {
            "" => json!({"node_id": "R_1", "permissions": {"push": can_push}}),
            "/pulls" => recorded["pulls"].clone(),
            "/collaborators" => json!([{"login": "ada", "permissions": {"push": true}}]),
            timeline => {
                let number = timeline.split('/').nth(2).expect("a number");
                recorded["timelines"][number].clone()
            }
        })
    }
}

fn store() -> (TempDir, Store) {
    let directory = tempfile::tempdir().expect("a directory");
    let store = Store::open(&directory.path().join("steward.db")).expect("a database");
    (directory, store)
}

/// Syncs precogly and gives the number of pull requests, new events and existing ones.
async fn sync(github: &GitHub, store: &mut Store) -> (usize, usize, usize) {
    let mut counts = (0, 0, 0);
    run(github, store, "precogly", "precogly", |written| {
        counts.0 += 1;
        counts.1 += written.new;
        counts.2 += written.existing;
    })
    .await
    .expect("a sync");
    counts
}

#[tokio::test]
async fn a_second_sync_adds_nothing() {
    let (github, _) = serve(precogly(true)).await;
    let (_directory, mut store) = store();

    assert_eq!(sync(&github, &mut store).await, (26, 229, 0));
    assert_eq!(sync(&github, &mut store).await, (26, 0, 229));

    let repository = store.repository("precogly", "precogly").expect("a read");
    let repository = repository.expect("a repository");
    assert!(repository.last_sync.is_some());
    assert_eq!(
        store.pull_requests(repository.id).expect("a read").len(),
        26
    );
    assert_eq!(store.tags(repository.id).expect("a read").len(), 1);
    let maintainers = store.maintainers(repository.id).expect("a read");
    assert_eq!(maintainers, Some(["ada".to_owned()].into()));
}

#[tokio::test]
async fn maintainers_are_not_asked_for_without_push_access() {
    let (github, log) = serve(precogly(false)).await;
    let (_directory, mut store) = store();
    sync(&github, &mut store).await;

    let repository = store.repository("precogly", "precogly").expect("a read");
    let id = repository.expect("a repository").id;
    assert_eq!(store.maintainers(id).expect("a read"), None);
    assert!(!asked(&log).iter().any(|url| url.contains("collaborators")));
}

#[tokio::test]
async fn a_sync_clears_the_holds_of_finished_pull_requests() {
    let (github, log) = serve(precogly(true)).await;
    let (_directory, mut store) = store();
    let recorded: Value = serde_json::from_str(RESPONSES).expect("the responses");
    let open: Vec<u64> = recorded["pulls"]
        .as_array()
        .expect("a list")
        .iter()
        .filter(|pull| pull["state"] == "open")
        .map(|pull| pull["number"].as_u64().expect("a number"))
        .collect();
    let [replied, tagged, ..] = open[..] else {
        panic!("the recording needs two open pull requests");
    };
    // Merged in the recording.
    let merged = 322;

    let id = store
        .add_repository("precogly", "precogly", "R_1")
        .expect("a write");
    let from_grace = Condition::Replied("grace".to_owned());
    let version = Condition::Tagged(Tagged {
        package: None,
        version: Version {
            major: 2,
            minor: 0,
            patch: 0,
        },
    });
    for (number, until) in [
        (replied, &from_grace),
        (merged, &from_grace),
        (tagged, &version),
    ] {
        store.place_hold(id, number, until).expect("a write");
    }
    sync(&github, &mut store).await;

    let mut kept = [replied, tagged];
    kept.sort_unstable();
    let holds = store.holds(id).expect("a read");
    assert_eq!(holds.into_keys().collect::<Vec<_>>(), kept);
    // Only a hold that waits for a reply needs the reactions.
    let reactions = store.reactions(id).expect("a read");
    assert_eq!(reactions.into_keys().collect::<Vec<_>>(), [replied]);
    let queries = asked(&log).iter().filter(|url| *url == "/graphql").count();
    assert_eq!(queries, 2, "one for the tags and one for the reactions");
}

async fn finished(syncs: &Syncs) -> Progress {
    for _ in 0..1000 {
        let progress = syncs.get("precogly", "precogly").expect("a sync");
        if !progress.running() {
            return progress;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("the sync did not finish");
}

#[tokio::test]
async fn a_sync_in_the_background_reports_how_far_it_got() {
    let (github, log): (GitHub, Log) = serve(precogly(true)).await;
    let (directory, _store) = store();
    let database = directory.path().join("steward.db");
    let syncs = Syncs::default();
    assert_eq!(syncs.get("precogly", "precogly"), None);

    let first = syncs.start(github.clone(), database.clone(), "precogly", "precogly");
    let second = syncs.start(github.clone(), database.clone(), "precogly", "precogly");
    assert!(first.running());
    assert_eq!(second.started_at, first.started_at, "it joins the first");

    let progress = finished(&syncs).await;
    assert_eq!(progress.error, None);
    assert_eq!(
        (progress.pull_requests, progress.new, progress.existing),
        (26, 229, 0)
    );
    assert_eq!(syncs.all(), [progress]);
    let reads = asked(&log);
    let started = reads
        .iter()
        .filter(|url| *url == "/repos/precogly/precogly");
    assert_eq!(started.count(), 1);

    syncs.start(github, database, "precogly", "precogly");
    assert_eq!(finished(&syncs).await.existing, 229);
}

#[tokio::test]
async fn a_failed_sync_keeps_what_it_wrote_and_can_start_again() {
    let answers = precogly(true);
    let fail = Arc::new(Mutex::new(true));
    let failing = Arc::clone(&fail);
    let (github, _) = serve(move |request, before| {
        if request.url == "/graphql" && *failing.lock().expect("the flag") {
            return Reply::Status(404, json!({"message": "Not Found"}));
        }
        answers(request, before)
    })
    .await;
    let (directory, store) = store();
    let database = directory.path().join("steward.db");
    let syncs = Syncs::default();

    syncs.start(github.clone(), database.clone(), "precogly", "precogly");
    let progress = finished(&syncs).await;
    assert_eq!(
        progress.error.as_deref(),
        Some("GitHub answered 404 Not Found for /graphql: Not Found")
    );
    let read = || {
        store
            .repository("precogly", "precogly")
            .expect("a read")
            .expect("a repository")
    };
    assert_eq!(read().last_sync, None);
    assert_eq!(store.pull_requests(read().id).expect("a read").len(), 26);

    *fail.lock().expect("the flag") = false;
    syncs.start(github, database, "precogly", "precogly");
    let progress = finished(&syncs).await;
    assert_eq!((progress.error, progress.existing), (None, 229));
    assert!(read().last_sync.is_some());
}
