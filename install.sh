#!/usr/bin/env bash
set -euo pipefail
project_dir="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
cd "$project_dir"
cargo build --release --locked
mkdir -p "$HOME/.local/bin" "${XDG_CONFIG_HOME:-$HOME/.config}/muxscope"
install -m 755 target/release/muxscope "$HOME/.local/bin/muxscope"
install -m 755 integrations/muxscope-aider "$HOME/.local/bin/muxscope-aider"
config_path="${XDG_CONFIG_HOME:-$HOME/.config}/muxscope/config.toml"
if [ ! -e "$config_path" ]; then
    install -m 644 config.example.toml "$config_path"
fi
"$HOME/.local/bin/muxscope" install-hooks
"$HOME/.local/bin/muxscope" install-omp
"$HOME/.local/bin/muxscope" install-claude
"$HOME/.local/bin/muxscope" install-opencode
"$HOME/.local/bin/muxscope" install-gemini
printf 'Installed muxscope. Add the binding from %s/integrations/tmux.conf to your tmux config.\n' "$project_dir"
