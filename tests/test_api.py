"""The JSON the interface reads.

Events come from the recorded
response, so what these assert is the API's shape over known events rather than
whatever a repository happens to look like today.
"""

from __future__ import annotations

import json
import re
import sqlite3
from collections.abc import Iterator
from pathlib import Path
from typing import Any

import httpx
import pytest
from fastapi.testclient import TestClient
from githubkit import GitHub

from steward.api import _sized, app
from steward.normalize import events_for_pull_request
from steward.store import replace_maintainers, repository_id, write

FIXTURE = Path(__file__).parent / "data" / "precogly_rest_timeline.json"
TIMELINE = re.compile(r"^/repos/precogly/precogly/issues/(\d+)/timeline$")
TOKEN = "launch-token"


@pytest.fixture
def client(
    db: sqlite3.Connection, tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> Iterator[TestClient]:
    recorded = json.loads(FIXTURE.read_text())

    def replay(request: httpx.Request) -> httpx.Response:
        if request.url.path == "/repos/precogly/precogly/pulls":
            return httpx.Response(200, json=recorded["pulls"])
        match = TIMELINE.match(request.url.path)
        assert match, f"no recording for {request.url.path}"
        return httpx.Response(200, json=recorded["timelines"][match.group(1)])

    gh: GitHub[Any] = GitHub("recorded", transport=httpx.MockTransport(replay))

    repo = repository_id(db, "precogly", "precogly", "R_kgDOabc")
    for pr in gh.rest.pulls.list(
        owner="precogly", repo="precogly", state="all", per_page=26
    ).parsed_data:
        write(
            db,
            repo,
            events_for_pull_request(
                pr,
                gh.rest.issues.list_events_for_timeline(
                    owner="precogly",
                    repo="precogly",
                    issue_number=pr.number,
                    per_page=100,
                ).parsed_data,
            ),
        )

    # The app opens steward.db in this directory, which is the file `db` holds.
    monkeypatch.setenv("STEWARD_DATA_DIR", str(tmp_path))
    monkeypatch.setenv("STEWARD_API_TOKEN", TOKEN)
    yield TestClient(app, headers={"authorization": f"Bearer {TOKEN}"})


def test_a_request_without_the_token_is_refused(client: TestClient) -> None:
    bare = TestClient(app)
    assert bare.get("/api/repositories").status_code == 401
    wrong = TestClient(app, headers={"authorization": "Bearer guessed"})
    assert wrong.get("/api/repositories").status_code == 401


def test_an_unset_token_refuses_everything(
    client: TestClient, monkeypatch: pytest.MonkeyPatch
) -> None:
    # Unset must not mean "no check": an empty expected token would otherwise
    # match `Bearer ` with nothing after it.
    monkeypatch.delenv("STEWARD_API_TOKEN")
    empty = TestClient(app, headers={"authorization": "Bearer "})
    assert empty.get("/api/repositories").status_code == 401


def test_a_preflight_needs_no_token(client: TestClient) -> None:
    # Browsers send the OPTIONS preflight without credentials, so a preflight
    # that demanded the token would block every real request behind it.
    response = TestClient(app).options(
        "/api/repositories",
        headers={
            "origin": "tauri://localhost",
            "access-control-request-method": "GET",
            "access-control-request-headers": "authorization",
        },
    )
    assert response.status_code == 200
    assert response.headers["access-control-allow-origin"] == "tauri://localhost"


def test_repositories_lists_what_was_synced(client: TestClient) -> None:
    body = client.get("/api/repositories").json()
    assert [(r["owner"], r["name"]) for r in body] == [("precogly", "precogly")]


def test_pulls_are_open_only_by_default(client: TestClient) -> None:
    open_only = client.get("/api/repositories/precogly/precogly/pulls").json()
    everything = client.get(
        "/api/repositories/precogly/precogly/pulls", params={"open_only": False}
    ).json()

    assert len(open_only) < len(everything)
    assert not {row["state"] for row in open_only} & {"MERGED", "CLOSED"}


def test_every_standing_carries_its_derivation(client: TestClient) -> None:
    for row in client.get("/api/repositories/precogly/precogly/pulls").json():
        assert row["derivation"] in {"EVENT", "POLICY", "UNKNOWN"}
        # An answer with no evidence behind it says so on both axes.
        if row["derivation"] == "UNKNOWN":
            assert row["blocked_on"] == "UNKNOWN"


def test_rules_answer_for_untriaged_pull_requests(
    client: TestClient, tmp_path: Path
) -> None:
    url = "/api/repositories/precogly/precogly/pulls"
    unanswered = {
        r["number"] for r in client.get(url).json() if r["derivation"] == "UNKNOWN"
    }
    assert unanswered, "the recording has no untriaged pull request to check"

    # Written after the first request: an edit applies without a restart.
    (tmp_path / "steward.toml").write_text(
        '["precogly/precogly".review]\nunrequested_open = "reviewer"\n'
        '["precogly/precogly".bots]\nunrequested_open = "nobody"\n'
    )
    rows = {r["number"]: r for r in client.get(url).json()}
    for number in unanswered:
        row = rows[number]
        assert row["derivation"] == "POLICY"
        assert row["blocked_on"] == ("NOBODY" if row["author_is_bot"] else "REVIEWER")


def test_a_row_names_the_last_maintainer_to_reply(
    client: TestClient, db: sqlite3.Connection
) -> None:
    url = "/api/repositories/precogly/precogly/pulls?open_only=false"
    rows = client.get(url).json()
    assert all(not r["maintainers_known"] and r["reply"] is None for r in rows)

    repo = repository_id(db, "precogly", "precogly", "R_kgDOabc")
    replace_maintainers(db, repo, {"AlvinKuruvilla", "vikram-s-narayan"})
    rows = client.get(url).json()
    assert all(r["maintainers_known"] for r in rows)
    replies = [r for r in rows if r["reply"]]
    assert replies, "the recording has no maintainer reply to check"
    for row in replies:
        assert row["reply"]["by"] in {"AlvinKuruvilla", "vikram-s-narayan"}
        assert row["reply"]["by"] != row["author"]


def test_an_event_marks_bots_and_maintainers(
    client: TestClient, db: sqlite3.Connection
) -> None:
    repo = repository_id(db, "precogly", "precogly", "R_kgDOabc")
    replace_maintainers(db, repo, {"AlvinKuruvilla"})
    pulls = "/api/repositories/precogly/precogly/pulls"
    events = [
        event
        for row in client.get(f"{pulls}?open_only=false").json()
        for event in client.get(f"{pulls}/{row['number']}").json()["events"]
    ]
    maintainers = {e["actor"] for e in events if e["actor_is_maintainer"]}
    bots = {e["actor"] for e in events if e["actor_is_bot"]}
    assert maintainers == {"AlvinKuruvilla"}
    assert "cla-assistant[bot]" in bots
    assert not bots & maintainers


def test_a_broken_rule_file_is_reported(client: TestClient, tmp_path: Path) -> None:
    (tmp_path / "steward.toml").write_text('["precogly/precogly".reviews]')
    answer = client.get("/api/repositories/precogly/precogly/pulls")
    assert answer.status_code == 500
    assert "steward.toml" in answer.json()["detail"]
    assert "no setting 'reviews'" in answer.json()["detail"]


def test_a_pull_request_carries_its_evidence(client: TestClient) -> None:
    body = client.get("/api/repositories/precogly/precogly/pulls/322").json()

    assert body["standing"]["state"] == "MERGED"
    assert body["episodes"][0]["state"] == "DRAFT"
    assert body["episodes"][-1]["end"] is None
    # Every episode boundary is an event the caller can see for itself.
    assert len(body["events"]) >= len(body["episodes"])
    assert body["events"] == sorted(body["events"], key=lambda e: e["occurred_at"])


def test_an_unsynced_repository_is_not_found(client: TestClient) -> None:
    assert client.get("/api/repositories/astral-sh/ruff/pulls").status_code == 404


@pytest.mark.parametrize(
    ("url", "expected"),
    [
        # The shape `GET /users/<login>` returns today.
        (
            "https://avatars.githubusercontent.com/u/5430905?v=4",
            "https://avatars.githubusercontent.com/u/5430905?v=4&s=64",
        ),
        # Nothing promises `v` stays, and `?` written where `&` belongs is how
        # string-joining a parameter onto a URL fails without saying so.
        (
            "https://avatars.githubusercontent.com/u/5430905",
            "https://avatars.githubusercontent.com/u/5430905?s=64",
        ),
        # A size already there is replaced rather than repeated.
        (
            "https://avatars.githubusercontent.com/u/5430905?v=4&s=200",
            "https://avatars.githubusercontent.com/u/5430905?v=4&s=64",
        ),
    ],
)
def test_an_avatar_url_carries_the_size_asked_for(url: str, expected: str) -> None:
    assert _sized(url, 64) == expected
