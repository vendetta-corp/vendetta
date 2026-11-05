#!/bin/sh
# A project machine's main process: its tmux and worker. Claude's settings are
# seeded only where missing; the Mod is refreshed on every start.
set -e
: "${MUXSCOPE_MACHINE:?the machine name}"
: "${MUXSCOPE_PROJECT_DIR:?the clone}"
mkdir -p -m 700 "$XDG_RUNTIME_DIR"
mkdir -p "$CLAUDE_CONFIG_DIR" ~/.config/muxscope
socket="/tmp/tmux-$(id -u)/muxscope"
cat > ~/.config/muxscope/config.toml <<CONFIG
[plugins.host-tmux]
socket = "$socket"

[notifications]
hud = false
CONFIG
/usr/bin/python3 - <<'PY'
import json, os
root = os.environ["CLAUDE_CONFIG_DIR"]
def merge(name, update):
    path = os.path.join(root, name)
    try:
        with open(path) as file: data = json.load(file)
    except FileNotFoundError:
        data = {}
    missing = {key: value for key, value in update.items() if key not in data}
    if missing:
        data.update(missing)
        tmp = path + ".tmp"
        with open(tmp, "w") as file: json.dump(data, file, indent=2)
        os.chmod(tmp, 0o600)
        os.replace(tmp, path)
merge("settings.json", {"permissions": {"defaultMode": "bypassPermissions"},
                        "skipDangerousModePermissionPrompt": True})
merge(".claude.json", {"hasCompletedOnboarding": True, "hasSeenAutoDefaultNudge": True})
PY
/usr/local/bin/muxscope install-claude
/usr/bin/tmux -L muxscope has-session -t "=$MUXSCOPE_MACHINE" 2>/dev/null \
    || /usr/bin/tmux -L muxscope new-session -d -s "$MUXSCOPE_MACHINE" -c "$MUXSCOPE_PROJECT_DIR"
exec /usr/local/bin/muxscope notify run
