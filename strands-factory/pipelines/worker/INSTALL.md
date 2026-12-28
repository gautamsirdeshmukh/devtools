# Installing the pipelines desktop worker

The worker runs on the cloud desktop as a systemd user service. It needs no inbound network
access: it long-polls the Pipelines stack's desktop queue and calls AWS and GitHub outbound.

## Before you start

- The `Pipelines` stack is deployed (`-c pipelines_enabled=true`). Note its outputs:
  `DesktopJobsQueueUrl`, `RunTableName`, `ArtifactsBucketName`, `AgentTokenSecretArn`,
  `WorkerRoleArn` and `AgentBedrockRoleArn`. Deploy with `-c pipelines_worker_trusted_principals=`
  set to the role the desktop's own credentials come from, so the desktop can assume both roles.
- The agents' fine-grained GitHub token (Contents read/write, Metadata read on the forks) is
  stored as the value of the `AgentTokenSecretArn` secret, or in a file readable only by you.
- Two AWS profiles that assume the stack's roles from the desktop's own credentials:

  ```ini
  [profile pipelines-worker]
  role_arn = <WorkerRoleArn>
  source_profile = default

  [profile pipelines-bedrock]
  role_arn = <AgentBedrockRoleArn>
  source_profile = default
  region = <a Region with the models enabled>
  ```

  The worker uses `pipelines-worker` for its own calls. Agents inherit none of the worker's AWS
  environment; a `byoa` hop gets `AWS_PROFILE=pipelines-bedrock`, which can only call Bedrock.
- `claude` and `codex` are installed and signed in, and a tiny headless prompt works with each.
- A webhook URL (for example a Slack incoming webhook) for the one alert the worker sends when
  credentials fail. A webhook needs no AWS credentials, so it still works in that state.

## Build and install

On the desktop, from `strands-factory/pipelines`:

```sh
cargo build --release -p pipelines-worker
install -m 0755 target/release/pipelines-worker ~/.local/bin/pipelines-worker
```

## Configure

```sh
mkdir -p ~/.config/pipelines-worker
cp worker/deploy/worker.example.toml ~/.config/pipelines-worker/worker.toml
printf '%s\n' 'https://hooks.example.com/…' > ~/.config/pipelines-worker/webhook-url
chmod 600 ~/.config/pipelines-worker/webhook-url
```

Edit `worker.toml`: the stack outputs, the AWS profiles, the CLI paths, and the agent
definitions and skills directories (`pipelines/agents` and `pipelines/skills` in a checkout).
Every path must be absolute, and `socket_dir` short (Unix socket paths are limited to about 100
bytes); `/run/user/<uid>/pipelines-worker` is a good choice. `credential_signs` lists any error
text, beyond the standard AWS messages, that your CLIs print when their sign-in expires.

## Run

```sh
cp worker/deploy/pipelines-worker.service ~/.config/systemd/user/
loginctl enable-linger "$USER"   # keep user services running when you're logged out
systemctl --user daemon-reload
systemctl --user enable --now pipelines-worker
journalctl --user -u pipelines-worker -f
```

When credentials expire, the worker logs `credentials failed; pausing`, posts one alert, and
resumes on its own once they work again. Running jobs wait; jobs whose heartbeat window passed
in the meantime are re-sent by the orchestrator.

## Upgrade

Build and install the new binary, then `systemctl --user restart pipelines-worker`. A restart
stops running CLIs and releases their jobs, which run again from a clean checkout and resume
their sessions. Each restart counts as a receive; a job released three times goes to the DLQ.

## Check it end to end

`cargo test -p pipelines-worker --test live -- --ignored --nocapture` runs the real CLIs
against local git remotes and in-memory AWS fakes: a denied model falling back, output
validation, and a codex critic asking a claude planner through the `ask` tool. It costs a few
small prompts.
