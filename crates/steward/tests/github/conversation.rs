//! Tests reading what people wrote on a pull request.

use serde_json::{Value, json};
use steward::github::Conversation;

use crate::server::{Reply, serve};

const PAGE: &str = "https://github.com/precogly/precogly/pull/763";

/// Reads pull request #763, whose timeline is `timeline`.
async fn conversation(timeline: Value) -> Conversation {
    let (github, _) = serve(move |request, _| {
        // Without this media type GitHub leaves `body_html` out.
        assert_eq!(request.accept, "application/vnd.github.full+json");
        Reply::Json(match request.url.split('?').next().expect("a path") {
            "/repos/precogly/precogly/issues/763" => {
                json!({"body_html": "<p>Scopes the endpoints.</p>", "html_url": PAGE})
            }
            "/repos/precogly/precogly/issues/763/timeline" => timeline.clone(),
            "/repos/precogly/precogly/pulls/763/comments" => json!([{
                "pull_request_review_id": 3,
                "path": "api/views.py",
                "line": null,
                "body_html": "<p>Filter by org.</p>",
                "html_url": format!("{PAGE}#r9"),
            }]),
            other => panic!("unexpected {other}"),
        })
    })
    .await;
    let read = github.conversation("precogly", "precogly", 763).await;
    read.expect("a conversation")
}

fn written(event: &str, number: u64, html: &str) -> Value {
    json!({
        "event": event,
        "id": number,
        "node_id": format!("node-{number}"),
        "body_html": html,
        "html_url": format!("{PAGE}#{number}"),
    })
}

#[tokio::test]
async fn text_is_keyed_by_the_event_it_belongs_to() {
    let mut liked = written("commented", 2, "<p>Looks good.</p>");
    liked["reactions"] = json!({"url": PAGE, "total_count": 3, "+1": 2, "eyes": 1, "-1": 0});
    let read = conversation(json!([
        {"event": "labeled", "id": 1},
        liked,
        written("reviewed", 3, ""),
        written("reviewed", 4, ""),
        written("commented", 5, ""),
    ]))
    .await;
    // The label event has no text. Review 4 has neither text nor notes.
    assert_eq!(
        serde_json::to_value(read).expect("JSON"),
        json!({
            "texts": {
                "pr:763:opened": {
                    "html": "<p>Scopes the endpoints.</p>",
                    "url": PAGE,
                    "reactions": {},
                    "notes": [],
                },
                "node-2": {
                    "html": "<p>Looks good.</p>",
                    "url": format!("{PAGE}#2"),
                    "reactions": {"+1": 2, "eyes": 1},
                    "notes": [],
                },
                "node-3": {
                    "html": "",
                    "url": format!("{PAGE}#3"),
                    "reactions": {},
                    "notes": [{
                        "path": "api/views.py",
                        "line": null,
                        "html": "<p>Filter by org.</p>",
                        "url": format!("{PAGE}#r9"),
                        "reactions": {},
                    }],
                },
                "node-5": {
                    "html": "",
                    "url": format!("{PAGE}#5"),
                    "reactions": {},
                    "notes": [],
                },
            },
            "references": {},
        })
    );
}

#[tokio::test]
async fn a_mention_carries_where_it_was_made() {
    for (source, state) in [
        (json!({"state": "open"}), "open"),
        (
            json!({"state": "closed", "state_reason": "not_planned"}),
            "not_planned",
        ),
        (
            json!({"state": "closed", "state_reason": null}),
            "completed",
        ),
        (
            json!({"state": "open", "draft": true, "pull_request": {"merged_at": null}}),
            "draft",
        ),
        (
            json!({"state": "closed", "pull_request": {"merged_at": null}}),
            "closed",
        ),
        (
            json!({"state": "closed", "pull_request": {"merged_at": "2026-12-24T19:00:00Z"}}),
            "merged",
        ),
    ] {
        let is_pull_request = source.get("pull_request").is_some();
        let mut issue = json!({
            "number": 65,
            "title": "Title 65",
            "html_url": "https://github.com/GSA-TTS/precogly/issues/65",
            "repository": {"full_name": "GSA-TTS/precogly"},
        });
        let (Value::Object(fields), Value::Object(source)) = (&mut issue, source) else {
            unreachable!("both are written as objects above");
        };
        fields.extend(source);
        let read = conversation(json!([{
            "event": "cross-referenced",
            "created_at": "2026-12-24T18:40:14Z",
            "source": {"issue": issue},
        }]))
        .await;

        // The page matches a mention to its event by this id, so it has to be the one
        // that `normalize` gives.
        let kind = if is_pull_request {
            "pull_request"
        } else {
            "issue"
        };
        let id = format!("xref:763:{kind}:65:2026-12-24T18:40:14+00:00");
        let references = serde_json::to_value(read.references).expect("JSON");
        assert_eq!(
            references,
            json!({id: {
                "repository": "GSA-TTS/precogly",
                "number": 65,
                "title": "Title 65",
                "url": "https://github.com/GSA-TTS/precogly/issues/65",
                "is_pull_request": is_pull_request,
                "state": state,
            }})
        );
    }
}
