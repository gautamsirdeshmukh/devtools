# Reviewer-learning examples

These examples show the abstraction level and outcome semantics. They are illustrative, not facts
to copy into a real run.

## Accepted human finding Strandly missed

Trajectory: a human notes that a broad retry handler swallows cancellation; the author agrees,
changes the handler, adds a regression test, and CI passes.

Episode:

```json
{
  "id": "episode-1",
  "summary": "A human reviewer caught cancellation being swallowed by retry handling.",
  "evidence_ids": [
    "github:review-comment:101",
    "github:commit:acme/widgets:abc",
    "github:check-run:303"
  ],
  "outcome": "accepted",
  "rationale": "The author acknowledged the concern, changed the handler, and added a passing test."
}
```

Learning:

```json
{
  "id": "candidate-episode-1-1",
  "instruction": "When reviewing retry loops, verify that cancellation and terminal exceptions escape broad retry handlers.",
  "rationale": "The accepted fix shows that tracing exceptional control flow would have caught the defect.",
  "episode_ids": ["episode-1"]
}
```

## Strandly false positive

Trajectory: Strandly requests a lock around shared state. The maintainer shows every call path
already holds the lock; the code correctly remains unchanged.

Episode outcome: `not_applicable`.

Learning:

```json
{
  "id": "candidate-episode-2-1",
  "instruction": "Before reporting unsynchronized shared-state access, trace callers for enclosing synchronization.",
  "rationale": "The reported race did not exist because all callers held the required lock.",
  "episode_ids": ["episode-2"]
}
```

## Partially accepted suggestion

Trajectory: a reviewer proposes replacing an entire API. The author keeps the API but adopts the
specific validation concern that motivated the proposal.

The Episode is `partially_accepted`. The Learning must address validation at the boundary, not
claim that the rejected replacement architecture is required.

## Rejected preference with no durable lesson

Trajectory: a reviewer prefers one equivalent naming style; the maintainer retains the existing
repo convention. No correctness, API, or comprehension issue is established.

The Episode may record the rejection when it is relevant to Strandly's behavior. The Learning
Analyst should return `[]`; "use the maintainer's preferred name" is not durable reviewer guidance.

## Deferred but valid concern

Trajectory: a resource-lifetime defect is accepted as real, but the team explicitly moves the fix
to a follow-up issue because the current PR cannot safely expand scope.

The Episode is `deferred`, not `rejected`. A Learning may still teach the reviewer to trace resource
ownership, provided it does not instruct future authors to expand every PR's scope.

## No Episode

A version bump receives bot updates and approval with no substantive discussion, failed checks, or
review-driven code changes. Correct output: `[]`.
