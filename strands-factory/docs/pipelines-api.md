---
title: "Pipelines API"
description: "How to start pipeline runs, read their runs and packets, and record the owner's decision, from a desktop client, the Slack head or the portal, and how the GitHub triggers, delivery and publishing work around it."
---

# Pipelines API

Pipelines are durable, multi-agent runs that take a GitHub issue or pull request to a review packet, wait for the owner's decision, and publish only after Approve. This page covers their edges: the API that starts runs and records decisions, the GitHub triggers, how a packet reaches Slack, and the publish step. The orchestrator itself is `pipelines/orchestrator`.

## Front doors

One implementation, `strandly.ops.pipelines.api`, serves the same routes and JSON through two front doors.

| Front door | Who | Authentication | Authorization |
|---|---|---|---|
| Function URL (`PipelinesApiUrl` output) | Desktop clients, the Slack head's agent and relay | SigV4, service `lambda` (`AuthType=AWS_IAM`) | The caller's IAM principal must be configured for a role; everything else is denied, even a principal whose own policy allows the call |
| Dashboard HTTP API, under `/api/pipelines` | The portal | The portal's Cognito access token | Only the people-directory row bound to the caller, with the owner's GitHub login |

Roles on the Function URL:

| Role | Context key | May |
|---|---|---|
| `owner` | `pipelines_owner_principals` | Start runs, read, decide (with the packet's `digest`) |
| `agent` | `pipelines_agent_principals` | Start runs and read. Never decides |
| `relay` | `pipelines_relay_principals` | Read (each packet read includes its decision token), record a packet's Slack delivery, decide for the Slack user who clicked, who must be `pipelines_owner_slack_user` |

An assumed-role session counts as its role. Role paths are ignored, because assumed-role ARNs drop them.

## Calling it from a desktop client

Sign each request with the owner's credentials, for example with botocore:

```python
import json

import boto3
import urllib3
from botocore.auth import SigV4Auth
from botocore.awsrequest import AWSRequest

def call(method: str, url: str, body: dict | None = None) -> tuple[int, dict]:
    data = json.dumps(body) if body is not None else None
    request = AWSRequest(method, url, data=data, headers={"content-type": "application/json"})
    SigV4Auth(boto3.Session().get_credentials(), "lambda", "us-east-1").add_auth(request)
    response = urllib3.request(method, url, body=data, headers=dict(request.headers))
    return response.status, json.loads(response.data)
```

Use the Region in the URL's host (`<id>.lambda-url.<region>.on.aws`).

## Routes

Bodies and responses are JSON. Errors are `{"error": "<message>"}` with 400, 403, 404, 405, 409, 410 or 5xx.

### `POST /runs`: start a run

```json
{"pipeline": "port", "subject": {"repo": "owner/repo", "number": 456, "pull_request": true},
 "notes": "Port to Rust", "request_id": "desktop-7f3a"}
```

- `pipeline` is `implement` (an issue), `port`, `review-own` or `review-others` (pull requests).
- `request_id` is 1-128 of `[A-Za-z0-9._:-]`. The trigger comes from the caller (`desktop` for the owner, `slack:head` for the agent), and the dedup key is `<trigger>:<request_id>`. The run id, and the durable execution name, derive from the dedup key, so repeating a request never starts a second run: the repeat returns the first run.
- The repository must be one of `pipelines_repos`.

`202 {"run_id": "r-…", "created": true}`, or `200 {"run_id": "r-…", "created": false}` for a repeat.

### `GET /runs?limit=20&cursor=…`: list runs

Newest first, `limit` 1-50. `{"runs": [RunSummary], "next_cursor": "…" | null}`, where a RunSummary is:

```json
{"run_id": "r-…", "pipeline": "implement", "subject": {"repo": "owner/repo", "number": 7, "pull_request": false},
 "trigger": "github:labeled", "notes": null, "created_at": "2026-12-26T10:00:00Z",
 "status": "RUNNING", "awaiting": 3}
```

`status` is the durable execution's status (`PENDING` until Lambda has it). `awaiting` is the sequence number of the packet waiting for the owner, or `null`.

### `GET /runs/{run_id}`: one run

`{"run": RunSummary, "events": [{"seq", "kind", "job", "detail"}], "packets": [{"seq", "created_at", "verdict", "headline", "state", "decision"}]}`. The events are the orchestrator's run log.

### `GET /runs/{run_id}/packets/{seq}`: one packet

```json
{"run_id": "r-…", "seq": 3, "created_at": "…", "packet": Packet, "digest": "<sha256 hex>",
 "state": "awaiting" | "decided", "decision": OwnerDecision | null, "decided_at": "…" | null,
 "portal_url": "https://<portal>/#/pipelines/r-…?packet=3" | null, "delivery": {"channel", "ts"} | null}
```

`packet` is the protocol's `packet::Packet` (`pipelines/protocol`, `packet.schema.json`). The relay's reads also carry `token`.

### `POST /runs/{run_id}/packets/{seq}/decision`: decide

```json
{"decision": {"kind": "approve"} | {"kind": "send_back", "notes": "…"} | {"kind": "discard"},
 "items": [{"item": 0, "choice": 1}],
 "digest": "<the packet's digest>"}
```

- `items` choose one option for some or all needs-you items: `item` indexes `packet.needs_you` and `choice` indexes that item's `choices`. Items may be left unanswered.
- Send back needs notes (at most 4000 characters).
- The owner and the portal send the `digest` of the packet they saw; one that doesn't match is a 400. The relay instead sends the clicked button's `token` and the clicker's `slack_user`.

Outcomes:

| Status | Body | Meaning |
|---|---|---|
| 200 | `{"accepted": true, "decision": OwnerDecision}` | Recorded, and the run resumed with it |
| 409 | `{"accepted": false, "reason": "already_decided", "decision": OwnerDecision}` | Another decision came first; it stands |
| 410 | `{"accepted": false, "reason": "not_waiting"}` | The run no longer waits on this packet |
| 403 | `{"error": …}` | Not the owner, or a token that isn't valid for this packet |

`OwnerDecision` is the protocol's `inputs::OwnerDecision`, with `decided_by` set by the API (`iam:<role>`, `slack:<user>` or `portal:<login>`).

### `PUT /runs/{run_id}/packets/{seq}/delivery` (relay)

`{"channel": "D…", "ts": "1700000000.000100"}`. The first delivery is recorded; a later one answers `{"recorded": false, "delivery": …}`.

### `GET /runs/{run_id}/artifacts?uri=s3://<bucket>/(runs|gates)/<run_id>/…`

`{"url": "<presigned GET>", "expires_in": 300}`, only for keys under the run's `runs/<run_id>/` (desktop worker) or `gates/<run_id>/` (checks runtime) prefix in the artifacts bucket (`ArtifactsBucketName` output).

## Decisions

The orchestrator waits for the owner by writing the packet, with the callback it suspends on, to the control table (`owner::await_owner`). The callback id never leaves the factory. A decision is recorded with a conditional write that succeeds only while the packet awaits one, so of any number of clicks, submissions and retries exactly one decision is recorded. Only then does the API complete the callback with it. If completing the callback fails part way, the next decision request on that packet sends the recorded decision again.

A Slack button carries a decision token: `v1.<payload>.<mac>`, where the payload names the run, the packet's sequence number and digest, and an expiry 14 days out, and the MAC is from a KMS HMAC key that only the API can use. A click counts only with a token for that exact packet.

## Delivery

The control table's stream sends each new packet item to the delivery function, which asynchronously invokes the Slack head's relay (`pipelines_relay_function_arn`) with only the packet's address, `{"__strands_factory_packet": {"run_id", "seq"}}`. The relay reads the packet, and its token, from this API as itself, posts it with its own bot, and records the delivery. The factory holds no Slack credential, and the invoke payload is never trusted for content. Records that fail every retry go to the `…-pipelines-delivery-dlq` queue.

## GitHub triggers

GitHub is polled every two minutes with the owner's read-only token (`ReadTokenSecretArn` output), because the owner can't add webhooks to the repositories in scope. That also leaves no public endpoint to defend. Every dedup key names a GitHub event, so a repeat poll starts nothing, and events from before the poller's first run never start a backlog.

| Event on a repository in `pipelines_repos` | Pipeline | Dedup key |
|---|---|---|
| The owner's review is requested on someone else's PR | `review-others` | the `review_requested` issue event |
| The owner opens a PR (not a draft) | `review-own` | `opened` |
| The owner marks a PR ready for review | `review-own` | the `ready_for_review` event |
| The `factory` label is added to an issue | `implement` | the `labeled` event |
| A watched PR gets a new CI failure or new comments or reviews from someone other than the owner | `review-own` | the failing head commit and the new comments |

A PR is watched once publishing opened it or pushed to it (`implement`, `port`, `review-own`), until it closes. A new round never starts while the last one still runs. Comments that arrive during a round wait for the next one. PRs that publishing opened carry a hidden marker, so they are watched rather than started as the owner's own.

## Publishing

The publish function is the only principal that can read the owner's write token (`PublishTokenSecretArn` output): the secret's resource policy denies `GetSecretValue` to every other principal in the account. Only the orchestrator may invoke it. It publishes nothing unless the owner's recorded decision on the packet is Approve, and then exactly the packet's `on_approve`, in order, through an allowlist of GitHub REST requests:

| Action | Requests |
|---|---|
| `push_branch` | read the repository, the commit and the branch; create the branch, or move it forward (`force: false`). Never the default branch |
| `open_pull_request` | list open PRs for the head and base; open one |
| `post_review` | list reviews; post one, with inline comments on head-side lines |
| `reply_to_thread` | list review comments; reply to one |
| `comment` | list issue comments; comment |
| `file_issue` | list the owner's issues; file one |

Any other method, path, repository (outside `pipelines_publish_repos`), query parameter or body field is refused before anything is sent. Every action is idempotent: a branch already at the commit is left alone, an open PR for the same head and base is reused, and reviews, replies, comments and issues carry a hidden marker naming the run, packet and action and are not posted twice.

## Configuration

`-c pipelines_enabled=true` plus:

| Key | Value |
|---|---|
| `pipelines_repos` | Repositories in scope, comma-separated |
| `pipelines_publish_repos` | Repositories publishing may write to: those in scope plus the owner's forks |
| `pipelines_owner_github` | The owner's GitHub login |
| `pipelines_owner_slack_user` | The owner's Slack user id in the Slack head's workspace |
| `pipelines_relay_function_arn` | The Slack head's relay Lambda |
| `pipelines_owner_principals`, `pipelines_relay_principals`, `pipelines_agent_principals` | IAM role or user ARNs, comma-separated; each principal has one role |
| `pipelines_portal_url` | The portal's URL, for "Open in portal" links |

After the deploy, put the tokens:

```bash
aws secretsmanager put-secret-value --secret-id <ReadTokenSecretArn> --secret-string '<read-only token>'
aws secretsmanager put-secret-value --secret-id <PublishTokenSecretArn> --secret-string '<write token>'
```
