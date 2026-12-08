# A Vendetta project sandbox. Two ways to get its programs:
# - `vendetta sandbox image build --local` copies this install's vendetta and
#   vendetta-terminal-tmux, vendetta-diff and vendetta-apps (whose `vendetta diff` and
#   `vendetta apps` ask the host), vendetta-harness-claude (the Claude Mod's
#   helper), and vendetta-harness-omp (omp's harness and extension) into the build
#   context (BINARIES=context).
# - CI (.github/workflows/sandbox-image.yml) builds them from the commit
#   (BINARIES=source, REVISION=<commit>, SOURCES=<sources.sh's hash>) and
#   publishes the image as :latest.
# Both pass UID, GID, CLAUDE_VERSION, and the CLAUDE_PROXY arguments as needed.
# Only the stage BINARIES names is built (BuildKit, Buildah).
# `--target guest` and `--target host` build the VM images (docs/dev/plans/vms.md); their
# context adds vendetta-guest, and the host's vendetta-provision-podman. With no target,
# the last stage is the sandbox.
ARG BINARIES=context

FROM scratch AS binaries-context
COPY vendetta vendetta-terminal-tmux vendetta-diff vendetta-apps vendetta-harness-claude vendetta-harness-omp /

FROM docker.io/library/rust:1.99.1-slim-trixie AS build
ARG REVISION=
WORKDIR /src
COPY . .
RUN test -n "$REVISION" \
 && VENDETTA_REVISION="$REVISION" cargo build --release --locked -p vendetta -p vendetta-terminal-tmux -p vendetta-diff -p vendetta-apps -p vendetta-harness-claude -p vendetta-harness-omp \
      -p vendetta-vm -p vendetta-provision-podman

FROM scratch AS binaries-source
COPY --from=build /src/target/release/vendetta /src/target/release/vendetta-terminal-tmux /src/target/release/vendetta-diff /src/target/release/vendetta-apps /src/target/release/vendetta-harness-claude /src/target/release/vendetta-harness-omp /

FROM binaries-${BINARIES} AS binaries

FROM debian:trixie-slim AS sandbox
ARG UID=1000
ARG GID=1000
ARG CLAUDE_VERSION=2.1.337
# omp, pinned by version and checksum, per architecture.
ARG OMP_VERSION=18.12.6
ARG OMP_SHA256_AMD64=85d9daf3a05fc76e8cd425ae1904eb576af8d21cc85fcf4690742626e07ccfa4
ARG OMP_SHA256_ARM64=eee8e586274cef2e725c218b2b28b48ca9965d46dd58f60998cb347eca4ad0cf
# How Claude reaches the admin's Claude proxy (docs/sandboxes.md): socket mode,
# or a dummy token on a forwarder inside the sandbox.
ARG CLAUDE_PROXY=socket
ARG CLAUDE_PROXY_SOCKET=/run/vendetta-link/claude/claude.sock
ARG CLAUDE_PROXY_BASE=http://localhost
ARG CLAUDE_PROXY_PLACEHOLDER=ssh-placeholder
# No sudo, no setuid helpers: agents run with bypassPermissions and must not get root.
# From xvfb on: what `playwright install-deps chromium` installs on Debian 13
# (Playwright 1.64.1), so agents' own Chromium runs; browsers stay in ~/.local/share.
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates curl git tmux procps less python3 \
      xz-utils unzip fonts-noto-core fonts-dejavu-core \
      xvfb fonts-noto-color-emoji fonts-unifont libfontconfig1 libfreetype6 xfonts-scalable \
      fonts-liberation fonts-ipafont-gothic fonts-wqy-zenhei fonts-tlwg-loma-otf fonts-freefont-ttf \
      libasound2t64 libatk-bridge2.0-0t64 libatk1.0-0t64 libatspi2.0-0t64 libcairo2 libcups2t64 \
      libdbus-1-3 libdrm2 libgbm1 libglib2.0-0t64 libnspr4 libnss3 libpango-1.0-0 libx11-6 \
      libxcb1 libxcomposite1 libxdamage1 libxext6 libxfixes3 libxkbcommon0 libxrandr2 \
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
# omp, root's as Claude is.
RUN arch="$(dpkg --print-architecture)" \
 && case "$arch" in amd64) asset=x64 sum="$OMP_SHA256_AMD64" ;; arm64) asset=arm64 sum="$OMP_SHA256_ARM64" ;; \
      *) echo "no omp for $arch" >&2; exit 1 ;; esac \
 && curl -fsSL -o /tmp/omp "https://github.com/can1357/oh-my-pi/releases/download/v$OMP_VERSION/omp-linux-$asset" \
 && echo "$sum  /tmp/omp" | sha256sum -c - \
 && install -o root -g root -m 0755 /tmp/omp /usr/local/bin/omp && rm /tmp/omp
# Git to the admin's git hosts goes through the admin's git proxy, by the
# gitconfig beside its socket (docs/sandboxes.md); git skips a missing include.
RUN git config --system include.path /run/vendetta-git/gitconfig \
 && git config --system --add include.path /run/vendetta-providers/gitconfig
# Vendetta's own programs, root's: an agent cannot replace what the next start runs.
COPY --from=binaries --chown=root:root --chmod=0755 /vendetta /vendetta-terminal-tmux /vendetta-diff /vendetta-apps /vendetta-harness-claude /vendetta-harness-omp /usr/local/bin/
COPY --chown=root:root --chmod=0755 integrations/sandbox/entrypoint.sh /usr/local/bin/vendetta-entrypoint
# The admin's proxy sockets, which the host's link serves here (docs/sandboxes.md).
RUN install -d -o agent -g agent -m 0700 /run/vendetta-link
USER agent
WORKDIR /home/agent
# ~/.local/share is a volume: tools agents install for their own MCP servers
# (uv, pipx, npm) and Playwright's browsers stay across recreate, as their Claude config does.
# So do ~/.gitconfig and ~/projects, links into it (the entrypoint makes the folder).
ENV PATH=/usr/local/bin:/usr/bin:/bin:/home/agent/.local/share/bin:/home/agent/.local/share/npm/bin \
    LANG=C.UTF-8 \
    npm_config_prefix=/home/agent/.local/share/npm \
    UV_TOOL_DIR=/home/agent/.local/share/uv/tools \
    UV_TOOL_BIN_DIR=/home/agent/.local/share/bin \
    PIPX_HOME=/home/agent/.local/share/pipx \
    PIPX_BIN_DIR=/home/agent/.local/share/bin \
    PLAYWRIGHT_BROWSERS_PATH=/home/agent/.local/share/ms-playwright \
    CLAUDE_CODE_PLUGIN_DIRS=/run/vendetta-claude/shared/plugin \
    CLAUDE_CONFIG_DIR=/home/agent/.claude \
    PI_CODING_AGENT_DIR=/home/agent/.local/state/omp/agent \
    XDG_STATE_HOME=/home/agent/.local/state \
    XDG_RUNTIME_DIR=/tmp/runtime-agent \
    DISABLE_AUTOUPDATER=1
RUN /usr/local/bin/claude --version && /usr/local/bin/omp --version \
 && ln -s .local/share/gitconfig /home/agent/.gitconfig \
 && ln -s .local/share/projects /home/agent/projects
# Claude's own API traffic goes through the proxy; it holds no login.
ENV ANTHROPIC_UNIX_SOCKET=$CLAUDE_PROXY_SOCKET \
    ANTHROPIC_BASE_URL=$CLAUDE_PROXY_BASE \
    CLAUDE_CODE_OAUTH_TOKEN=$CLAUDE_PROXY_PLACEHOLDER \
    CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1 \
    VENDETTA_CLAUDE_PROXY=$CLAUDE_PROXY
# The commit CI built it from and the hash of its sources (sources.sh); empty
# for a local build. Installs use a pulled image only when its sources are theirs.
ARG REVISION=
ARG SOURCES=
LABEL vendetta.claude-proxy=$CLAUDE_PROXY \
      dev.vendetta.sources=$SOURCES \
      org.opencontainers.image.revision=$REVISION \
      org.opencontainers.image.source=https://github.com/vendetta-corp/vendetta
CMD ["/usr/local/bin/vendetta-entrypoint"]

# A VM's image: the sandbox with a kernel, systemd, and the guest agent
# (integrations/sandbox/guest). The VMMs boot its kernel and initrd directly.
FROM scratch AS guest-binaries-context
COPY vendetta-guest /

FROM scratch AS guest-binaries-source
COPY --from=build /src/target/release/vendetta-guest /

FROM guest-binaries-${BINARIES} AS guest-binaries

FROM sandbox AS guest
USER root
WORKDIR /
RUN apt-get update \
 && apt-get install -y --no-install-recommends linux-image-cloud-amd64 systemd-sysv udev dbus \
      systemd-resolved e2fsprogs kmod iproute2 \
 && rm -rf /var/lib/apt/lists/* \
 && find / -xdev -perm /6000 -type f -exec chmod ug-s {} + \
 && systemctl enable systemd-networkd.service systemd-resolved.service \
 && systemctl mask systemd-networkd-wait-online.service
COPY --from=guest-binaries --chown=root:root --chmod=0755 /vendetta-guest /usr/local/sbin/
RUN /usr/local/sbin/vendetta-guest install guest

# A host VM: the guest with rootless Podman, its worker and scheduler as agent's
# units, and a first boot that joins the coordinator. agent's subordinate IDs are
# useradd's: a second line for the same range makes newuidmap refuse every container.
FROM scratch AS host-binaries-context
COPY vendetta-provision-podman /

FROM scratch AS host-binaries-source
COPY --from=build /src/target/release/vendetta-provision-podman /

FROM host-binaries-${BINARIES} AS host-binaries

FROM guest AS host
RUN apt-get update \
 && apt-get install -y --no-install-recommends podman uidmap passt crun fuse-overlayfs \
      dbus-user-session catatonit \
 && rm -rf /var/lib/apt/lists/* \
 && find / -xdev -perm /6000 -type f ! -name newuidmap ! -name newgidmap -exec chmod ug-s {} + \
 && grep -qx 'agent:100000:65536' /etc/subuid && grep -qx 'agent:100000:65536' /etc/subgid
COPY --from=host-binaries --chown=root:root --chmod=0755 /vendetta-provision-podman /usr/local/bin/
RUN /usr/local/sbin/vendetta-guest install host

# The sandbox, what a build with no target makes.
FROM sandbox
