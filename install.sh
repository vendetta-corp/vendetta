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
    mv -fT -- "$temporary" "$destination"
)

# Keep the always-on schedule worker on the newly installed binary. An existing
# unit (and its PATH) is preserved; a new one captures the installer's PATH.
install_schedule_service() (
    set -euo pipefail
    local template="$1" unit_dir="${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user"
    local unit="$unit_dir/muxscope-schedule.service"
    if ! command -v systemctl >/dev/null 2>&1 || ! systemctl --user show-environment >/dev/null 2>&1; then
        printf 'No systemd user manager; start the scheduler with: muxscope schedule start\n'
        return 0
    fi
    if [[ ! -e "$unit" ]]; then
        mkdir -p -- "$unit_dir"
        awk -v line="Environment=\"PATH=${PATH//%/%%}\"" \
            '/^# Provider executables/ { print line; skip = 1; next } skip && /^#/ { next } { skip = 0; print }' \
            "$template" >"$unit"
    fi
    systemctl --user daemon-reload
    systemctl --user enable muxscope-schedule.service >/dev/null
    # Stop a worker started outside the service so the unit can own the lock.
    "$HOME/.local/bin/muxscope" schedule stop >/dev/null || true
    systemctl --user restart muxscope-schedule.service
    printf 'Restarted muxscope-schedule.service on the installed binary.\n'
)

# Install a Muxscope skill into the shared skills folder and link it for agents
# that read their own; existing entries that are not ours are left alone.
install_skill() (
    set -euo pipefail
    local source="$1" name shared link
    name="$(basename -- "$source")"
    shared="$HOME/.agents/skills/$name"
    mkdir -p -- "$shared"
    install -m 644 -- "$source/SKILL.md" "$shared/SKILL.md"
    for folder in "$HOME/.claude/skills" "$HOME/.codex/skills"; do
        [[ -d "$folder" ]] || continue
        link="$folder/$name"
        if [[ ! -e "$link" && ! -L "$link" ]]; then
            ln -s -- "$shared" "$link"
        fi
    done
)

# Build the web client and swap it into the folder the app endpoint serves.
# Without Bun the web client is skipped; the native app and Telegram still work.
install_web() (
    set -euo pipefail
    local source="$1" destination="${XDG_DATA_HOME:-$HOME/.local/share}/muxscope/web" staging
    if ! command -v bun >/dev/null 2>&1; then
        printf 'Bun not found; skipping the web client.\n'
        return 0
    fi
    (cd -- "$source" && bun install --frozen-lockfile --ignore-scripts >/dev/null && bun run build >/dev/null)
    mkdir -p -- "$(dirname -- "$destination")"
    staging="$(mktemp -d -- "${destination}.tmp.XXXXXXXX")"
    trap 'rm -rf -- "$staging"' EXIT
    cp -R -- "$source/dist/." "$staging/"
    chmod -R u=rwX,go=rX -- "$staging"
    if [[ -d "$destination" ]]; then
        mv -T -- "$destination" "${destination}.old"
        mv -T -- "$staging" "$destination"
        rm -rf -- "${destination}.old"
    else
        mv -T -- "$staging" "$destination"
    fi
)

main() {
    set -euo pipefail
    local project_dir config_path
    project_dir="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
    cd "$project_dir"
    cargo build --release --locked
    mkdir -p "$HOME/.local/bin" "${XDG_CONFIG_HOME:-$HOME/.config}/muxscope"
    install_binary target/release/muxscope "$HOME/.local/bin/muxscope"
    install_binary target/release/muxscope-messaging "$HOME/.local/bin/muxscope-messaging"
    install_binary target/release/muxscope-hud "$HOME/.local/bin/muxscope-hud"
    install_binary target/release/muxscope-tabs "$HOME/.local/bin/muxscope-tabs"
    install_binary target/release/muxscope-dictation "$HOME/.local/bin/muxscope-dictation"
    # The Hyprland dictation frontend and panels need GTK 4 and gtk4-layer-shell.
    if pkg-config --exists gtk4 gtk4-layer-shell-0 2>/dev/null; then
        local hyprland
        for hyprland in dictation-hyprland hud-hyprland todo-hyprland; do
            cargo build --release --locked -p "muxscope-$hyprland"
            install_binary "target/release/muxscope-$hyprland" "$HOME/.local/bin/muxscope-$hyprland"
        done
    fi
    install -m 755 integrations/muxscope-aider "$HOME/.local/bin/muxscope-aider"
    install -m 755 integrations/claude-master "$HOME/.local/bin/claude-master"
    install_schedule_service integrations/muxscope-schedule.service
    install_skill integrations/skills/muxscope-pages
    install_web web
    config_path="${XDG_CONFIG_HOME:-$HOME/.config}/muxscope/config.toml"
    if [ ! -e "$config_path" ]; then
        install -m 644 config.example.toml "$config_path"
    fi
    prompt_path="${XDG_CONFIG_HOME:-$HOME/.config}/muxscope/master-prompt.md"
    if [ ! -e "$prompt_path" ]; then
        install -m 644 integrations/master-prompt.md "$prompt_path"
    fi
    "$HOME/.local/bin/muxscope" install-master-mcp
    "$HOME/.local/bin/muxscope" install-hooks
    "$HOME/.local/bin/muxscope" install-omp
    "$HOME/.local/bin/muxscope" install-claude
    "$HOME/.local/bin/muxscope" install-opencode
    "$HOME/.local/bin/muxscope" install-gemini
    printf 'Installed muxscope. Add the binding from %s/integrations/tmux.conf to your tmux config.\n' "$project_dir"
}

if [[ "${BASH_SOURCE[0]}" == "$0" ]]; then
    main "$@"
fi
