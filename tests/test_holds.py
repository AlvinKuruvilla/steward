"""Which tag names count as a version, and what lifts a hold."""

from __future__ import annotations

import json
import sqlite3
from collections.abc import Iterable, Mapping
from contextlib import closing
from datetime import UTC, datetime, timedelta, timezone
from pathlib import Path
from typing import Any

import httpx
import pytest
from githubkit import GitHub

import steward.sync
from steward.holds import (
    Condition,
    Hold,
    Lifted,
    PullClosed,
    Reaction,
    Replied,
    Tag,
    Tagged,
    Version,
    lifted,
    parse_tag,
)
from steward.migrate import apply, connect
from steward.model import ActorType, Event, EventKind, OpenedPayload, SubjectType
from steward.state import WorkflowState
from steward.store import (
    clear_hold,
    place_hold,
    read_holds,
    read_reactions,
    read_tags,
    replace_reactions,
    replace_tags,
    repository_id,
    write,
)


@pytest.mark.parametrize(
    ("name", "expected"),
    [
        ("v0.5.0", Tagged(None, Version(0, 5, 0))),
        ("0.5.0", Tagged(None, Version(0, 5, 0))),
        ("tokio-1.55.1", Tagged("tokio", Version(1, 55, 1))),
        ("tokio-util-0.7.20", Tagged("tokio-util", Version(0, 7, 20))),
    ],
)
def test_a_stable_tag_names_a_package_and_a_version(
    name: str, expected: Tagged
) -> None:
    assert parse_tag(name) == expected
    assert parse_tag(str(expected)) == expected


@pytest.mark.parametrize(
    "name",
    [
        "v1.38.0-rc.1",
        "2026.12.0b7",
        "tokio-0.2.0-alpha.5",
        "v0.6",
        "nightly",
        "",
    ],
)
def test_a_tag_that_is_not_a_stable_version_is_none(name: str) -> None:
    assert parse_tag(name) is None


def test_versions_order_by_number() -> None:
    assert Version(0, 10, 0) > Version(0, 9, 0)
    assert Version(1, 0, 0) > Version(0, 99, 99)


def _day(day: int) -> datetime:
    return datetime(2026, 12, day, tzinfo=UTC)


def _pull(*history: tuple[EventKind, int]) -> list[Event]:
    """Pull request #784's events, from each one's kind and day of the month."""
    return [
        Event(
            subject_type=SubjectType.PULL_REQUEST,
            subject_number=784,
            kind=kind,
            occurred_at=_day(day),
            source_id=f"{kind.value}:{day}",
            actor="someone",
            actor_type=ActorType.USER,
            payload=OpenedPayload(title="feat!: v0.6.0", draft=False)
            if kind is EventKind.OPENED
            else None,
        )
        for kind, day in history
    ]


V0_6_0 = Tagged(None, Version(0, 6, 0))


def _lifted(
    until: Condition,
    *,
    tags: Iterable[Tag] = (),
    pulls: Mapping[int, list[Event]] | None = None,
    reactions: Iterable[Reaction] = (),
) -> Lifted | None:
    """What lifts a hold on #763 placed on the 10th."""
    return lifted(763, Hold(until, _day(10)), pulls or {}, tags, reactions)


@pytest.mark.parametrize("name", ["v0.5.9", "v0.6.0-rc.1", "tokio-0.6.0", "nightly"])
def test_other_tags_do_not_lift_a_hold(name: str) -> None:
    assert _lifted(V0_6_0, tags=[Tag(name, _day(1))]) is None


def test_a_later_version_lifts_a_hold_on_one_that_was_skipped() -> None:
    tag = Tag("v0.6.1", _day(1))
    assert _lifted(V0_6_0, tags=[tag]) == Lifted(_day(1), tag)


def test_the_earliest_tag_that_qualifies_dates_the_lift() -> None:
    tags = [
        Tag("v0.7.0", _day(20)),
        Tag("v0.6.0", _day(10)),
        Tag("v0.5.0", _day(5)),
    ]
    assert _lifted(V0_6_0, tags=tags) == Lifted(_day(10), tags[1])


def test_only_the_same_package_lifts_a_hold() -> None:
    until = Tagged("tokio-util", Version(0, 7, 21))
    other = Tag("tokio-1.55.1", _day(1))
    same = Tag("tokio-util-0.7.21", _day(2))
    assert _lifted(until, tags=[other]) is None
    assert _lifted(until, tags=[other, same]) == Lifted(_day(2), same)


OPENED = (EventKind.OPENED, 1)
CLOSED = (EventKind.CLOSED, 2)
MERGED = (EventKind.MERGED, 2)
REOPENED = (EventKind.REOPENED, 3)


@pytest.mark.parametrize(
    ("history", "expected"),
    [
        ([OPENED], None),
        ([OPENED, CLOSED, MERGED], Lifted(_day(2), WorkflowState.MERGED)),
        ([OPENED, CLOSED], Lifted(_day(2), WorkflowState.CLOSED)),
        ([OPENED, CLOSED, REOPENED], None),
    ],
)
def test_a_pull_request_lifts_a_hold_while_it_is_merged_or_closed(
    history: list[tuple[EventKind, int]], expected: Lifted | None
) -> None:
    assert _lifted(PullClosed(784), pulls={784: _pull(*history)}) == expected


def test_a_pull_request_missing_from_the_log_lifts_nothing() -> None:
    assert _lifted(PullClosed(784)) is None


@pytest.mark.parametrize(
    "until",
    [
        V0_6_0,
        Tagged("tokio-util", Version(0, 7, 21)),
        PullClosed(784),
        Replied("vikram-s-narayan"),
    ],
)
def test_a_hold_survives_the_round_trip(
    db: sqlite3.Connection, until: Condition
) -> None:
    repository_id(db, "precogly", "precogly", "R_kgDOabc")
    place_hold(db, "precogly", "precogly", 763, until)

    holds = read_holds(db, "precogly", "precogly")
    assert {number: hold.until for number, hold in holds.items()} == {763: until}


def test_a_new_hold_replaces_the_old_one(db: sqlite3.Connection) -> None:
    repository_id(db, "precogly", "precogly", "R_kgDOabc")
    place_hold(db, "precogly", "precogly", 763, V0_6_0)
    db.execute("UPDATE holds SET placed_at = '2020-01-01T00:00:00Z'")
    db.commit()

    place_hold(db, "precogly", "precogly", 763, PullClosed(784))

    hold = read_holds(db, "precogly", "precogly")[763]
    assert hold.until == PullClosed(784)
    assert hold.placed_at.year > 2020


def test_clearing_a_hold_leaves_the_others(db: sqlite3.Connection) -> None:
    for name in ("precogly", "docs"):
        repository_id(db, "precogly", name, f"R_{name}")
        place_hold(db, "precogly", name, 763, V0_6_0)
    place_hold(db, "precogly", "precogly", 760, PullClosed(784))

    clear_hold(db, "precogly", "precogly", 763)

    assert set(read_holds(db, "precogly", "precogly")) == {760}
    assert set(read_holds(db, "precogly", "docs")) == {763}


def test_a_hold_needs_a_synced_repository(db: sqlite3.Connection) -> None:
    with pytest.raises(LookupError, match="precogly/precogly has not been synced"):
        place_hold(db, "precogly", "precogly", 763, V0_6_0)


def test_replacing_the_tags_drops_a_deleted_one(db: sqlite3.Connection) -> None:
    repo = repository_id(db, "precogly", "precogly", "R_kgDOabc")
    replace_tags(db, repo, [Tag("v0.5.0", _day(5)), Tag("v0.5.1", _day(6))])
    replace_tags(db, repo, [Tag("v0.5.0", _day(5))])
    assert read_tags(db, "precogly", "precogly") == [Tag("v0.5.0", _day(5))]


def test_a_tag_date_with_an_offset_is_stored_as_utc(db: sqlite3.Connection) -> None:
    # GitHub sends a tagger's date with the offset it was made at.
    repo = repository_id(db, "precogly", "precogly", "R_kgDOabc")
    india = timezone(timedelta(hours=5, minutes=30))
    replace_tags(
        db, repo, [Tag("v0.5.0", datetime(2026, 12, 5, 10, 38, 18, tzinfo=india))]
    )
    assert db.execute("SELECT dated_at FROM tags").fetchone() == (
        "2026-12-05T05:08:18Z",
    )


VIKRAM = "vikram-s-narayan"


def _said(kind: EventKind, actor: str, at: datetime) -> Event:
    return Event(
        subject_type=SubjectType.PULL_REQUEST,
        subject_number=763,
        kind=kind,
        occurred_at=at,
        source_id=f"{kind.value}:{actor}:{at}",
        actor=actor,
        actor_type=ActorType.USER,
        payload=None,
    )


def _reacted(login: str, at: datetime) -> Reaction:
    return Reaction(f"REA_{login}_{at}", login, "THUMBS_UP", at)


@pytest.mark.parametrize("kind", [EventKind.COMMENT, EventKind.REVIEW])
def test_a_comment_or_a_review_is_a_reply(kind: EventKind) -> None:
    reply = _said(kind, VIKRAM, _day(11))
    assert _lifted(Replied(VIKRAM), pulls={763: [reply]}) == Lifted(_day(11), reply)


def test_a_reaction_is_a_reply() -> None:
    thumbs_up = _reacted(VIKRAM, _day(11))
    assert _lifted(Replied(VIKRAM), reactions=[thumbs_up]) == Lifted(
        _day(11), thumbs_up
    )


def test_the_earliest_reply_after_the_hold_lifts_it() -> None:
    before = _said(EventKind.COMMENT, VIKRAM, _day(9))
    thumbs_up = _reacted(VIKRAM, _day(12))
    comment = _said(EventKind.COMMENT, VIKRAM, _day(13))
    assert _lifted(
        Replied(VIKRAM), pulls={763: [before, comment]}, reactions=[thumbs_up]
    ) == Lifted(_day(12), thumbs_up)


def test_a_reply_in_the_same_second_as_the_hold_lifts_it() -> None:
    reply = _said(EventKind.COMMENT, VIKRAM, _day(10))
    assert _lifted(Replied(VIKRAM), pulls={763: [reply]}) == Lifted(_day(10), reply)


def test_a_login_matches_in_any_case() -> None:
    reply = _said(EventKind.COMMENT, VIKRAM, _day(11))
    assert _lifted(Replied("Vikram-S-Narayan"), pulls={763: [reply]}) is not None


def test_nothing_else_is_a_reply() -> None:
    pulls = {
        763: [
            _said(EventKind.COMMENT, VIKRAM, _day(9)),
            _said(EventKind.COMMENT, "vedantvijay", _day(11)),
            _said(EventKind.LABELED, VIKRAM, _day(11)),
        ],
        784: [_said(EventKind.COMMENT, VIKRAM, _day(11))],
    }
    reactions = [_reacted(VIKRAM, _day(9)), _reacted("vedantvijay", _day(11))]
    assert _lifted(Replied(VIKRAM), pulls=pulls, reactions=reactions) is None


def test_replacing_the_reactions_drops_a_removed_one(db: sqlite3.Connection) -> None:
    repo = repository_id(db, "precogly", "precogly", "R_kgDOabc")
    kept, removed = _reacted(VIKRAM, _day(11)), _reacted("sidd190", _day(11))
    replace_reactions(db, repo, {763: [kept], 760: [removed]})
    replace_reactions(db, repo, {763: [kept]})
    assert read_reactions(db, "precogly", "precogly") == {763: [kept]}


async def test_a_sync_reads_reactions_for_pull_requests_held_for_a_reply(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    database = tmp_path / "steward.db"
    with closing(connect(database)) as conn:
        apply(conn)
        repo = repository_id(conn, "precogly", "precogly", "R_kgDOabc")
        place_hold(conn, "precogly", "precogly", 827, Replied(VIKRAM))
        place_hold(conn, "precogly", "precogly", 760, PullClosed(784))
        # Merged since it was held, so the sync clears it and asks nothing.
        write(conn, repo, _pull(OPENED, MERGED))
        place_hold(conn, "precogly", "precogly", 784, Replied(VIKRAM))

    recorded = Path(__file__).parent / "data" / "precogly_repository.json"
    repository = json.loads(recorded.read_text()) | {"permissions": None}
    asked: list[int] = []

    def graphql(request: httpx.Request) -> dict[str, Any]:
        body = json.loads(request.content)
        if "query Tags" in body["query"]:
            page_info = {"hasNextPage": False, "endCursor": None}
            return {"refs": {"pageInfo": page_info, "nodes": []}}
        asked.append(body["variables"]["number"])
        # The app writes to the database during a sync, on its own connection.
        with closing(connect(database)) as app:
            place_hold(app, "precogly", "precogly", 763, V0_6_0)
        thumbs_up = {
            "id": "REA_1",
            "content": "THUMBS_UP",
            "createdAt": "2026-12-11T00:00:00Z",
            "user": {"login": VIKRAM},
        }
        deleted = thumbs_up | {"id": "REA_2", "user": None}
        none: dict[str, Any] = {"nodes": []}
        review = {"reactions": {"nodes": [thumbs_up, deleted]}, "comments": none}
        return {
            "pullRequest": {
                "reactions": none,
                "comments": none,
                "reviews": {"nodes": [review]},
            }
        }

    def replay(request: httpx.Request) -> httpx.Response:
        if request.url.path == "/graphql":
            return httpx.Response(200, json={"data": {"repository": graphql(request)}})
        if request.url.path.endswith("/pulls"):
            return httpx.Response(200, json=[])
        return httpx.Response(200, json=repository)

    monkeypatch.setattr(steward.sync, "_progress", {})
    monkeypatch.setattr(
        steward.sync,
        "GitHub",
        lambda token, **_: GitHub(token, async_transport=httpx.MockTransport(replay)),
    )
    progress = await steward.sync.run(
        "precogly", "precogly", token="t", database=database
    )

    assert progress.error is None
    assert asked == [827]
    with closing(connect(database)) as conn:
        assert read_reactions(conn, "precogly", "precogly") == {
            827: [Reaction("REA_1", VIKRAM, "THUMBS_UP", _day(11))]
        }
        assert set(read_holds(conn, "precogly", "precogly")) == {760, 763, 827}
