# Agent definitions

An agent definition says what runs a pipelines role on the desktop worker: which CLI, which models
in which order, which skill, which tools, and how long it may take. The orchestrator sets an outer
bound on every agent job, and the worker holds each job to the shorter of that bound and its
definition's limits. The files here are placeholder examples. A deployment keeps its real
definitions, with real model ids, in its own private directory, and checks them with
`python ../scripts/check_skills.py --agents <dir>`, which also requires a definition for every
role.

## Format

One TOML file per role.

| Key | Type | Meaning |
|---|---|---|
| `role` | string | The role (table below). |
| `harness` | `claude` \| `codex` | The CLI agent the worker runs. |
| `chain` | array of tables | Model hops, tried in order: `model` (the id the harness takes), `account` (`shared` for the harness's default credentials, `byoa` for the owner's own model account through the harness's profile option), `effort` (claude: `low` \| `medium` \| `high` \| `xhigh` \| `max`; codex: `minimal` \| `low` \| `medium` \| `high` \| `xhigh`). |
| `alternate` | table, optional | The other model family: a `harness` other than this one, and its own `chain`. |
| `skill` | string | The directory under `../skills/`, as in the table below. |
| `tools` | array | Capabilities the executor grants (below). |
| `timeout_secs` | integer | The job fails as timed out after this long. |
| `heartbeat_secs` | integer | The job fails as lost after this long without a heartbeat. Must be less than `timeout_secs`. |

**How the chain is used.** A denied or unknown model (401, 403 or 404) moves to the next hop at once. A 429 retries 3 times with
backoff and then moves on, with at most 10 minutes of throttle waiting per job across the whole
chain. The worker reports the hop that ran in `measured.hop`.

**When a role is stuck**, the orchestrator sends it back with an `angle`:

- `other-model-family` runs the job on the definition's `alternate`. A role without one runs on its
  own chain, so give an alternate to every role that can be sent back this way: the planner and the
  fixer.
- `fresh-session` starts the role's next session from nothing instead of resuming it.
- `replan` goes to the planner, with what got stuck.

**The arbiter** has no definition. The role that raised the disputed item rules on it, so the
worker runs the arbiter skill on that role's definition, and resumes that role's session when it
can. The worker refuses an `arbiter.toml`, and so does the check.

**Tools:**

| Tool | Grants |
|---|---|
| `read` | Read the checkout and the input artifacts. |
| `shell` | Run commands: tests, probes, read-only `gh` and `git`. |
| `edit` | Modify the checkout and commit. Only code-writing roles get it. |
| `ask` | `ask(role, message)`, which the orchestrator routes to another role and logs. |
| `search_memory` | The maintainer review memory (see `../../pr-review-extractor`). |
| `web` | Fetch public web pages that the subject links to. |

No role gets push, GitHub writes or subagents. The executor pushes the commit a job ends on, and
only the publish step writes to GitHub, after the owner approves.

## What every skill expects from its executor

The executor's prompt gives the agent:

- the skill's `SKILL.md`;
- the job's `RoleInput` as JSON, with every artifact URI replaced by a local file path;
- the output path, the path of the schema the output must match, and the skills directory;
- a checkout of `workspace.repo` at `workspace.head`, as the working directory.

The executor validates the output file against the schema before it completes the job. The roles
that write code, the test-writer and the implementer, also end on a commit, and their output is the
report of what they decided along the way.

## Roles

| Role | Skill | `RoleInput` | `timeout_secs` | `heartbeat_secs` |
|---|---|---|---|---|
| `planner` | `planner` | `planner` | 5400 | 300 |
| `plan-critic-correctness` | `plan-critic` | `plan-critic`, `focus: correctness` | 3600 | 300 |
| `plan-critic-buildability` | `plan-critic` | `plan-critic`, `focus: buildability` | 3600 | 300 |
| `test-writer` | `test-writer` | `test-writer` | 3600 | 300 |
| `implementer` | `implementer` | `implementer` | 7200 | 300 |
| `fixer` | `fixer` | `fixer` | 5400 | 300 |
| `lens-reviewer` | `lens-reviewer` | `lens`, `lens: reviewer` | 3600 | 300 |
| `lens-api-bar-raiser` | `lens-api-bar-raiser` | `lens`, `lens: api-bar-raiser` | 2700 | 300 |
| `lens-adversarial-tester` | `lens-adversarial-tester` | `lens`, `lens: adversarial-tester` | 5400 | 300 |
| `verifier` | `verifier` | `verifier` | 3600 | 300 |
| `port-validator` | `port-validator` | `port-validator` | 5400 | 300 |
| `review-drafter` | `review-drafter` | `review-drafter` | 1200 | 300 |

The roles are what the orchestrator puts in `Job.role`, the file names here and in a deployment's
directory, and what the worker looks up. The check derives them from the skills: a skill's name, or
`<name>-<focus>` for each focus it declares. The port validator must not share a model with the
implementer, because its independence is the point. The check enforces this too.

**Why these limits.** A timeout bounds a job that is stuck, not one that is slow. Each includes the
10 minutes of throttle waiting the chain allows. Measured runs, at maximum effort on a one-line
bug fix and on a 70-line PR:

- **The planner** took 17 minutes, much of it waiting on throttled requests. A feature, or a port
  across many files, reads and probes several times more, hence 90 minutes.
- **The reviewer lens** took 5–8 minutes, while running the affected package's full suite on five
  Python versions. A PR ten times larger fits in 60 minutes.

The other limits scale from these by what each role runs:

- **The critics, the test-writer and the verifier** run the planner's or the lenses' probes and suites, so they
  get 60 minutes.
- **The implementer** runs the whole TDD loop and every local gate, so it gets the longest
  timeout, 2 hours. The fixer, which answers a bounded list of items, gets 90 minutes.
- **The adversarial tester and the port validator** run repeated base-versus-head experiments, or
  the target's whole CI command list, so they get 90 minutes.
- **The API bar raiser** mostly reads, so it gets 45 minutes.
- **The review drafter** writes from verified findings, so it gets 20 minutes.
- **An arbiter job** runs on the raising role's limits.

The executor's wrapper, not the agent, sends heartbeats while the agent process is alive, about
once a minute. Five minutes of silence therefore means the worker or its host is gone, not that the
agent is thinking. Five minutes also tolerates a few missed beats from queue or callback latency.
