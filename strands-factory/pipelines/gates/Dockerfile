# The pipelines CHECKS runtime image: the `gates` runner plus every toolchain the gates run.
#
# Build context: strands-factory/pipelines. Multi-arch through TARGETARCH: arm64 for AgentCore
# Runtime instances (Graviton), amd64 to run it on an x86 machine.
#
# The runner runs as its own unprivileged user (`gates`, 1000) and starts every repository command
# as the `checks` user (uid/gid 1001, GATES_RUN_AS) through `gates-sandbox`, a helper set-user-ID
# to `checks` (AgentCore's container root holds no capabilities, so no root can switch users), with
# a cleared environment that passes through only PATH and the toolchain variables set below. So every tool lives on PATH or under one of those variables, and anything a
# repository's CI writes to (rustup, cargo, Playwright's browsers) is owned by 1001.
#
# Every downloaded archive is pinned and sha256-checked; cargo crates are checked by crates.io.

# --- The runner ------------------------------------------------------------------------------
FROM docker.io/library/rust:1.94-bookworm@sha256:6ae102bdbf528294bc79ad6e1fae682f6f7c2a6e6621506ba959f9685b308a55 AS build
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY protocol protocol
COPY gates gates
# Only the runner's crates: without the orchestrator in the workspace, an orchestrator change does
# not change this image. Cargo keeps every remaining locked version and only prunes the rest.
RUN sed -i -E 's/^members = .*/members = ["protocol", "gates"]/' Cargo.toml \
    && cargo build --release -p pipelines-gates --bin gates --bin gates-sandbox \
    && install -D target/release/gates /out/gates \
    && install -D target/release/gates-sandbox /out/gates-sandbox \
    && mkdir -p gates/configs

# --- The intake function ----------------------------------------------------------------------
# Intake holds the GitHub tokens, so it runs here, as a Lambda function that runs no repository
# code, never in the checks runtime: git, and the runner.
FROM docker.io/library/debian:bookworm-slim@sha256:8fc23199a66929a35c183c2592c022cd5a99f07fd512fc0e1b9cee4b7329fe2c AS intake
RUN apt-get update \
    && apt-get install -y --no-install-recommends git ca-certificates \
    && rm -rf /var/lib/apt/lists/*
COPY --from=build /out/gates /usr/local/bin/gates
COPY --from=build /src/gates/configs /opt/gates/configs
ENV GATES_WORK=/tmp/gates GATES_PRIVATE=/tmp/gates-private GATES_CONFIG_DIR=/opt/gates/configs \
    HOME=/tmp GIT_TERMINAL_PROMPT=0 GIT_PAGER=cat LANG=C.UTF-8
ENTRYPOINT ["/usr/local/bin/gates", "lambda"]

# --- The checks image ------------------------------------------------------------------------
FROM docker.io/library/debian:bookworm-slim@sha256:8fc23199a66929a35c183c2592c022cd5a99f07fd512fc0e1b9cee4b7329fe2c
ARG TARGETARCH

# - git, bash, util-linux (setpriv): checkouts, CI scripts, the privilege drop
# - tini: PID 1, reaps what tests orphan
# - build tools and headers: native extensions (pip, node-gyp, cargo build scripts); PortAudio's
#   headers for pyaudio. The checks user has no root, so a missing -dev package can't be added later
# - tmux: harness-sdk's CLI TUI integration tests drive the CLI in it
# - python3-minimal is NOT installed: every Python comes from uv below, one per CI matrix version
RUN apt-get update \
    && apt-get install -y --no-install-recommends \
        git bash util-linux ca-certificates curl jq tar gzip xz-utils bzip2 zstd unzip zip patch \
        gcc g++ make pkg-config libssl-dev libc6-dev portaudio19-dev tmux tini procps \
    && rm -rf /var/lib/apt/lists/* \
    && groupadd --gid 1001 checks \
    && useradd --uid 1001 --gid 1001 --no-create-home --home-dir /mnt/workspace/gates/home checks

ENV PATH=/opt/uv/bin:/opt/node/22/bin:/opt/rust/cargo/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin \
    UV_PYTHON_INSTALL_DIR=/opt/uv/python \
    UV_PYTHON_BIN_DIR=/usr/local/bin \
    UV_TOOL_DIR=/opt/uv/tools \
    UV_TOOL_BIN_DIR=/opt/uv/bin \
    RUSTUP_HOME=/opt/rust/rustup \
    CARGO_HOME=/opt/rust/cargo \
    KANI_HOME=/opt/kani \
    PLAYWRIGHT_BROWSERS_PATH=/opt/ms-playwright \
    GATES_CONFIG_DIR=/opt/gates/configs \
    GATES_WORK=/mnt/workspace/gates \
    GATES_NODE_DIR=/opt/node \
    GATES_RUN_AS=1001:1001 \
    LANG=C.UTF-8 \
    PYTHONDONTWRITEBYTECODE=1 \
    GIT_TERMINAL_PROMPT=0 \
    GIT_PAGER=cat \
    PAGER=cat \
    COREPACK_ENABLE_DOWNLOAD_PROMPT=0

# uv, and through it every Python the CI matrices use (`python3.10` … `python3.14` on PATH, as
# after actions/setup-python), then the Python-based gate tools, each in its own environment.
COPY --from=ghcr.io/astral-sh/uv:0.13.4@sha256:9f130421e930bfbdc563c00740466603f8723158e90297d07957c2294640262b /uv /uvx /usr/local/bin/
RUN uv python install 3.10 3.11 3.12 3.13 3.14 \
    && for v in 3.10 3.11 3.12 3.13 3.14; do "python$v" -V; done \
    && uv tool install --python 3.12 hatch==1.18.2 \
    && uv tool install --python 3.12 semgrep==1.190.0 \
    && uv tool install --python 3.12 griffe==2.5.0 \
    && uv tool install --python 3.12 cosmic-ray==8.9.0 \
    && uv tool install --python 3.12 coverage==7.18.0 \
    && rm -rf /root/.cache

# Node.js 22 (harness-sdk's .node-version) and 24 (the TypeScript test matrix), official tarballs.
ARG NODE22_VERSION=22.23.4
ARG NODE22_SHA256_ARM64=6287aa46b6c375d816e63ae66d024fbbfd70404825aabdfdf898a970871d2f4b
ARG NODE22_SHA256_AMD64=1805bcd35e6815559bd2eb97db438d3fdb0eb3a5e6a977b7c1badca76337e9ce
ARG NODE24_VERSION=24.24.0
ARG NODE24_SHA256_ARM64=1d72b6c0f94bed300f455af7a57c373b1b899cf6768c51176b336a200db5de31
ARG NODE24_SHA256_AMD64=e18f625c59096773a08eabc889e41a9b44a265478ca3ad36441b66f8216dde17
RUN set -eu; \
    case "$TARGETARCH" in arm64) arch=arm64 ;; amd64) arch=x64 ;; *) exit 1 ;; esac; \
    for major in 22 24; do \
      eval "version=\$NODE${major}_VERSION; sha=\$NODE${major}_SHA256_$(echo "$TARGETARCH" | tr a-z A-Z)"; \
      curl -fsSL "https://nodejs.org/dist/v${version}/node-v${version}-linux-${arch}.tar.xz" -o /tmp/node.tar.xz; \
      echo "${sha}  /tmp/node.tar.xz" | sha256sum -c -; \
      mkdir -p "/opt/node/${major}"; \
      tar -xJf /tmp/node.tar.xz -C "/opt/node/${major}" --strip-components=1; \
      rm /tmp/node.tar.xz; \
      "/opt/node/${major}/bin/node" --version; \
    done; \
    corepack enable --install-directory /opt/node/22/bin pnpm yarn

# Chromium for Playwright browser tests: the OS libraries (root only, so baked here) and the browser
# of harness-sdk's Playwright, in a 1001-owned PLAYWRIGHT_BROWSERS_PATH so `npx playwright install`
# in CI steps adds or finds a revision without root.
ARG PLAYWRIGHT_VERSION=1.64.1
RUN npx -y "playwright@${PLAYWRIGHT_VERSION}" install --with-deps chromium \
    && chown -R 1001:1001 "$PLAYWRIGHT_BROWSERS_PATH" \
    && rm -rf /var/lib/apt/lists/* /root/.npm /root/.cache /tmp/*

# gitleaks, from its release tarball.
ARG GITLEAKS_VERSION=8.30.1
ARG GITLEAKS_SHA256_ARM64=e4a487ee7ccd7d3a7f7ec08657610aa3606637dab924210b3aee62570fb4b080
ARG GITLEAKS_SHA256_AMD64=551f6fc83ea457d62a0d98237cbad105af8d557003051f41f3e7ca7b3f2470eb
RUN set -eu; \
    case "$TARGETARCH" in arm64) arch=arm64; sha=$GITLEAKS_SHA256_ARM64 ;; amd64) arch=x64; sha=$GITLEAKS_SHA256_AMD64 ;; esac; \
    curl -fsSL "https://github.com/gitleaks/gitleaks/releases/download/v${GITLEAKS_VERSION}/gitleaks_${GITLEAKS_VERSION}_linux_${arch}.tar.gz" -o /tmp/gitleaks.tgz; \
    echo "${sha}  /tmp/gitleaks.tgz" | sha256sum -c -; \
    tar -xzf /tmp/gitleaks.tgz -C /usr/local/bin gitleaks; \
    rm /tmp/gitleaks.tgz; \
    gitleaks version

# Rust: rustup and the toolchains harness-sdk's CI uses (rust-toolchain.toml, and the MSRV check),
# owned by 1001 because CI steps run `rustup toolchain install` and `cargo install` themselves.
ARG RUSTUP_VERSION=1.29.3
ARG RUSTUP_SHA256_ARM64=9f608c142e0e38a78957d0661ba1dfaf0b6fb37184cfaa4b9a0aa57af6184282
ARG RUSTUP_SHA256_AMD64=b1c8cb14e30889e7e2999e6b69e62d9e9b9ffc0f4df8180564d306d9680e6c55
ARG RUST_TOOLCHAIN=1.100.0
ARG RUST_MSRV=1.96.0
RUN install -d -o 1001 -g 1001 /opt/rust "$RUSTUP_HOME" "$CARGO_HOME" "$KANI_HOME"
USER 1001:1001
RUN set -eu; \
    case "$TARGETARCH" in arm64) triple=aarch64-unknown-linux-gnu; sha=$RUSTUP_SHA256_ARM64 ;; amd64) triple=x86_64-unknown-linux-gnu; sha=$RUSTUP_SHA256_AMD64 ;; esac; \
    curl -fsSL "https://static.rust-lang.org/rustup/archive/${RUSTUP_VERSION}/${triple}/rustup-init" -o /tmp/rustup-init; \
    echo "${sha}  /tmp/rustup-init" | sha256sum -c -; \
    chmod +x /tmp/rustup-init; \
    HOME=/tmp /tmp/rustup-init -y --no-modify-path --profile minimal --default-toolchain "$RUST_TOOLCHAIN" \
      --component rustfmt,clippy,llvm-tools-preview; \
    rm /tmp/rustup-init; \
    HOME=/tmp rustup toolchain install "$RUST_MSRV" --profile minimal; \
    rustc --version

# Cargo gate tools: release binaries where the project publishes them for both arches, else built
# by `cargo install --locked` (cargo-mutants has no arm64 Linux release; kani-verifier is the small
# `cargo kani` front end, whose bundle is the checked tarball below).
ARG LLVM_COV_VERSION=0.9.4
ARG LLVM_COV_SHA256_ARM64=ec696360f94e7fca7ab941f4ac234edb5e6172c3132eff7fd6458b240f8d22b9
ARG LLVM_COV_SHA256_AMD64=d01fe75620737e7319bedcee93cd3a44d312ed0c0702cff6d4ea3e1a1f98b482
ARG SEMVER_CHECKS_VERSION=0.52.0
ARG SEMVER_CHECKS_SHA256_ARM64=86fa1e039a2ae58b440cc13e509c1e0667eee53aa561bb1fc13a0854841c62d4
ARG SEMVER_CHECKS_SHA256_AMD64=3240d156a489369b42e17dddced9cb4bb3e976dc4a84ab1d93e46e47115e0e4b
ARG CARGO_DENY_VERSION=0.22.3
ARG CARGO_DENY_SHA256_ARM64=7058ed596d0c395c793f8b9da2a5f9c1701bcf80988bead0e3774b30fc15b68d
ARG CARGO_DENY_SHA256_AMD64=f035cdae94653ba549241b4ef9e442b35649e9f7f5c1ee462381571763a9ff8c
ARG CARGO_MUTANTS_VERSION=27.1.0
ARG KANI_VERSION=0.69.0
ARG KANI_SHA256_ARM64=dbf9545e7a4d9c0daeb0e66ac095c3d9dd42aeb89acb976ccf942d41ea6925ec
ARG KANI_SHA256_AMD64=1e1085ea784c153027bc0160b37fc530efbebad31751158f2a8063684de23e35
RUN set -eu; \
    case "$TARGETARCH" in \
      arm64) gnu=aarch64-unknown-linux-gnu; musl=aarch64-unknown-linux-musl; A=ARM64 ;; \
      amd64) gnu=x86_64-unknown-linux-gnu; musl=x86_64-unknown-linux-musl; A=AMD64 ;; \
    esac; \
    fetch() { curl -fsSL "$1" -o "$2"; echo "$3  $2" | sha256sum -c -; }; \
    eval "sha=\$LLVM_COV_SHA256_$A"; \
    fetch "https://github.com/taiki-e/cargo-llvm-cov/releases/download/v${LLVM_COV_VERSION}/cargo-llvm-cov-${gnu}.tar.gz" /tmp/t.tgz "$sha"; \
    tar -xzf /tmp/t.tgz -C "$CARGO_HOME/bin" cargo-llvm-cov; \
    eval "sha=\$SEMVER_CHECKS_SHA256_$A"; \
    fetch "https://github.com/obi1kenobi/cargo-semver-checks/releases/download/v${SEMVER_CHECKS_VERSION}/cargo-semver-checks-${gnu}.tar.gz" /tmp/t.tgz "$sha"; \
    tar -xzf /tmp/t.tgz -C "$CARGO_HOME/bin" cargo-semver-checks; \
    eval "sha=\$CARGO_DENY_SHA256_$A"; \
    fetch "https://github.com/EmbarkStudios/cargo-deny/releases/download/${CARGO_DENY_VERSION}/cargo-deny-${CARGO_DENY_VERSION}-${musl}.tar.gz" /tmp/t.tgz "$sha"; \
    tar -xzf /tmp/t.tgz -C "$CARGO_HOME/bin" --strip-components=1 "cargo-deny-${CARGO_DENY_VERSION}-${musl}/cargo-deny"; \
    HOME=/tmp cargo install --locked "cargo-mutants@${CARGO_MUTANTS_VERSION}" "kani-verifier@${KANI_VERSION}"; \
    eval "sha=\$KANI_SHA256_$A"; \
    fetch "https://github.com/model-checking/kani/releases/download/kani-${KANI_VERSION}/kani-${KANI_VERSION}-${gnu}.tar.gz" /tmp/kani.tgz "$sha"; \
    HOME=/tmp cargo kani setup --use-local-bundle /tmp/kani.tgz; \
    rm -rf /tmp/t.tgz /tmp/kani.tgz /tmp/.cargo "$CARGO_HOME/registry" "$CARGO_HOME/git" \
      "$RUSTUP_HOME/downloads" "$RUSTUP_HOME/tmp"; \
    cargo llvm-cov --version; cargo semver-checks --version; cargo deny --version; \
    cargo mutants --version; cargo kani --version
USER root

COPY --from=build /out/gates /usr/local/bin/gates
COPY --from=build /src/gates/configs /opt/gates/configs
COPY --from=build /out/gates-sandbox /usr/local/bin/gates-sandbox
COPY --from=build /src/gates/attack-probe.sh /opt/gates/attack-probe.sh
# The runner's user, whose private directory (job logs) and HOME no repository command can reach;
# and the switch to `checks`: set-user-ID and set-group-ID (chmod after chown, which clears them).
RUN groupadd --gid 1000 gates \
    && useradd --uid 1000 --gid 1000 --no-create-home --home-dir /var/lib/gates gates \
    && install -d -o 1000 -g 1000 -m 0700 /var/lib/gates \
    && chown 1001:1001 /usr/local/bin/gates-sandbox \
    && chmod 6755 /usr/local/bin/gates-sandbox
ENV HOME=/var/lib/gates GATES_PRIVATE=/var/lib/gates

# The AgentCore Runtime service contract: HTTP on 8080 with /invocations and /ping.
EXPOSE 8080
WORKDIR /
# The runner's own user: AgentCore's container root holds no capabilities, so it could neither
# switch users nor write the caches `checks` owns. Repository commands run as `checks` through
# gates-sandbox; `gates serve` refuses to start unless an attack from inside the sandbox on the
# runner (its environment, memory, signals, private directory) fails. The workspace volume is
# group-writable (setgid) for the runtime's group, which both users keep.
USER 1000:1000
ENTRYPOINT ["/usr/bin/tini", "--"]
CMD ["gates", "serve"]
