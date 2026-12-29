"""The state engine, over the recorded response.

No database and no network: events come from the recording, through the
normalizer, into the fold.

The recording is one page of pull requests plus #322, which is older than that
page and is the case the audit turns on -- opened as a draft, marked ready, then
merged, so `draft` reads false and the interval exists only in the events.
"""

from __future__ import annotations

import json
import re
from dataclasses import replace
from datetime import UTC, datetime
from itertools import pairwise
from pathlib import Path
from typing import Any

import httpx
import pytest
from githubkit import GitHub

from steward.model import (
    ActorRef,
    ActorType,
    Event,
    EventKind,
    LabelPayload,
    OpenedPayload,
    PullRequestReviewState,
    RenamePayload,
    ReviewPayload,
    SubjectType,
)
from steward.normalize import events_for_pull_request
from steward.policy import Holds, Policy
from steward.state import (
    BlockedOn,
    Derivation,
    Interval,
    Reply,
    WorkflowState,
    current,
    fold,
    last_reply,
    summarise,
)

FIXTURE = Path(__file__).parent / "data" / "precogly_rest_timeline.json"
TIMELINE = re.compile(r"^/repos/precogly/precogly/issues/(\d+)/timeline$")


@pytest.fixture(scope="module")
def by_number() -> dict[int, list[Event]]:
    recorded = json.loads(FIXTURE.read_text())

    def replay(request: httpx.Request) -> httpx.Response:
        if request.url.path == "/repos/precogly/precogly/pulls":
            return httpx.Response(200, json=recorded["pulls"])
        match = TIMELINE.match(request.url.path)
        assert match, f"no recording for {request.url.path}"
        return httpx.Response(200, json=recorded["timelines"][match.group(1)])

    gh: GitHub[Any] = GitHub("recorded", transport=httpx.MockTransport(replay))
    pulls = gh.rest.pulls.list(
        owner="precogly", repo="precogly", state="all", per_page=25
    ).parsed_data
    return {
        pr.number: events_for_pull_request(
            pr,
            gh.rest.issues.list_events_for_timeline(
                owner="precogly", repo="precogly", issue_number=pr.number, per_page=100
            ).parsed_data,
        )
        for pr in pulls
    }


def _event(kind: EventKind, minute: int, payload: Any = None) -> Event:
    return Event(
        subject_type=SubjectType.PULL_REQUEST,
        subject_number=1,
        kind=kind,
        occurred_at=datetime(2026, 9, 1, 12, minute, tzinfo=UTC),
        source_id=f"{kind.value}:{minute}",
        actor="someone",
        actor_type=ActorType.USER,
        payload=payload,
    )


def test_no_events_is_no_answer() -> None:
    assert fold([]) == []
    assert current([]) is None


def test_intervals_are_contiguous(by_number: dict[int, list[Event]]) -> None:
    for events in by_number.values():
        intervals = fold(events)
        for earlier, later in pairwise(intervals):
            assert earlier.end == later.start
        assert intervals[-1].end is None


def test_a_commented_review_creates_no_obligation() -> None:
    # GitHub records neither a request nor an approval for a comment, so
    # neither does the engine. Precogly #382 merged this way.
    events = [
        _event(EventKind.OPENED, 0),
        _event(EventKind.REVIEW_REQUESTED, 1, ActorRef("reviewer", ActorType.USER)),
        _event(EventKind.REVIEW, 2, ReviewPayload(PullRequestReviewState.COMMENTED)),
    ]
    answer = current(events)
    assert answer is not None
    assert answer.state is WorkflowState.REVIEW_WAIT
    assert answer.blocked_on is BlockedOn.REVIEWER


COPILOT = ActorRef("Copilot", ActorType.BOT)


def test_a_review_requested_from_a_bot_asks_no_person() -> None:
    events = [
        _event(EventKind.OPENED, 0),
        _event(EventKind.REVIEW_REQUESTED, 1, COPILOT),
        _event(EventKind.REVIEW, 2, ReviewPayload(PullRequestReviewState.COMMENTED)),
    ]
    answer = current(events)
    assert answer is not None
    assert answer.state is WorkflowState.UNTRIAGED
    assert answer.derivation is Derivation.UNKNOWN


def test_a_draft_that_asked_only_a_bot_is_untriaged_once_ready() -> None:
    events = [
        _event(EventKind.OPENED, 0, OpenedPayload("a pull request", draft=True)),
        _event(EventKind.REVIEW_REQUESTED, 1, COPILOT),
        _event(EventKind.READY_FOR_REVIEW, 2),
    ]
    answer = current(events)
    assert answer is not None
    assert answer.state is WorkflowState.UNTRIAGED


@pytest.mark.parametrize(
    "asked", [ActorRef("ada", ActorType.USER), ActorRef("core", ActorType.TEAM)]
)
def test_a_person_or_team_asked_beside_a_bot_still_holds_it(asked: ActorRef) -> None:
    events = [
        _event(EventKind.OPENED, 0),
        _event(EventKind.REVIEW_REQUESTED, 1, asked),
        _event(EventKind.REVIEW_REQUESTED, 2, COPILOT),
    ]
    answer = current(events)
    assert answer is not None
    assert answer.state is WorkflowState.REVIEW_WAIT
    assert answer.blocked_on is BlockedOn.REVIEWER


ADA = ActorRef("ada", ActorType.USER)
BOB = ActorRef("bob", ActorType.USER)
APPROVED = ReviewPayload(PullRequestReviewState.APPROVED)


def _review(minute: int, by: str, payload: ReviewPayload) -> Event:
    return replace(_event(EventKind.REVIEW, minute, payload), actor=by)


@pytest.mark.parametrize(
    ("events", "state"),
    [
        pytest.param(
            [
                _event(EventKind.REVIEW_REQUESTED, 1, ADA),
                _event(EventKind.REVIEW_REQUEST_REMOVED, 2, ADA),
            ],
            WorkflowState.UNTRIAGED,
            id="the only request",
        ),
        pytest.param(
            [
                _event(EventKind.REVIEW_REQUESTED, 1, ADA),
                _event(EventKind.REVIEW_REQUESTED, 2, BOB),
                _event(EventKind.REVIEW_REQUEST_REMOVED, 3, ADA),
            ],
            WorkflowState.REVIEW_WAIT,
            id="one of two",
        ),
        pytest.param(
            [
                _event(EventKind.REVIEW_REQUESTED, 1, ADA),
                _review(2, "ada", APPROVED),
                _event(EventKind.REVIEW_REQUESTED, 3, BOB),
                _event(EventKind.REVIEW_REQUEST_REMOVED, 4, BOB),
            ],
            WorkflowState.APPROVED,
            id="a second one after an approval",
        ),
        pytest.param(
            [
                _event(EventKind.CONVERT_TO_DRAFT, 1),
                _event(EventKind.REVIEW_REQUESTED, 2, ADA),
                _event(EventKind.REVIEW_REQUEST_REMOVED, 3, ADA),
                _event(EventKind.READY_FOR_REVIEW, 4),
            ],
            WorkflowState.UNTRIAGED,
            id="while a draft",
        ),
    ],
)
def test_a_withdrawn_request_no_longer_holds_it(
    events: list[Event], state: WorkflowState
) -> None:
    answer = current([_event(EventKind.OPENED, 0), *events])
    assert answer is not None
    assert answer.state is state


def test_a_draft_reviewed_before_it_was_ready_waits_on_a_reviewer() -> None:
    events = [
        _event(EventKind.OPENED, 0),
        _event(EventKind.REVIEW_REQUESTED, 1, ADA),
        _review(2, "ada", APPROVED),
        _event(EventKind.CONVERT_TO_DRAFT, 3),
        _event(EventKind.READY_FOR_REVIEW, 4),
    ]
    answer = current(events)
    assert answer is not None
    assert answer.state is WorkflowState.REVIEW_WAIT


def test_merging_beats_closing_on_a_tied_timestamp() -> None:
    # Merging also closes, and both events can share a timestamp.
    merged = _event(EventKind.MERGED, 5)
    closed = _event(EventKind.CLOSED, 5)
    for order in ([merged, closed], [closed, merged]):
        answer = current([_event(EventKind.OPENED, 0), *order])
        assert answer is not None
        assert answer.state is WorkflowState.MERGED


def test_a_reopened_pull_request_goes_back_to_where_it_stood() -> None:
    events = [
        _event(EventKind.OPENED, 0),
        _event(EventKind.REVIEW_REQUESTED, 1, ActorRef("ada", ActorType.USER)),
        _event(EventKind.CLOSED, 2),
        _event(EventKind.REOPENED, 3),
    ]
    assert [i.state for i in fold(events)] == [
        WorkflowState.UNTRIAGED,
        WorkflowState.REVIEW_WAIT,
        WorkflowState.CLOSED,
        WorkflowState.REVIEW_WAIT,
    ]


def test_a_review_while_closed_shows_only_after_reopening() -> None:
    changes = ReviewPayload(PullRequestReviewState.CHANGES_REQUESTED)
    closed = [
        _event(EventKind.OPENED, 0),
        _event(EventKind.CLOSED, 1),
        _event(EventKind.REVIEW, 2, changes),
    ]
    answer = current(closed)
    assert answer is not None
    assert answer.state is WorkflowState.CLOSED
    # Closed since minute 1: the review did not start a new interval.
    assert answer.start.minute == 1

    answer = current([*closed, _event(EventKind.REOPENED, 3)])
    assert answer is not None
    assert answer.state is WorkflowState.CHANGES_REQUESTED


def test_a_push_after_approval_returns_it_to_a_reviewer() -> None:
    events = [
        _event(EventKind.OPENED, 0),
        _event(EventKind.REVIEW, 1, ReviewPayload(PullRequestReviewState.APPROVED)),
        _event(EventKind.COMMIT, 2),
    ]
    answer = current(events)
    assert answer is not None
    assert answer.state is WorkflowState.RE_REVIEW_WAIT
    assert answer.blocked_on is BlockedOn.REVIEWER


def test_a_draft_interval_is_recovered_from_events(
    by_number: dict[int, list[Event]],
) -> None:
    intervals = fold(by_number[322])
    drafts = [i for i in intervals if i.state is WorkflowState.DRAFT]
    assert len(drafts) == 1
    assert drafts[0].start.date() == datetime(2026, 8, 15, tzinfo=UTC).date()
    assert drafts[0].end is not None
    assert drafts[0].end.date() == datetime(2026, 8, 29, tzinfo=UTC).date()
    assert drafts[0].blocked_on is BlockedOn.AUTHOR


def test_a_draft_never_marked_ready_waits_on_its_author(
    by_number: dict[int, list[Event]],
) -> None:
    # #556 opened as a draft and was never marked ready before it closed, so its
    # timeline has no draft event at all.
    assert not any(
        e.kind in (EventKind.READY_FOR_REVIEW, EventKind.CONVERT_TO_DRAFT)
        for e in by_number[556]
    )
    first = fold(by_number[556])[0]
    assert first.state is WorkflowState.DRAFT
    assert first.blocked_on is BlockedOn.AUTHOR
    assert first.derivation is Derivation.EVENT


def test_an_untriaged_pull_request_says_unknown_rather_than_guessing(
    by_number: dict[int, list[Event]],
) -> None:
    # Without a policy rule there is no answer, and the engine says so rather
    # than naming an author or a reviewer.
    untriaged = [
        interval
        for events in by_number.values()
        for interval in fold(events)
        if interval.state is WorkflowState.UNTRIAGED
    ]
    assert untriaged, "the recording has no untriaged interval to check"
    assert all(i.blocked_on is BlockedOn.UNKNOWN for i in untriaged)
    assert all(i.derivation is Derivation.UNKNOWN for i in untriaged)


RULES = Policy(
    unrequested_open=Holds.REVIEWER,
    bots_unrequested_open=Holds.NOBODY,
    bot_logins=frozenset({"k8s-triage-robot"}),
)


@pytest.mark.parametrize(
    ("login", "kind", "blocked_on"),
    [
        ("ada", ActorType.USER, BlockedOn.REVIEWER),
        ("dependabot[bot]", ActorType.BOT, BlockedOn.NOBODY),
        ("k8s-triage-robot", ActorType.USER, BlockedOn.NOBODY),
    ],
)
def test_a_rule_says_who_holds_an_untriaged_pull_request(
    login: str, kind: ActorType, blocked_on: BlockedOn
) -> None:
    opened = replace(_event(EventKind.OPENED, 0), actor=login, actor_type=kind)
    answer = current([opened], RULES)
    assert answer is not None
    assert answer.state is WorkflowState.UNTRIAGED
    assert answer.blocked_on is blocked_on
    assert answer.derivation is Derivation.POLICY


def test_a_rule_changes_only_untriaged_intervals(
    by_number: dict[int, list[Event]],
) -> None:
    for events in by_number.values():
        for bare, ruled in zip(fold(events), fold(events, RULES), strict=True):
            if bare.state is WorkflowState.UNTRIAGED:
                assert ruled.derivation is Derivation.POLICY
            else:
                assert ruled == bare


def test_every_interval_carries_its_derivation(
    by_number: dict[int, list[Event]],
) -> None:
    # A state with no derivation class is a claim with no provenance.
    for events in by_number.values():
        for interval in fold(events):
            assert isinstance(interval, Interval)
            assert interval.derivation in set(Derivation)


def _by(login: str, kind: EventKind, minute: int) -> Event:
    payload = (
        ReviewPayload(PullRequestReviewState.COMMENTED)
        if kind is EventKind.REVIEW
        else None
    )
    return replace(_event(kind, minute, payload), actor=login)


OPENED_BY_ADA = _by("ada", EventKind.OPENED, 0)


@pytest.mark.parametrize(
    "event",
    [
        _by("grace", EventKind.LABELED, 1),
        _by("grace", EventKind.ASSIGNED, 1),
        _by("grace", EventKind.FORCE_PUSHED, 1),
        _by("passerby", EventKind.COMMENT, 1),
        _by("ada", EventKind.COMMENT, 1),
    ],
)
def test_only_a_maintainers_comment_or_review_is_a_reply(event: Event) -> None:
    # ada is a maintainer too. The case where she comments checks that a
    # maintainer's comment on their own pull request is not a reply.
    assert last_reply([OPENED_BY_ADA, event], {"ada", "grace"}) is None


@pytest.mark.parametrize("kind", [EventKind.COMMENT, EventKind.REVIEW])
def test_the_latest_reply_is_the_one_kept(kind: EventKind) -> None:
    second = _by("linus", kind, 3)
    events = [OPENED_BY_ADA, _by("grace", EventKind.COMMENT, 1), second]
    assert last_reply(events, {"grace", "linus"}) == Reply("linus", second.occurred_at)


@pytest.mark.parametrize(
    ("event", "counts"),
    [
        (_by("ada", EventKind.COMMENT, 2), True),
        (_by("ada", EventKind.FORCE_PUSHED, 2), True),
        (replace(_event(EventKind.COMMIT, 2), actor=None, actor_type=None), True),
        (_by("grace", EventKind.FORCE_PUSHED, 2), False),
        (_by("passerby", EventKind.COMMENT, 2), False),
        (_by("ada", EventKind.LABELED, 2), False),
    ],
)
def test_the_authors_activity_after_a_reply_is_dated(
    event: Event, counts: bool
) -> None:
    later = _by("ada", EventKind.COMMENT, 5)
    events = [OPENED_BY_ADA, _by("grace", EventKind.COMMENT, 1), event, later]
    reply = last_reply(events, {"grace"})
    assert reply is not None
    first = event if counts else later
    assert reply.author_active_at == first.occurred_at


@pytest.mark.parametrize(
    ("reviewer", "asked", "maintainers", "state"),
    [
        ("grace", False, {"grace"}, WorkflowState.APPROVED),
        ("passerby", False, {"grace"}, WorkflowState.UNTRIAGED),
        ("passerby", True, {"grace"}, WorkflowState.APPROVED),
        ("passerby", False, None, WorkflowState.APPROVED),
    ],
)
def test_an_approval_counts_from_a_maintainer_or_a_requested_reviewer(
    reviewer: str,
    asked: bool,
    maintainers: set[str] | None,
    state: WorkflowState,
) -> None:
    request = _event(EventKind.REVIEW_REQUESTED, 1, ActorRef(reviewer, ActorType.USER))
    approval = _review(2, reviewer, ReviewPayload(PullRequestReviewState.APPROVED))
    events = [OPENED_BY_ADA, *([request] if asked else []), approval]
    answer = current(events, maintainers=maintainers)
    assert answer is not None
    assert answer.state is state


def test_a_requested_reviewer_can_approve_again_after_new_commits() -> None:
    approved = ReviewPayload(PullRequestReviewState.APPROVED)
    events = [
        OPENED_BY_ADA,
        _event(EventKind.REVIEW_REQUESTED, 1, ActorRef("passerby", ActorType.USER)),
        _review(2, "passerby", approved),
        _event(EventKind.COMMIT, 3),
        _review(4, "passerby", approved),
    ]
    answer = current(events, maintainers={"grace"})
    assert answer is not None
    assert answer.state is WorkflowState.APPROVED


def test_a_new_reply_clears_the_authors_earlier_activity() -> None:
    events = [
        OPENED_BY_ADA,
        _by("grace", EventKind.COMMENT, 1),
        _by("ada", EventKind.COMMENT, 2),
        _by("grace", EventKind.COMMENT, 3),
    ]
    reply = last_reply(events, {"grace"})
    assert reply is not None
    assert reply.author_active_at is None


def test_the_title_folds_from_the_log(by_number: dict[int, list[Event]]) -> None:
    # Not a snapshot: the opening title is on OPENED, every change after is a
    # rename event, and the current title is what the fold arrives at.
    for number, events in by_number.items():
        about = summarise(events)
        assert about.title, f"#{number} has no title"


def test_a_rename_replaces_the_opening_title() -> None:
    events = [
        _event(EventKind.OPENED, 0, OpenedPayload("first", draft=False)),
        _event(EventKind.RENAMED, 1, RenamePayload(before="first", after="second")),
    ]
    assert summarise(events).title == "second"


def test_labels_fold_to_what_is_currently_on_it() -> None:
    events = [
        _event(EventKind.OPENED, 0, OpenedPayload("a pull request", draft=False)),
        _event(EventKind.LABELED, 1, LabelPayload("bug")),
        _event(EventKind.LABELED, 2, LabelPayload("urgent")),
        _event(EventKind.UNLABELED, 3, LabelPayload("bug")),
    ]
    assert summarise(events).labels == ("urgent",)


def test_the_recording_carries_a_rename(by_number: dict[int, list[Event]]) -> None:
    renames = [
        event
        for events in by_number.values()
        for event in events
        if event.kind is EventKind.RENAMED
    ]
    assert renames, "the recording no longer exercises the rename path"
    assert all(isinstance(event.payload, RenamePayload) for event in renames)
