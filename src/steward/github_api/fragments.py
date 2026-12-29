from datetime import datetime
from typing import Optional

from pydantic import Field

from .base_model import BaseModel
from .enums import ReactionContent


class Reacted(BaseModel):
    nodes: Optional[list[Optional["ReactedNodes"]]]


class ReactedNodes(BaseModel):
    id: str
    content: ReactionContent
    created_at: datetime = Field(alias="createdAt")
    user: Optional["ReactedNodesUser"]


class ReactedNodesUser(BaseModel):
    login: str


Reacted.model_rebuild()
