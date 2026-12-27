# A Vendetta project sandbox. Two ways to get its programs:
# - `vendetta sandbox image build --local` copies this install's vendetta and
#   vendetta-terminal-tmux, vendetta-diff and vendetta-apps (whose `vendetta diff` and
#   `vendetta apps` ask the host), vendetta-harness-claude (the Claude Mod's
#   helper), vendetta-harness-omp (omp's harness and extension), and vendetta-harness-codex
#   and vendetta-harness-agy (Codex's and agy's harnesses) into the build
#   context, and names it the `binaries`, `guest-binaries`, and `host-binaries`
#   contexts (`--build-context binaries=CONTEXT`), which take those stages' place:
#   no layer of their own, so no cached one is reused.
# - CI (.github/workflows/sandbox-image.yml) builds them from the commit
#   (REVISION=<commit>, SOURCES=<sources.sh's hash>) and publishes the image, tagged with that hash.
# Both pass UID, GID, CLAUDE_VERSION, and the CLAUDE_PROXY arguments as needed.
# Only the stages a build uses are built (BuildKit, Buildah).
# `--target guest` and `--target host` build the VM images (docs/dev/plans/vms.md); their
# context adds vendetta-guest, and the host's vendetta-provision-podman. With no target,
# the last stage is the sandbox.
FROM docker.io/library/rust:1.99.1-slim-trixie AS build
ARG REVISION=
WORKDIR /src
COPY . .
RUN test -n "$REVISION" \
 && VENDETTA_REVISION="$REVISION" cargo build --release --locked -p vendetta -p vendetta-terminal-tmux -p vendetta-diff -p vendetta-apps -p vendetta-harness-claude -p vendetta-harness-omp -p vendetta-harness-codex -p vendetta-harness-agy \
      -p vendetta-vm -p vendetta-provision-podman

FROM scratch AS binaries
COPY --from=build /src/target/release/vendetta /src/target/release/vendetta-terminal-tmux /src/target/release/vendetta-diff /src/target/release/vendetta-apps /src/target/release/vendetta-harness-claude /src/target/release/vendetta-harness-omp /src/target/release/vendetta-harness-codex /src/target/release/vendetta-harness-agy /

# Fedora bootc: one base for the sandbox, the VM images, and the machine image.
FROM quay.io/fedora/fedora-bootc:45 AS sandbox
ARG UID=1000
ARG GID=1000
ARG CLAUDE_VERSION=2.1.356
# omp, pinned by version and checksum, per architecture.
ARG OMP_VERSION=18.12.6
ARG OMP_SHA256_AMD64=85d9daf3a05fc76e8cd425ae1904eb576af8d21cc85fcf4690742626e07ccfa4
ARG OMP_SHA256_ARM64=eee8e586274cef2e725c218b2b28b48ca9965d46dd58f60998cb347eca4ad0cf
# Codex and agy (Antigravity), likewise (#342, #350).
ARG CODEX_VERSION=0.153.4
ARG CODEX_SHA256_AMD64=f479424eca092484dc40d87ae28c44f4cc40234a60045d6131e493800d814a30
ARG CODEX_SHA256_ARM64=5cda6182bd94c3a30f2eb63a495489ebf7f691fddb14d70f48c6c1a5071b6cde
ARG AGY_VERSION=1.5.27
ARG AGY_SHA256_AMD64=7265b9b1ce68fce4e5b29e12bcfbb2c67a04c675d5b1f7698ed6d693e93422d2
ARG AGY_SHA256_ARM64=bd48b7c4d813475221540ed0dc6e1b7bdc5403f7a7542dab0a7f420bd44ae54d
# How Claude reaches the admin's Claude proxy (docs/sandboxes.md): socket mode,
# or a dummy token on a forwarder inside the sandbox.
ARG CLAUDE_PROXY=socket
ARG CLAUDE_PROXY_SOCKET=/run/vendetta-link/claude/claude.sock
ARG CLAUDE_PROXY_BASE=http://localhost
ARG CLAUDE_PROXY_PLACEHOLDER=ssh-placeholder
# /home is a folder of the container's, not bootc's link to var/home: Vendetta refuses
# private paths through a link. The host stage moves it back.
# No root for agents: they run with bypassPermissions. Every setuid and setgid bit and
# file capability goes (sudo, su, pkexec, newuidmap), and agent gets no subordinate IDs.
# From xvfb on: what Playwright's `install-deps chromium` installs (its Debian list, in
# Fedora's names), so agents' own Chromium runs; browsers stay in ~/.local/share.
# A mirror that stalls mid-download fails dnf's metadata fetch without trying another:
# the metadata is fetched again, from the mirrors the metalink picks then.
RUN for try in 1 2 3 4; do dnf -y makecache && break; [ "$try" = 4 ] && exit 1; sleep 10; done \
 && dnf -y install --setopt=install_weak_deps=False ca-certificates curl git tmux procps-ng less python3 \
      xz unzip google-noto-sans-fonts google-noto-serif-fonts dejavu-sans-fonts dejavu-sans-mono-fonts \
      xorg-x11-server-Xvfb google-noto-color-emoji-fonts unifont-fonts fontconfig freetype \
      xorg-x11-fonts-Type1 liberation-fonts ipa-gothic-fonts wqy-zenhei-fonts thai-scalable-loma-fonts \
      gnu-free-sans-fonts gnu-free-serif-fonts gnu-free-mono-fonts \
      alsa-lib at-spi2-atk atk at-spi2-core cairo cups-libs dbus-libs libdrm mesa-libgbm glib2 nspr nss \
      pango libX11 libxcb libXcomposite libXdamage libXext libXfixes libxkbcommon libXrandr \
 && dnf clean all && rm -rf /var/cache/* /var/log/dnf5.log* \
 && find / -xdev -path /sysroot -prune -o -perm /6000 -type f -exec chmod ug-s {} + \
 && getcap -r /usr 2>/dev/null | cut -d' ' -f1 | xargs -r -n1 setcap -r \
 && rm /home && mkdir -m 0755 /home \
 && groupadd -g $GID agent && useradd -m -d /home/agent -u $UID -g $GID -s /bin/bash agent \
 && sed -i '/^agent:/d' /etc/subuid /etc/subgid
# Every download retries, and one that stalls (under 1 KB/s for 30 s) fails and is tried
# again: curl alone waits on a stalled connection for good. CURL_OPTS for this file's own
# curl calls, a ~/.curlrc while Claude's installer runs its own.
ARG CURL_OPTS="--retry 5 --retry-connrefused --connect-timeout 30 --speed-limit 1024 --speed-time 30"
# Claude Code, installed as the agent, then copied where only root can change it.
USER agent
RUN printf 'retry = 5\nretry-connrefused\nconnect-timeout = 30\nspeed-limit = 1024\nspeed-time = 30\n' > ~/.curlrc \
 && curl $CURL_OPTS -fsSL https://claude.ai/install.sh | bash -s "$CLAUDE_VERSION" \
 && rm ~/.curlrc \
 && cp -L /home/agent/.local/bin/claude /tmp/claude
USER root
RUN install -o root -g root -m 0755 /tmp/claude /usr/local/bin/claude && rm /tmp/claude \
 && rm -rf /home/agent/.local/bin /home/agent/.local/share/claude
# omp, root's as Claude is.
RUN arch="$(uname -m)" \
 && case "$arch" in x86_64) asset=x64 sum="$OMP_SHA256_AMD64" ;; aarch64) asset=arm64 sum="$OMP_SHA256_ARM64" ;; \
      *) echo "no omp for $arch" >&2; exit 1 ;; esac \
 && curl $CURL_OPTS -fsSL -o /tmp/omp "https://github.com/can1357/oh-my-pi/releases/download/v$OMP_VERSION/omp-linux-$asset" \
 && echo "$sum  /tmp/omp" | sha256sum -c - \
 && install -o root -g root -m 0755 /tmp/omp /usr/local/bin/omp && rm /tmp/omp
# Codex and agy, root's too.
RUN arch=$(uname -m) \
 && case "$arch" in x86_64) codex=x86_64 codex_sum="$CODEX_SHA256_AMD64" agy=x64 agy_sum="$AGY_SHA256_AMD64" ;; \
      aarch64) codex=aarch64 codex_sum="$CODEX_SHA256_ARM64" agy=arm64 agy_sum="$AGY_SHA256_ARM64" ;; \
      *) echo "no Codex or agy for $arch" >&2; exit 1 ;; esac \
 && curl $CURL_OPTS -fsSL -o /tmp/codex.tar.gz "https://github.com/openai/codex/releases/download/rust-v$CODEX_VERSION/codex-$codex-unknown-linux-musl.tar.gz" \
 && echo "$codex_sum  /tmp/codex.tar.gz" | sha256sum -c - \
 && tar -xzf /tmp/codex.tar.gz -C /tmp \
 && install -o root -g root -m 0755 "/tmp/codex-$codex-unknown-linux-musl" /usr/local/bin/codex \
 && curl $CURL_OPTS -fsSL -o /tmp/agy.tar.gz "https://github.com/google-antigravity/antigravity-cli/releases/download/$AGY_VERSION/agy_cli_linux_$agy.tar.gz" \
 && echo "$agy_sum  /tmp/agy.tar.gz" | sha256sum -c - \
 && tar -xzf /tmp/agy.tar.gz -C /tmp \
 && install -o root -g root -m 0755 /tmp/antigravity /usr/local/bin/agy \
 && rm -f /tmp/codex.tar.gz "/tmp/codex-$codex-unknown-linux-musl" /tmp/agy.tar.gz /tmp/antigravity
# Git to the admin's git hosts goes through the admin's git proxy, by the
# gitconfig beside its socket (docs/sandboxes.md); git skips a missing include.
RUN git config --system include.path /run/vendetta-git/gitconfig \
 && git config --system --add include.path /run/vendetta-providers/gitconfig
# Vendetta's own programs, root's: an agent cannot replace what the next start runs.
COPY --from=binaries --chown=root:root --chmod=0755 /vendetta /vendetta-terminal-tmux /vendetta-diff /vendetta-apps /vendetta-harness-claude /vendetta-harness-omp /vendetta-harness-codex /vendetta-harness-agy /usr/local/bin/
COPY --chown=root:root --chmod=0755 integrations/sandbox/entrypoint.sh /usr/local/bin/vendetta-entrypoint
# The admin's proxy sockets, which the host's link serves here (docs/sandboxes.md).
RUN install -d -o agent -g agent -m 0700 /run/vendetta-link
USER agent
WORKDIR /home/agent
# ~/.local/share is a volume: tools agents install for their own MCP servers
# (uv, pipx, npm) and Playwright's browsers stay across recreate, as their Claude config does.
# So do ~/.gitconfig and ~/projects, links into it (the entrypoint makes the folder);
# ~/.gemini, agy's folder, and CODEX_HOME are in the state volume.
ENV PATH=/usr/local/bin:/usr/bin:/bin:/home/agent/.local/share/bin:/home/agent/.local/share/npm/bin \
    LANG=C.UTF-8 \
    npm_config_prefix=/home/agent/.local/share/npm \
    UV_TOOL_DIR=/home/agent/.local/share/uv/tools \
    UV_TOOL_BIN_DIR=/home/agent/.local/share/bin \
    PIPX_HOME=/home/agent/.local/share/pipx \
    PIPX_BIN_DIR=/home/agent/.local/share/bin \
    PLAYWRIGHT_BROWSERS_PATH=/home/agent/.local/share/ms-playwright \
    CLAUDE_CONFIG_DIR=/home/agent/.claude \
    PI_CODING_AGENT_DIR=/home/agent/.local/state/omp/agent \
    CODEX_HOME=/home/agent/.local/state/codex \
    XDG_STATE_HOME=/home/agent/.local/state \
    XDG_RUNTIME_DIR=/tmp/runtime-agent \
    DISABLE_AUTOUPDATER=1
RUN /usr/local/bin/claude --version && /usr/local/bin/omp --version \
 && /usr/local/bin/codex --version && /usr/local/bin/agy --version \
 && ln -s .local/state/gemini /home/agent/.gemini \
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

# A VM's image: the sandbox booting the base's kernel and systemd, with the guest agent
# (integrations/sandbox/guest). The VMMs boot its kernel and initramfs directly.
FROM scratch AS guest-binaries
COPY --from=build /src/target/release/vendetta-guest /

FROM sandbox AS guest
USER root
WORKDIR /
# The base has the kernel, systemd, udev, NetworkManager (DHCP from passt), and resolved.
# A sandbox VM is reached through the guest agent alone. bootc's own units run only on
# an ostree boot: a direct-boot VM has no bootloader or deployment to update.
RUN systemctl disable sshd.service \
 && for unit in bootloader-update.service bootc-fetch-apply-updates.service rpm-ostree-countme.service; do \
      mkdir -p "/etc/systemd/system/$unit.d" \
      && printf '[Unit]\nConditionPathExists=/run/ostree-booted\n' > "/etc/systemd/system/$unit.d/ostree.conf"; \
    done
COPY --from=guest-binaries --chown=root:root --chmod=0755 /vendetta-guest /usr/local/sbin/
RUN /usr/local/sbin/vendetta-guest install guest

# A host VM: the guest with rootless Podman, its worker and scheduler as agent's
# units, and a first boot that joins the coordinator.
FROM scratch AS host-binaries
COPY --from=build /src/target/release/vendetta-provision-podman /

FROM guest AS host
# Podman, crun, passt, and fuse-overlayfs are the base's. Rootless Podman needs agent's
# subordinate IDs and newuidmap's capabilities, which the sandbox stage took away.
# A bootc system keeps homes in /var: agent's is /var/home/agent itself (as Fedora Atomic's
# users' are), so no path of the worker goes through the /home link.
RUN mkdir -p /var/home && mv /home/agent /var/home/agent && rmdir /home && ln -s var/home /home \
 && usermod -d /var/home/agent agent \
 && usermod --add-subuids 100000-165535 --add-subgids 100000-165535 agent \
 && setcap cap_setuid=ep /usr/bin/newuidmap && setcap cap_setgid=ep /usr/bin/newgidmap
COPY --from=host-binaries --chown=root:root --chmod=0755 /vendetta-provision-podman /usr/local/bin/
RUN /usr/local/sbin/vendetta-guest install host

# The sandbox, what a build with no target makes.
FROM sandbox
