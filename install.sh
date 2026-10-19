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

main() {
    set -euo pipefail
    local project_dir config_path
    project_dir="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
    cd "$project_dir"
    cargo build --release --locked
    mkdir -p "$HOME/.local/bin" "${XDG_CONFIG_HOME:-$HOME/.config}/muxscope"
    install_binary target/release/muxscope "$HOME/.local/bin/muxscope"
    install -m 755 integrations/muxscope-aider "$HOME/.local/bin/muxscope-aider"
    install -m 755 integrations/claude-master "$HOME/.local/bin/claude-master"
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
