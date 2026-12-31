"""Reading a repository into the log, and saying how far it got.

Both the CLI and the API call `run`. The API also has to answer "is it still
going", so progress is kept here rather than in either caller.
"""

from __future__ import annotations

import asyncio
import sqlite3
from contextlib import closing
from dataclasses import dataclass
from datetime import UTC, datetime, timedelta
from pathlib import Path

import httpx
from githubkit import GitHub
from githubkit.exception import GitHubException, RequestError
from githubkit.retry import (
    RETRY_RATE_LIMIT,
    RETRY_SERVER_ERROR,
    RetryChainDecision,
    RetryOption,
)
from githubkit.throttling import LocalThrottler

from steward import fetch, store
from steward.holds import Replied
from steward.migrate import connect
from steward.model import Event
from steward.state import FINISHED, current

# The longest silence allowed on a connection, in seconds. githubkit sets no
# limit, so a sync would hang on a connection that died without closing, as one
# can when the computer sleeps. GitHub ends a request itself after 10 seconds.
# https://docs.github.com/en/rest/using-the-rest-api/troubleshooting-the-rest-api
TIMEOUT = 30


def _retry_lost_connection(err: GitHubException, retries: int) -> RetryOption:
    """Retry a request that got no complete answer, up to three times.

    A sync only reads, so sending a request twice changes nothing on GitHub.
    """
    lost = isinstance(err, RequestError) and isinstance(err.exc, httpx.TransportError)
    if lost and retries < 3:
        # 1, 4 and 9 seconds, the waits githubkit uses after a server error.
        return RetryOption(True, timedelta(seconds=(retries + 1) ** 2))
    return RetryOption(False)


# A first sync of a large repository runs for hours. An error from any one
# request ends it, and githubkit's own rules do not retry a lost connection.
RETRY = RetryChainDecision(RETRY_RATE_LIMIT, RETRY_SERVER_ERROR, _retry_lost_connection)


@dataclass
class Progress:
    """How a sync is going, for a caller that cannot watch it."""

    owner: str
    name: str
    started_at: datetime
    pull_requests: int = 0
    new: int = 0
    seen: int = 0
    finished_at: datetime | None = None
    error: str | None = None

    @property
    def running(self) -> bool:
        return self.finished_at is None


# Keyed by repository, so a second request for one already syncing joins the
# first rather than starting a competing read of the same history.
_progress: dict[tuple[str, str], Progress] = {}
_tasks: dict[tuple[str, str], asyncio.Task[Progress]] = {}


def _events(
    conn: sqlite3.Connection, owner: str, name: str, number: int
) -> list[Event]:
    return store.read_events(conn, owner, name, number=number).get(number, [])


def progress(owner: str, name: str) -> Progress | None:
    return _progress.get((owner, name))


def everything() -> list[Progress]:
    return list(_progress.values())


async def run(owner: str, name: str, *, token: str, database: Path) -> Progress:
    """Read a repository's history into the log, start to finish."""
    state = _progress.setdefault(
        (owner, name), Progress(owner=owner, name=name, started_at=datetime.now(UTC))
    )
    try:
        async with GitHub(
            token,
            throttler=LocalThrottler(fetch.CONCURRENCY),
            timeout=TIMEOUT,
            auto_retry=RETRY,
        ) as gh:
            repository = await gh.rest.repos.async_get(owner=owner, repo=name)
            # closing(), not the connection's own `with`: on sqlite3 that
            # commits and leaves the connection open.
            with closing(connect(database)) as conn:
                repo_id = store.repository_id(
                    conn, owner, name, repository.parsed_data.node_id
                )
                async for events in fetch.events(gh, owner, name):
                    added, already = store.write(conn, repo_id, events)
                    state.pull_requests += 1
                    state.new += added
                    state.seen += already
                # Asked of the repository rather than learned from a 403, which
                # GitHub also sends for a rate limit.
                access = repository.parsed_data.permissions
                store.replace_maintainers(
                    conn,
                    repo_id,
                    await fetch.maintainers(gh, owner, name)
                    if access and access.push
                    else None,
                )
                store.replace_tags(conn, repo_id, await fetch.tags(gh, owner, name))
                # `with conn` ends the read before the requests below. A hold
                # placed in the app while a read was still open would make the
                # write after it fail with "database is locked".
                with conn:
                    holds = store.read_holds(conn, owner, name)
                    finished = {
                        number
                        for number in holds
                        if (now := current(_events(conn, owner, name, number)))
                        and now.state in FINISHED
                    }
                for number in finished:
                    store.clear_hold(conn, owner, name, number)
                store.replace_reactions(
                    conn,
                    repo_id,
                    {
                        number: await fetch.reactions(gh, owner, name, number)
                        for number, hold in holds.items()
                        if number not in finished and isinstance(hold.until, Replied)
                    },
                )
                store.record_sync(conn, repo_id)
    # Recorded on the progress rather than raised: the caller is a background
    # task, and a traceback nobody sees is worse than a message in the UI.
    except Exception as err:
        state.error = f"{type(err).__name__}: {err}"
    finally:
        state.finished_at = datetime.now(UTC)
    return state


def start(owner: str, name: str, *, token: str, database: Path) -> Progress:
    """Begin a sync in the background, or return the one already running."""
    key = (owner, name)
    existing = _progress.get(key)
    if existing is not None and existing.running:
        return existing

    state = Progress(owner=owner, name=name, started_at=datetime.now(UTC))
    _progress[key] = state
    _tasks[key] = asyncio.create_task(run(owner, name, token=token, database=database))
    return state
