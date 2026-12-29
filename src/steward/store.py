"""Writing events to the log, and reading them back.

Inserts are idempotent through the unique key on `events`. A second sync of the
same repository adds nothing.

Timestamps cross into SQLite as UTC text in the one shape the schema accepts,
`2026-09-23T14:05:00Z`, and come back as aware datetimes. The conversion is
written out here rather than registered as a sqlite3 adapter: Python 3.12
deprecated the default adapters, and a registered one is global to the process.
"""

from __future__ import annotations

import json
import sqlite3
from collections.abc import Iterable, Mapping
from datetime import UTC, datetime

from steward.holds import (
    Condition,
    Hold,
    PullClosed,
    Reaction,
    Replied,
    Tag,
    Tagged,
    Version,
)
from steward.model import (
    ActorType,
    Event,
    EventKind,
    SubjectType,
    payload_from_dict,
    payload_to_dict,
)

INSERT = """
INSERT INTO events (
    repo_id, subject_type, subject_number, kind, occurred_at,
    actor, actor_type, payload, source_id
)
VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)
ON CONFLICT (repo_id, subject_type, subject_number, source_id) DO NOTHING
"""


def _timestamp(moment: datetime) -> str:
    # GitHub reports whole seconds. A fractional second or a naive datetime
    # means something upstream changed, and truncating it would reorder events
    # that share a second without anyone seeing why.
    if moment.tzinfo is None:
        raise ValueError(f"{moment} has no timezone; the log stores UTC")
    if moment.microsecond:
        raise ValueError(f"{moment} has a fractional second; the log stores seconds")
    return moment.astimezone(UTC).strftime("%Y-%m-%dT%H:%M:%SZ")


def _moment(stored: str) -> datetime:
    return datetime.fromisoformat(stored)


def repository_id(conn: sqlite3.Connection, owner: str, name: str, node_id: str) -> int:
    """The id of this repository's row, inserting it the first time."""
    with conn:
        row = conn.execute(
            "INSERT INTO repositories (owner, name, node_id) VALUES (?, ?, ?) "
            "ON CONFLICT (owner, name) DO UPDATE SET node_id = excluded.node_id "
            "RETURNING id",
            (owner, name, node_id),
        ).fetchone()
    assert row is not None, "RETURNING id yields a row"
    return int(row[0])


def write(
    conn: sqlite3.Connection, repo_id: int, events: Iterable[Event]
) -> tuple[int, int]:
    """Write events, returning how many were new and how many were already there."""
    rows = [
        (
            repo_id,
            event.subject_type.value,
            event.subject_number,
            event.kind.value,
            _timestamp(event.occurred_at),
            event.actor,
            event.actor_type.value if event.actor_type else None,
            # Sorted and compact, so the same payload is always the same bytes.
            json.dumps(
                payload_to_dict(event.payload), sort_keys=True, separators=(",", ":")
            ),
            event.source_id,
        )
        for event in events
    ]
    with conn:
        # executemany sums rowcount across the batch, and a row the unique key
        # turned away counts zero.
        new = conn.executemany(INSERT, rows).rowcount
    return new, len(rows) - new


def record_sync(conn: sqlite3.Connection, repo_id: int) -> None:
    with conn:
        conn.execute(
            "UPDATE repositories SET last_sync = strftime('%Y-%m-%dT%H:%M:%SZ', 'now') "
            "WHERE id = ?",
            (repo_id,),
        )


def replace_maintainers(
    conn: sqlite3.Connection, repo_id: int, logins: Iterable[str] | None
) -> None:
    """Replace the repository's maintainers with `logins`.

    `None` records that the list could not be read.
    """
    # One transaction, so a reader never sees the old list gone and the new one
    # not yet there.
    with conn:
        conn.execute("DELETE FROM maintainers WHERE repo_id = ?", (repo_id,))
        if logins is not None:
            conn.executemany(
                "INSERT INTO maintainers (repo_id, login) VALUES (?, ?)",
                [(repo_id, login) for login in set(logins)],
            )
        conn.execute(
            "UPDATE repositories SET maintainers_read_at = "
            "CASE WHEN ? THEN strftime('%Y-%m-%dT%H:%M:%SZ', 'now') END "
            "WHERE id = ?",
            (logins is not None, repo_id),
        )


def read_maintainers(
    conn: sqlite3.Connection, owner: str, name: str
) -> frozenset[str] | None:
    """The repository's maintainers as of its last sync, or `None` with no list."""
    row = conn.execute(
        "SELECT id, maintainers_read_at FROM repositories WHERE owner = ? AND name = ?",
        (owner, name),
    ).fetchone()
    if row is None or row[1] is None:
        return None
    return frozenset(
        login
        for (login,) in conn.execute(
            "SELECT login FROM maintainers WHERE repo_id = ?", (row[0],)
        )
    )


def replace_tags(conn: sqlite3.Connection, repo_id: int, tags: Iterable[Tag]) -> None:
    """Replace the repository's tags with `tags`."""
    rows = [(repo_id, tag.name, _timestamp(tag.dated_at)) for tag in tags]
    with conn:
        conn.execute("DELETE FROM tags WHERE repo_id = ?", (repo_id,))
        conn.executemany(
            "INSERT INTO tags (repo_id, name, dated_at) VALUES (?, ?, ?)", rows
        )


def read_tags(conn: sqlite3.Connection, owner: str, name: str) -> list[Tag]:
    """The repository's tags as of its last sync."""
    return [
        Tag(tag, _moment(dated_at))
        for tag, dated_at in conn.execute(
            "SELECT t.name, t.dated_at FROM tags t "
            "JOIN repositories r ON r.id = t.repo_id "
            "WHERE r.owner = ? AND r.name = ?",
            (owner, name),
        )
    ]


# REPLACE deletes the old row first, so `placed_at` takes its default again,
# which dates a changed hold from the change.
PLACE_HOLD = """
INSERT OR REPLACE INTO holds (
    repo_id, subject_number,
    until_package, until_major, until_minor, until_patch, until_pull,
    until_reply_from
)
SELECT id, ?, ?, ?, ?, ?, ?, ? FROM repositories WHERE owner = ? AND name = ?
"""


def place_hold(
    conn: sqlite3.Connection, owner: str, name: str, number: int, until: Condition
) -> None:
    """Hold a pull request, in place of any hold already on it.

    Raises `LookupError` for a repository that has not been synced.
    """
    columns: tuple[str | int | None, ...]
    match until:
        case Tagged(package, Version(major, minor, patch)):
            columns = (package, major, minor, patch, None, None)
        case PullClosed(other):
            columns = (None, None, None, None, other, None)
        case Replied(login):
            columns = (None, None, None, None, None, login)
    with conn:
        placed = conn.execute(PLACE_HOLD, (number, *columns, owner, name)).rowcount
    if not placed:
        raise LookupError(f"{owner}/{name} has not been synced")


def clear_hold(conn: sqlite3.Connection, owner: str, name: str, number: int) -> None:
    """Remove a pull request's hold, if it has one."""
    with conn:
        conn.execute(
            "DELETE FROM holds WHERE subject_number = ? AND repo_id = "
            "(SELECT id FROM repositories WHERE owner = ? AND name = ?)",
            (number, owner, name),
        )


def read_holds(conn: sqlite3.Connection, owner: str, name: str) -> dict[int, Hold]:
    """Every hold in the repository by pull request number, lifted ones included."""
    holds: dict[int, Hold] = {}
    for number, package, major, minor, patch, pull, login, placed_at in conn.execute(
        "SELECT h.subject_number, h.until_package, h.until_major, h.until_minor, "
        "h.until_patch, h.until_pull, h.until_reply_from, h.placed_at FROM holds h "
        "JOIN repositories r ON r.id = h.repo_id "
        "WHERE r.owner = ? AND r.name = ?",
        (owner, name),
    ):
        until: Condition
        if pull is not None:
            until = PullClosed(pull)
        elif login is not None:
            until = Replied(login)
        else:
            until = Tagged(package, Version(major, minor, patch))
        holds[number] = Hold(until, _moment(placed_at))
    return holds


def replace_reactions(
    conn: sqlite3.Connection, repo_id: int, by_pull: Mapping[int, Iterable[Reaction]]
) -> None:
    """Replace the repository's reactions with `by_pull`, keyed by number."""
    rows = [
        (
            reaction.node_id,
            repo_id,
            number,
            reaction.login,
            reaction.content,
            _timestamp(reaction.at),
        )
        for number, reactions in by_pull.items()
        for reaction in reactions
    ]
    with conn:
        conn.execute("DELETE FROM reactions WHERE repo_id = ?", (repo_id,))
        conn.executemany(
            "INSERT INTO reactions "
            "(node_id, repo_id, subject_number, login, content, reacted_at) "
            "VALUES (?, ?, ?, ?, ?, ?)",
            rows,
        )


def read_reactions(
    conn: sqlite3.Connection, owner: str, name: str
) -> dict[int, list[Reaction]]:
    """Every stored reaction in the repository, by pull request number."""
    by_pull: dict[int, list[Reaction]] = {}
    for number, node_id, login, content, reacted_at in conn.execute(
        "SELECT x.subject_number, x.node_id, x.login, x.content, x.reacted_at "
        "FROM reactions x JOIN repositories r ON r.id = x.repo_id "
        "WHERE r.owner = ? AND r.name = ?",
        (owner, name),
    ):
        by_pull.setdefault(number, []).append(
            Reaction(node_id, login, content, _moment(reacted_at))
        )
    return by_pull


SELECT_EVENTS = """
SELECT e.subject_number, e.kind, e.occurred_at, e.source_id,
       e.actor, e.actor_type, e.payload
FROM events e
JOIN repositories r ON r.id = e.repo_id
WHERE r.owner = ? AND r.name = ? AND e.subject_type = ?
"""


def read_events(
    conn: sqlite3.Connection,
    owner: str,
    name: str,
    *,
    subject_type: SubjectType = SubjectType.PULL_REQUEST,
    number: int | None = None,
) -> dict[int, list[Event]]:
    """Every stored event for a repository, grouped by subject number."""
    sql = SELECT_EVENTS
    params: tuple[object, ...] = (owner, name, subject_type.value)
    if number is not None:
        sql += " AND e.subject_number = ?"
        params += (number,)

    grouped: dict[int, list[Event]] = {}
    for row in conn.execute(sql, params).fetchall():
        subject_number, kind, occurred_at, source_id, actor, actor_type, payload = row
        grouped.setdefault(subject_number, []).append(
            Event(
                subject_type=subject_type,
                subject_number=subject_number,
                kind=EventKind(kind),
                occurred_at=_moment(occurred_at),
                source_id=source_id,
                actor=actor,
                actor_type=ActorType(actor_type) if actor_type else None,
                payload=payload_from_dict(EventKind(kind), json.loads(payload)),
            )
        )
    return grouped


def repositories(conn: sqlite3.Connection) -> list[tuple[str, str, datetime | None]]:
    """Every synced repository, with when it was last read."""
    return [
        (owner, name, _moment(last_sync) if last_sync else None)
        for owner, name, last_sync in conn.execute(
            "SELECT owner, name, last_sync FROM repositories ORDER BY owner, name"
        ).fetchall()
    ]
