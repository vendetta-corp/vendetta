# A Muxscope project machine. Two ways to get its programs:
# - `muxscope machine image build --local` copies this install's muxscope and
#   muxscope-host-tmux and muxscope-diff (whose `muxscope diff` asks the host) into the build context (BINARIES=context).
# - CI (.forgejo/workflows/machine-image.yml) builds them from the commit
#   (BINARIES=source, REVISION=<commit>, SOURCES=<sources.sh's hash>) and
#   publishes the image as :latest.
# Both pass UID, GID, CLAUDE_VERSION, and the CLAUDE_PROXY arguments as needed.
# Only the stage BINARIES names is built (BuildKit, Buildah, kaniko --skip-unused-stages).
ARG BINARIES=context

FROM scratch AS binaries-context
COPY muxscope muxscope-host-tmux muxscope-diff /

FROM docker.io/library/rust:1.99.1-slim-trixie AS build
ARG REVISION=
WORKDIR /src
COPY . .
RUN test -n "$REVISION" \
 && MUXSCOPE_REVISION="$REVISION" cargo build --release --locked -p muxscope -p muxscope-host-tmux -p muxscope-diff

FROM scratch AS binaries-source
COPY --from=build /src/target/release/muxscope /src/target/release/muxscope-host-tmux /src/target/release/muxscope-diff /

FROM binaries-${BINARIES} AS binaries

FROM debian:trixie-slim
ARG UID=1000
ARG GID=1000
ARG CLAUDE_VERSION=2.1.318
# How Claude reaches the admin's Claude proxy (docs/machines.md): socket mode,
# or a dummy token on a forwarder inside the machine.
ARG CLAUDE_PROXY=socket
ARG CLAUDE_PROXY_SOCKET=/run/muxscope-claude/claude.sock
ARG CLAUDE_PROXY_BASE=http://localhost
ARG CLAUDE_PROXY_PLACEHOLDER=ssh-placeholder
# No sudo, no setuid helpers: agents run with bypassPermissions and must not get root.
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates curl git tmux procps less python3 \
 && rm -rf /var/lib/apt/lists/* \
 && find / -xdev -perm /6000 -type f -exec chmod ug-s {} + \
 && groupadd -g $GID agent && useradd -m -u $UID -g $GID -s /bin/bash agent
# Claude Code, installed as the agent, then copied where only root can change it.
USER agent
RUN curl -fsSL https://claude.ai/install.sh | bash -s "$CLAUDE_VERSION" \
 && cp -L /home/agent/.local/bin/claude /tmp/claude
USER root
RUN install -o root -g root -m 0755 /tmp/claude /usr/local/bin/claude && rm /tmp/claude \
 && rm -rf /home/agent/.local/bin /home/agent/.local/share/claude
# Git to the admin's git hosts goes through the admin's git proxy, by the
# gitconfig beside its socket (docs/machines.md); git skips a missing include.
RUN git config --system include.path /run/muxscope-claude/gitconfig \
 && git config --system --add include.path /run/muxscope-providers/gitconfig
# Muxscope's own programs, root's: an agent cannot replace what the next start runs.
COPY --from=binaries --chown=root:root --chmod=0755 /muxscope /muxscope-host-tmux /muxscope-diff /usr/local/bin/
COPY --chown=root:root --chmod=0755 integrations/machine/entrypoint.sh /usr/local/bin/muxscope-entrypoint
USER agent
WORKDIR /home/agent
# ~/.local/share is a volume: tools agents install for their own MCP servers
# (uv, pipx, npm) stay across recreate, as their Claude config does.
ENV PATH=/usr/local/bin:/usr/bin:/bin:/home/agent/.local/share/bin:/home/agent/.local/share/npm/bin \
    LANG=C.UTF-8 \
    npm_config_prefix=/home/agent/.local/share/npm \
    UV_TOOL_DIR=/home/agent/.local/share/uv/tools \
    UV_TOOL_BIN_DIR=/home/agent/.local/share/bin \
    PIPX_HOME=/home/agent/.local/share/pipx \
    PIPX_BIN_DIR=/home/agent/.local/share/bin \
    CLAUDE_CODE_PLUGIN_DIRS=/run/muxscope-claude/shared/plugin \
    CLAUDE_CONFIG_DIR=/home/agent/.claude \
    XDG_STATE_HOME=/home/agent/.local/state \
    XDG_RUNTIME_DIR=/tmp/runtime-agent \
    DISABLE_AUTOUPDATER=1
RUN /usr/local/bin/claude --version
# Claude's own API traffic goes through the proxy; it holds no login.
ENV ANTHROPIC_UNIX_SOCKET=$CLAUDE_PROXY_SOCKET \
    ANTHROPIC_BASE_URL=$CLAUDE_PROXY_BASE \
    CLAUDE_CODE_OAUTH_TOKEN=$CLAUDE_PROXY_PLACEHOLDER \
    CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1 \
    MUXSCOPE_CLAUDE_PROXY=$CLAUDE_PROXY
# The commit CI built it from and the hash of its sources (sources.sh); empty
# for a local build. Installs use a pulled image only when its sources are theirs.
ARG REVISION=
ARG SOURCES=
LABEL muxscope.claude-proxy=$CLAUDE_PROXY \
      dev.muxscope.sources=$SOURCES \
      org.opencontainers.image.revision=$REVISION \
      org.opencontainers.image.source=https://git.example.com/gngeorgiev/muxscope
CMD ["/usr/local/bin/muxscope-entrypoint"]
