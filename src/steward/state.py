"""Events and rules in, `(state, blocked_on)` out.

A pure function: the same events and rules give the same answer, with no network
call and no model in the path.

CHECKS_FAILED and CONFLICTED are in ROADMAP's diagram and not here. Both need
check runs and mergeability, and ingestion pulls neither.
"""

from __future__ import annotations

from collections.abc import Collection, Iterable, Sequence
from dataclasses import dataclass, replace
from datetime import datetime
from enum import StrEnum

from steward.model import (
    ActorRef,
    Event,
    EventKind,
    LabelPayload,
    OpenedPayload,
    PullRequestReviewState,
    RenamePayload,
    ReviewPayload,
)
from steward.policy import Holds, Policy


class WorkflowState(StrEnum):
    DRAFT = "DRAFT"
    # Open, and nothing has said who should look at it.
    UNTRIAGED = "UNTRIAGED"
    REVIEW_WAIT = "REVIEW_WAIT"
    CHANGES_REQUESTED = "CHANGES_REQUESTED"
    RE_REVIEW_WAIT = "RE_REVIEW_WAIT"
    APPROVED = "APPROVED"
    MERGED = "MERGED"
    CLOSED = "CLOSED"


# The states of a pull request that needs nothing more from anyone.
FINISHED = frozenset({WorkflowState.MERGED, WorkflowState.CLOSED})


class BlockedOn(StrEnum):
    AUTHOR = "AUTHOR"
    REVIEWER = "REVIEWER"
    # Approved and not merged: whoever holds the merge button.
    MERGER = "MERGER"
    NOBODY = "NOBODY"
    UNKNOWN = "UNKNOWN"


class Derivation(StrEnum):
    """Where an answer came from."""

    EVENT = "EVENT"
    POLICY = "POLICY"
    UNKNOWN = "UNKNOWN"


@dataclass(frozen=True, slots=True)
class Interval:
    start: datetime
    end: datetime | None
    state: WorkflowState
    blocked_on: BlockedOn
    derivation: Derivation


@dataclass(frozen=True, slots=True)
class _Standing:
    """A workflow state, who it is blocked on, and how that answer was derived."""

    state: WorkflowState
    blocked_on: BlockedOn
    derivation: Derivation = Derivation.EVENT


_DRAFT = _Standing(WorkflowState.DRAFT, BlockedOn.AUTHOR)
_REVIEW_WAIT = _Standing(WorkflowState.REVIEW_WAIT, BlockedOn.REVIEWER)
_CHANGES_REQUESTED = _Standing(WorkflowState.CHANGES_REQUESTED, BlockedOn.AUTHOR)
_RE_REVIEW_WAIT = _Standing(WorkflowState.RE_REVIEW_WAIT, BlockedOn.REVIEWER)
_APPROVED = _Standing(WorkflowState.APPROVED, BlockedOn.MERGER)
_MERGED = _Standing(WorkflowState.MERGED, BlockedOn.NOBODY)
_CLOSED = _Standing(WorkflowState.CLOSED, BlockedOn.NOBODY)


# Events do not say who holds an untriaged pull request. A rule can.
_UNTRIAGED = {
    Holds.REVIEWER: _Standing(
        WorkflowState.UNTRIAGED, BlockedOn.REVIEWER, Derivation.POLICY
    ),
    Holds.NOBODY: _Standing(
        WorkflowState.UNTRIAGED, BlockedOn.NOBODY, Derivation.POLICY
    ),
    Holds.UNKNOWN: _Standing(
        WorkflowState.UNTRIAGED, BlockedOn.UNKNOWN, Derivation.UNKNOWN
    ),
}

_NO_RULES = Policy()


def fold(
    events: Iterable[Event],
    policy: Policy = _NO_RULES,
    maintainers: Collection[str] | None = None,
) -> list[Interval]:
    """Every interval a pull request has been through, oldest first.

    The last interval has no end, whether it is still running or terminal.

    An approval or a request for changes counts only from a maintainer or from
    an account asked to review. With `maintainers` as `None` it counts from any
    account.
    """
    ordered = sorted(
        events,
        key=lambda event: (event.occurred_at, event.kind is not EventKind.OPENED),
    )
    if not ordered:
        return []

    _, author_is_bot = _author(ordered, policy)
    untriaged = _UNTRIAGED[
        policy.bots_unrequested_open if author_is_bot else policy.unrequested_open
    ]

    # `closed` is kept apart from `standing` so that reviews and pushes arriving
    # while the pull request is closed still update `standing`, which reopening
    # then shows.
    standing = _DRAFT if _opened_as_draft(ordered) else untriaged
    closed = False
    requested = False
    # Requests still open, by login or team slug. A person's approval or request
    # for changes answers the review request made of them. A team's review
    # request stays open until it is withdrawn, because a review names the person
    # and not the team. `unasked` is the standing to go back to if every request
    # is withdrawn while the pull request is still in REVIEW_WAIT.
    asked: set[str] = set()
    # Everyone asked, less those whose request was withdrawn. Unlike `asked`,
    # answering a request does not remove a login, so a second review after new
    # commits still counts.
    invited: set[str] = set()
    unasked = untriaged

    intervals: list[Interval] = []
    shown = standing
    start = ordered[0].occurred_at

    for event in ordered:
        if event.kind is EventKind.CONVERT_TO_DRAFT:
            standing = _DRAFT

        elif event.kind is EventKind.READY_FOR_REVIEW:
            unasked = untriaged
            standing = _REVIEW_WAIT if requested else untriaged

        elif event.kind is EventKind.REVIEW_REQUESTED:
            # A request to a bot asks no person. Counting it would leave the
            # pull request waiting on a reviewer after the bot had commented,
            # because a COMMENTED review ends no wait.
            reviewer = event.payload
            if not isinstance(reviewer, ActorRef) or policy.is_bot(
                reviewer.name, reviewer.type
            ):
                continue
            requested = True
            asked.add(reviewer.name)
            invited.add(reviewer.name)
            if standing not in (_DRAFT, _REVIEW_WAIT):
                unasked, standing = standing, _REVIEW_WAIT

        elif event.kind is EventKind.REVIEW_REQUEST_REMOVED:
            reviewer = event.payload
            if not isinstance(reviewer, ActorRef) or reviewer.name not in asked:
                continue
            asked.remove(reviewer.name)
            invited.discard(reviewer.name)
            if not asked:
                requested = False
                if standing is _REVIEW_WAIT:
                    standing = unasked

        elif event.kind is EventKind.REVIEW:
            # A COMMENTED review creates no obligation: GitHub recorded neither
            # a request nor an approval, so neither does this.
            payload = event.payload
            if not isinstance(payload, ReviewPayload):
                continue
            # GitHub lets any account approve a public pull request. Counting
            # an outsider's approval would drop the pull request from the
            # maintainers' review queue unreviewed.
            if (
                maintainers is not None
                and event.actor not in maintainers
                and event.actor not in invited
            ):
                continue
            if payload.state is PullRequestReviewState.CHANGES_REQUESTED:
                standing = _CHANGES_REQUESTED
            elif payload.state is PullRequestReviewState.APPROVED:
                standing = _APPROVED
            else:
                continue
            if event.actor is not None:
                asked.discard(event.actor)

        elif event.kind in (EventKind.COMMIT, EventKind.FORCE_PUSHED):
            # New work answers a review, approving or otherwise.
            if standing in (_CHANGES_REQUESTED, _APPROVED):
                standing = _RE_REVIEW_WAIT

        elif event.kind is EventKind.CLOSED:
            closed = True

        elif event.kind is EventKind.REOPENED:
            closed = False

        merged = event.kind is EventKind.MERGED
        now = _MERGED if merged else _CLOSED if closed else standing
        if now != shown:
            # Events can share a second, so a state can be replaced the moment
            # it starts. No interval is recorded for it.
            if event.occurred_at > start:
                intervals.append(_interval(start, event.occurred_at, shown))
            shown, start = now, event.occurred_at
        # Merging also closes, sometimes in the same second. Stopping here keeps
        # a CLOSED that sorts after its MERGED from replacing it.
        if merged:
            break

    intervals.append(_interval(start, None, shown))
    return intervals


def _interval(start: datetime, end: datetime | None, during: _Standing) -> Interval:
    return Interval(start, end, during.state, during.blocked_on, during.derivation)


def current(
    events: Iterable[Event],
    policy: Policy = _NO_RULES,
    maintainers: Collection[str] | None = None,
) -> Interval | None:
    """Where a pull request stands now."""
    intervals = fold(events, policy, maintainers)
    return intervals[-1] if intervals else None


def _author(events: Iterable[Event], policy: Policy) -> tuple[str | None, bool]:
    """The login that opened the pull request, and whether it is a bot."""
    for event in events:
        if event.kind is EventKind.OPENED:
            return event.actor, policy.is_bot(event.actor, event.actor_type)
    return None, False


def _opened_as_draft(ordered: Sequence[Event]) -> bool:
    """Whether the pull request was opened as a draft, from its OPENED event."""
    return any(
        isinstance(event.payload, OpenedPayload) and event.payload.draft
        for event in ordered
    )


@dataclass(frozen=True, slots=True)
class Reply:
    """A maintainer's latest comment or review on a pull request they did not open."""

    by: str
    at: datetime
    # The author's first activity after the reply. `None` if there is none.
    author_active_at: datetime | None = None


# What an author does that a maintainer may need to look at.
_AUTHOR_ACTIVITY = frozenset(
    {
        EventKind.COMMENT,
        EventKind.REVIEW,
        EventKind.REVIEW_REQUESTED,
        EventKind.READY_FOR_REVIEW,
        EventKind.REOPENED,
        EventKind.FORCE_PUSHED,
    }
)


def last_reply(events: Iterable[Event], maintainers: Collection[str]) -> Reply | None:
    """The latest maintainer reply, or `None` if no maintainer has replied.

    Labels, assignments and pushes are not replies, because none of them tells
    the author anything in words. A maintainer's comments on their own pull
    request are not replies either.
    """
    ordered = sorted(events, key=lambda event: event.occurred_at)
    author, _ = _author(ordered, _NO_RULES)

    reply: Reply | None = None
    for event in ordered:
        if (
            event.kind in (EventKind.COMMENT, EventKind.REVIEW)
            and event.actor is not None
            and event.actor != author
            and event.actor in maintainers
        ):
            reply = Reply(event.actor, event.occurred_at)
        elif reply is None or reply.author_active_at is not None:
            continue
        # GitHub's timeline gives a commit no actor, so every commit counts as
        # the author's, including a maintainer's merge of the base branch.
        elif event.kind is EventKind.COMMIT or (
            event.kind in _AUTHOR_ACTIVITY
            and author is not None
            and event.actor == author
        ):
            reply = replace(reply, author_active_at=event.occurred_at)
    return reply


@dataclass(frozen=True, slots=True)
class Summary:
    """What a queue row needs, all of it folded from the log."""

    title: str | None
    labels: tuple[str, ...]
    comments: int
    author: str | None
    author_is_bot: bool
    # The last thing that happened, which answers "why has this not moved" far
    # better than a timestamp does.
    last_kind: EventKind | None
    last_actor: str | None
    last_at: datetime | None


def summarise(events: Iterable[Event], policy: Policy = _NO_RULES) -> Summary:
    """Everything about a subject that is not its state.

    Title and labels are current values folded from the events that changed
    them, not a snapshot: a snapshot could not be replayed from the log, and
    anything that cannot be replayed has to be re-fetched to be trusted.
    """
    ordered = sorted(events, key=lambda event: event.occurred_at)

    title: str | None = None
    labels: list[str] = []
    comments = 0
    author, author_is_bot = _author(ordered, policy)

    for event in ordered:
        payload = event.payload
        if event.kind is EventKind.OPENED:
            if isinstance(payload, OpenedPayload):
                title = payload.title
        elif event.kind is EventKind.RENAMED and isinstance(payload, RenamePayload):
            title = payload.after
        elif event.kind is EventKind.LABELED and isinstance(payload, LabelPayload):
            if payload.name not in labels:
                labels.append(payload.name)
        elif event.kind is EventKind.UNLABELED and isinstance(payload, LabelPayload):
            if payload.name in labels:
                labels.remove(payload.name)
        elif event.kind is EventKind.COMMENT:
            comments += 1

    last = ordered[-1] if ordered else None
    return Summary(
        title=title,
        labels=tuple(labels),
        comments=comments,
        author=author,
        author_is_bot=author_is_bot,
        last_kind=last.kind if last else None,
        last_actor=last.actor if last else None,
        last_at=last.occurred_at if last else None,
    )
