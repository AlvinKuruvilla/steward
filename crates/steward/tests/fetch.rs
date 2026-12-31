//! Tests reading a repository, against a local server in GitHub's place.

use std::sync::{Arc, Mutex};

use futures_util::TryStreamExt;
use serde_json::{Value, json};
use steward::github::{Error, GitHub};
use steward_core::holds::Tag;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};

const RESPONSES: &str = include_str!("../../../tests/data/precogly_rest_timeline.json");

struct Received {
    /// The path and query.
    url: String,
    body: Value,
}

enum Reply {
    Json(Value),
    /// The items of one page, and the URL of the next.
    Page(Value, String),
    Status(u16, Value),
    /// Closes the connection without an answer.
    Hangup,
    /// Closes the connection halfway through the body.
    CutOff,
}

/// What the server was asked for, in order.
type Log = Arc<Mutex<Vec<String>>>;

/// Starts a server that answers with `reply`, given each request and how many came
/// before it.
async fn serve(reply: impl Fn(&Received, usize) -> Reply + Send + 'static) -> (GitHub, Log) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("a free port");
    let address = format!("http://{}", listener.local_addr().expect("an address"));
    let log = Log::default();
    let asked = Arc::clone(&log);
    tokio::spawn(async move {
        loop {
            let (stream, _) = listener.accept().await.expect("a connection");
            let mut stream = BufReader::new(stream);
            let received = receive(&mut stream).await;
            let before = {
                let mut asked = asked.lock().expect("no test panics with the lock");
                asked.push(received.url.clone());
                asked.len() - 1
            };
            answer(stream.into_inner(), reply(&received, before)).await;
        }
    });
    (GitHub::at(&address, "t").expect("a client"), log)
}

async fn receive(stream: &mut BufReader<TcpStream>) -> Received {
    let mut url = String::new();
    let mut length = 0;
    loop {
        let mut line = String::new();
        stream.read_line(&mut line).await.expect("a header");
        let line = line.trim_end().to_ascii_lowercase();
        if url.is_empty() {
            url = line.split(' ').nth(1).expect("a path").to_owned();
        } else if let Some(value) = line.strip_prefix("content-length:") {
            length = value.trim().parse().expect("a length");
        } else if line.is_empty() {
            break;
        }
    }
    let mut body = vec![0; length];
    stream.read_exact(&mut body).await.expect("a body");
    Received {
        url,
        body: serde_json::from_slice(&body).unwrap_or(Value::Null),
    }
}

async fn answer(mut stream: TcpStream, reply: Reply) {
    let (status, link, body, sent) = match reply {
        Reply::Json(body) => (200, String::new(), body, 1),
        Reply::Page(body, next) => {
            let host = stream.local_addr().expect("an address");
            let link = format!("link: <http://{host}{next}>; rel=\"next\"\r\n");
            (200, link, body, 1)
        }
        Reply::Status(status, body) => (status, String::new(), body, 1),
        Reply::Hangup => return,
        Reply::CutOff => (200, String::new(), json!(["cut", "off"]), 2),
    };
    let body = body.to_string();
    // One connection for each request, so that a hangup never meets a reused one, which
    // the HTTP client would repeat by itself.
    let head = format!(
        "HTTP/1.1 {status} -\r\nconnection: close\r\n{link}content-length: {}\r\n\r\n",
        body.len()
    );
    let sent = &body[..body.len() / sent];
    stream
        .write_all(format!("{head}{sent}").as_bytes())
        .await
        .expect("the client reads the answer");
}

fn asked(log: &Log) -> Vec<String> {
    log.lock().expect("no test panics with the lock").clone()
}

#[tokio::test]
async fn events_come_from_every_page_in_the_order_of_the_pull_requests() {
    let recorded: Value = serde_json::from_str(RESPONSES).expect("the responses");
    let pulls = recorded["pulls"].as_array().expect("a list").clone();
    let numbers: Vec<u64> = pulls
        .iter()
        .map(|pull| pull["number"].as_u64().expect("a number"))
        .collect();
    let split = |items: &[Value], url: &str| {
        let (first, second) = items.split_at(items.len() / 2);
        if url.contains("page=2") && !url.contains("per_page=100") {
            Reply::Json(json!(second))
        } else {
            let path = url.split('?').next().expect("a path");
            Reply::Page(json!(first), format!("{path}?page=2"))
        }
    };
    let (github, log) = serve(move |request, _| {
        let path = request.url.split('?').next().expect("a path");
        if path == "/repos/precogly/precogly/pulls" {
            return split(&pulls, &request.url);
        }
        let number = path
            .strip_prefix("/repos/precogly/precogly/issues/")
            .and_then(|rest| rest.strip_suffix("/timeline"))
            .expect("a timeline");
        let items = recorded["timelines"][number].as_array().expect("a list");
        split(items, &request.url)
    })
    .await;

    let events: Vec<_> = github
        .events("precogly", "precogly")
        .try_collect()
        .await
        .expect("a history");

    let read: Vec<u64> = events.iter().map(|one| one[0].subject_number).collect();
    assert_eq!(read, numbers);
    // Compared with Python's events in `normalize.rs`.
    assert_eq!(events.iter().map(Vec::len).sum::<usize>(), 229);
    let asked = asked(&log);
    assert!(asked.contains(&"/repos/precogly/precogly/pulls?state=all&per_page=100".to_owned()));
    // Two pages of pull requests, and two of each timeline.
    assert_eq!(asked.len(), 2 + 2 * numbers.len());
}

#[tokio::test]
async fn a_lost_request_is_sent_again() {
    let (github, log) = serve(|_, before| match before {
        0 => Reply::Hangup,
        _ => Reply::Json(json!({"node_id": "R_1", "permissions": {"push": true}})),
    })
    .await;
    let repository = github.repository("ada", "engine").await.expect("an answer");
    assert_eq!(repository.node_id, "R_1");
    assert!(repository.can_push);
    assert_eq!(asked(&log), ["/repos/ada/engine"; 2]);
}

#[tokio::test]
async fn an_answer_that_was_cut_off_is_asked_for_again() {
    let (github, log) = serve(|_, before| match before {
        0 => Reply::CutOff,
        _ => Reply::Json(json!([])),
    })
    .await;
    let logins = github.maintainers("ada", "engine").await;
    assert!(logins.expect("an answer").is_empty());
    assert_eq!(asked(&log).len(), 2);
}

#[tokio::test]
async fn a_refused_request_gives_githubs_reason() {
    let (github, log) = serve(|_, _| Reply::Status(404, json!({"message": "Not Found"}))).await;
    let error = github.repository("ada", "engine").await.expect_err("404");
    assert_eq!(
        error.to_string(),
        "GitHub answered 404 Not Found for /repos/ada/engine: Not Found"
    );
    assert_eq!(asked(&log).len(), 1);
}

#[tokio::test]
async fn permissions_are_hidden_from_a_token_that_cannot_push() {
    let (github, _) = serve(|_, _| Reply::Json(json!({"node_id": "R_1"}))).await;
    let repository = github.repository("ada", "engine").await.expect("an answer");
    assert!(!repository.can_push);
}

#[tokio::test]
async fn maintainers_are_the_collaborators_who_can_push() {
    let (github, _) = serve(|_, _| {
        Reply::Json(json!([
            {"login": "ada", "role_name": "chief", "permissions": {"push": true}},
            {"login": "grace", "role_name": "read", "permissions": {"push": false}},
        ]))
    })
    .await;
    let logins = github.maintainers("ada", "engine").await;
    assert_eq!(
        logins.expect("an answer").into_iter().collect::<Vec<_>>(),
        ["ada"]
    );
}

fn refs(nodes: Value, next: Option<&str>) -> Reply {
    Reply::Json(json!({"data": {"repository": {"refs": {
        "pageInfo": {"hasNextPage": next.is_some(), "endCursor": next},
        "nodes": nodes,
    }}}}))
}

#[tokio::test]
async fn tags_are_dated_and_read_past_the_first_page() {
    let (github, _) = serve(|request, _| {
        if request.body["variables"]["cursor"] == "second" {
            refs(
                json!([
                    {"name": "v0.5.0", "target": {"committedDate": "2026-12-05T05:08:16Z"}},
                    {"name": "a-tree", "target": {}},
                    null,
                ]),
                None,
            )
        } else {
            refs(
                json!([{"name": "v0.1.0", "target": {"tagger": {"date": "2026-04-28T16:42:29+05:30"}}}]),
                Some("second"),
            )
        }
    })
    .await;
    let tag = |name: &str, dated_at: &str| Tag {
        name: name.to_owned(),
        dated_at: dated_at.parse().expect("a time"),
    };
    assert_eq!(
        github.tags("ada", "engine").await.expect("tags"),
        [
            tag("v0.1.0", "2026-04-28T11:12:29Z"),
            tag("v0.5.0", "2026-12-05T05:08:16Z")
        ]
    );
}

#[tokio::test]
async fn a_missing_tag_list_is_an_error() {
    let page_info = json!({"hasNextPage": false, "endCursor": null});
    for repository in [
        json!(null),
        json!({"refs": null}),
        json!({"refs": {"pageInfo": page_info, "nodes": null}}),
    ] {
        let reply = json!({"data": {"repository": repository}});
        let (github, _) = serve(move |_, _| Reply::Json(reply.clone())).await;
        let error = github.tags("ada", "engine").await.expect_err("no list");
        assert_eq!(error.to_string(), "GitHub sent no tag list for ada/engine");
    }
}

#[tokio::test]
async fn reactions_come_from_every_kind_of_text() {
    let left = |id: &str, login: Option<&str>| {
        json!({"nodes": [{
            "id": id,
            "content": "HEART",
            "createdAt": "2026-12-01T00:00:00Z",
            "user": login.map(|login| json!({"login": login})),
        }]})
    };
    let pull = json!({
        "reactions": left("description", Some("ada")),
        "comments": {"nodes": [
            {"reactions": left("comment", Some("ada"))},
            {"reactions": left("deleted account", None)},
        ]},
        "reviews": {"nodes": [{
            "reactions": left("review", Some("ada")),
            "comments": {"nodes": [{"reactions": left("note", Some("ada"))}, null]},
        }]},
    });
    let (github, _) = serve(move |request, _| {
        assert_eq!(
            request.body["variables"],
            json!({"owner": "ada", "repo": "engine", "number": 5})
        );
        Reply::Json(json!({"data": {"repository": {"pullRequest": pull}}}))
    })
    .await;
    let reactions = github
        .reactions("ada", "engine", 5)
        .await
        .expect("reactions");
    let ids: Vec<&str> = reactions.iter().map(|one| one.node_id.as_str()).collect();
    assert_eq!(ids, ["description", "comment", "review", "note"]);
}

#[tokio::test]
async fn a_query_that_failed_in_part_is_an_error() {
    let (github, _) = serve(|_, _| {
        Reply::Json(json!({
            "data": {"repository": null},
            "errors": [{"type": "NOT_FOUND", "message": "no such repository"}],
        }))
    })
    .await;
    let error = github
        .reactions("ada", "engine", 5)
        .await
        .expect_err("errors");
    assert!(matches!(&error, Error::Query(why) if why == "no such repository"));
}
