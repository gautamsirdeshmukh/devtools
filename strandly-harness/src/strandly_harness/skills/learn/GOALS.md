# Goals: learn

VERIFICATION_REQUIRED: this is an artifact-producing task. The critic MUST NOT return BYPASS merely
because Learnings are proposals; it must inspect the run directory with tools.

- `manifest.json` reports complete primary evidence and every listed hash validates.
- `timeline.jsonl` contains no evidence later than the immutable cutoff.
- `episodes.json` is valid `Episode[]`; every evidence ID resolves and zero Episodes is allowed.
- Exactly one Learning Analyst job exists for every Episode, every job completed successfully, and
  `learnings.combined.json` is valid `Learning[]`.
- `learnings.final.json` is valid, deduplicated `Learning[]`; every Episode reference resolves and
  zero final Learnings is allowed.
- `curation.md` accounts for every candidate Learning and explains merges, filtering, conflicts,
  current-guidance coverage, and unchanged prior proposals using the required machine-checkable
  ledger lines.
- `report.md`, `run-validation.json`, and `artifact-manifest.json` exist; final artifact hashes
  validate, `run-validation.json` says `valid: true`, and the frozen `manifest.json` was not changed.
- The run did not mutate frozen evidence, GitHub, long-term memory, or the live `code-review` skill.
