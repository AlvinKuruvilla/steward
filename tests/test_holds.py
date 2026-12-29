"""Which tag names count as a version, and what lifts a hold."""

from __future__ import annotations

import sqlite3
from datetime import UTC, datetime, timedelta, timezone

import pytest

from steward.holds import (
    Condition,
    Lifted,
    PullClosed,
    Tag,
    Tagged,
    Version,
    lifted,
    parse_tag,
)
from steward.model import ActorType, Event, EventKind, OpenedPayload, SubjectType
from steward.state import WorkflowState
from steward.store import (
    clear_hold,
    place_hold,
    read_holds,
    read_tags,
    replace_tags,
    repository_id,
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


@pytest.mark.parametrize("name", ["v0.5.9", "v0.6.0-rc.1", "tokio-0.6.0", "nightly"])
def test_other_tags_do_not_lift_a_hold(name: str) -> None:
    assert lifted(V0_6_0, [Tag(name, _day(1))], {}) is None


def test_a_later_version_lifts_a_hold_on_one_that_was_skipped() -> None:
    tag = Tag("v0.6.1", _day(1))
    assert lifted(V0_6_0, [tag], {}) == Lifted(_day(1), tag)


def test_the_earliest_tag_that_qualifies_dates_the_lift() -> None:
    tags = [
        Tag("v0.7.0", _day(20)),
        Tag("v0.6.0", _day(10)),
        Tag("v0.5.0", _day(5)),
    ]
    assert lifted(V0_6_0, tags, {}) == Lifted(_day(10), tags[1])


def test_only_the_same_package_lifts_a_hold() -> None:
    until = Tagged("tokio-util", Version(0, 7, 21))
    other = Tag("tokio-1.55.1", _day(1))
    same = Tag("tokio-util-0.7.21", _day(2))
    assert lifted(until, [other], {}) is None
    assert lifted(until, [other, same], {}) == Lifted(_day(2), same)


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
    assert lifted(PullClosed(784), [], {784: _pull(*history)}) == expected


def test_a_pull_request_missing_from_the_log_lifts_nothing() -> None:
    assert lifted(PullClosed(784), [], {}) is None


@pytest.mark.parametrize(
    "until",
    [V0_6_0, Tagged("tokio-util", Version(0, 7, 21)), PullClosed(784)],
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
