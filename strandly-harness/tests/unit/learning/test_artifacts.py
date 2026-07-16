from __future__ import annotations

import hashlib
import json
from pathlib import Path

import pytest

from strandly_harness.learning.artifacts import (
    ArtifactValidationError,
    combine_learning_jobs,
    finalize_run,
    prepare_learning_jobs,
    validate_episodes,
    validate_evidence,
    validate_final_learnings,
    validate_run,
)


def _json(path, value):
    path = Path(path)
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(value, indent=2) + "\n")


def _run(tmp_path):
    root = tmp_path / "run"
    root.mkdir()
    records = [
        {
            "evidence_id": "github:review-comment:1",
            "kind": "review_comment",
            "occurred_at": "2026-01-01T01:00:00Z",
            "actor": "reviewer",
            "source_path": "raw/review-comments.json",
            "thread_id": "github:review-thread:1",
            "body": "Cancellation is swallowed.",
        },
        {
            "evidence_id": "github:review-comment:2",
            "kind": "review_comment",
            "occurred_at": "2026-01-01T02:00:00Z",
            "actor": "author",
            "source_path": "raw/review-comments.json",
            "thread_id": "github:review-thread:1",
            "body": "Fixed.",
        },
    ]
    timeline = root / "timeline.jsonl"
    timeline.write_text("".join(json.dumps(record) + "\n" for record in records))
    raw = root / "raw/review-comments.json"
    _json(raw, [])
    proposals = root / "prior-learning-proposals.json"
    _json(proposals, [])
    files = []
    for path in (timeline, raw, proposals):
        content = path.read_bytes()
        files.append(
            {
                "path": str(path.relative_to(root)),
                "bytes": len(content),
                "sha256": hashlib.sha256(content).hexdigest(),
            }
        )
    _json(
        root / "manifest.json",
        {
            "schema_version": 1,
            "collector_version": 1,
            "run_id": "learning-run-test",
            "source_pr": {
                "owner": "acme",
                "repo": "widgets",
                "number": 1,
                "url": "https://github.com/acme/widgets/pull/1",
            },
            "requested_by": "maintainer",
            "authenticated_as": "strandly-the-agent",
            "cutoff": "2026-01-02T00:00:00Z",
            "collection": {"primary_complete": True},
            "files": files,
        },
    )
    _json(
        root / "episodes.json",
        [
            {
                "id": "episode-1",
                "summary": "Cancellation was swallowed.",
                "evidence_ids": ["github:review-comment:1"],
                "outcome": "accepted",
                "rationale": "The author fixed the accepted review concern.",
            }
        ],
    )
    return root


def test_validate_evidence_rejects_post_cutoff_record(tmp_path):
    root = _run(tmp_path)
    records = [
        {
            "evidence_id": "late",
            "kind": "comment",
            "occurred_at": "2026-02-01T00:00:00Z",
        }
    ]
    (root / "timeline.jsonl").write_text(json.dumps(records[0]) + "\n")
    content = (root / "timeline.jsonl").read_bytes()
    manifest = json.loads((root / "manifest.json").read_text())
    manifest["files"][0] = {
        "path": "timeline.jsonl",
        "bytes": len(content),
        "sha256": hashlib.sha256(content).hexdigest(),
    }
    _json(root / "manifest.json", manifest)
    with pytest.raises(ArtifactValidationError, match="after the cutoff"):
        validate_evidence(root)


def test_episode_jobs_expand_thread_context_and_combine(tmp_path):
    root = _run(tmp_path)
    assert len(validate_episodes(root)) == 1
    index_path = prepare_learning_jobs(root)
    index = json.loads(index_path.read_text())
    bundle = json.loads(Path(index[0]["input_path"]).read_text())
    assert {item["evidence_id"] for item in bundle["evidence"]} == {
        "github:review-comment:1",
        "github:review-comment:2",
    }
    _json(
        index[0]["output_path"],
        [
            {
                "id": "temporary",
                "instruction": "Trace cancellation through broad retry handlers.",
                "rationale": "The accepted fix preserved cancellation.",
                "episode_ids": ["episode-1"],
            }
        ],
    )
    combined = combine_learning_jobs(root)
    assert combined[0].id == "learning-episode-1-01"


def test_finalize_valid_run(tmp_path):
    root = _run(tmp_path)
    frozen_manifest = (root / "manifest.json").read_bytes()
    index = json.loads(prepare_learning_jobs(root).read_text())
    _json(index[0]["output_path"], [])
    combine_learning_jobs(root)
    _json(root / "learnings.final.json", [])
    (root / "curation.md").write_text("No candidates were produced.\n")
    result = finalize_run(root)
    assert result["valid"] is True
    assert result["episode_count"] == 1
    assert result["final_learning_count"] == 0
    assert (root / "report.md").is_file()
    assert (root / "artifact-manifest.json").is_file()
    assert (root / "manifest.json").read_bytes() == frozen_manifest
    assert validate_run(root)["artifact_count"] > 0


def test_curation_ledger_must_account_for_each_combined_learning(tmp_path):
    root = _run(tmp_path)
    index = json.loads(prepare_learning_jobs(root).read_text())
    _json(
        index[0]["output_path"],
        [
            {
                "id": "temporary",
                "instruction": "Trace cancellation through broad retry handlers.",
                "rationale": "The accepted fix preserved cancellation.",
                "episode_ids": ["episode-1"],
            }
        ],
    )
    combined = combine_learning_jobs(root)
    _json(
        root / "learnings.final.json",
        [learning.model_dump(mode="json") for learning in combined],
    )
    (root / "curation.md").write_text("Kept the useful instruction.\n")
    with pytest.raises(ArtifactValidationError, match="account for every combined Learning"):
        validate_final_learnings(root)
    (root / "curation.md").write_text(
        "- `learning-episode-1-01`: kept - Novel reviewer behavior for retry loops.\n"
    )
    assert len(validate_final_learnings(root)) == 1


def test_learning_job_index_rejects_duplicate_episode_jobs(tmp_path):
    root = _run(tmp_path)
    index_path = prepare_learning_jobs(root)
    index = json.loads(index_path.read_text())
    _json(index_path, [*index, index[0]])
    with pytest.raises(ArtifactValidationError, match="every Episode exactly once"):
        combine_learning_jobs(root)


def test_final_artifact_manifest_detects_tampering(tmp_path):
    root = _run(tmp_path)
    index = json.loads(prepare_learning_jobs(root).read_text())
    _json(index[0]["output_path"], [])
    combine_learning_jobs(root)
    _json(root / "learnings.final.json", [])
    (root / "curation.md").write_text("No combined Learnings were produced.\n")
    finalize_run(root)
    (root / "report.md").write_text("tampered\n")
    with pytest.raises(ArtifactValidationError, match="artifact (size|hash) mismatch"):
        validate_run(root)
