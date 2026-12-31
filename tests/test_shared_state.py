"""Check the state of every recorded pull request against a shared file.

`crates/core/tests/state.rs` reads the same file. Each line has one pull request's
rules and maintainers, and what `state.py` answers for them.

`uv run pytest --snapshot-update` rewrites the file after a deliberate change to
`state.py`.
"""

from __future__ import annotations

import json
from collections import defaultdict
from collections.abc import Collection
from datetime import UTC, datetime
from pathlib import Path
from typing import Any

from syrupy.assertion import SnapshotAssertion
from syrupy.extensions.single_file import SingleFileSnapshotExtension, WriteMode

from steward.model import (
    ActorType,
    Event,
    EventKind,
    SubjectType,
    payload_from_dict,
)
from steward.policy import Policy, parse
from steward.state import fold, last_reply, summarise

EVENTS = (
    Path(__file__).parent
    / "__snapshots__/test_shared_events/test_events_match_the_shared_file.jsonl"
)
RULES = """
["precogly/precogly".review]
unrequested_open = "reviewer"

["precogly/precogly".bots]
unrequested_open = "nobody"
"""


class JsonLines(SingleFileSnapshotExtension):
    _write_mode = WriteMode.TEXT
    file_extension = "jsonl"


def event(row: dict[str, Any]) -> Event:
    kind = EventKind(row["kind"])
    return Event(
        subject_type=SubjectType(row["subject_type"]),
        subject_number=row["subject_number"],
        kind=kind,
        occurred_at=datetime.fromisoformat(row["occurred_at"]),
        source_id=row["source_id"],
        actor=row["actor"],
        actor_type=ActorType(row["actor_type"]) if row["actor_type"] else None,
        payload=payload_from_dict(kind, row["payload"]),
    )


def _time(at: datetime | None) -> str | None:
    return at.astimezone(UTC).strftime("%Y-%m-%dT%H:%M:%SZ") if at else None


def answers(
    events: list[Event], policy: Policy, maintainers: Collection[str] | None
) -> dict[str, Any]:
    reply = last_reply(events, maintainers or set())
    about = summarise(events, policy)
    return {
        "intervals": [
            [_time(i.start), _time(i.end), i.state, i.blocked_on, i.derivation]
            for i in fold(events, policy, maintainers)
        ],
        "reply": reply and [reply.by, _time(reply.at), _time(reply.author_active_at)],
        "title": about.title,
        "labels": about.labels,
        "comments": about.comments,
        "author": about.author,
        "author_is_bot": about.author_is_bot,
        "last": [about.last_kind, about.last_actor, _time(about.last_at)],
    }


def test_states_match_the_shared_file(snapshot: SnapshotAssertion) -> None:
    by_number = defaultdict(list)
    for line in EVENTS.read_text().splitlines():
        row = json.loads(line)
        by_number[row["subject_number"]].append(event(row))
    merged_by = {
        event.actor
        for events in by_number.values()
        for event in events
        if event.kind is EventKind.MERGED and event.actor
    }
    lines = [
        json.dumps(
            {
                "subject_number": number,
                "rules": rules,
                "maintainers": maintainers,
                "answers": answers(
                    events,
                    parse(rules).get("precogly/precogly", Policy()),
                    maintainers,
                ),
            },
            ensure_ascii=False,
        )
        for number, events in by_number.items()
        for rules, maintainers in (("", None), (RULES, sorted(merged_by)))
    ]
    assert "\n".join(lines) + "\n" == snapshot(extension_class=JsonLines)
