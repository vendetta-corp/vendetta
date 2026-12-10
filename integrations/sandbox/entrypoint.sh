#!/bin/sh
# A project sandbox's main process: its tmux, worker, and scheduler. Claude's
# settings are seeded only where missing; the Mod, omp's extension, and Codex's
# and agy's hooks are refreshed on every start.
set -e
: "${VENDETTA_SANDBOX:?the sandbox name}"
: "${VENDETTA_PROJECT_DIR:?the clone}"
mkdir -p -m 700 "$XDG_RUNTIME_DIR"
mkdir -p "$CLAUDE_CONFIG_DIR" ~/.config/vendetta ~/.local/share/projects
socket="/tmp/tmux-$(id -u)/vendetta"
cat > ~/.config/vendetta/config.toml <<CONFIG
[plugins.terminal-tmux]
socket = "$socket"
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
/usr/local/bin/vendetta install claude
# omp's extension, in its folder in the state volume (PI_CODING_AGENT_DIR).
/usr/local/bin/vendetta install omp
# Codex's hooks in CODEX_HOME and agy's plugin in ~/.gemini, both in the state volume.
mkdir -p "$CODEX_HOME" ~/.local/state/gemini
/usr/local/bin/vendetta install codex
# Codex asks to trust a folder, and to update, before it starts: the clone is
# trusted and the pinned Codex never offers an update, where not set already.
/usr/bin/python3 - <<'PY'
import json, os, tomllib
path = os.path.join(os.environ["CODEX_HOME"], "config.toml")
clone = os.environ["VENDETTA_PROJECT_DIR"]
try:
    with open(path, "rb") as file: text = file.read().decode()
except FileNotFoundError:
    text = ""
data = tomllib.loads(text)
if "check_for_update_on_startup" not in data:
    text = "check_for_update_on_startup = false\n" + text
if clone not in data.get("projects", {}):
    text += f'\n[projects.{json.dumps(clone)}]\ntrust_level = "trusted"\n'
tmp = path + ".tmp"
with open(tmp, "w") as file: file.write(text)
os.replace(tmp, path)
PY
/usr/local/bin/vendetta install agy
# agy asks for a color scheme on its first start: the terminal's, where not set.
/usr/bin/python3 - <<'PY'
import json, os
path = os.path.expanduser("~/.gemini/antigravity-cli/settings.json")
try:
    with open(path) as file: data = json.load(file)
except FileNotFoundError:
    data = {}
if "colorScheme" not in data:
    data["colorScheme"] = "terminal"
    os.makedirs(os.path.dirname(path), exist_ok=True)
    tmp = path + ".tmp"
    with open(tmp, "w") as file: json.dump(data, file, indent=2)
    os.replace(tmp, path)
PY
# Claude's login is the admin's, through the proxy: a credentials file here
# would be adopted on a 401, so none stays. A sandbox of an instance with its
# own account ("own") keeps its /login.
case "${VENDETTA_CLAUDE_PROXY:-socket}" in
    own) ;;
    token)
        rm -f "$CLAUDE_CONFIG_DIR/.credentials.json"
        (while :; do /usr/local/bin/vendetta claude-forward; sleep 1; done) &
        ;;
    *) rm -f "$CLAUDE_CONFIG_DIR/.credentials.json" ;;
esac
/usr/bin/tmux -L vendetta has-session -t "=$VENDETTA_SANDBOX" 2>/dev/null \
    || /usr/bin/tmux -L vendetta new-session -d -s "$VENDETTA_SANDBOX" -c "$VENDETTA_PROJECT_DIR"
# Its schedules, which its agents add here: its own scheduler beside its worker,
# as the host's unit runs one, started again whenever it exits. Their state is
# in the state volume, so a recreate keeps them; a one-time run missed while the
# sandbox was down runs once on start.
(while :; do /usr/local/bin/vendetta schedule run >/dev/null 2>&1; sleep 5; done) &
exec /usr/local/bin/vendetta notify run
