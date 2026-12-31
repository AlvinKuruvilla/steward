"""Check the events normalized from the recorded responses against a shared file.

`crates/core/tests/model.rs` reads the same file.

`uv run pytest --snapshot-update` rewrites the file after a deliberate change to
the normalizer.
"""

from __future__ import annotations

import json
import re
from datetime import UTC
from pathlib import Path
from typing import Any

import httpx
from githubkit import GitHub
from syrupy.assertion import SnapshotAssertion
from syrupy.extensions.single_file import SingleFileSnapshotExtension, WriteMode

from steward.model import Event, payload_to_dict
from steward.normalize import events_for_pull_request

FIXTURE = Path(__file__).parent / "data" / "precogly_rest_timeline.json"
TIMELINE = re.compile(r"^/repos/precogly/precogly/issues/(\d+)/timeline$")


class JsonLines(SingleFileSnapshotExtension):
    _write_mode = WriteMode.TEXT
    file_extension = "jsonl"


def _line(event: Event) -> str:
    row = {
        "subject_type": event.subject_type,
        "subject_number": event.subject_number,
        "kind": event.kind,
        "occurred_at": event.occurred_at.astimezone(UTC).strftime("%Y-%m-%dT%H:%M:%SZ"),
        "source_id": event.source_id,
        "actor": event.actor,
        "actor_type": event.actor_type,
        "payload": payload_to_dict(event.payload),
    }
    return json.dumps(row, ensure_ascii=False)


def test_events_match_the_shared_file(snapshot: SnapshotAssertion) -> None:
    recorded = json.loads(FIXTURE.read_text())

    def replay(request: httpx.Request) -> httpx.Response:
        match = TIMELINE.match(request.url.path)
        return httpx.Response(
            200, json=recorded["timelines"][match[1]] if match else recorded["pulls"]
        )

    gh: GitHub[Any] = GitHub("recorded", transport=httpx.MockTransport(replay))
    lines = [
        _line(event)
        for pr in gh.rest.pulls.list("precogly", "precogly").parsed_data
        for event in events_for_pull_request(
            pr,
            gh.rest.issues.list_events_for_timeline(
                "precogly", "precogly", pr.number
            ).parsed_data,
        )
    ]
    assert "\n".join(lines) + "\n" == snapshot(extension_class=JsonLines)
