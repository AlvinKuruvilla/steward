"""What a sync does when a request to GitHub fails."""

from __future__ import annotations

import json
from collections.abc import Awaitable, Callable
from contextlib import closing
from pathlib import Path
from typing import Any

import anyio
import httpx
import pytest
from githubkit import GitHub

import steward.sync
from steward.migrate import apply, connect

REPOSITORY = "/repos/precogly/precogly"
FIXTURE = Path(__file__).parent / "data" / "precogly_repository.json"

Sync = Callable[[Callable[[int], httpx.Response]], Awaitable[steward.sync.Progress]]


@pytest.fixture
def waits(monkeypatch: pytest.MonkeyPatch) -> list[float]:
    """The seconds waited before each retry. The waits themselves are skipped."""
    waited: list[float] = []

    async def skip(seconds: float) -> None:
        waited.append(seconds)

    monkeypatch.setattr(anyio, "sleep", skip)
    return waited


@pytest.fixture
def sync(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> Sync:
    """Sync a repository with no pull requests.

    `pulls` answers the pull request list, given how many times it was asked for
    before.
    """
    database = tmp_path / "steward.db"
    with closing(connect(database)) as conn:
        apply(conn)
    monkeypatch.setattr(steward.sync, "_progress", {})

    async def synced(
        pulls: Callable[[int], httpx.Response],
    ) -> steward.sync.Progress:
        asked = 0

        def replay(request: httpx.Request) -> httpx.Response:
            nonlocal asked
            assert request.extensions.get("timeout"), "would wait forever"
            if request.url.path == "/graphql":
                page_info = {"hasNextPage": False, "endCursor": None}
                refs = {"pageInfo": page_info, "nodes": []}
                return httpx.Response(
                    200, json={"data": {"repository": {"refs": refs}}}
                )
            if request.url.path == f"{REPOSITORY}/pulls":
                asked += 1
                return pulls(asked - 1)
            repository = json.loads(FIXTURE.read_text())
            return httpx.Response(200, json=repository | {"permissions": None})

        def recorded(token: str, **options: Any) -> GitHub[Any]:
            return GitHub(token, async_transport=httpx.MockTransport(replay), **options)

        monkeypatch.setattr(steward.sync, "GitHub", recorded)
        return await steward.sync.run(
            "precogly", "precogly", token="t", database=database
        )

    return synced


@pytest.mark.parametrize(
    "lost",
    [
        httpx.RemoteProtocolError("peer closed connection"),
        httpx.ConnectError("no route to host"),
        httpx.ReadTimeout("silent"),
    ],
    ids=lambda lost: type(lost).__name__,
)
async def test_a_lost_connection_is_retried(
    sync: Sync, waits: list[float], lost: httpx.TransportError
) -> None:
    def pulls(before: int) -> httpx.Response:
        if before < 3:
            raise lost
        return httpx.Response(200, json=[])

    progress = await sync(pulls)

    assert progress.error is None
    assert waits == [1, 4, 9]


async def test_a_sync_that_cannot_connect_gives_up(
    sync: Sync, waits: list[float]
) -> None:
    def pulls(before: int) -> httpx.Response:
        raise httpx.ConnectError("no route to host")

    progress = await sync(pulls)

    assert progress.error is not None
    assert "no route to host" in progress.error
    assert len(waits) == 3


async def test_a_refused_request_is_not_retried(sync: Sync, waits: list[float]) -> None:
    progress = await sync(lambda before: httpx.Response(404, json={}))

    assert progress.error is not None
    assert "RequestFailed" in progress.error
    assert waits == []


async def test_a_server_error_is_still_retried(sync: Sync, waits: list[float]) -> None:
    # Passing `auto_retry` replaces githubkit's own rules.
    progress = await sync(
        lambda before: httpx.Response(200 if before else 502, json=[])
    )

    assert progress.error is None
    assert waits == [1]
