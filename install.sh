#!/usr/bin/env bash

# Sourceable so installation atomicity can be exercised on explicit fixture paths.
install_binary() (
    set -euo pipefail
    local source="$1" destination="$2" temporary
    temporary="$(mktemp -- "${destination}.tmp.XXXXXXXX")" || return $?
    trap 'rm -f -- "$temporary"' EXIT
    install -m 755 -- "$source" "$temporary" || return $?
    if [[ -f "$destination" && ! -L "$destination" ]] && cmp -s -- "$temporary" "$destination"; then
        chmod 755 -- "$destination" || return $?
        return 0
    fi
    # BSD mv has no -T: a directory there would take the binary inside it.
    if [[ -d "$destination" ]]; then
        printf '%s is a directory\n' "$destination" >&2
        return 1
    fi
    mv -f -- "$temporary" "$destination"
)

# Keep the always-on schedule worker on the newly installed binary. An existing
# unit (and its PATH) is preserved; a new one captures the installer's PATH.
install_schedule_service() (
    set -euo pipefail
    local template="$1" unit_dir="${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user"
    local unit="$unit_dir/vendetta-schedule.service"
    if ! command -v systemctl >/dev/null 2>&1 || ! systemctl --user show-environment >/dev/null 2>&1; then
        printf 'No systemd user manager; start the scheduler with: vendetta schedule start\n'
        return 0
    fi
    if [[ ! -e "$unit" ]]; then
        mkdir -p -- "$unit_dir"
        awk -v line="Environment=\"PATH=${PATH//%/%%}\"" \
            '/^# Provider executables/ { print line; skip = 1; next } skip && /^#/ { next } { skip = 0; print }' \
            "$template" >"$unit"
    fi
    systemctl --user daemon-reload
    systemctl --user enable vendetta-schedule.service >/dev/null
    # Stop a worker started outside the service so the unit can own the lock.
    "$HOME/.local/bin/vendetta" schedule stop >/dev/null || true
    systemctl --user restart vendetta-schedule.service
    printf 'Restarted vendetta-schedule.service on the installed binary.\n'
)

# On macOS, launchd keeps a worker running from login on the installed binary,
# with the installer's PATH for provider executables. The running worker stops
# through its own command first, as systemd's ExecStop does.
install_launch_agent() (
    set -euo pipefail
    local name="$1" agents="$HOME/Library/LaunchAgents" domain
    local label="dev.vendetta.$name"
    local plist="$agents/$label.plist" binary="$HOME/.local/bin/vendetta"
    domain="gui/$(id -u)"
    xml() { sed -e 's/&/\&amp;/g' -e 's/</\&lt;/g' -e 's/>/\&gt;/g' <<<"$1"; }
    mkdir -p -- "$agents"
    cat >"$plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key><string>$label</string>
    <key>ProgramArguments</key>
    <array><string>$(xml "$binary")</string><string>$name</string><string>run</string></array>
    <key>EnvironmentVariables</key>
    <dict><key>PATH</key><string>$(xml "$PATH")</string></dict>
    <key>RunAtLoad</key><true/>
    <key>KeepAlive</key><true/>
    <key>ThrottleInterval</key><integer>5</integer>
    <!-- Agents and tmux servers the worker started outlive it. -->
    <key>AbandonProcessGroup</key><true/>
</dict>
</plist>
PLIST
    "$binary" "$name" stop >/dev/null 2>&1 || true
    launchctl bootout "$domain/$label" >/dev/null 2>&1 || true
    launchctl bootstrap "$domain" "$plist"
    printf 'Started %s on the installed binary.\n' "$label"
)

# Install a Vendetta skill into the shared skills folder and link it for agents
# that read their own; existing entries that are not ours are left alone.
# Claude's vendetta skill is its Mod's folder, which its install writes.
install_skill() (
    set -euo pipefail
    local source="$1" name shared link
    name="$(basename -- "$source")"
    shared="$HOME/.agents/skills/$name"
    mkdir -p -- "$shared"
    install -m 644 -- "$source/SKILL.md" "$shared/SKILL.md"
    for folder in "$HOME/.claude/skills" "$HOME/.codex/skills"; do
        [[ -d "$folder" ]] || continue
        [[ "$name" == vendetta && "$folder" == "$HOME/.claude/skills" ]] && continue
        link="$folder/$name"
        if [[ ! -e "$link" && ! -L "$link" ]]; then
            ln -s -- "$shared" "$link"
        fi
    done
)

# A clicked vendetta:// link opens its agent, unless another handler has the scheme.
install_url_handler() (
    set -euo pipefail
    local binary="$1" desktop=vendetta-open.desktop current
    local applications="${XDG_DATA_HOME:-$HOME/.local/share}/applications"
    if ! command -v xdg-mime >/dev/null 2>&1; then
        printf 'xdg-mime not found; vendetta:// links will not open agents.\n'
        return 0
    fi
    current="$(xdg-mime query default x-scheme-handler/vendetta 2>/dev/null || true)"
    if [[ -n "$current" && "$current" != "$desktop" ]]; then
        return 0
    fi
    mkdir -p -- "$applications"
    printf '%s\n' '[Desktop Entry]' 'Type=Application' 'Name=Vendetta' \
        'Comment=Open the agent a Vendetta link names' "Exec=\"$binary\" open %u" \
        'NoDisplay=true' 'MimeType=x-scheme-handler/vendetta;' >"$applications/$desktop"
    xdg-mime default "$desktop" x-scheme-handler/vendetta
)

# Build the web client and swap it into the folder the app endpoint serves.
# Without Bun the web client is skipped; the native app and Telegram still work.
install_web() (
    set -euo pipefail
    local source="$1" destination="${XDG_DATA_HOME:-$HOME/.local/share}/vendetta/web" staging
    if ! command -v bun >/dev/null 2>&1; then
        printf 'Bun not found; skipping the web client.\n'
        return 0
    fi
    if ! command -v wasm-bindgen >/dev/null 2>&1; then
        printf 'wasm-bindgen not found; skipping the web client (docs/install.md).\n'
        return 0
    fi
    (cd -- "$source" && bun install --frozen-lockfile --ignore-scripts >/dev/null && bun run build >/dev/null)
    mkdir -p -- "$(dirname -- "$destination")"
    staging="$(mktemp -d -- "${destination}.tmp.XXXXXXXX")"
    trap 'rm -rf -- "$staging"' EXIT
    cp -R -- "$source/dist/." "$staging/"
    chmod -R u=rwX,go=rX -- "$staging"
    # Each rename's target is gone first, so mv never moves into a directory.
    rm -rf -- "${destination}.old"
    if [[ -d "$destination" ]]; then
        mv -- "$destination" "${destination}.old"
        mv -- "$staging" "$destination"
        rm -rf -- "${destination}.old"
    else
        mv -- "$staging" "$destination"
    fi
)

# The official apps (docs/marketplace.md) beside the web client; the owner's own,
# in `marketplace/local`, stay.
install_marketplace() (
    set -euo pipefail
    local source="$1" destination="${XDG_DATA_HOME:-$HOME/.local/share}/vendetta/marketplace/vendetta" staging
    mkdir -p -- "$(dirname -- "$destination")"
    staging="$(mktemp -d -- "${destination}.tmp.XXXXXXXX")"
    trap 'rm -rf -- "$staging"' EXIT
    cp -R -- "$source/." "$staging/"
    chmod -R u=rwX,go=rX -- "$staging"
    rm -rf -- "${destination}.old"
    if [[ -d "$destination" ]]; then
        mv -- "$destination" "${destination}.old"
        mv -- "$staging" "$destination"
        rm -rf -- "${destination}.old"
    else
        mv -- "$staging" "$destination"
    fi
)

main() {
    set -euo pipefail
    local project_dir config_path
    project_dir="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
    cd "$project_dir"
    # The commit this install is and its machine image's sources
    # (docs/machines.md): only a clean checkout has them.
    local revision sources
    if revision="$(git rev-parse HEAD 2>/dev/null)" && [[ -z "$(git status --porcelain 2>/dev/null)" ]] \
        && sources="$(sh integrations/machine/sources.sh 2>/dev/null)"; then
        export VENDETTA_REVISION="$revision" VENDETTA_IMAGE_SOURCES="$sources"
    else
        unset VENDETTA_REVISION VENDETTA_IMAGE_SOURCES
    fi
    cargo build --release --locked
    mkdir -p "$HOME/.local/bin" "${XDG_CONFIG_HOME:-$HOME/.config}/vendetta"
    # Codex's hooks run its harness's binary: point them there before
    # `vendetta`, which once ran them, is replaced.
    install_binary target/release/vendetta-harness-codex "$HOME/.local/bin/vendetta-harness-codex"
    "$HOME/.local/bin/vendetta-harness-codex" install \
        || printf 'Skipped the Codex hooks; rerun `vendetta install codex` once Codex is installed.\n' >&2
    # A Claude Mod starts its helper from the binary its host.js names; the
    # Mod reinstalled names the harness's, before `vendetta` is replaced.
    install_binary target/release/vendetta-harness-claude "$HOME/.local/bin/vendetta-harness-claude"
    "$HOME/.local/bin/vendetta-harness-claude" install \
        || printf 'Skipped the Claude Mod; rerun `vendetta install claude` once Claude Code is installed.\n' >&2
    install_binary target/release/vendetta "$HOME/.local/bin/vendetta"
    ln -sfn vendetta "$HOME/.local/bin/vt"
    install_binary target/release/vendetta-tui "$HOME/.local/bin/vendetta-tui"
    install_binary target/release/vendetta-app "$HOME/.local/bin/vendetta-app"
    install_binary target/release/vendetta-telegram "$HOME/.local/bin/vendetta-telegram"
    install_binary target/release/vendetta-discord "$HOME/.local/bin/vendetta-discord"
    install_binary target/release/vendetta-hud-kitty "$HOME/.local/bin/vendetta-hud-kitty"
    install_binary target/release/vendetta-host-tmux "$HOME/.local/bin/vendetta-host-tmux"
    install_binary target/release/vendetta-host-kitty "$HOME/.local/bin/vendetta-host-kitty"
    install_binary target/release/vendetta-provision-docker "$HOME/.local/bin/vendetta-provision-docker"
    install_binary target/release/vendetta-provision-podman "$HOME/.local/bin/vendetta-provision-podman"
    install_binary target/release/vendetta-provision-ssh "$HOME/.local/bin/vendetta-provision-ssh"
    install_binary target/release/vendetta-shortcuts "$HOME/.local/bin/vendetta-shortcuts"
    install_binary target/release/vendetta-dictation "$HOME/.local/bin/vendetta-dictation"
    install_binary target/release/vendetta-webhooks "$HOME/.local/bin/vendetta-webhooks"
    install_binary target/release/vendetta-ntfy "$HOME/.local/bin/vendetta-ntfy"
    install_binary target/release/vendetta-desktop-alerts "$HOME/.local/bin/vendetta-desktop-alerts"
    install_binary target/release/vendetta-speech "$HOME/.local/bin/vendetta-speech"
    install_binary target/release/vendetta-personal-hub "$HOME/.local/bin/vendetta-personal-hub"
    install_binary target/release/vendetta-claude-proxy "$HOME/.local/bin/vendetta-claude-proxy"
    install_binary target/release/vendetta-git-proxy "$HOME/.local/bin/vendetta-git-proxy"
    install_binary target/release/vendetta-tailscale "$HOME/.local/bin/vendetta-tailscale"
    install_binary target/release/vendetta-github "$HOME/.local/bin/vendetta-github"
    install_binary target/release/vendetta-dashboard "$HOME/.local/bin/vendetta-dashboard"
    install_binary target/release/vendetta-diff "$HOME/.local/bin/vendetta-diff"
    install_binary target/release/vendetta-apps "$HOME/.local/bin/vendetta-apps"
    install_binary target/release/vendetta-proton-pass "$HOME/.local/bin/vendetta-proton-pass"
    install_binary target/release/vendetta-forges "$HOME/.local/bin/vendetta-forges"
    install_binary target/release/vendetta-harness-gemini "$HOME/.local/bin/vendetta-harness-gemini"
    install_binary target/release/vendetta-harness-aider "$HOME/.local/bin/vendetta-harness-aider"
    install_binary target/release/vendetta-harness-opencode "$HOME/.local/bin/vendetta-harness-opencode"
    install_binary target/release/vendetta-harness-omp "$HOME/.local/bin/vendetta-harness-omp"
    if [[ "$(uname -s)" == Darwin ]]; then
        # The macOS HUD draws through the Vendetta app; this is its core.
        cargo build --release --locked -p vendetta-hud
        install_binary target/release/vendetta-hud "$HOME/.local/bin/vendetta-hud"
    # The Hyprland dictation frontend and HUD need GTK 4 and gtk4-layer-shell.
    elif pkg-config --exists gtk4 gtk4-layer-shell-0 2>/dev/null; then
        local desktop
        for desktop in dictation-hyprland hud; do
            cargo build --release --locked -p "vendetta-$desktop"
            install_binary "target/release/vendetta-$desktop" "$HOME/.local/bin/vendetta-$desktop"
        done
    fi
    install -m 755 integrations/master-autostart "$HOME/.local/bin/vendetta-master-autostart"
    if [[ "$(uname -s)" == Darwin ]]; then
        install_launch_agent notify
        install_launch_agent schedule
    else
        install_schedule_service integrations/vendetta-schedule.service
        install_url_handler "$HOME/.local/bin/vendetta"
    fi
    install_skill integrations/skills/vendetta
    install_skill integrations/skills/vendetta-pages
    install_skill integrations/skills/vendetta-alerts
    install_web web
    install_marketplace marketplace
    config_path="${XDG_CONFIG_HOME:-$HOME/.config}/vendetta/config.toml"
    if [ ! -e "$config_path" ]; then
        install -m 644 config.example.toml "$config_path"
    fi
    local prompt
    for prompt in master-prompt.md manager-prompt.md; do
        prompt_path="${XDG_CONFIG_HOME:-$HOME/.config}/vendetta/$prompt"
        if [ ! -e "$prompt_path" ]; then
            install -m 644 "integrations/$prompt" "$prompt_path"
        fi
    done
    # Providers are optional: one that is missing or too old must not stop the rest.
    local integration
    while read -r integration; do
        # shellcheck disable=SC2086 # "install gemini" is a command and its argument.
        "$HOME/.local/bin/vendetta" $integration || printf 'Skipped %s; rerun `vendetta %s` once that provider is installed.\n' "$integration" "$integration" >&2
    done < <(integrations)
    printf 'Installed vendetta. Start its worker with `vendetta notify start`, and set up your terminal: %s/docs/terminals.md\n' "$project_dir"
}

# The vendetta commands that install each provider's integration, one per line.
integrations() {
    printf '%s\n' "install codex" "install omp" "install opencode" "install gemini" "install aider"
}

if [[ "${BASH_SOURCE[0]}" == "$0" ]]; then
    main "$@"
fi
