"""Prepare, validate, aggregate, and render reviewer-learning run artifacts."""

from __future__ import annotations

import argparse
import hashlib
import json
import re
from collections import Counter
from datetime import datetime, timezone
from pathlib import Path
from typing import Any

from pydantic import TypeAdapter, ValidationError

from strandly_harness.learning.models import Episode, Learning

_EPISODES = TypeAdapter(list[Episode])
_LEARNINGS = TypeAdapter(list[Learning])
_ARTIFACT_MANIFEST = "artifact-manifest.json"
_CURATION_ENTRY = re.compile(
    r"^- `(?P<id>[^`]+)`: "
    r"(?P<action>kept|filtered|merged into `(?P<target>[^`]+)`) "
    r"- (?P<reason>\S.*)$"
)


class ArtifactValidationError(RuntimeError):
    """A learning artifact is missing, malformed, or internally inconsistent."""


def _read_json(path: Path) -> Any:
    try:
        return json.loads(path.read_text())
    except FileNotFoundError as exc:
        raise ArtifactValidationError(f"required artifact is missing: {path}") from exc
    except json.JSONDecodeError as exc:
        raise ArtifactValidationError(f"artifact is not valid JSON: {path}: {exc}") from exc


def _write_json(path: Path, value: Any) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(value, indent=2, sort_keys=True) + "\n")


def _load_episodes(path: Path) -> list[Episode]:
    try:
        return _EPISODES.validate_python(_read_json(path))
    except ValidationError as exc:
        raise ArtifactValidationError(f"invalid Episode[] in {path}: {exc}") from exc


def _load_learnings(path: Path) -> list[Learning]:
    try:
        return _LEARNINGS.validate_python(_read_json(path))
    except ValidationError as exc:
        raise ArtifactValidationError(f"invalid Learning[] in {path}: {exc}") from exc


def _load_timeline(run_dir: Path) -> list[dict[str, Any]]:
    path = run_dir / "timeline.jsonl"
    try:
        lines = path.read_text().splitlines()
    except FileNotFoundError as exc:
        raise ArtifactValidationError(f"required artifact is missing: {path}") from exc
    records: list[dict[str, Any]] = []
    for line_number, line in enumerate(lines, 1):
        if not line.strip():
            continue
        try:
            record = json.loads(line)
        except json.JSONDecodeError as exc:
            raise ArtifactValidationError(
                f"{path}:{line_number} is not valid JSON: {exc}"
            ) from exc
        if not isinstance(record, dict) or not record.get("evidence_id"):
            raise ArtifactValidationError(
                f"{path}:{line_number} must be an object with evidence_id"
            )
        records.append(record)
    ids = [str(record["evidence_id"]) for record in records]
    duplicates = sorted(value for value, count in Counter(ids).items() if count > 1)
    if duplicates:
        raise ArtifactValidationError(f"duplicate timeline evidence ids: {duplicates}")
    return records


def _parse_time(value: Any) -> datetime | None:
    if not isinstance(value, str) or not value:
        return None
    try:
        return datetime.fromisoformat(value.replace("Z", "+00:00")).astimezone(timezone.utc)
    except ValueError:
        return None


def validate_evidence(run_dir: str | Path) -> dict[str, Any]:
    """Validate the frozen manifest, inventory, timeline, and cutoff."""
    root = Path(run_dir).resolve()
    manifest = _read_json(root / "manifest.json")
    if not isinstance(manifest, dict):
        raise ArtifactValidationError("manifest.json must contain an object")
    if manifest.get("schema_version") != 1 or manifest.get("collector_version") != 1:
        raise ArtifactValidationError("manifest schema_version or collector_version is unsupported")
    if not (manifest.get("collection") or {}).get("primary_complete"):
        raise ArtifactValidationError("manifest does not mark primary PR evidence complete")
    if str(manifest.get("authenticated_as") or "").lower() != "strandly-the-agent":
        raise ArtifactValidationError(
            "manifest does not record strandly-the-agent as the authenticated collector"
        )
    if not str(manifest.get("requested_by") or "").strip():
        raise ArtifactValidationError("manifest requested_by is missing")
    cutoff = _parse_time(manifest.get("cutoff"))
    if cutoff is None:
        raise ArtifactValidationError("manifest cutoff is missing or invalid")
    entries = manifest.get("files")
    if not isinstance(entries, list) or any(not isinstance(entry, dict) for entry in entries):
        raise ArtifactValidationError("manifest files must be an array of objects")
    inventory_paths = [str(entry.get("path") or "") for entry in entries]
    if not inventory_paths or len(inventory_paths) != len(set(inventory_paths)):
        raise ArtifactValidationError("manifest file inventory is empty or contains duplicate paths")
    frozen_paths = {
        str(path.relative_to(root))
        for path in root.rglob("*")
        if path.is_file()
        and (
            path.is_relative_to(root / "raw")
            or path in {root / "timeline.jsonl", root / "prior-learning-proposals.json"}
        )
    }
    if set(inventory_paths) != frozen_paths:
        raise ArtifactValidationError(
            "manifest does not exactly cover the frozen evidence "
            f"(missing={sorted(set(inventory_paths) - frozen_paths)}, "
            f"untracked={sorted(frozen_paths - set(inventory_paths))})"
        )
    for entry in entries:
        path = (root / str(entry.get("path") or "")).resolve()
        try:
            path.relative_to(root)
        except ValueError as exc:
            raise ArtifactValidationError(
                f"manifest path escapes the run directory: {entry.get('path')}"
            ) from exc
        if not path.is_file():
            raise ArtifactValidationError(f"manifest file is missing: {path}")
        content = path.read_bytes()
        expected_size = entry.get("bytes")
        expected_hash = entry.get("sha256")
        if expected_size != len(content):
            raise ArtifactValidationError(f"manifest size mismatch for {path}")
        if expected_hash != hashlib.sha256(content).hexdigest():
            raise ArtifactValidationError(f"manifest hash mismatch for {path}")
    timeline = _load_timeline(root)
    post_cutoff: list[str] = []
    for record in timeline:
        occurred_at = _parse_time(record.get("occurred_at"))
        if occurred_at is not None and occurred_at > cutoff:
            post_cutoff.append(str(record["evidence_id"]))
    if post_cutoff:
        raise ArtifactValidationError(
            f"timeline contains evidence after the cutoff: {post_cutoff[:10]}"
        )
    return {
        "run_id": manifest.get("run_id"),
        "evidence_count": len(timeline),
        "cutoff": manifest.get("cutoff"),
    }


def validate_episodes(run_dir: str | Path) -> list[Episode]:
    """Validate Episode schema, IDs, and evidence references."""
    root = Path(run_dir).resolve()
    episodes = _load_episodes(root / "episodes.json")
    ids = [episode.id for episode in episodes]
    duplicates = sorted(value for value, count in Counter(ids).items() if count > 1)
    if duplicates:
        raise ArtifactValidationError(f"duplicate Episode ids: {duplicates}")
    evidence_ids = {
        str(record["evidence_id"]) for record in _load_timeline(root)
    }
    missing = sorted(
        evidence_id
        for episode in episodes
        for evidence_id in episode.evidence_ids
        if evidence_id not in evidence_ids
    )
    if missing:
        raise ArtifactValidationError(
            f"Episode evidence_ids do not resolve in timeline.jsonl: {missing}"
        )
    return episodes


def _safe_id(value: str) -> str:
    slug = re.sub(r"[^a-z0-9-]+", "-", value.lower()).strip("-")
    return slug or hashlib.sha256(value.encode()).hexdigest()[:12]


def prepare_learning_jobs(run_dir: str | Path) -> Path:
    """Build one deterministic evidence bundle and output path per Episode."""
    root = Path(run_dir).resolve()
    episodes = validate_episodes(root)
    timeline = _load_timeline(root)
    by_id = {str(record["evidence_id"]): record for record in timeline}
    jobs: list[dict[str, Any]] = []
    for episode in episodes:
        selected = {
            evidence_id: by_id[evidence_id] for evidence_id in episode.evidence_ids
        }
        thread_ids = {
            str(record.get("thread_id"))
            for record in selected.values()
            if record.get("thread_id")
        }
        thread_ids.update(
            evidence_id
            for evidence_id, record in selected.items()
            if record.get("kind") == "review_thread"
        )
        commit_shas = {
            str(record.get("commit_sha"))
            for record in selected.values()
            if record.get("commit_sha")
        }
        parent_ids = set(episode.evidence_ids)
        for record in timeline:
            evidence_id = str(record["evidence_id"])
            if (
                record.get("thread_id") in thread_ids
                or record.get("parent_id") in parent_ids
                or record.get("commit_sha") in commit_shas
            ):
                selected[evidence_id] = record
        job_dir = root / "learning-jobs" / _safe_id(episode.id)
        input_path = job_dir / "input.json"
        output_path = job_dir / "learnings.json"
        _write_json(
            input_path,
            {
                "episode": episode.model_dump(mode="json"),
                "evidence": sorted(
                    selected.values(),
                    key=lambda item: (
                        str(item.get("occurred_at") or ""),
                        str(item.get("evidence_id")),
                    ),
                ),
                "artifact_root": str(root),
            },
        )
        jobs.append(
            {
                "episode_id": episode.id,
                "input_path": str(input_path),
                "output_path": str(output_path),
            }
        )
    index = root / "learning-jobs" / "index.json"
    _write_json(index, jobs)
    return index


def _load_learning_job_index(
    root: Path, episode_ids: set[str]
) -> list[dict[str, Any]]:
    path = root / "learning-jobs" / "index.json"
    index = _read_json(path)
    if not isinstance(index, list) or any(not isinstance(job, dict) for job in index):
        raise ArtifactValidationError("learning-jobs/index.json must be an array of objects")
    counts = Counter(str(job.get("episode_id") or "") for job in index)
    if set(counts) != episode_ids or any(count != 1 for count in counts.values()):
        raise ArtifactValidationError(
            "learning-jobs/index.json must cover every Episode exactly once"
        )
    input_paths = [str(job.get("input_path") or "") for job in index]
    output_paths = [str(job.get("output_path") or "") for job in index]
    if len(input_paths) != len(set(input_paths)) or len(output_paths) != len(set(output_paths)):
        raise ArtifactValidationError("learning jobs must have distinct input and output paths")
    jobs_root = (root / "learning-jobs").resolve()
    for job, input_path, output_path in zip(index, input_paths, output_paths, strict=True):
        for label, raw_path in (("input", input_path), ("output", output_path)):
            candidate = Path(raw_path).resolve()
            try:
                candidate.relative_to(jobs_root)
            except ValueError as exc:
                raise ArtifactValidationError(
                    f"learning job {label} path escapes the run directory: {raw_path}"
                ) from exc
        if not Path(input_path).is_file():
            raise ArtifactValidationError(f"learning job input is missing: {input_path}")
        if Path(output_path).name != "learnings.json":
            raise ArtifactValidationError(
                f"learning job output must be named learnings.json: {output_path}"
            )
        if not Path(output_path).is_file():
            raise ArtifactValidationError(f"learning job output is missing: {output_path}")
        if not job.get("episode_id"):
            raise ArtifactValidationError("learning job is missing episode_id")
    return index


def combine_learning_jobs(run_dir: str | Path) -> list[Learning]:
    """Validate every worker output and mechanically combine it."""
    root = Path(run_dir).resolve()
    episodes = {episode.id for episode in validate_episodes(root)}
    index = _load_learning_job_index(root, episodes)
    combined: list[Learning] = []
    for job in index:
        episode_id = str(job.get("episode_id"))
        output_path = Path(str(job.get("output_path")))
        learnings = _load_learnings(output_path)
        for ordinal, learning in enumerate(learnings, 1):
            if set(learning.episode_ids) != {episode_id}:
                raise ArtifactValidationError(
                    f"{output_path}: worker Learning must reference only {episode_id!r}"
                )
            combined.append(
                learning.model_copy(
                    update={
                        "id": f"learning-{_safe_id(episode_id)}-{ordinal:02d}",
                        "episode_ids": [episode_id],
                    }
                )
            )
    ids = [learning.id for learning in combined]
    if len(ids) != len(set(ids)):
        raise ArtifactValidationError("combined Learning ids are not unique")
    _write_json(
        root / "learnings.combined.json",
        [learning.model_dump(mode="json") for learning in combined],
    )
    return combined


def validate_final_learnings(run_dir: str | Path) -> list[Learning]:
    """Validate final Learning schema, references, IDs, and exact duplicates."""
    root = Path(run_dir).resolve()
    episode_ids = {episode.id for episode in validate_episodes(root)}
    combined = _load_learnings(root / "learnings.combined.json")
    combined_ids = [learning.id for learning in combined]
    if len(combined_ids) != len(set(combined_ids)):
        raise ArtifactValidationError("combined Learning ids are not unique")
    combined_id_set = set(combined_ids)
    learnings = _load_learnings(root / "learnings.final.json")
    ids = [learning.id for learning in learnings]
    if len(ids) != len(set(ids)):
        raise ArtifactValidationError("final Learning ids are not unique")
    invented = sorted(set(ids) - combined_id_set)
    if invented:
        raise ArtifactValidationError(
            f"final Learnings must retain an existing combined Learning id: {invented}"
        )
    missing = sorted(
        episode_id
        for learning in learnings
        for episode_id in learning.episode_ids
        if episode_id not in episode_ids
    )
    if missing:
        raise ArtifactValidationError(
            f"final Learning episode_ids do not resolve: {missing}"
        )
    normalized = [
        " ".join(learning.instruction.lower().split()) for learning in learnings
    ]
    duplicates = sorted(
        value for value, count in Counter(normalized).items() if count > 1
    )
    if duplicates:
        raise ArtifactValidationError(
            f"final Learnings contain exact duplicate instructions: {duplicates}"
        )
    curation = root / "curation.md"
    if not curation.is_file() or not curation.read_text().strip():
        raise ArtifactValidationError("curation.md is missing or empty")
    entries: dict[str, tuple[str, str | None]] = {}
    duplicate_entries: list[str] = []
    for line in curation.read_text().splitlines():
        match = _CURATION_ENTRY.fullmatch(line.strip())
        if not match:
            continue
        candidate_id = match.group("id")
        if candidate_id in entries:
            duplicate_entries.append(candidate_id)
        entries[candidate_id] = (match.group("action"), match.group("target"))
    if duplicate_entries:
        raise ArtifactValidationError(
            f"curation.md accounts for candidates more than once: {sorted(duplicate_entries)}"
        )
    missing_entries = sorted(combined_id_set - set(entries))
    unknown_entries = sorted(set(entries) - combined_id_set)
    if missing_entries or unknown_entries:
        raise ArtifactValidationError(
            "curation.md must account for every combined Learning exactly once "
            f"(missing={missing_entries}, unknown={unknown_entries})"
        )
    final_id_set = set(ids)
    kept_ids = {
        candidate_id
        for candidate_id, (action, _) in entries.items()
        if action == "kept"
    }
    if kept_ids != final_id_set:
        raise ArtifactValidationError(
            "curation.md kept entries must exactly match learnings.final.json "
            f"(ledger_only={sorted(kept_ids - final_id_set)}, "
            f"final_only={sorted(final_id_set - kept_ids)})"
        )
    invalid_targets = sorted(
        target
        for action, target in entries.values()
        if action.startswith("merged into") and target not in final_id_set
    )
    if invalid_targets:
        raise ArtifactValidationError(
            f"curation.md merge targets must be retained final Learnings: {invalid_targets}"
        )
    return learnings


def _evidence_link(record: dict[str, Any]) -> str:
    evidence_id = str(record.get("evidence_id"))
    url = record.get("url") or record.get("details_url")
    return f"[`{evidence_id}`]({url})" if url else f"`{evidence_id}`"


def render_report(run_dir: str | Path) -> Path:
    """Render a stable human-readable report from validated domain artifacts."""
    root = Path(run_dir).resolve()
    manifest = _read_json(root / "manifest.json")
    episodes = validate_episodes(root)
    learnings = validate_final_learnings(root)
    by_evidence = {
        str(record["evidence_id"]): record for record in _load_timeline(root)
    }
    source = manifest.get("source_pr") or {}
    lines = [
        "# Strandly Reviewer Learning Run",
        "",
        f"- **Run:** `{manifest.get('run_id')}`",
        f"- **Source:** [{source.get('owner')}/{source.get('repo')}#{source.get('number')}]"
        f"({source.get('url')})",
        f"- **Requested by:** `{manifest.get('requested_by')}`",
        f"- **Authenticated as:** `{manifest.get('authenticated_as')}`",
        f"- **Evidence cutoff:** `{manifest.get('cutoff')}`",
        f"- **Episodes:** {len(episodes)}",
        f"- **Final learnings:** {len(learnings)}",
        "",
        "## Episodes",
        "",
    ]
    if not episodes:
        lines.extend(["No reviewer-learning Episodes were supported by the evidence.", ""])
    for episode in episodes:
        lines.extend(
            [
                f"### {episode.id}: {episode.summary}",
                "",
                f"- **Outcome:** `{episode.outcome}`",
                f"- **Rationale:** {episode.rationale}",
                "- **Evidence:** "
                + ", ".join(
                    _evidence_link(by_evidence[evidence_id])
                    for evidence_id in episode.evidence_ids
                ),
                "",
            ]
        )
    lines.extend(["## Learnings", ""])
    if not learnings:
        lines.extend(["No novel reviewer Learnings survived curation.", ""])
    for learning in learnings:
        lines.extend(
            [
                f"### {learning.id}",
                "",
                learning.instruction,
                "",
                f"**Why:** {learning.rationale}",
                "",
                "**Episodes:** "
                + ", ".join(f"`{episode_id}`" for episode_id in learning.episode_ids),
                "",
            ]
        )
    lines.extend(
        [
            "## Curation",
            "",
            (root / "curation.md").read_text().strip(),
            "",
        ]
    )
    report = root / "report.md"
    report.write_text("\n".join(lines))
    return report


def _artifact_inventory(root: Path) -> list[dict[str, Any]]:
    entries: list[dict[str, Any]] = []
    for path in sorted(root.rglob("*")):
        if not path.is_file() or path.name == _ARTIFACT_MANIFEST:
            continue
        content = path.read_bytes()
        entries.append(
            {
                "path": str(path.relative_to(root)),
                "bytes": len(content),
                "sha256": hashlib.sha256(content).hexdigest(),
            }
        )
    return entries


def write_artifact_manifest(run_dir: str | Path) -> Path:
    """Inventory the completed run without mutating the frozen evidence manifest."""
    root = Path(run_dir).resolve()
    evidence_manifest = _read_json(root / "manifest.json")
    path = root / _ARTIFACT_MANIFEST
    manifest = {
        "schema_version": 1,
        "run_id": evidence_manifest.get("run_id"),
        "generated_at": datetime.now(timezone.utc).isoformat().replace("+00:00", "Z"),
        "files": _artifact_inventory(root),
    }
    _write_json(path, manifest)
    return path


def validate_artifact_manifest(run_dir: str | Path) -> dict[str, Any]:
    """Verify the final artifact inventory and reject missing, extra, or changed files."""
    root = Path(run_dir).resolve()
    manifest = _read_json(root / _ARTIFACT_MANIFEST)
    if not isinstance(manifest, dict) or not isinstance(manifest.get("files"), list):
        raise ArtifactValidationError(f"{_ARTIFACT_MANIFEST} must contain a files array")
    entries = manifest["files"]
    paths = [str(entry.get("path") or "") for entry in entries if isinstance(entry, dict)]
    if len(paths) != len(entries) or len(paths) != len(set(paths)):
        raise ArtifactValidationError(
            f"{_ARTIFACT_MANIFEST} contains malformed or duplicate file entries"
        )
    actual_paths = {
        str(path.relative_to(root))
        for path in root.rglob("*")
        if path.is_file() and path.name != _ARTIFACT_MANIFEST
    }
    if set(paths) != actual_paths:
        raise ArtifactValidationError(
            f"{_ARTIFACT_MANIFEST} inventory mismatch "
            f"(missing={sorted(set(paths) - actual_paths)}, "
            f"untracked={sorted(actual_paths - set(paths))})"
        )
    for entry in entries:
        path = (root / str(entry["path"])).resolve()
        try:
            path.relative_to(root)
        except ValueError as exc:
            raise ArtifactValidationError(
                f"{_ARTIFACT_MANIFEST} path escapes the run directory: {entry['path']}"
            ) from exc
        content = path.read_bytes()
        if entry.get("bytes") != len(content):
            raise ArtifactValidationError(f"artifact size mismatch for {path}")
        if entry.get("sha256") != hashlib.sha256(content).hexdigest():
            raise ArtifactValidationError(f"artifact hash mismatch for {path}")
    return {"artifact_count": len(entries)}


def _validate_run_contents(run_dir: str | Path) -> dict[str, Any]:
    root = Path(run_dir).resolve()
    evidence = validate_evidence(root)
    episodes = validate_episodes(root)
    combined = _load_learnings(root / "learnings.combined.json")
    final = validate_final_learnings(root)
    if not (root / "report.md").is_file():
        raise ArtifactValidationError("report.md is missing")
    _load_learning_job_index(root, {episode.id for episode in episodes})
    return {
        **evidence,
        "episode_count": len(episodes),
        "candidate_learning_count": len(combined),
        "final_learning_count": len(final),
        "valid": True,
    }


def validate_run(run_dir: str | Path) -> dict[str, Any]:
    """Validate the completed pipeline and return a concise run summary."""
    result = _validate_run_contents(run_dir)
    result.update(validate_artifact_manifest(run_dir))
    return result


def finalize_run(run_dir: str | Path) -> dict[str, Any]:
    root = Path(run_dir).resolve()
    render_report(root)
    result = _validate_run_contents(root)
    _write_json(root / "run-validation.json", result)
    write_artifact_manifest(root)
    result.update(validate_artifact_manifest(root))
    return result


def _build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="command", required=True)
    for command in (
        "validate-evidence",
        "validate-episodes",
        "prepare-learning-jobs",
        "combine-learning-jobs",
        "validate-final",
        "finalize",
        "validate-run",
    ):
        child = sub.add_parser(command)
        child.add_argument("--run-dir", required=True)
    return parser


def main(argv: list[str] | None = None) -> int:
    args = _build_parser().parse_args(argv)
    actions = {
        "validate-evidence": validate_evidence,
        "validate-episodes": validate_episodes,
        "prepare-learning-jobs": prepare_learning_jobs,
        "combine-learning-jobs": combine_learning_jobs,
        "validate-final": validate_final_learnings,
        "finalize": finalize_run,
        "validate-run": validate_run,
    }
    try:
        result = actions[args.command](args.run_dir)
    except ArtifactValidationError as exc:
        print(f"INVALID: {exc}")
        return 1
    if isinstance(result, Path):
        rendered: Any = str(result)
    elif isinstance(result, list):
        rendered = {"count": len(result)}
    else:
        rendered = result
    print(json.dumps(rendered, indent=2, sort_keys=True))
    return 0


if __name__ == "__main__":  # pragma: no cover
    raise SystemExit(main())
