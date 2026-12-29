from datetime import datetime
from typing import Annotated, Literal, Optional, Union

from pydantic import Field

from .base_model import BaseModel


class Tags(BaseModel):
    repository: Optional["TagsRepository"]


class TagsRepository(BaseModel):
    refs: Optional["TagsRepositoryRefs"]


class TagsRepositoryRefs(BaseModel):
    page_info: "TagsRepositoryRefsPageInfo" = Field(alias="pageInfo")
    nodes: Optional[list[Optional["TagsRepositoryRefsNodes"]]]


class TagsRepositoryRefsPageInfo(BaseModel):
    has_next_page: bool = Field(alias="hasNextPage")
    end_cursor: Optional[str] = Field(alias="endCursor")


class TagsRepositoryRefsNodes(BaseModel):
    name: str
    target: Optional[
        Annotated[
            Union[
                "TagsRepositoryRefsNodesTargetGitObject",
                "TagsRepositoryRefsNodesTargetCommit",
                "TagsRepositoryRefsNodesTargetTag",
            ],
            Field(discriminator="typename__"),
        ]
    ]


class TagsRepositoryRefsNodesTargetGitObject(BaseModel):
    typename__: Literal["Blob", "GitObject", "Tree"] = Field(alias="__typename")


class TagsRepositoryRefsNodesTargetCommit(BaseModel):
    typename__: Literal["Commit"] = Field(alias="__typename")
    committed_date: datetime = Field(alias="committedDate")


class TagsRepositoryRefsNodesTargetTag(BaseModel):
    typename__: Literal["Tag"] = Field(alias="__typename")
    tagger: Optional["TagsRepositoryRefsNodesTargetTagTagger"]


class TagsRepositoryRefsNodesTargetTagTagger(BaseModel):
    date: Optional[datetime]


Tags.model_rebuild()
TagsRepository.model_rebuild()
TagsRepositoryRefs.model_rebuild()
TagsRepositoryRefsNodes.model_rebuild()
TagsRepositoryRefsNodesTargetTag.model_rebuild()
