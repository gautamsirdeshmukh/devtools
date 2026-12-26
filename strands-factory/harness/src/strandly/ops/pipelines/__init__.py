"""The edges of the pipelines orchestrator: starting runs, owner decisions, delivery and publishing.

The orchestrator (``pipelines/orchestrator``, Rust) owns each run's control flow. Everything here
runs around it, on stdlib and boto3 only:

- :mod:`.api` is the Pipelines API: start runs, read runs and packets, record owner decisions. It
  has an IAM front door (a Function URL with ``AWS_IAM`` auth) and a portal front door (the
  dashboard's Cognito-authorized HTTP API).
- :mod:`.triggers` polls GitHub with the owner's read token and starts runs, including the review
  rounds on pull requests a pipeline has published to.
- :mod:`.delivery` hands each new packet to the Slack head for posting.
- :mod:`.publish` executes an approved packet's publish actions with the owner's write token,
  through a strict allowlist of GitHub operations.

State lives in the pipelines control table (:mod:`.store`): one item per run, packet, watched pull
request and the poller's start time. The orchestrator writes each packet item together with the
callback id it waits on; nothing outside the factory ever sees a callback id.
"""
