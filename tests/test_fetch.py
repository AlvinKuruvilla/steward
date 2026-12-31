"""Paging, against a recorded response served across two pages.

The items are real; only the split is synthetic. A test whose fixture fits in
one page cannot tell a paged reader from an unpaged one, which is the bug being
guarded against.
"""

from __future__ import annotations

import json
from datetime import UTC, datetime
from pathlib import Path
from typing import Any

import httpx
import pytest
from githubkit import GitHub

from steward.fetch import pull_requests, tags, timeline
from steward.holds import Tag

FIXTURE = Path(__file__).parent / "data" / "precogly_rest_timeline.json"
NEXT = '<https://api.github.com{path}?page=2>; rel="next"'


@pytest.fixture(scope="module")
def recorded() -> dict[str, Any]:
    loaded: dict[str, Any] = json.loads(FIXTURE.read_text())
    return loaded


def _split_serving(items: list[Any], path: str) -> httpx.MockTransport:
    """Serve `items` as two pages, the first announcing the second."""
    half = len(items) // 2

    def replay(request: httpx.Request) -> httpx.Response:
        assert request.url.path == path, f"no recording for {request.url.path}"
        if request.url.params.get("page") == "2":
            return httpx.Response(200, json=items[half:])
        return httpx.Response(
            200, json=items[:half], headers={"Link": NEXT.format(path=path)}
        )

    return httpx.MockTransport(replay)


async def test_timeline_reads_past_the_first_page(recorded: dict[str, Any]) -> None:
    number, items = max(recorded["timelines"].items(), key=lambda kv: len(kv[1]))
    path = f"/repos/precogly/precogly/issues/{number}/timeline"
    gh: GitHub[Any] = GitHub("recorded", async_transport=_split_serving(items, path))

    read = await timeline(gh, "precogly", "precogly", int(number))

    assert len(read) == len(items)
    assert [item.node_id for item in read if hasattr(item, "node_id")] == [
        item["node_id"] for item in items if "node_id" in item
    ]


async def test_pull_requests_read_past_the_first_page(recorded: dict[str, Any]) -> None:
    path = "/repos/precogly/precogly/pulls"
    gh: GitHub[Any] = GitHub(
        "recorded",
        async_transport=_split_serving(recorded["pulls"], path),
    )

    read = [pr async for pr in pull_requests(gh, "precogly", "precogly")]

    assert [pr.number for pr in read] == [pr["number"] for pr in recorded["pulls"]]


async def test_a_single_page_is_not_requested_twice(recorded: dict[str, Any]) -> None:
    # A reader that keeps going without a `Link` header would loop on the last
    # page, which a split fixture cannot catch.
    calls = 0

    def replay(request: httpx.Request) -> httpx.Response:
        nonlocal calls
        calls += 1
        return httpx.Response(200, json=recorded["pulls"])

    gh: GitHub[Any] = GitHub("recorded", async_transport=httpx.MockTransport(replay))
    read = [pr async for pr in pull_requests(gh, "precogly", "precogly")]
    assert len(read) == len(recorded["pulls"])
    assert calls == 1


async def test_a_pull_request_with_an_archived_label_is_read(
    recorded: dict[str, Any],
) -> None:
    pull = dict(recorded["pulls"][0])
    pull["labels"] = [
        {
            "id": 1,
            "node_id": "LA_1",
            "url": "https://api.github.com/repos/precogly/precogly/labels/mypy_primer",
            "name": "mypy_primer",
            "description": None,
            "color": "ededed",
            "default": False,
            "archived_at": "2026-10-06T12:57:49Z",
            "archived_by": pull["user"],
        }
    ]
    gh: GitHub[Any] = GitHub(
        "recorded",
        async_transport=httpx.MockTransport(lambda _: httpx.Response(200, json=[pull])),
    )

    read = [pr async for pr in pull_requests(gh, "precogly", "precogly")]

    assert [pr.number for pr in read] == [pull["number"]]


def _refs(nodes: list[Any], after: str | None = None) -> httpx.Response:
    """One GraphQL page of tags. `after` is the cursor of the page that follows."""
    page_info = {"hasNextPage": after is not None, "endCursor": after}
    refs = {"pageInfo": page_info, "nodes": nodes}
    return httpx.Response(200, json={"data": {"repository": {"refs": refs}}})


async def test_tags_are_dated_and_read_past_the_first_page() -> None:
    annotated = {
        "name": "v0.1.0",
        "target": {
            "__typename": "Tag",
            "tagger": {"date": "2026-04-28T16:42:29+05:30"},
        },
    }
    lightweight = {
        "name": "v0.5.0",
        "target": {"__typename": "Commit", "committedDate": "2026-12-05T05:08:16Z"},
    }
    on_a_tree = {"name": "a-tree", "target": {"__typename": "Tree"}}

    def replay(request: httpx.Request) -> httpx.Response:
        assert request.url.path == "/graphql"
        if json.loads(request.content)["variables"].get("cursor") == "second":
            return _refs([lightweight, on_a_tree])
        return _refs([annotated], after="second")

    gh: GitHub[Any] = GitHub("recorded", async_transport=httpx.MockTransport(replay))

    assert await tags(gh, "precogly", "precogly") == [
        Tag("v0.1.0", datetime(2026, 4, 28, 11, 12, 29, tzinfo=UTC)),
        Tag("v0.5.0", datetime(2026, 12, 5, 5, 8, 16, tzinfo=UTC)),
    ]


async def test_a_repository_without_tags_has_none() -> None:
    gh: GitHub[Any] = GitHub(
        "recorded", async_transport=httpx.MockTransport(lambda _: _refs([]))
    )
    assert await tags(gh, "octocat", "Hello-World") == []


@pytest.mark.parametrize(
    "repository",
    [
        None,
        {"refs": None},
        {
            "refs": {
                "pageInfo": {"hasNextPage": False, "endCursor": None},
                "nodes": None,
            }
        },
    ],
)
async def test_a_missing_tag_list_is_an_error(repository: Any) -> None:
    def replay(_: httpx.Request) -> httpx.Response:
        return httpx.Response(200, json={"data": {"repository": repository}})

    gh: GitHub[Any] = GitHub("recorded", async_transport=httpx.MockTransport(replay))
    with pytest.raises(ValueError, match="no tag list for precogly/precogly"):
        await tags(gh, "precogly", "precogly")
