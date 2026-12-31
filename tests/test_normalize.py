"""The normalizer, against a recorded response rather than invented events.

`tests/data/precogly_rest_timeline.json` holds one real `pulls.list` response
and the timeline of each pull request in it, kept verbatim. Hand-written
timeline JSON would only ever contain what someone already believed GitHub
sends; this contains what it sent.

It is replayed through `httpx.MockTransport`, so githubkit parses it exactly as
it would parse the live API and the test covers the real path from bytes to
`Event`. That is the recorded-cassette shape `ROADMAP.md` describes, one
endpoint short of `steward sync` being able to record its own.
"""

from __future__ import annotations

import json
import re
from collections import Counter
from pathlib import Path
from typing import Any

import httpx
import pytest
from githubkit import GitHub
from githubkit.utils import UNSET
from githubkit_schemas.latest.models import (
    ReviewRequestedIssueEvent,
    TimelineAssignedIssueEvent,
)

from steward.model import EventKind, OpenedPayload, RenamePayload, validate_payload
from steward.normalize import (
    IGNORED,
    KIND_FOR_EVENT,
    NormalizationError,
    events_for_pull_request,
)

FIXTURE = Path(__file__).parent / "data" / "precogly_rest_timeline.json"
TIMELINE = re.compile(r"^/repos/precogly/precogly/issues/(\d+)/timeline$")


@pytest.fixture(scope="module")
def github() -> GitHub[Any]:
    recorded = json.loads(FIXTURE.read_text())

    def replay(request: httpx.Request) -> httpx.Response:
        if request.url.path == "/repos/precogly/precogly/pulls":
            return httpx.Response(200, json=recorded["pulls"])
        match = TIMELINE.match(request.url.path)
        if match:
            return httpx.Response(200, json=recorded["timelines"][match.group(1)])
        raise AssertionError(f"no recording for {request.url.path}")

    return GitHub("recorded", transport=httpx.MockTransport(replay))


def _pulls_and_timelines(gh: GitHub[Any]) -> list[tuple[Any, list[Any]]]:
    pulls = gh.rest.pulls.list(
        owner="precogly", repo="precogly", state="all", per_page=25
    ).parsed_data
    return [
        (
            pr,
            gh.rest.issues.list_events_for_timeline(
                owner="precogly", repo="precogly", issue_number=pr.number, per_page=100
            ).parsed_data,
        )
        for pr in pulls
    ]


def test_every_item_becomes_an_event_or_is_named_as_ignored(
    github: GitHub[Any],
) -> None:
    for pr, timeline in _pulls_and_timelines(github):
        kept = [
            item
            for item in timeline
            if getattr(item, "event", type(item).__name__) not in IGNORED
        ]
        # Plus OPENED, which GitHub emits no timeline item for.
        assert len(events_for_pull_request(pr, timeline)) == len(kept) + 1


def test_every_kind_but_opened_is_reachable_from_an_event_name() -> None:
    # A kind nothing maps onto can never be ingested. OPENED is the exception:
    # GitHub emits no timeline item when a pull request opens.
    assert set(EventKind) - set(KIND_FOR_EVENT.values()) == {EventKind.OPENED}


def test_the_dispatch_agrees_with_the_table(github: GitHub[Any]) -> None:
    # KIND_FOR_EVENT is only a claim about the log unless the branches that set
    # `kind` are held to it. Every event produced here must be the kind the
    # table names for the item it came from.
    for pr, timeline in _pulls_and_timelines(github):
        events = events_for_pull_request(pr, timeline)
        by_source = {event.source_id: event for event in events}
        for item in timeline:
            name = getattr(item, "event", type(item).__name__)
            if name in IGNORED:
                continue
            node_id = getattr(item, "node_id", None)
            if node_id is None:  # a cross reference, whose key is synthesized
                continue
            assert by_source[node_id].kind is KIND_FOR_EVENT[name]


def test_payloads_match_their_kinds(github: GitHub[Any]) -> None:
    # The normalizer validates as it builds; this checks what came out, so a
    # branch that skipped the call cannot pass unnoticed.
    for pr, timeline in _pulls_and_timelines(github):
        for event in events_for_pull_request(pr, timeline):
            validate_payload(event.kind, event.payload)


@pytest.mark.parametrize(
    ("number", "opened_as_draft"),
    [
        (322, True),  # marked ready, merged
        (554, True),  # marked ready, converted back, marked ready again
        (556, True),  # no draft events, still a draft when it closed
        (559, False),  # converted to a draft after opening
        (553, False),  # no draft events, never a draft
    ],
)
def test_opened_says_whether_it_was_a_draft(
    github: GitHub[Any], number: int, opened_as_draft: bool
) -> None:
    pr, timeline = next(
        pair for pair in _pulls_and_timelines(github) if pair[0].number == number
    )
    opened = next(
        event
        for event in events_for_pull_request(pr, timeline)
        if event.kind is EventKind.OPENED
    )
    assert isinstance(opened.payload, OpenedPayload)
    assert opened.payload.draft is opened_as_draft


def test_opened_has_the_title_from_before_the_first_rename(
    github: GitHub[Any],
) -> None:
    renamed = 0
    for pr, timeline in _pulls_and_timelines(github):
        events = events_for_pull_request(pr, timeline)
        opened = next(e.payload for e in events if e.kind is EventKind.OPENED)
        assert isinstance(opened, OpenedPayload)
        renames = [e.payload for e in events if isinstance(e.payload, RenamePayload)]
        renamed += bool(renames)
        assert opened.title == (renames[0].before if renames else pr.title)
    assert renamed, "the recording has no renamed pull request"


@pytest.mark.parametrize("absent", [UNSET, None])
def test_a_review_request_that_names_nobody_is_kept_without_a_payload(
    github: GitHub[Any], absent: object
) -> None:
    pr, request = next(
        (pr, item)
        for pr, timeline in _pulls_and_timelines(github)
        for item in timeline
        if isinstance(item, ReviewRequestedIssueEvent)
    )
    nameless = request.model_copy(
        update={"requested_reviewer": absent, "requested_team": absent}
    )
    event = next(
        event
        for event in events_for_pull_request(pr, [nameless])
        if event.source_id == request.node_id
    )
    assert event.kind is EventKind.REVIEW_REQUESTED
    assert event.payload is None


def test_an_assignment_that_names_nobody_is_refused(github: GitHub[Any]) -> None:
    pr, _ = _pulls_and_timelines(github)[0]
    # Built by hand because the recording has no assignments, and without
    # validation because githubkit's model requires an assignee.
    nameless = TimelineAssignedIssueEvent.model_construct(
        node_id="assignment",
        event="assigned",
        created_at="2026-09-21T19:00:26Z",
        actor=pr.user,
        assignee=None,
    )
    with pytest.raises(NormalizationError, match="names neither"):
        events_for_pull_request(pr, [nameless])


def _without(timeline: list[Any], *names: str) -> list[Any]:
    return [item for item in timeline if getattr(item, "event", None) not in names]


@pytest.mark.parametrize(
    ("number", "kind"), [(556, EventKind.CLOSED), (322, EventKind.MERGED)]
)
def test_an_ending_the_timeline_leaves_out_is_taken_from_the_pull_request(
    github: GitHub[Any], number: int, kind: EventKind
) -> None:
    pr, timeline = next(
        pair for pair in _pulls_and_timelines(github) if pair[0].number == number
    )
    silent = _without(timeline, "closed", "merged")
    assert len(silent) < len(timeline)

    added = [
        event
        for event in events_for_pull_request(pr, silent)
        if event.kind in (EventKind.CLOSED, EventKind.MERGED)
    ]
    assert [(event.kind, event.occurred_at) for event in added] == [
        (kind, pr.closed_at)
    ]


def test_events_are_ordered_by_time(github: GitHub[Any]) -> None:
    for pr, timeline in _pulls_and_timelines(github):
        times = [e.occurred_at for e in events_for_pull_request(pr, timeline)]
        assert times == sorted(times)


def test_opened_leads_everything_except_earlier_commits(github: GitHub[Any]) -> None:
    # A rebased commit keeps its original date, so it can sit before the pull
    # request. Anything else ahead of OPENED would be invented history.
    for pr, timeline in _pulls_and_timelines(github):
        events = events_for_pull_request(pr, timeline)
        opened = next(i for i, e in enumerate(events) if e.kind is EventKind.OPENED)
        assert all(e.kind is EventKind.COMMIT for e in events[:opened])


def test_source_ids_are_unique_within_a_pull_request(github: GitHub[Any]) -> None:
    # source_id is what makes a re-sync idempotent. A collision would make the
    # second sync a no-op for one of two events rather than for neither. Cross
    # references matter most here: REST gives them no id, so theirs is built
    # from the event's own fields.
    for pr, timeline in _pulls_and_timelines(github):
        ids = [e.source_id for e in events_for_pull_request(pr, timeline)]
        assert len(set(ids)) == len(ids)


def test_recording_exercises_most_of_the_model(github: GitHub[Any]) -> None:
    seen = Counter(
        event.kind
        for pr, timeline in _pulls_and_timelines(github)
        for event in events_for_pull_request(pr, timeline)
    )
    assert set(seen) >= {
        EventKind.OPENED,
        EventKind.COMMIT,
        EventKind.REVIEW,
        EventKind.LABELED,
        EventKind.MERGED,
        EventKind.CLOSED,
        EventKind.CROSS_REFERENCED,
        EventKind.COMMENT,
    }
    # Naming the gap is the point: these kinds have no coverage here, and the
    # corpus cassettes are what will have to supply them.
    missing = set(KIND_FOR_EVENT.values()) - set(seen)
    assert missing == {
        EventKind.ASSIGNED,
        EventKind.UNASSIGNED,
        EventKind.REVIEW_DISMISSED,
        EventKind.REVIEW_REQUEST_REMOVED,
        EventKind.UNLABELED,
    }
