"""JSON for the interface.

Every response carries the derivation class alongside the state. A caller that
cannot tell an EVENT from a POLICY from an UNKNOWN cannot render the difference,
and the difference is the product.

Every /api request carries `Authorization: Bearer <STEWARD_API_TOKEN>`. The
server listens on loopback, and loopback is shared with every other process on
the machine; the token, which the desktop app makes fresh at each launch, is
what tells its window apart from them.
"""

from __future__ import annotations

import hmac
import os
import sqlite3
import sys
from collections.abc import (
    AsyncIterator,
    Awaitable,
    Callable,
    Collection,
    Iterator,
    Mapping,
)
from contextlib import asynccontextmanager, closing, contextmanager
from datetime import UTC, datetime
from pathlib import Path
from typing import Annotated, Literal
from urllib.parse import parse_qsl, urlencode, urlsplit, urlunsplit

from fastapi import FastAPI, HTTPException, Request, Response
from fastapi.middleware.cors import CORSMiddleware
from fastapi.responses import JSONResponse
from githubkit import GitHub
from githubkit.exception import RequestError, RequestFailed
from pydantic import BaseModel, Field

from steward import fetch, policy, sync
from steward.holds import (
    Condition,
    Hold,
    PullClosed,
    Reaction,
    Replied,
    Tag,
    Tagged,
    lifted,
    parse_tag,
)
from steward.migrate import DATABASE, apply, connect, default_data_dir
from steward.model import Event, payload_to_dict
from steward.state import (
    FINISHED,
    BlockedOn,
    Derivation,
    WorkflowState,
    current,
    fold,
    last_reply,
    summarise,
)
from steward.store import (
    clear_hold,
    place_hold,
    read_events,
    read_holds,
    read_maintainers,
    read_reactions,
    read_tags,
    repositories,
)


@asynccontextmanager
async def lifespan(_: FastAPI) -> AsyncIterator[None]:
    """Bring the schema up to date, so starting the app is the whole install."""
    with closing(connect(_database())) as conn:
        for migration in apply(conn):
            # stderr: stdout carries the handshake the desktop app reads.
            print(f"applied {migration.version:04d}_{migration.name}", file=sys.stderr)
    yield


# No /api/docs: it is a page for a browser, and a browser cannot send the token.
# The schema is still at /api/openapi.json, for anything that can.
app = FastAPI(
    title="Steward",
    docs_url=None,
    redoc_url=None,
    openapi_url="/api/openapi.json",
    lifespan=lifespan,
)


@app.middleware("http")
async def require_token(
    request: Request, call_next: Callable[[Request], Awaitable[Response]]
) -> Response:
    """Refuse any /api request that does not carry this launch's token."""
    if request.url.path.startswith("/api"):
        expected = os.environ.get("STEWARD_API_TOKEN", "")
        given = request.headers.get("authorization", "")
        # An unset token must refuse everything rather than accept an empty
        # header. compare_digest, so the time taken says nothing about how
        # much of a guess was right.
        if not expected or not hmac.compare_digest(given, f"Bearer {expected}"):
            return JSONResponse({"detail": "missing or wrong token"}, status_code=401)
    return await call_next(request)


# Added after require_token, so it wraps it: a preflight OPTIONS is answered
# here without a token, as browsers send preflights without credentials, and
# a 401 still carries the headers that let the page read it.
#
# The interface's origin is tauri://localhost on macOS and Linux and
# http://tauri.localhost on Windows; `tauri dev` serves it from Vite. CORS is
# not what keeps other processes out -- they are not browsers and ignore it.
# The token is.
app.add_middleware(
    CORSMiddleware,
    allow_origins=[
        "tauri://localhost",
        "http://tauri.localhost",
        "http://localhost:5173",
    ],
    allow_methods=["GET", "POST", "PUT", "DELETE"],
    allow_headers=["authorization", "content-type"],
    max_age=600,
)


class Repository(BaseModel):
    """A repository the log holds events for."""

    owner: str
    name: str
    last_sync: datetime | None
    syncing: bool = False
    pull_requests_read: int = 0
    sync_error: str | None = None


class AddRepository(BaseModel):
    owner: str
    name: str


class LastReply(BaseModel):
    """A maintainer's latest comment or review."""

    by: str
    at: datetime
    author_active_at: datetime | None


class UntilVersion(BaseModel):
    """A version being tagged: `0.6.0`, or `tokio-util-0.7.21` with a package."""

    kind: Literal["version"] = "version"
    version: str


class UntilPull(BaseModel):
    """Another pull request being merged or closed."""

    kind: Literal["pull"] = "pull"
    number: int


class UntilReply(BaseModel):
    """A comment, review or reaction from one person."""

    kind: Literal["reply"] = "reply"
    login: str


type Until = Annotated[
    UntilVersion | UntilPull | UntilReply, Field(discriminator="kind")
]


class PlaceHold(BaseModel):
    until: Until


class Held(BaseModel):
    """What a pull request is waiting for, and what lifted the hold if it has."""

    until: Until
    placed_at: datetime
    # Null while the hold stands.
    lifted_at: datetime | None
    # The tag's name; `MERGED` or `CLOSED`; `comment` or `review`; or GitHub's
    # name for a reaction, such as `THUMBS_UP`.
    lifted_by: str | None


class Standing(BaseModel):
    """Where a pull request is, what put it there, and what it is about."""

    number: int
    title: str | None
    state: WorkflowState
    blocked_on: BlockedOn
    derivation: Derivation
    since: datetime
    author: str | None
    author_is_bot: bool
    labels: list[str]
    comments: int
    last_kind: str | None
    last_actor: str | None
    last_at: datetime | None
    # Without a maintainer list a missing `reply` says nothing about whether a
    # maintainer has replied.
    maintainers_known: bool
    reply: LastReply | None
    hold: Held | None


class Moment(BaseModel):
    """One event, as evidence."""

    # `Event.source_id`, which is also the key `get_conversation` answers with.
    id: str
    kind: str
    occurred_at: datetime
    actor: str | None
    actor_is_bot: bool
    # False for every actor when the repository has no maintainer list, so False
    # does not mean the actor is known not to be a maintainer.
    actor_is_maintainer: bool
    payload: dict[str, str | int | bool]


class Episode(BaseModel):
    """One stretch of a pull request's life, in one state.

    The last episode of a pull request has no end, whether it is still running
    or was merged or closed.
    """

    start: datetime
    end: datetime | None
    state: WorkflowState
    blocked_on: BlockedOn
    derivation: Derivation


class PullRequest(BaseModel):
    """Where a pull request stands, how it got there, and the evidence."""

    standing: Standing
    episodes: list[Episode]
    events: list[Moment]


def _database() -> Path:
    """The database file. `steward serve` sets the directory before starting."""
    return Path(os.environ.get("STEWARD_DATA_DIR") or default_data_dir()) / DATABASE


@contextmanager
def _connect() -> Iterator[sqlite3.Connection]:
    """A connection for one request, closed when it ends.

    Opened per request rather than shared: a sqlite3 read holds its snapshot
    until the transaction ends, and a connection kept open across requests
    would keep the write-ahead log from ever being checkpointed.
    """
    with closing(connect(_database())) as conn:
        yield conn


def _rules(owner: str, name: str) -> policy.Policy:
    """The repository's rules, read on every request so an edit applies at once."""
    try:
        return policy.load(_database().parent, owner, name)
    except policy.PolicyError as err:
        # Shown in place of the queue. Carrying on without the rules would show
        # pull requests as unknown that the maintainer has written a rule for.
        raise HTTPException(500, str(err)) from err


def _held(
    number: int,
    hold: Hold | None,
    pulls: Mapping[int, list[Event]],
    tags: list[Tag],
    reactions: Mapping[int, list[Reaction]],
) -> Held | None:
    """A hold as the interface reads it, with what lifted it."""
    if hold is None:
        return None
    until: UntilVersion | UntilPull | UntilReply
    match hold.until:
        case Tagged() as tagged:
            until = UntilVersion(version=str(tagged))
        case PullClosed(other):
            until = UntilPull(number=other)
        case Replied(login):
            until = UntilReply(login=login)

    lift = lifted(number, hold, pulls, tags, reactions.get(number, []))
    by: str | None = None
    match lift.by if lift else None:
        case Tag(name):
            by = name
        case WorkflowState() as state:
            by = state.value
        case Event() as event:
            by = event.kind.value
        case Reaction() as reaction:
            by = reaction.content
    return Held(
        until=until,
        placed_at=hold.placed_at,
        lifted_at=lift.at if lift else None,
        lifted_by=by,
    )


def _standing(
    number: int,
    events: list[Event],
    rules: policy.Policy,
    maintainers: frozenset[str] | None,
    hold: Held | None,
) -> Standing | None:
    """One row of the queue, from the log, the rules and the maintainer list."""
    now = current(events, rules, maintainers)
    if now is None:
        return None
    about = summarise(events, rules)
    reply = last_reply(events, maintainers or frozenset())
    return Standing(
        number=number,
        title=about.title,
        state=now.state,
        blocked_on=now.blocked_on,
        derivation=now.derivation,
        since=now.start,
        author=about.author,
        author_is_bot=about.author_is_bot,
        labels=list(about.labels),
        comments=about.comments,
        last_kind=about.last_kind.value if about.last_kind else None,
        last_actor=about.last_actor,
        last_at=about.last_at,
        maintainers_known=maintainers is not None,
        reply=LastReply(
            by=reply.by, at=reply.at, author_active_at=reply.author_active_at
        )
        if reply
        else None,
        hold=hold,
    )


# Avatars, by login, because a login is all the log stores.
#
# `github.com/<login>.png` covers people and not GitHub Apps: an app's login
# carries a `[bot]` suffix that belongs to no account, and `github-actions` has
# no user page at all. `GET /users/<login>` answers for every kind of account,
# and it needs the token this process already holds. An organisation answers
# there too: a repository has no picture of its own, so its owner's stands in.
#
# A login that resolves to nothing is stored as `None`, so a deleted author
# costs one lookup and not one per render. Membership is the test for a hit;
# `.get` cannot tell a miss from a known-miss. Nothing expires, so an account
# created after Steward asked stays missing until restart.
_avatars: dict[str, str | None] = {}

# Unsized, the CDN sends the whole upload: 22KB where `s=40` is 1.6KB, for an
# image drawn into a 20-pixel circle (avatars.githubusercontent.com,
# 2026-09-22). Nothing renders above 22 CSS pixels, so 64 is crisp at 2x and
# soft at 3x; going higher is paid on every row of the inbox. One size for
# every caller: one entry per login here, one URL per login in the browser.
_AVATAR_PIXELS = 64


def _sized(url: str, pixels: int) -> str:
    """Return `url` with GitHub's `s` parameter set, preserving the rest."""
    parts = urlsplit(url)
    query = dict(parse_qsl(parts.query))
    query["s"] = str(pixels)
    return urlunsplit(parts._replace(query=urlencode(query)))


class Avatar(BaseModel):
    url: str


# JSON rather than a redirect, because the interface draws avatars with <img>,
# and an <img> request cannot carry the token. The interface asks here with the
# token and points the <img> at GitHub's CDN.
@app.get("/api/avatars/{login}")
async def get_avatar(login: str) -> Avatar:
    """An account's avatar URL, whatever kind of account it is."""
    if login not in _avatars:
        token = os.environ.get("GITHUB_TOKEN")
        if not token:
            raise HTTPException(500, "GITHUB_TOKEN is not set")
        try:
            async with GitHub(token) as gh:
                account = await gh.rest.users.async_get_by_username(username=login)
        except RequestFailed as failed:
            # Only a 404 is about the account. A 403 is the rate limit and
            # a 401 a bad token; caching either would blank that face until
            # restart over something that clears on its own.
            if failed.response.status_code == 404:
                _avatars[login] = None
            raise HTTPException(404, f"no account named {login}") from failed
        _avatars[login] = _sized(account.parsed_data.avatar_url, _AVATAR_PIXELS)

    known = _avatars[login]
    if known is None:
        raise HTTPException(404, f"no account named {login}")
    return Avatar(url=known)


# Label colours, by repository. The log stores a label's name and nothing else,
# and GitHub recolours a label everywhere the moment it is edited, so the colour
# a chip should carry is the repository's current one rather than whichever hex
# rode along on the event. That is a property of the repository, so it is
# fetched per repository and not folded.
_labels: dict[tuple[str, str], dict[str, str]] = {}


@app.get("/api/repositories/{owner}/{name}/labels")
async def get_labels(owner: str, name: str) -> dict[str, str]:
    """Every label the repository defines, name to six-digit hex, no `#`."""
    known = _labels.get((owner, name))
    if known is None:
        token = os.environ.get("GITHUB_TOKEN")
        if not token:
            raise HTTPException(500, "GITHUB_TOKEN is not set")
        try:
            async with GitHub(token) as gh:
                pages = gh.rest.paginate(
                    gh.rest.issues.async_list_labels_for_repo,
                    owner=owner,
                    repo=name,
                    per_page=100,
                )
                known = {label.name: label.color async for label in pages}
        except RequestFailed as failed:
            raise HTTPException(
                404, f"cannot read labels for {owner}/{name}"
            ) from failed
        _labels[(owner, name)] = known

    # A label that no longer exists keeps no colour here; the interface falls
    # back to a neutral chip rather than inventing one.
    return known


@app.get("/api/repositories")
def get_repositories() -> list[Repository]:
    """Every repository that has been synced, and any sync now running."""
    with _connect() as conn:
        known = repositories(conn)

    rows = {
        (owner, name): Repository(owner=owner, name=name, last_sync=last_sync)
        for owner, name, last_sync in known
    }
    # A repository being read for the first time has no row yet, so the
    # in-flight syncs are folded in rather than looked up.
    for state in sync.everything():
        row = rows.setdefault(
            (state.owner, state.name),
            Repository(owner=state.owner, name=state.name, last_sync=None),
        )
        row.syncing = state.running
        row.pull_requests_read = state.pull_requests
        row.sync_error = state.error
    return sorted(rows.values(), key=lambda r: (r.owner, r.name))


# async, because starting the sync needs the running event loop that FastAPI
# gives an async endpoint and not the threadpool it gives a sync one.
@app.post("/api/repositories", status_code=202)
async def add_repository(body: AddRepository) -> Repository:
    """Start reading a repository's history. Returns before it finishes."""
    token = os.environ.get("GITHUB_TOKEN")
    if not token:
        raise HTTPException(500, "GITHUB_TOKEN is not set")
    state = sync.start(body.owner, body.name, token=token, database=_database())
    return Repository(
        owner=state.owner,
        name=state.name,
        last_sync=None,
        syncing=state.running,
        pull_requests_read=state.pull_requests,
        sync_error=state.error,
    )


@app.get("/api/repositories/{owner}/{name}/pulls")
def get_pulls(owner: str, name: str, open_only: bool = True) -> list[Standing]:
    """Every pull request's standing, most recently moved first."""
    with _connect() as conn:
        grouped = read_events(conn, owner, name)
        maintainers = read_maintainers(conn, owner, name)
        holds = read_holds(conn, owner, name)
        tags = read_tags(conn, owner, name)
        reactions = read_reactions(conn, owner, name)
    if not grouped:
        raise HTTPException(404, f"{owner}/{name} has no events; sync it first")

    rules = _rules(owner, name)
    standings = []
    for number, events in grouped.items():
        held = _held(number, holds.get(number), grouped, tags, reactions)
        standing = _standing(number, events, rules, maintainers, held)
        if standing is None:
            continue
        if open_only and standing.state in FINISHED:
            continue
        standings.append(standing)
    # Stalest first. A queue is read from the top, and the thing that has been
    # waiting longest is the thing most likely to have been forgotten.
    return sorted(standings, key=lambda s: s.since)


@app.get("/api/repositories/{owner}/{name}/pulls/{number}")
def get_pull(owner: str, name: str, number: int) -> PullRequest:
    """One pull request: its standing, every episode, and every event."""
    with _connect() as conn:
        grouped = read_events(conn, owner, name, number=number)
        maintainers = read_maintainers(conn, owner, name)
        hold = read_holds(conn, owner, name).get(number)
        # Whether this hold has lifted depends on the other pull request.
        if hold and isinstance(hold.until, PullClosed):
            grouped |= read_events(conn, owner, name, number=hold.until.number)
        tags = read_tags(conn, owner, name)
        reactions = read_reactions(conn, owner, name)
    events = grouped.get(number)
    if not events:
        raise HTTPException(404, f"no events for {owner}/{name}#{number}")

    rules = _rules(owner, name)
    held = _held(number, hold, grouped, tags, reactions)
    standing = _standing(number, events, rules, maintainers, held)
    assert standing is not None, "events exist, so an interval does"
    return PullRequest(
        standing=standing,
        episodes=[
            Episode(
                start=i.start,
                end=i.end,
                state=i.state,
                blocked_on=i.blocked_on,
                derivation=i.derivation,
            )
            for i in fold(events, rules, maintainers)
        ],
        events=[
            Moment(
                id=e.source_id,
                kind=e.kind.value,
                occurred_at=e.occurred_at,
                actor=e.actor,
                actor_is_bot=rules.is_bot(e.actor, e.actor_type),
                actor_is_maintainer=maintainers is not None and e.actor in maintainers,
                payload=payload_to_dict(e.payload),
            )
            for e in sorted(events, key=lambda e: e.occurred_at)
        ],
    )


def _condition(
    until: UntilVersion | UntilPull | UntilReply,
    number: int,
    pulls: Mapping[int, list[Event]],
    tags: list[Tag],
    maintainers: Collection[str],
) -> Condition:
    """The condition a request asks for.

    Raises a 422 if it names a tag prefix, a pull request or a person not found
    in the stored tags, events and maintainers. A misspelled one would hold the
    pull request until the hold was removed.
    """
    match until:
        case UntilVersion(version=text):
            wanted = parse_tag(text)
            if wanted is None:
                raise HTTPException(
                    422, f"{text!r} is not a version. Write it as 0.6.0 or name-0.6.0"
                )
            packages = {named.package for tag in tags if (named := parse_tag(tag.name))}
            # With no version tagged yet, there is no prefix to check against.
            if packages and wanted.package not in packages:
                known = ", ".join(sorted(p or "no prefix" for p in packages))
                raise HTTPException(
                    422, f"no tag here is named like {text!r}. Tag prefixes: {known}"
                )
            return wanted
        case UntilPull(number=other):
            if other == number:
                raise HTTPException(422, f"#{number} cannot wait for itself")
            if other not in pulls:
                raise HTTPException(
                    422,
                    f"no pull request #{other} has been read. Read again if it is new",
                )
            return PullClosed(other)
        case UntilReply(login=login):
            people = {e.actor for events in pulls.values() for e in events if e.actor}
            for person in people | set(maintainers):
                if person.lower() == login.lower():
                    return Replied(person)
            raise HTTPException(
                422, f"{login!r} has not taken part in any pull request here"
            )


@app.put("/api/repositories/{owner}/{name}/pulls/{number}/hold")
def put_hold(owner: str, name: str, number: int, body: PlaceHold) -> Held:
    """Hold a pull request, in place of any hold already on it."""
    with _connect() as conn:
        # `with conn` ends the read before the write below, which would otherwise
        # fail with "database is locked" if a sync wrote in between.
        with conn:
            pulls = read_events(conn, owner, name)
            tags = read_tags(conn, owner, name)
            maintainers = read_maintainers(conn, owner, name) or frozenset()
        now = current(pulls.get(number, []))
        if now is None:
            raise HTTPException(404, f"no events for {owner}/{name}#{number}")
        if now.state in FINISHED:
            raise HTTPException(409, f"#{number} is already {now.state.value.lower()}")

        until = _condition(body.until, number, pulls, tags, maintainers)
        # Only a reply after the hold is placed counts, so there is none to find.
        if not isinstance(until, Replied):
            met = _held(number, Hold(until, datetime.now(UTC)), pulls, tags, {})
            if met and met.lifted_by:
                raise HTTPException(
                    409,
                    f"#{until.number} is already {met.lifted_by.lower()}"
                    if isinstance(until, PullClosed)
                    else f"{met.lifted_by} is already tagged, at or above {until}",
                )

        place_hold(conn, owner, name, number, until)
        placed = read_holds(conn, owner, name).get(number)
    held = _held(number, placed, pulls, tags, {})
    assert held is not None, "the hold was just placed"
    return held


@app.delete("/api/repositories/{owner}/{name}/pulls/{number}/hold", status_code=204)
def delete_hold(owner: str, name: str, number: int) -> None:
    """Remove a pull request's hold, lifted or not. Removing none is not an error."""
    with _connect() as conn:
        clear_hold(conn, owner, name, number)


# Fetched when a pull request is opened and not stored. The log holds what
# happened, which never changes, whereas a comment can be edited or deleted at
# any time. The titles and states of the issues and pull requests that mention
# the pull request can change too.
@app.get("/api/repositories/{owner}/{name}/pulls/{number}/conversation")
async def get_conversation(owner: str, name: str, number: int) -> fetch.Conversation:
    """A pull request's text, and the issues and pull requests that mention it."""
    token = os.environ.get("GITHUB_TOKEN")
    if not token:
        raise HTTPException(500, "GITHUB_TOKEN is not set")
    try:
        async with GitHub(token) as gh:
            return await fetch.conversation(gh, owner, name, number)
    except RequestFailed as failed:
        raise HTTPException(
            502, f"GitHub answered {failed.response.status_code} for the comments"
        ) from failed
    except RequestError as failed:
        raise HTTPException(502, "cannot reach GitHub for the comments") from failed
