"""Reading a repository from GitHub."""

from __future__ import annotations

import asyncio
from collections.abc import AsyncIterator
from dataclasses import dataclass
from datetime import datetime
from typing import Any

from githubkit import GitHub
from githubkit_schemas.latest.models import Collaborator, PullRequestSimple

from steward.github_api import Client, Reacted
from steward.github_api import TagsRepositoryRefsNodesTargetCommit as OnCommit
from steward.github_api import TagsRepositoryRefsNodesTargetTag as OnAnnotatedTag
from steward.holds import Reaction, Tag
from steward.model import Event, SubjectType
from steward.normalize import cross_reference_id, events_for_pull_request, opened_id

# GitHub's maximum.
PAGE = 100

# GitHub allows 900 points a minute against REST and a GET is one point, so the
# ceiling is 15 requests a second. A backfill measured 0.48s per request, and
# 15 * 0.48 is roughly seven in flight to reach that ceiling. Five leaves
# headroom, and githubkit's auto_retry backs off if the estimate is wrong.
#
# GitHub also advises making requests serially. That advice exists to keep
# clients under these limits, which the arithmetic above already does.
CONCURRENCY = 5


async def pull_requests(
    gh: GitHub[Any], owner: str, repo: str
) -> AsyncIterator[PullRequestSimple]:
    # state="all": a closed pull request's history is as much of the log as an
    # open one's.
    # The paginator's element type does not survive the overload, so the loop
    # variables below are annotated rather than inferred.
    pr: PullRequestSimple
    async for pr in gh.rest.paginate(
        gh.rest.pulls.async_list,
        owner=owner,
        repo=repo,
        state="all",
        per_page=PAGE,
    ):
        yield pr


async def timeline(gh: GitHub[Any], owner: str, repo: str, number: int) -> list[object]:
    items: list[object] = []
    item: object
    async for item in gh.rest.paginate(
        gh.rest.issues.async_list_events_for_timeline,
        owner=owner,
        repo=repo,
        issue_number=number,
        per_page=PAGE,
    ):
        items.append(item)
    return items


async def maintainers(gh: GitHub[Any], owner: str, repo: str) -> list[str]:
    """The logins of everyone who can push to the repository.

    GitHub answers 403 unless the token's own account can push.
    """
    logins: list[str] = []
    person: Collaborator
    async for person in gh.rest.paginate(
        gh.rest.repos.async_list_collaborators,
        owner=owner,
        repo=repo,
        per_page=PAGE,
    ):
        # `permissions` and not `role_name`: an organisation can define roles
        # with names of its own, and `push` is true for any that include it.
        if not person.permissions:
            raise ValueError(f"GitHub sent no permissions for {person.login}")
        if person.permissions.push:
            logins.append(person.login)
    return logins


# GraphQL, where every other read here is REST: REST lists tags without dates,
# so reading each one's date would take another request per tag.
async def tags(gh: GitHub[Any], owner: str, repo: str) -> list[Tag]:
    """Every tag in the repository that has a date.

    The date is the tagger's for an annotated tag and the commit's for a
    lightweight one.
    """
    client = Client(gh)
    found: list[Tag] = []
    cursor: str | None = None
    while True:
        repository = (await client.tags(owner, repo, PAGE, cursor)).repository
        refs = repository.refs if repository else None
        # The schema allows a null at each level. Reading one as no tags would
        # delete the stored ones.
        if refs is None or refs.nodes is None:
            raise ValueError(f"GitHub sent no tag list for {owner}/{repo}")
        for node in refs.nodes:
            if node is None:
                continue
            date: datetime | None = None
            if isinstance(node.target, OnCommit):
                date = node.target.committed_date
            elif isinstance(node.target, OnAnnotatedTag) and node.target.tagger:
                date = node.target.tagger.date
            if date is not None:
                found.append(Tag(node.name, date))
        if not refs.page_info.has_next_page:
            return found
        cursor = refs.page_info.end_cursor


async def reactions(
    gh: GitHub[Any], owner: str, repo: str, number: int
) -> list[Reaction]:
    """The newest reactions on a pull request's description, comments and reviews.

    `queries/reactions.graphql` sets how many of each are read. A reaction whose
    account was deleted is left out.
    """
    repository = (await Client(gh).reactions(owner, repo, number)).repository
    pull = repository.pull_request if repository else None
    if pull is None:
        raise ValueError(f"GitHub sent no pull request {owner}/{repo}#{number}")

    groups: list[Reacted] = [pull.reactions]
    for comment in pull.comments.nodes or []:
        if comment is not None:
            groups.append(comment.reactions)
    for review in (pull.reviews.nodes if pull.reviews else None) or []:
        if review is None:
            continue
        groups.append(review.reactions)
        for note in review.comments.nodes or []:
            if note is not None:
                groups.append(note.reactions)
    return [
        Reaction(node.id, node.user.login, node.content.value, node.created_at)
        for group in groups
        for node in group.nodes or []
        if node is not None and node.user is not None
    ]


@dataclass(frozen=True, slots=True)
class Note:
    """A review comment on one line of the diff."""

    path: str
    # `None` once new commits have changed the line it was written on.
    line: int | None
    html: str
    url: str
    reactions: dict[str, int]


@dataclass(frozen=True, slots=True)
class Text:
    """What a person wrote in a description, a comment or a review."""

    html: str
    url: str
    # How many accounts left each reaction, by GitHub's name for it (`+1`,
    # `heart`). Reactions nobody left are absent. Always empty for a review,
    # because GitHub's timeline sends none for one.
    reactions: dict[str, int]
    notes: list[Note]


@dataclass(frozen=True, slots=True)
class Reference:
    """The issue or pull request a mention was made in, as it is now."""

    # `owner/name`, which can differ from the repository being read.
    repository: str
    number: int
    title: str
    url: str
    is_pull_request: bool
    # `open`, `draft`, `merged` or `closed` for a pull request. `open`,
    # `completed`, `not_planned` or `duplicate` for an issue.
    state: str


@dataclass(frozen=True, slots=True)
class Conversation:
    """A pull request's texts and mentions, each keyed by `Event.source_id`."""

    texts: dict[str, Text]
    references: dict[str, Reference]


# Adds `body_html`: the Markdown as GitHub renders it, with mentions and issue
# numbers linked. Uploaded images get signed URLs that expire within minutes.
_WITH_HTML = {"Accept": "application/vnd.github.full+json"}


def _reactions(item: dict[str, Any]) -> dict[str, int]:
    counts = item.get("reactions") or {}
    # GitHub sends a total and a URL beside the counts.
    return {
        name: count
        for name, count in counts.items()
        if name not in ("total_count", "url") and count
    }


def _reference(source: dict[str, Any]) -> Reference:
    pull_request = source.get("pull_request")
    state = source["state"]
    if pull_request and pull_request.get("merged_at"):
        state = "merged"
    elif pull_request and state == "open" and source.get("draft"):
        state = "draft"
    elif not pull_request and state == "closed":
        # Issues closed before GitHub had reasons carry none. GitHub shows those
        # as completed.
        state = source.get("state_reason") or "completed"
    return Reference(
        repository=source["repository"]["full_name"],
        number=source["number"],
        title=source["title"],
        url=source["html_url"],
        is_pull_request=bool(pull_request),
        state=state,
    )


async def conversation(
    gh: GitHub[Any], owner: str, repo: str, number: int
) -> Conversation:
    """A pull request's text, and the issues and pull requests that mention it.

    Empty descriptions are left out, and so are reviews with neither text nor
    notes.
    """

    async def pages(method: Any, **where: Any) -> list[dict[str, Any]]:
        # `json()` rather than the parsed models, which would reject the whole
        # page over one field this does not read.
        return [
            item
            async for item in gh.rest.paginate(
                method,
                map_func=lambda response: response.json(),
                owner=owner,
                repo=repo,
                per_page=PAGE,
                headers=_WITH_HTML,
                **where,
            )
        ]

    issue, items, diff_comments = await asyncio.gather(
        gh.rest.issues.async_get(owner, repo, number, headers=_WITH_HTML),
        pages(gh.rest.issues.async_list_events_for_timeline, issue_number=number),
        pages(gh.rest.pulls.async_list_review_comments, pull_number=number),
    )

    notes: dict[int, list[Note]] = {}
    for comment in diff_comments:
        notes.setdefault(comment["pull_request_review_id"], []).append(
            Note(
                path=comment["path"],
                line=comment.get("line"),
                html=comment["body_html"],
                url=comment["html_url"],
                reactions=_reactions(comment),
            )
        )

    found: dict[str, Text] = {}
    description = issue.json()
    if description.get("body_html"):
        found[opened_id(number)] = Text(
            description["body_html"],
            description["html_url"],
            _reactions(description),
            [],
        )
    references: dict[str, Reference] = {}
    for item in items:
        if item["event"] == "cross-referenced":
            reference = _reference(item["source"]["issue"])
            key = cross_reference_id(
                number,
                SubjectType.PULL_REQUEST
                if reference.is_pull_request
                else SubjectType.ISSUE,
                reference.number,
                datetime.fromisoformat(item["created_at"]),
            )
            references[key] = reference
        if item["event"] not in ("commented", "reviewed"):
            continue
        html = item.get("body_html") or ""
        attached = notes.get(item["id"], []) if item["event"] == "reviewed" else []
        # A comment is kept even when it renders to nothing, so that one missing
        # from the answer is one GitHub no longer has.
        if html or attached or item["event"] == "commented":
            found[item["node_id"]] = Text(
                html, item["html_url"], _reactions(item), attached
            )
    return Conversation(found, references)


async def events(
    gh: GitHub[Any], owner: str, repo: str, *, concurrency: int = CONCURRENCY
) -> AsyncIterator[list[Event]]:
    """Every event in the repository, a pull request at a time."""

    async def one(pr: PullRequestSimple) -> list[Event]:
        return events_for_pull_request(pr, await timeline(gh, owner, repo, pr.number))

    # A batch at a time, so a repository's history never has to be in memory at
    # once and the caller can write as it goes.
    batch: list[PullRequestSimple] = []
    async for pr in pull_requests(gh, owner, repo):
        batch.append(pr)
        if len(batch) == concurrency:
            for found in await asyncio.gather(*map(one, batch)):
                yield found
            batch = []
    for found in await asyncio.gather(*map(one, batch)):
        yield found
