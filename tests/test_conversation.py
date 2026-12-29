"""Tests for `fetch.conversation` and the endpoint that serves it."""

from __future__ import annotations

from collections.abc import Callable
from typing import Any

import httpx
import pytest
from fastapi.testclient import TestClient
from githubkit import GitHub

from steward import api

ISSUE = "/repos/precogly/precogly/issues/763"
URL = "/api/repositories/precogly/precogly/pulls/763/conversation"
PAGE = "https://github.com/precogly/precogly/pull/763"


def _written(event: str, number: int, html: str) -> dict[str, Any]:
    return {
        "event": event,
        "id": number,
        "node_id": f"node-{number}",
        "body_html": html,
        "html_url": f"{PAGE}#{number}",
    }


def _source(number: int, repository: str, **rest: Any) -> dict[str, Any]:
    return {
        "number": number,
        "title": f"Title {number}",
        "html_url": f"https://github.com/{repository}/issues/{number}",
        "repository": {"full_name": repository},
    } | rest


ANSWERS: dict[str, Any] = {
    ISSUE: {"body_html": "<p>Scopes the endpoints.</p>", "html_url": PAGE},
    f"{ISSUE}/timeline": [
        {"event": "labeled", "id": 1},
        _written("commented", 2, "<p>Looks good.</p>")
        | {"reactions": {"url": PAGE, "total_count": 3, "+1": 2, "eyes": 1, "-1": 0}},
        _written("reviewed", 3, ""),
        _written("reviewed", 4, ""),
        _written("commented", 5, ""),
    ],
    "/repos/precogly/precogly/pulls/763/comments": [
        {
            "pull_request_review_id": 3,
            "path": "api/views.py",
            "line": None,
            "body_html": "<p>Filter by org.</p>",
            "html_url": f"{PAGE}#r9",
        }
    ],
}


@pytest.fixture
def client(monkeypatch: pytest.MonkeyPatch) -> TestClient:
    monkeypatch.setenv("STEWARD_API_TOKEN", "launch-token")
    monkeypatch.setenv("GITHUB_TOKEN", "recorded")
    return TestClient(api.app, headers={"authorization": "Bearer launch-token"})


def _github(
    monkeypatch: pytest.MonkeyPatch, answer: Callable[[httpx.Request], httpx.Response]
) -> None:
    def replayed(token: str) -> GitHub[Any]:
        return GitHub(
            token, async_transport=httpx.MockTransport(answer), auto_retry=False
        )

    monkeypatch.setattr(api, "GitHub", replayed)


def test_text_is_keyed_by_the_event_it_belongs_to(
    client: TestClient, monkeypatch: pytest.MonkeyPatch
) -> None:
    def answer(request: httpx.Request) -> httpx.Response:
        # Without this media type GitHub leaves `body_html` out.
        assert request.headers["accept"] == "application/vnd.github.full+json"
        return httpx.Response(200, json=ANSWERS[request.url.path])

    _github(monkeypatch, answer)
    texts = client.get(URL).json()["texts"]

    # The label event has no text. Review 4 has neither text nor notes.
    assert set(texts) == {"pr:763:opened", "node-2", "node-3", "node-5"}
    assert texts["pr:763:opened"]["html"] == "<p>Scopes the endpoints.</p>"
    assert texts["node-2"]["url"] == f"{PAGE}#2"
    assert texts["node-2"]["reactions"] == {"+1": 2, "eyes": 1}
    assert texts["node-3"]["reactions"] == {}
    assert texts["node-3"]["notes"] == [
        {
            "path": "api/views.py",
            "line": None,
            "html": "<p>Filter by org.</p>",
            "url": f"{PAGE}#r9",
            "reactions": {},
        }
    ]


@pytest.mark.parametrize(
    ("source", "state"),
    [
        ({"state": "open"}, "open"),
        ({"state": "closed", "state_reason": "not_planned"}, "not_planned"),
        ({"state": "closed", "state_reason": None}, "completed"),
        (
            {"state": "open", "draft": True, "pull_request": {"merged_at": None}},
            "draft",
        ),
        ({"state": "closed", "pull_request": {"merged_at": None}}, "closed"),
        (
            {"state": "closed", "pull_request": {"merged_at": "2026-12-24T19:00:00Z"}},
            "merged",
        ),
    ],
)
def test_a_mention_carries_where_it_was_made(
    client: TestClient,
    monkeypatch: pytest.MonkeyPatch,
    source: dict[str, Any],
    state: str,
) -> None:
    mention = {
        "event": "cross-referenced",
        "created_at": "2026-12-24T18:40:14Z",
        "source": {"issue": _source(65, "GSA-TTS/precogly", **source)},
    }
    answers = ANSWERS | {f"{ISSUE}/timeline": [mention]}
    _github(monkeypatch, lambda r: httpx.Response(200, json=answers[r.url.path]))

    kind = "pull_request" if "pull_request" in source else "issue"
    assert client.get(URL).json()["references"] == {
        # The id the normalizer gives the same event, because the page matches
        # the two by id.
        f"xref:763:{kind}:65:2026-12-24T18:40:14+00:00": {
            "repository": "GSA-TTS/precogly",
            "number": 65,
            "title": "Title 65",
            "url": "https://github.com/GSA-TTS/precogly/issues/65",
            "is_pull_request": kind == "pull_request",
            "state": state,
        }
    }


def test_a_github_failure_is_reported(
    client: TestClient, monkeypatch: pytest.MonkeyPatch
) -> None:
    _github(monkeypatch, lambda _: httpx.Response(403, json={}))
    answer = client.get(URL)
    assert answer.status_code == 502
    assert "403" in answer.json()["detail"]


def test_no_network_is_reported(
    client: TestClient, monkeypatch: pytest.MonkeyPatch
) -> None:
    def offline(request: httpx.Request) -> httpx.Response:
        raise httpx.ConnectError("offline", request=request)

    _github(monkeypatch, offline)
    answer = client.get(URL)
    assert answer.status_code == 502
    assert "cannot reach GitHub" in answer.json()["detail"]
