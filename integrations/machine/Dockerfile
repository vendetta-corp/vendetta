# A Muxscope project machine. `muxscope machine image build` copies muxscope and
# muxscope-host-tmux into the build context and passes UID, GID, and CLAUDE_VERSION.
FROM debian:trixie-slim
ARG UID=1000
ARG GID=1000
ARG CLAUDE_VERSION=2.1.318
# No sudo, no setuid helpers: agents run with bypassPermissions and must not get root.
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates curl git tmux procps less python3 \
 && rm -rf /var/lib/apt/lists/* \
 && find / -xdev -perm /6000 -type f -exec chmod ug-s {} + \
 && groupadd -g $GID agent && useradd -m -u $UID -g $GID -s /bin/bash agent
USER agent
WORKDIR /home/agent
ENV PATH=/home/agent/.local/bin:$PATH \
    LANG=C.UTF-8 \
    CLAUDE_CONFIG_DIR=/home/agent/.claude \
    XDG_STATE_HOME=/home/agent/.local/state \
    XDG_RUNTIME_DIR=/tmp/runtime-agent \
    DISABLE_AUTOUPDATER=1
RUN curl -fsSL https://claude.ai/install.sh | bash -s "$CLAUDE_VERSION" && claude --version
COPY --chown=agent:agent muxscope muxscope-host-tmux /home/agent/.local/bin/
COPY --chown=agent:agent entrypoint.sh /home/agent/entrypoint.sh
CMD ["/home/agent/entrypoint.sh"]
