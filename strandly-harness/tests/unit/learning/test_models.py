from __future__ import annotations

import pytest
from pydantic import ValidationError

from strandly_harness.learning.models import Episode, Learning


def test_episode_accepts_the_six_outcomes():
    for outcome in (
        "accepted",
        "partially_accepted",
        "rejected",
        "deferred",
        "not_applicable",
        "unresolved",
    ):
        episode = Episode(
            id="episode-1",
            summary="A coherent review interaction",
            evidence_ids=["github:comment:1"],
            outcome=outcome,
            rationale="The evidence establishes the disposition.",
        )
        assert episode.outcome == outcome


def test_episode_rejects_duplicate_evidence_ids():
    with pytest.raises(ValidationError, match="evidence_ids must be unique"):
        Episode(
            id="episode-1",
            summary="Duplicate evidence",
            evidence_ids=["github:comment:1", "github:comment:1"],
            outcome="accepted",
            rationale="Duplicate.",
        )


def test_learning_rejects_duplicate_episode_ids():
    with pytest.raises(ValidationError, match="episode_ids must be unique"):
        Learning(
            id="learning-1",
            instruction="Trace the enclosing synchronization before reporting a race.",
            rationale="The report missed a caller-held lock.",
            episode_ids=["episode-1", "episode-1"],
        )


def test_domain_models_reject_extra_fields_and_blank_text():
    with pytest.raises(ValidationError, match="Extra inputs are not permitted"):
        Episode(
            id="episode-1",
            summary="A coherent review interaction",
            evidence_ids=["github:comment:1"],
            outcome="accepted",
            rationale="Supported.",
            confidence=0.9,
        )
    with pytest.raises(ValidationError):
        Learning(
            id="learning-1",
            instruction=" ",
            rationale="Supported.",
            episode_ids=["episode-1"],
        )


def test_episode_id_is_safe_for_deterministic_job_paths():
    with pytest.raises(ValidationError, match="String should match pattern"):
        Episode(
            id="../episode-1",
            summary="Unsafe id",
            evidence_ids=["github:comment:1"],
            outcome="accepted",
            rationale="Supported.",
        )
