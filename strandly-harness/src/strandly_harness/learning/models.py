"""The two domain models produced by the reviewer-learning pipeline."""

from __future__ import annotations

from typing import Literal

from pydantic import BaseModel, ConfigDict, Field, field_validator

EpisodeOutcome = Literal[
    "accepted",
    "partially_accepted",
    "rejected",
    "deferred",
    "not_applicable",
    "unresolved",
]


class Episode(BaseModel):
    """A coherent review interaction traced through its disposition."""

    model_config = ConfigDict(extra="forbid", str_strip_whitespace=True)

    id: str = Field(
        min_length=1,
        pattern=r"^episode-[a-z0-9]+(?:-[a-z0-9]+)*$",
    )
    summary: str = Field(min_length=1)
    evidence_ids: list[str] = Field(min_length=1)
    outcome: EpisodeOutcome
    rationale: str = Field(min_length=1)

    @field_validator("evidence_ids")
    @classmethod
    def evidence_ids_are_unique(cls, value: list[str]) -> list[str]:
        if len(value) != len(set(value)):
            raise ValueError("evidence_ids must be unique")
        return value


class Learning(BaseModel):
    """An actionable instruction for improving the reviewer agent."""

    model_config = ConfigDict(extra="forbid", str_strip_whitespace=True)

    id: str = Field(min_length=1)
    instruction: str = Field(min_length=1)
    rationale: str = Field(min_length=1)
    episode_ids: list[str] = Field(min_length=1)

    @field_validator("episode_ids")
    @classmethod
    def episode_ids_are_unique(cls, value: list[str]) -> list[str]:
        if len(value) != len(set(value)):
            raise ValueError("episode_ids must be unique")
        return value
