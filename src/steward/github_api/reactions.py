from typing import Optional

from pydantic import Field

from .base_model import BaseModel
from .fragments import Reacted


class Reactions(BaseModel):
    repository: Optional["ReactionsRepository"]


class ReactionsRepository(BaseModel):
    pull_request: Optional["ReactionsRepositoryPullRequest"] = Field(
        alias="pullRequest"
    )


class ReactionsRepositoryPullRequest(BaseModel):
    reactions: "ReactionsRepositoryPullRequestReactions"
    comments: "ReactionsRepositoryPullRequestComments"
    reviews: Optional["ReactionsRepositoryPullRequestReviews"]


ReactionsRepositoryPullRequestReactions = Reacted


class ReactionsRepositoryPullRequestComments(BaseModel):
    nodes: Optional[list[Optional["ReactionsRepositoryPullRequestCommentsNodes"]]]


class ReactionsRepositoryPullRequestCommentsNodes(BaseModel):
    reactions: "ReactionsRepositoryPullRequestCommentsNodesReactions"


ReactionsRepositoryPullRequestCommentsNodesReactions = Reacted


class ReactionsRepositoryPullRequestReviews(BaseModel):
    nodes: Optional[list[Optional["ReactionsRepositoryPullRequestReviewsNodes"]]]


class ReactionsRepositoryPullRequestReviewsNodes(BaseModel):
    reactions: "ReactionsRepositoryPullRequestReviewsNodesReactions"
    comments: "ReactionsRepositoryPullRequestReviewsNodesComments"


ReactionsRepositoryPullRequestReviewsNodesReactions = Reacted


class ReactionsRepositoryPullRequestReviewsNodesComments(BaseModel):
    nodes: Optional[
        list[Optional["ReactionsRepositoryPullRequestReviewsNodesCommentsNodes"]]
    ]


class ReactionsRepositoryPullRequestReviewsNodesCommentsNodes(BaseModel):
    reactions: "ReactionsRepositoryPullRequestReviewsNodesCommentsNodesReactions"


ReactionsRepositoryPullRequestReviewsNodesCommentsNodesReactions = Reacted
Reactions.model_rebuild()
ReactionsRepository.model_rebuild()
ReactionsRepositoryPullRequest.model_rebuild()
ReactionsRepositoryPullRequestComments.model_rebuild()
ReactionsRepositoryPullRequestCommentsNodes.model_rebuild()
ReactionsRepositoryPullRequestReviews.model_rebuild()
ReactionsRepositoryPullRequestReviewsNodes.model_rebuild()
ReactionsRepositoryPullRequestReviewsNodesComments.model_rebuild()
ReactionsRepositoryPullRequestReviewsNodesCommentsNodes.model_rebuild()
