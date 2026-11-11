# A Muxscope project machine. `muxscope machine image build` copies muxscope and
# muxscope-host-tmux into the build context and passes UID, GID, CLAUDE_VERSION,
# and the CLAUDE_PROXY arguments.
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
COPY --chown=root:root --chmod=0755 muxscope muxscope-host-tmux /usr/local/bin/
COPY --chown=root:root --chmod=0755 entrypoint.sh /usr/local/bin/muxscope-entrypoint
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
LABEL muxscope.claude-proxy=$CLAUDE_PROXY
CMD ["/usr/local/bin/muxscope-entrypoint"]
