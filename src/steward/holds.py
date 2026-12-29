"""What a held pull request waits for, and whether that has happened.

A hold sets a pull request aside until a version is tagged, another pull request
is merged or closed, or a named person replies.
"""

from __future__ import annotations

import re
from collections.abc import Iterable, Mapping
from dataclasses import dataclass
from datetime import datetime

from steward.model import Event, EventKind
from steward.state import FINISHED, WorkflowState, current


@dataclass(frozen=True, slots=True, order=True)
class Version:
    """A stable version. Prereleases have no `Version`."""

    major: int
    minor: int
    patch: int


@dataclass(frozen=True, slots=True)
class Tagged:
    """A package at a version."""

    # The tag's prefix, for a repository that versions several packages:
    # `tokio-util` in `tokio-util-0.7.20`. `None` for a tag without one.
    package: str | None
    version: Version

    def __str__(self) -> str:
        """The tag name without a `v`, which `parse_tag` reads back."""
        prefix = f"{self.package}-" if self.package else ""
        version = self.version
        return f"{prefix}{version.major}.{version.minor}.{version.patch}"


@dataclass(frozen=True, slots=True)
class PullClosed:
    """Another pull request in the same repository, merged or closed."""

    number: int


@dataclass(frozen=True, slots=True)
class Replied:
    """A comment, review or reaction from one person on the held pull request."""

    login: str


type Condition = Tagged | PullClosed | Replied


@dataclass(frozen=True, slots=True)
class Hold:
    """A pull request set aside until `until` happens."""

    until: Condition
    placed_at: datetime


@dataclass(frozen=True, slots=True)
class Tag:
    """A git tag, named as GitHub sends it."""

    name: str
    # The tagger's date for an annotated tag, the commit's for a lightweight one.
    dated_at: datetime


@dataclass(frozen=True, slots=True)
class Reaction:
    """An emoji left on a pull request's description, comments or reviews."""

    node_id: str
    login: str
    # GitHub's name for it, such as `THUMBS_UP`.
    content: str
    at: datetime


@dataclass(frozen=True, slots=True)
class Lifted:
    """When a condition was met, and the evidence."""

    at: datetime
    # The tag, whether the other pull request was merged or closed, or the reply.
    by: Tag | WorkflowState | Event | Reaction


# `[0-9]` and not `\d`, which also matches digits from other scripts.
_TAG = re.compile(r"(?:(?P<package>.+)-)?v?([0-9]+)\.([0-9]+)\.([0-9]+)")


def parse_tag(name: str) -> Tagged | None:
    """The package and version a tag names, or `None` if it names no stable version.

    `v0.6.0` and `0.6.0` are the same version.
    """
    # The whole name has to match. A prefix match would read `v0.6.0-rc.1` as
    # 0.6.0 and lift a hold while only the release candidate is out.
    match = _TAG.fullmatch(name)
    if match is None:
        return None
    package, major, minor, patch = match.groups()
    return Tagged(package, Version(int(major), int(minor), int(patch)))


def lifted(
    number: int,
    hold: Hold,
    pulls: Mapping[int, list[Event]],
    tags: Iterable[Tag],
    reactions: Iterable[Reaction],
) -> Lifted | None:
    """How the hold on pull request `number` lifted, or `None` while it stands.

    `pulls` is the event log by pull request number, and `reactions` are the ones
    on `number`. A pull request missing from `pulls` counts as still open.
    """
    match hold.until:
        case PullClosed(other):
            return _closed(pulls.get(other, []))
        case Replied(login):
            return _replied(login, hold.placed_at, pulls.get(number, []), reactions)
        case Tagged() as until:
            return _tagged(until, tags)


def _closed(events: list[Event]) -> Lifted | None:
    now = current(events)
    # Read from the pull request's current state, so reopening it puts the hold
    # back.
    if now is None or now.state not in FINISHED:
        return None
    return Lifted(now.start, now.state)


def _tagged(until: Tagged, tags: Iterable[Tag]) -> Lifted | None:
    # At or above, so that a version the project skips does not hold forever:
    # 0.6.1 lifts a hold on 0.6.0.
    met = [
        tag
        for tag in tags
        if (named := parse_tag(tag.name)) is not None
        and named.package == until.package
        and named.version >= until.version
    ]
    if not met:
        return None
    first = min(met, key=lambda tag: tag.dated_at)
    return Lifted(first.dated_at, first)


def _replied(
    login: str,
    since: datetime,
    events: Iterable[Event],
    reactions: Iterable[Reaction],
) -> Lifted | None:
    # GitHub ignores case in a login.
    who = login.lower()
    replies = [
        Lifted(event.occurred_at, event)
        for event in events
        if event.kind in (EventKind.COMMENT, EventKind.REVIEW)
        and event.actor is not None
        and event.actor.lower() == who
    ]
    replies += [
        Lifted(reaction.at, reaction)
        for reaction in reactions
        if reaction.login.lower() == who
    ]
    # `>=`, because times are whole seconds: a reply in the same second as the
    # hold may have come after it.
    return min(
        (reply for reply in replies if reply.at >= since),
        key=lambda reply: reply.at,
        default=None,
    )
