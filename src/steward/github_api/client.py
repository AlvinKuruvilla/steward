from typing import Any, Optional, Union

from .base_model import UNSET, UnsetType
from .githubkit_client import GitHubKitClient
from .reactions import Reactions
from .tags import Tags


def gql(q: str) -> str:
    return q


class Client(GitHubKitClient):
    async def reactions(
        self, owner: str, repo: str, number: int, **kwargs: Any
    ) -> Reactions:
        query = gql("""
            query Reactions($owner: String!, $repo: String!, $number: Int!) {
              repository(owner: $owner, name: $repo) {
                pullRequest(number: $number) {
                  reactions(last: 20) {
                    ...Reacted
                  }
                  comments(last: 100) {
                    nodes {
                      reactions(last: 20) {
                        ...Reacted
                      }
                    }
                  }
                  reviews(last: 50) {
                    nodes {
                      reactions(last: 20) {
                        ...Reacted
                      }
                      comments(last: 20) {
                        nodes {
                          reactions(last: 20) {
                            ...Reacted
                          }
                        }
                      }
                    }
                  }
                }
              }
            }

            fragment Reacted on ReactionConnection {
              nodes {
                id
                content
                createdAt
                user {
                  login
                }
              }
            }
            """)
        variables: dict[str, object] = {"owner": owner, "repo": repo, "number": number}
        response = await self.execute(
            query=query, operation_name="Reactions", variables=variables, **kwargs
        )
        data = self.get_data(response)
        return Reactions.model_validate(data)

    async def tags(
        self,
        owner: str,
        repo: str,
        page: int,
        cursor: Union[Optional[str], UnsetType] = UNSET,
        **kwargs: Any,
    ) -> Tags:
        query = gql("""
            query Tags($owner: String!, $repo: String!, $page: Int!, $cursor: String) {
              repository(owner: $owner, name: $repo) {
                refs(refPrefix: "refs/tags/", first: $page, after: $cursor) {
                  pageInfo {
                    hasNextPage
                    endCursor
                  }
                  nodes {
                    name
                    target {
                      __typename
                      ... on Commit {
                        committedDate
                      }
                      ... on Tag {
                        tagger {
                          date
                        }
                      }
                    }
                  }
                }
              }
            }
            """)
        variables: dict[str, object] = {
            "owner": owner,
            "repo": repo,
            "page": page,
            "cursor": cursor,
        }
        response = await self.execute(
            query=query, operation_name="Tags", variables=variables, **kwargs
        )
        data = self.get_data(response)
        return Tags.model_validate(data)
