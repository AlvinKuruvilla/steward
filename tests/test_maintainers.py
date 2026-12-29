"""Who a sync records as a maintainer, and what it records when it cannot tell.

The repository is a recorded response. The collaborators are invented, because
GitHub shows the real list only to accounts that can push.
"""

from __future__ import annotations

import json
from collections.abc import Callable
from contextlib import closing
from pathlib import Path
from typing import Any

import httpx
import pytest
from githubkit import GitHub

import steward.sync
from steward.fetch import maintainers
from steward.migrate import apply, connect
from steward.store import read_maintainers, read_tags
from steward.sync import run

FIXTURE = Path(__file__).parent / "data" / "precogly_repository.json"
REPOSITORY = "/repos/precogly/precogly"
ROLES = ("pull", "triage", "push", "maintain", "admin")

V0_5_0 = {
    "name": "v0.5.0",
    "target": {"__typename": "Commit", "committedDate": "2026-12-05T05:08:16Z"},
}

Sync = Callable[..., Any]


def _access(role: str) -> dict[str, bool]:
    """GitHub's permissions object: a role holds every permission below it."""
    return {name: ROLES.index(name) <= ROLES.index(role) for name in ROLES}


def _collaborator(login: str, role: str, role_name: str | None = None) -> Any:
    account = json.loads(FIXTURE.read_text())["owner"]
    return account | {
        "login": login,
        "type": "User",
        "role_name": role_name or role,
        "permissions": _access(role),
    }


@pytest.fixture
def database(tmp_path: Path) -> Path:
    path = tmp_path / "steward.db"
    with closing(connect(path)) as conn:
        apply(conn)
    return path


@pytest.fixture
def sync(database: Path, monkeypatch: pytest.MonkeyPatch) -> Sync:
    """Sync a repository with no pull requests, as an account with `role`.

    `collaborators=None` fails the test if the sync asks for the list.
    """
    monkeypatch.setattr(steward.sync, "_progress", {})

    async def synced(role: str, collaborators: list[Any] | None) -> None:
        def replay(request: httpx.Request) -> httpx.Response:
            if request.url.path == REPOSITORY:
                repository = json.loads(FIXTURE.read_text())
                return httpx.Response(
                    200, json=repository | {"permissions": _access(role)}
                )
            if request.url.path == f"{REPOSITORY}/pulls":
                return httpx.Response(200, json=[])
            if request.url.path == "/graphql":
                refs = {
                    "pageInfo": {"hasNextPage": False, "endCursor": None},
                    "nodes": [V0_5_0],
                }
                return httpx.Response(
                    200, json={"data": {"repository": {"refs": refs}}}
                )
            assert request.url.path == f"{REPOSITORY}/collaborators"
            assert collaborators is not None, "asked for a list it cannot read"
            return httpx.Response(200, json=collaborators)

        def recorded(token: str, **_: object) -> GitHub[Any]:
            return GitHub(token, async_transport=httpx.MockTransport(replay))

        monkeypatch.setattr(steward.sync, "GitHub", recorded)
        progress = await run("precogly", "precogly", token="t", database=database)
        # `run` records an exception on the progress instead of raising it.
        assert progress.error is None

    return synced


def _stored(database: Path) -> frozenset[str] | None:
    with closing(connect(database)) as conn:
        return read_maintainers(conn, "precogly", "precogly")


async def test_only_accounts_that_can_push_are_maintainers(
    sync: Sync, database: Path
) -> None:
    await sync(
        "admin",
        [
            _collaborator("ada", "admin"),
            _collaborator("mel", "maintain"),
            _collaborator("wes", "push", role_name="write"),
            _collaborator("cam", "push", role_name="release-engineer"),
            _collaborator("tia", "triage"),
            _collaborator("ren", "pull", role_name="read"),
        ],
    )
    assert _stored(database) == frozenset({"ada", "mel", "wes", "cam"})


async def test_an_account_that_lost_access_is_dropped(
    sync: Sync, database: Path
) -> None:
    await sync("admin", [_collaborator("ada", "admin"), _collaborator("wes", "push")])
    await sync("admin", [_collaborator("ada", "admin")])
    assert _stored(database) == frozenset({"ada"})


async def test_without_push_the_list_is_unknown_and_never_requested(
    sync: Sync, database: Path
) -> None:
    await sync("pull", None)
    assert _stored(database) is None


async def test_losing_push_clears_the_list(sync: Sync, database: Path) -> None:
    await sync("admin", [_collaborator("ada", "admin")])
    await sync("pull", None)

    assert _stored(database) is None
    with closing(connect(database)) as conn:
        assert conn.execute("SELECT count(*) FROM maintainers").fetchone() == (0,)


async def test_an_empty_list_is_not_an_unknown_one(sync: Sync, database: Path) -> None:
    await sync("admin", [])
    assert _stored(database) == frozenset()


async def test_a_sync_stores_the_tags(sync: Sync, database: Path) -> None:
    await sync("pull", None)
    with closing(connect(database)) as conn:
        stored = read_tags(conn, "precogly", "precogly")
    assert [tag.name for tag in stored] == ["v0.5.0"]


async def test_maintainers_read_past_the_first_page() -> None:
    path = f"{REPOSITORY}/collaborators"

    def replay(request: httpx.Request) -> httpx.Response:
        assert request.url.path == path
        if request.url.params.get("page") == "2":
            return httpx.Response(200, json=[_collaborator("wes", "push")])
        return httpx.Response(
            200,
            json=[_collaborator("ada", "admin")],
            headers={"link": f'<https://api.github.com{path}?page=2>; rel="next"'},
        )

    gh: GitHub[Any] = GitHub("recorded", async_transport=httpx.MockTransport(replay))
    assert await maintainers(gh, "precogly", "precogly") == ["ada", "wes"]
