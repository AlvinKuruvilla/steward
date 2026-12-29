"""Sends the generated queries through githubkit.

ariadne-codegen copies this file into `steward.github_api`, where the generated
`Client` inherits from it. The HTTP client ariadne-codegen ships would bypass
githubkit's authentication, throttling and rate-limit retries.
"""

from __future__ import annotations

from typing import Any

from githubkit import GitHub


class GitHubKitClient:
    def __init__(self, gh: GitHub[Any]) -> None:
        self._gh = gh

    async def execute(
        self, query: str, operation_name: str, variables: dict[str, object]
    ) -> dict[str, Any]:
        return await self._gh.graphql.arequest(query, variables)

    def get_data(self, response: dict[str, Any]) -> dict[str, Any]:
        # githubkit has already raised on any errors and unwrapped `data`.
        return response
