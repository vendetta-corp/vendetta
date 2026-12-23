#!/usr/bin/env python3
"""Tests scripts/deploy/: a dry-run round against a fake [deploy] config and git repo; then for real, with
stand-ins on PATH, the steps that go on after a round (agent_after.sh, tf_after.sh, ios_after.sh,
people_after.sh), round.sh's steps that reach every host, and its checks. `ssh` runs the script it is given
in a folder that plays the Mac. No real hosts, no logins, no network, and never this host's own vendetta."""

import fcntl
import json
import os
import re
import select
import shutil
import signal
import subprocess
import sys
import tempfile
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SCRIPTS = ROOT / "scripts" / "deploy"


def run(cmd: list[str], **kwargs) -> subprocess.CompletedProcess[str]:
    return subprocess.run(cmd, text=True, capture_output=True, **kwargs)


def git(cwd: Path, *args: str) -> str:
    res = run(["git", "-C", str(cwd), *args])
    if res.returncode != 0:
        raise AssertionError(f"git {' '.join(args)} failed: {res.stderr}")
    return res.stdout.strip()


# Each stand-in reads its orders from files in $T.
STAND_INS = {
    "ssh": """
echo "$*" >> "$T/ssh.calls"
[ ! -e "$T/ssh.fails" ] || { echo "ssh: no route to host" >&2; exit 255; }
# As the real one, it reads its input to the end unless told not to.
[[ " $* " == *" -n "* || "$*" == *"bash -s"* ]] || cat >/dev/null
[[ "$*" != *"coordinator workers"* ]] || exec vendetta coordinator workers
[[ "$*" == *"bash -s"* ]] || { [[ "$*" != *"wc -l"* ]] || echo 1; exit; }
echo "${SSH_AUTH_SOCK:-}" > "$T/ssh.agent"
if [ -e "$T/lost" ]; then
    # The connection goes once the script has done its work there.
    [ "$(cat "$T/lost")" = before ] || HOME="$T/mac" PATH="$T/mac/.local/bin:/usr/bin:/bin" bash -s
    [ "$(cat "$T/lost")" = late ] && exit 124  # as `timeout` does at the limit
    exit 255
fi
echo $$ > "$T/shell.pid"
call="$*"
HOME="$T/mac" PATH="$T/mac/.local/bin:/usr/bin:/bin:/sshd-only" exec env -u XDG_RUNTIME_DIR bash -c "exec bash -s${call#*bash -s}"
""",
    # Runs the unit to its end, so a test needs no waiting; a name already taken is refused.
    "systemd-run": """
echo "$*" >> "$T/units.calls"
[[ " $* " == *" --scope "* ]] || for v in SSH_AUTH_SOCK DEPLOY_AGENT; do [[ " $* " == *" --setenv=$v"* ]] || unset "$v"; done
while [[ "$1" == -* ]]; do
    case "$1" in --unit=*) unit="${1#--unit=}";; -p) shift;; esac
    shift
done
mkdir "$T/units/$unit" 2>/dev/null || { echo "Unit $unit.service was already loaded" >&2; exit 1; }
trap 'rmdir "$T/units/$unit"' EXIT
"$@" || true
""",
    "vendetta": """
case "$1 $2" in
    "coordinator workers") printf '{"workers":[{"id":"w1","state":"%s","revision":"%s"}]}' \
        "$([ -e "$T/down" ] && echo unreachable || echo linked)" "$(cat "$T/revision")" ;;
    "agent key") echo round-key ;;
    "notify status") [ ! -e "$T/down" ] || exit 1; echo "Notification worker running (PID 1)" ;;
    "agent list")
        # What each look finds, from $T/turns; the last stays.
        if [ -s "$T/turns" ]; then
            mapfile -t turns < "$T/turns"; echo "${turns[0]}" > "$T/turn"
            for turn in "${turns[@]:1}"; do echo "$turn"; done > "$T/turns"
        fi
        turn=""; [ ! -e "$T/turn" ] || turn=$(<"$T/turn")
        [ ! -e "$T/down" ] && [ "${turn:-busy}" = busy ] || { echo "no answer in time" >&2; exit 1; }
        cat "$T/agents.json" ;;
    "agent create")
        while [ $# -gt 0 ]; do case "$1" in --name) name="$2";; --prompt) prompt="$2";; esac; shift; done
        printf '{"agents":[{"title":"%s","conversation_key":"k1","state":"idle"}]}' "$name" > "$T/agents.json"
        sed -n '/^```bash$/,/^```$/{//!p}' <<<"$prompt" > "$T/agent.script"
        HOME="$T/mac" PATH="$T/mac/.local/bin:/usr/bin:/bin" bash "$T/agent.script" </dev/null > "$T/agent.out" 2>&1 || true
        python3 -c 'import json, sys
prompt, out = (open(f).read() for f in sys.argv[1:3])
said = [{"owner": True, "text": prompt}, {"owner": False, "text": "```\\n" + "".join(out.splitlines(True)[-20:]) + "```"}]
for n, file in enumerate(sys.argv[3:], 1): json.dump({"messages": said[:n]}, open(file, "w"))' \
            "$T/agent.script" "$T/agent.out" "$T/prompt.json" "$T/reply.json"
        echo 0 > "$T/reads" ;;
    # The script has run, but its agent replies only from the second look on; until then it counts as running.
    "agent transcript")
        n=$(($(<"$T/reads") + 1)); echo $n > "$T/reads"
        [ $n -gt 1 ] && echo "$(<"$T/reply.json")" || echo "$(<"$T/prompt.json")" ;;
    "agent delete") [ "$(<"$T/reads")" -gt 1 ] || echo "$3" >> "$T/deleted-early" ;;
    "alert --sound") [ ${#4} -le 300 ] || exit 1; echo "$VENDETTA_AGENT: $4" >> "$T/alerts" ;;
    "people update") exit 1 ;;
    "secret exec")
        while [ "$1" != -- ]; do shift; done; shift
        case "$*" in
            *testflight-upload.py*) "$@" ;;
            *filter?version?*) [ ! -e "$T/asc.fails" ] || exit 1; echo '{"data":[{"attributes":{"version":"8","processingState":"VALID"}}]}' ;;
            *) echo '{"data":[{"attributes":{"version":"7"}}]}' ;;
        esac ;;
esac
""",
    "sleep": "",
    # Ends every wait of a script after two looks, or as many as the test says.
    "seq": 'most=2; [ ! -e "$T/looks" ] || most=$(<"$T/looks"); for ((i = $1; i <= $2 && i <= most; i++)); do echo $i; done',
    # A person's worker is always there.
    "pgrep": "echo 1",
    "systemctl": """
echo "$*" >> "$T/systemctl.calls"
case "$*" in
    *"show vendetta-notify.service"*)
        [ ! -e "$T/turn" ] || turn=$(<"$T/turn"); [ ! -e "$T/down" ] || turn=down
        case "$turn" in
            silent) exit 1 ;;
            unused) printf 'ActiveState=inactive\\nUnitFileState=disabled\\nMainPID=0\\n' ;;
            down) printf 'ActiveState=inactive\\nUnitFileState=enabled\\nMainPID=0\\n' ;;
            restart) printf 'ActiveState=activating\\nUnitFileState=disabled\\nMainPID=0\\n' ;;
            *) printf 'ActiveState=active\\nUnitFileState=enabled\\nMainPID=42\\n' ;;
        esac ;;
    *) ! grep -qxF -- "$*" "$T/restart.fails" 2>/dev/null ;;
esac
""",
    "tar": '[ ! -e "$T/tar.fails" ] || exit 1; exec /usr/bin/tar "$@"',
    # Says on a fifo that it is about to wait; or the time is up at once.
    "flock": """
case "$1" in
    -n) ;;
    -w) [ ! -p "$T/waiting" ] || echo > "$T/waiting"; [ ! -e "$T/no-wait" ] || exec /usr/bin/flock -n "${@:3}" ;;
esac
exec /usr/bin/flock "$@"
""",
    # What $T/hangs names is stopped at its limit.
    "timeout": '[ ! -e "$T/hangs" ] || [[ "$*" != *"$(cat "$T/hangs")"* ]] || exit 124; exec /usr/bin/timeout "$@"',
    "launchctl": """
[ ! -e "$T/launchctl.rc" ] || exit "$(cat "$T/launchctl.rc")"
[ ! -e "$T/turn" ] || turn=$(<"$T/turn"); [ ! -e "$T/down" ] || turn=down
case "$1 $turn" in
    *" silent") exit 112 ;;
    "print-disabled unused") echo '	"dev.vendetta.notify" => disabled' ;;
    "print-disabled "*) echo '	"dev.vendetta.notify" => enabled' ;;
    "print unused" | "print down") exit 113 ;;
    "print restart") echo "	state = spawn scheduled" ;;
    *) echo "	pid = 42" ;;
esac
""",
    "plutil": 'cat "${@: -1}"',  # the test's plist is the PATH itself
    "scp": 'to="${@: -1}"; cp "${@: -2:1}" "${to#*:}"',
    "shasum": 'shift 2; exec sha256sum "$@"',
}

# The commit's own install.sh and iOS scripts, as the Mac runs them.
INSTALL = """#!/bin/bash
[ ! -e "$T/reads-stdin" ] || cat > "$T/install.stdin"
echo "$PATH" > "$T/install.path"
echo "${XDG_RUNTIME_DIR:-}" > "$T/install.runtime"
git rev-parse HEAD >> "$T/installs"
# The worker relinks well before the install ends.
git rev-parse HEAD > "$T/revision"
rm -f "$T/down"
if [ -p "$T/hold" ]; then
    mv "$T/hold" "$T/held"
    echo installing > "$T/started"
    read -r _ < "$T/held"
    git rev-parse HEAD > "$T/head-after-hold"
fi
[ ! -e "$T/install.out" ] || cat "$T/install.out"
[ ! -e "$T/install.fails" ] || { echo "web build failed"; exit 1; }
"""
IOS = {
    "kit.sh": '[ ! -e "$T/reads-stdin" ] || cat > "$T/kit.stdin"; [ ! -e "$T/kit.fails" ] || { echo "kit failed"; exit 1; }\n',
    "build-ipa.sh": 'echo "ipa of $(git rev-parse HEAD)" > "$1"\n',
    "sign-ipa.sh": 'cp "$1" "$2"\n',
    "testflight-upload.py": "import os, shutil, sys\n"
    "t = os.environ['T']\n"
    "if os.path.exists(t + '/upload.fails'): sys.exit('refused')\n"
    "open(t + '/uploads', 'a').write(open(sys.argv[1]).read())\n"
    "if os.path.exists(t + '/hold'):\n"
    "    os.rename(t + '/hold', t + '/held')\n"
    "    open(t + '/started', 'w').write('x')\n"
    "    open(t + '/held').readline()\n"
    "shutil.copy(sys.argv[1], t + '/uploaded')\n",
}
SSH = {"ssh": "mac-ssh", "launchd_labels": ["dev.vendetta.notify"]}


class Remote:
    """This host's repository and state, and the Mac's checkout, workers and launchd plist."""

    def __init__(self, base: Path, prepared: "Remote | None" = None):
        self.base = base
        self.repo, self.mac, self.state = base / "repo", base / "mac", base / "state"
        self.cwd = self.mac / "vendetta"
        self.worker_path = f"{self.mac}/.provider tool/bin:{self.mac}/.local/bin:/usr/bin:/bin"
        # A home of its own: nothing here may reach the state of this host's own rounds.
        self.env = {**os.environ, "T": str(base), "HOME": str(base / "home"), "PATH": f"{base}/bin:{os.environ['PATH']}",
                    "SSH_AUTH_SOCK": str(base / "agent.sock"), "DEPLOY_AGENT": "round-agent",
                    "VENDETTA_TEST_WORKER_DOWN_MS": "5000"}  # one look
        self.env.pop("XDG_STATE_HOME", None)
        if prepared:
            self.first, self.second = prepared.first, prepared.second
            shutil.copytree(prepared.base, base, symlinks=True, dirs_exist_ok=True)
            config = self.cwd / ".git" / "config"
            config.write_text(config.read_text().replace(str(prepared.base), str(base)))
        else:
            self.prepare()
        (self.mac / ".local" / "bin").symlink_to(base / "bin")
        (self.mac / "Library" / "LaunchAgents" / "dev.vendetta.notify.plist").write_text(self.worker_path)

    def prepare(self) -> None:
        scripts = self.repo / "ios" / "scripts"
        for d in (scripts, self.mac / ".local", self.mac / "Library" / "LaunchAgents", *(
                self.base / d for d in ("bin", "home", "units", "signing"))):
            d.mkdir(parents=True)
        for name, body in STAND_INS.items():
            self.stand_in(name, body)
        self.write("agents.json", '{"agents":[]}')
        git(self.repo, "init", "-q", "-b", "main", "--template=")
        git(self.repo, "config", "user.name", "Test")
        git(self.repo, "config", "user.email", "test@example.com")
        for path, text in [(self.repo / "install.sh", INSTALL), *((scripts / n, t) for n, t in IOS.items())]:
            path.write_text(text if text.startswith("#!") or path.suffix == ".py" else f"#!/bin/bash\n{text}")
            path.chmod(0o755)
        self.first = self.commit("first")
        self.second = self.commit("second")
        self.write("revision", self.first)
        git(self.base, "clone", "-q", "--template=", "-c", "maintenance.auto=false", str(self.repo), str(self.cwd))

    def stand_in(self, name: str, body: str) -> None:
        path = self.base / "bin" / name
        path.write_text(f"#!/bin/bash\n{body}\n")
        path.chmod(0o755)

    def write(self, name: str, text: str = "") -> None:
        (self.base / name).write_text(text)

    def read(self, name: str) -> str:
        path = self.base / name
        return path.read_text().strip() if path.exists() else ""

    def clear(self, *names: str) -> None:
        for name in names:
            (self.base / name).unlink()

    def build_there(self) -> Path:
        """Puts the binary installed on the remote host into its build folder."""
        built = self.mac / "src" / "vendetta-remote" / "target" / "release" / "vendetta"
        built.parent.mkdir(parents=True, exist_ok=True)
        return Path(shutil.copy(self.base / "bin" / "vendetta", built))

    def commit(self, text: str) -> str:
        (self.repo / "ios" / "app").write_text(text)
        git(self.repo, "add", "-A")
        git(self.repo, "commit", "-q", "-m", text)
        return git(self.repo, "rev-parse", "HEAD")

    def update_cmd(self, commit: str, tag: str, keys: dict) -> list[str]:
        host = {"name": "m", "place": "mac", "worker_id": "w1", "cwd": str(self.cwd), **keys}
        return ["bash", str(SCRIPTS / "agent_after.sh"), commit, tag, str(self.state), json.dumps(host), "start"]

    def step(self, cmd: list[str], env: dict | None = None, **kwargs) -> subprocess.CompletedProcess[str]:
        """Runs CMD and waits for all it leaves running: each holds the pipe's other end."""
        done, low = os.pipe()
        held = fcntl.fcntl(low, fcntl.F_DUPFD, 100)  # the scripts open their locks on 8 and 9
        os.close(low)
        try:
            res = run(cmd, env=env or self.env, timeout=30, pass_fds=(held,), stdin=subprocess.DEVNULL, **kwargs)
        finally:
            os.close(held)
        try:
            assert select.select([done], [], [], 30)[0], f"still running after 30 s: {cmd[1]}"
        finally:
            os.close(done)
        return res

    def update(self, commit: str, tag: str, keys: dict = SSH) -> tuple[str, str]:
        """Updates the Mac; the log and its last line."""
        self.step(self.update_cmd(commit, tag, keys))
        return self.log(f"agent-mac-{tag}")

    def testflight_cmd(self, tag: str, keys: dict, commit: str = "", last: str = "") -> list[str]:
        tf = {"build_cwd": str(self.cwd), "signing_dir": str(self.base / "signing"), "app_id": "1",
              "asc_key_secret": "ref", "upload_ssh": "here", **keys}
        return ["bash", str(SCRIPTS / "tf_after.sh"), str(self.repo), commit or self.second,
                last or self.first, tag, str(self.state), json.dumps(tf), "start"]

    def testflight(self, tag: str, keys: dict, commit: str = "", last: str = "") -> tuple[str, str]:
        self.step(self.testflight_cmd(tag, keys, commit, last))
        return self.log(f"tf-{tag}")

    def round_step(self, call: str, cfg: dict, before: str = "") -> subprocess.CompletedProcess[str]:
        """Runs CALL, a step of round.sh, with its functions alone: the rest of a round needs real hosts."""
        text = (SCRIPTS / "round.sh").read_text()
        parts = re.findall(r"^\w+\(\) \{\n(?:.*\n)*?\}\n|^.*DEPLOY_AGENT=\"\$\{DEPLOY_AGENT:-.*\n", text, re.M)
        rel = self.base / "wt" / "integrations"
        rel.mkdir(parents=True, exist_ok=True)
        (rel / "binaries.txt").write_text("bin vendetta -\ngone vendetta-old\n")
        env = {k: v for k, v in self.env.items() if k != "DEPLOY_AGENT"}
        env |= {"cfg_json": json.dumps(cfg), "SCRIPT_DIR": str(SCRIPTS), "STATE_DIR": str(self.state), "tag": "t1",
                "LOG_DIR": str(self.state / "logs"), "COMMIT": self.second, "LAST": self.first, "dry_run": "0",
                "REPO": str(self.repo), "WORKTREE": str(self.base / "wt"), "BIN_DIR": str(self.base / "bin"),
                "SLICE": "s", "ROLLBACK_DIR": str(self.state / "rollback-t1"), "QUIET_WAIT": "1",
                "BUSY_MAX": "4", "BUSY_WAIT": "1",
                "COMMIT_FILE": str(self.base / "commit"), "WORKER_UNIT": "w.service"}
        (self.state / "logs").mkdir(parents=True, exist_ok=True)
        remote = f'[ ! -f {SCRIPTS}/remote.sh ] || . {SCRIPTS}/remote.sh\n'
        # No quiet window to wait for: the proxy a real check would find is this host's own.
        script = f"set -euo pipefail\n{remote}{''.join(parts)}combined_active_check() {{ :; }}\n{before}\n{call}"
        # A group of its own, so a test can end what outlives it.
        return self.step(["bash", "-c", script], env, start_new_session=True)

    def log(self, name: str) -> tuple[str, str]:
        text = (self.state / "logs" / f"{name}.log").read_text()
        return text, (text.splitlines() or [""])[-1]


def expect(got: tuple[str, str], last: str, *texts: str) -> None:
    log, end = got
    assert end == last, f"expected {last!r} at the end of:\n{log}"
    for text in texts:
        assert text in log, f"missing {text!r} in:\n{log}"


def update_succeeds(r: Remote) -> None:
    logs = r.state / "logs"
    logs.mkdir(parents=True)
    (logs / "agent-mac-t1.ssh.log").write_text("old failure\nssh exit 13\n")
    log = r.update(r.second, "t1", {**SSH, "coordinator_ssh": "coordinator"})
    expect(log, "agent-done 0")
    assert "old failure" not in log[0], f"failed by a stale log: {log[0]}"
    assert r.read("installs") == r.second
    path = r.read("install.path")
    assert path.startswith(r.worker_path + ":"), f"the worker's PATH is not first: {path}"
    assert path.endswith("/sshd-only") and len(set(path.split(":"))) == len(path.split(":")), path
    assert r.read("ssh.agent") == r.env["SSH_AUTH_SOCK"], "the detached ssh has no SSH agent"
    calls = r.read("ssh.calls")
    for option in ("BatchMode=yes", "ConnectTimeout=", "ServerAliveInterval="):
        assert option in calls, calls
    calls = [c for c in calls.splitlines() if "coordinator workers" in c]
    assert calls and all("ConnectTimeout=" in c and "ServerAliveInterval=" in c for c in calls), calls
    # The next run at the commit has nothing to do.
    expect(r.update(r.second, "t2"), "agent-done 0", "already on")
    assert r.read("installs") == r.second and not r.read("alerts")


def update_fails_after_the_worker_relinked(r: Remote) -> None:
    r.write("install.fails")
    expect(r.update(r.second, "t1"), "agent-done 1", "web build failed", "exit 13")
    assert r.read("revision") == r.second
    alert = r.read("alerts")
    assert alert.startswith("round-agent: Deploy t1: the update of mac") and "exit 13: web build failed" in alert, alert
    # A rerun at the commit repairs it.
    r.clear("install.fails")
    expect(r.update(r.second, "t2"), "agent-done 0", "did not finish")
    assert r.read("installs").split() == [r.second] * 2


def update_leaves_a_job_or_the_web_client_out(r: Remote) -> None:
    r.write("launchctl.rc", "113")
    # Over SSH a tool's input is the rest of the script, which would then end early with status 0.
    r.write("reads-stdin")
    expect(r.update(r.second, "t1"), "agent-done 1", "dev.vendetta.notify is not loaded", "exit 15")
    assert not r.read("install.stdin")
    r.clear("launchctl.rc")
    r.write("install.out", "The web client was not built. Install, then rerun install.sh:\n  - Bun\n")
    expect(r.update(r.second, "t2"), "agent-done 1", "web client was not built", "- Bun")


def update_loses_the_connection(r: Remote) -> None:
    # Lost after the install: the worker is on the commit, and still nothing says how it ended.
    for when in ("before", "after", "late"):
        r.write("lost", when)
        expect(r.update(r.second, f"lost-{when}"), "agent-done 1", "may still be running")
    r.clear("lost")
    expect(r.update(r.second, "t2"), "agent-done 0", "did not finish")


def two_updates_at_once(r: Remote) -> None:
    for fifo in ("hold", "started"):
        os.mkfifo(r.base / fifo)
    # Both ends open, so nothing here or there blocks on a side that never comes.
    hold, started = (os.open(r.base / fifo, os.O_RDWR) for fifo in ("hold", "started"))
    r.write("revision", "0" * 40)
    first = subprocess.Popen(r.update_cmd(r.first, "t1", SSH), env=r.env)
    try:
        assert select.select([started], [], [], 30)[0], "the first update never installed"
        expect(r.update(r.second, "t2"), "agent-done 1", "nothing done")
        expect(r.update(r.first, "t1"), "agent-done 1", "may still be running")
        assert r.read("installs") == r.first, "both installed"
    finally:
        os.write(hold, b"go\n")
        first.wait(30)
        os.close(hold)
        os.close(started)
    expect(r.log("agent-mac-t1"), "agent-done 0")
    # The refused run did nothing, so it leaves nothing unfinished.
    expect(r.update(r.first, "t4"), "agent-done 0", "already on")
    assert r.read("head-after-hold") == r.first, "the second round moved the first's worktree"
    expect(r.update(r.second, "t3"), "agent-done 0")


def the_lock_outlives_the_outer_shell(r: Remote) -> None:
    for fifo in ("hold", "started"):
        os.mkfifo(r.base / fifo)
    hold, started = (os.open(r.base / fifo, os.O_RDWR) for fifo in ("hold", "started"))
    first = subprocess.Popen(r.update_cmd(r.second, "t1", SSH), env=r.env)
    try:
        assert select.select([started], [], [], 30)[0], "the first update never installed"
        os.kill(int(r.read("shell.pid")), signal.SIGKILL)
        first.wait(30)
        expect(r.log("agent-mac-t1"), "agent-done 1")
        expect(r.update(r.second, "t2"), "agent-done 1", "nothing done")
    finally:
        os.write(hold, b"go\n")
        with open(r.mac / "vendetta-wt" / "deploy-agent.lock") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX)  # until the first script ends
        os.close(hold)
        os.close(started)
    # Free again, and the first never said how it ended.
    expect(r.update(r.second, "t3"), "agent-done 0", "did not finish")


def update_repairs_a_worker_left_down(r: Remote) -> None:
    r.write("down")
    r.write("install.fails")
    expect(r.update(r.second, "t1", {}), "agent-done 1", "is not linked")
    assert not r.read("installs")
    expect(r.update(r.second, "t2"), "agent-done 1", "the worker does not run: installing", "exit 13")
    r.write("down")
    r.clear("install.fails")
    expect(r.update(r.second, "t3"), "agent-done 0", "unreachable")


def an_agents_update_is_judged_by_its_exit_status(r: Remote) -> None:
    # Another step's agent at work does not refuse it.
    r.write("agents.json", json.dumps({"agents": [{"title": "Host update TestFlight 8 120000", "state": "running",
                                                   "conversation_key": "k9", "worker": {"id": "w1"}}]}))
    r.write("install.fails")
    expect(r.update(r.second, "t1", {}), "agent-done 1", "web build failed", "exit 13", "agent k1", "agent deleted")
    assert not r.read("deleted-early"), "the agent was deleted while its script ran"
    r.clear("install.fails")
    expect(r.update(r.second, "t2", {}), "agent-done 0", "did not finish")
    assert r.read("installs").split() == [r.second] * 2 and not r.read("ssh.calls")


def an_agent_that_never_says_is_left_alone(r: Remote) -> None:
    script = r.base / "bin" / "vendetta"
    script.write_text(script.read_text().replace('"agent transcript")', '"agent transcript") exit 1 ;; unused)'))
    expect(r.update(r.second, "t1", {}), "agent-done 1", "may still be running")
    assert "agent deleted" not in r.log("agent-mac-t1")[0]


def a_failed_testflight_build_is_made_up_for(r: Remote) -> None:
    keys = {"build_ssh": "mac-ssh"}
    for when in ("after", "before"):
        r.write("lost", when)
        expect(r.testflight(f"lost-{when}", keys), "tf-done 1", "may still be running")
        assert not r.read("uploaded")
    assert "round-agent: Deploy lost-before: TestFlight" in r.read("alerts"), r.read("alerts")
    r.clear("lost")
    # The next round starts from the commit whose build failed, and changes nothing in ios/.
    (r.repo / "README.md").write_text("more")
    git(r.repo, "add", "-A")
    git(r.repo, "commit", "-q", "-m", "third")
    third = git(r.repo, "rev-parse", "HEAD")
    expect(r.testflight("t2", keys, third, r.second), "tf-done 0", "build 8: VALID")
    assert r.read("uploaded") == f"ipa of {third}"
    expect(r.testflight("t3", keys, third, r.second), "tf-done 0", "no ios/ change")


def the_round_says_what_did_not_start(r: Remote) -> None:
    host = {"role": "agent", "place": "mac", "worker_id": "w1", "cwd": "relative"}
    tf = {"enabled": True, "build_cwd": "relative", "ios_after_checks": True}
    res = r.round_step("step_optional_after", {"hosts": {"m": host}, "people": {"enabled": True}, "testflight": tf})
    assert res.returncode == 0, res.stderr
    # The worktree has no tests/run.py to ask for the iOS checks.
    for text in ("needs an absolute cwd", "build_cwd must be an absolute path", "iOS checks were not started"):
        assert text in res.stdout + res.stderr, f"the round does not say {text!r}: {res.stdout}{res.stderr}"
    alerts = r.read("alerts")
    for text in ("the update of mac", "TestFlight", "the people update"):
        assert f"round-key: Deploy t1: {text}" in alerts, f"no alert for {text!r}: {alerts}"


def the_round_reaches_every_host(r: Remote) -> None:
    def agent_host(place):
        return {"role": "agent", "place": place, "worker_id": "w1", "cwd": str(r.cwd), "coordinator_ssh": "c", **SSH}

    res = r.round_step("step_optional_after", {"hosts": {"a": agent_host("a"), "b": agent_host("b")}})
    logs = sorted(p.name for p in (r.state / "logs").glob("agent-*-t1.log"))
    assert logs == ["agent-a-t1.log", "agent-b-t1.log"], f"{logs} {res.stderr}"
    r.build_there()
    ssh_hosts = {"hosts": {h: {"role": "ssh", "ssh": h} for h in ("one", "two")}}
    for step in ("step_stage_rollback", "step_verify"):
        r.write("ssh.calls")
        res = r.round_step(step, ssh_hosts)
        hosts = {re.sub(r"^(-o \S+ )+", "", c).split()[0] for c in r.read("ssh.calls").splitlines()}
        assert hosts == {"one", "two"}, f"{step} reached {hosts}: {res.stdout}{res.stderr}"
    # What any loop runs could read the list the loop reads.
    assert not re.search(r"^[^#\n]*\bwhile\b.*\bread\b", (SCRIPTS / "round.sh").read_text(), re.M)


def a_push_fails_only_for_a_commit_the_branch_lacks(r: Remote) -> None:
    origin = r.base / "origin.git"
    git(r.base, "clone", "-q", "--bare", "--template=", str(r.repo), str(origin))
    git(r.repo, "remote", "add", "origin", str(origin))
    step = f'WORKTREE={r.repo}; REMOTE_BRANCH=refs/heads/main; step_push'
    git(r.repo, "push", "-q", "origin", f"+{r.first}:refs/heads/main")
    res = r.round_step(step, {})
    assert res.returncode == 0 and f"pushed {r.second}" in res.stdout, res.stdout + res.stderr
    # Main moved on from the round's commit: it is there already.
    third = r.commit("third")
    git(r.repo, "push", "-q", "origin", f"{third}:refs/heads/main")
    res = r.round_step(step, {})
    assert res.returncode == 0 and "nothing to push" in res.stdout, res.stdout + res.stderr
    assert git(origin, "rev-parse", "refs/heads/main") == third
    # Main has another history: the commit is not in it.
    git(r.repo, "checkout", "-q", "-B", "other", r.first)
    other = r.commit("other")
    git(r.repo, "push", "-q", "origin", f"+{other}:refs/heads/main")
    res = r.round_step(step, {})
    assert res.returncode == 1 and "FAIL [push]" in res.stderr, res.stdout + res.stderr


def every_connection_has_the_shared_options(r: Remote) -> None:
    # A connection that drops is noticed only with the shared options.
    calls = [f"{p.name}: {line}" for p in SCRIPTS.glob("*.sh") for line in p.read_text().splitlines()
             if re.search(r'''^(?!\s*(#|echo )).*?(^|[\s("])(ssh|scp|rsync) +["$-]''', line)]
    assert {c.split(":")[0] for c in calls} >= {"round.sh", "build_ssh.sh", "tf_after.sh"}, calls
    assert all("ssh_options" in c for c in calls), [c for c in calls if "ssh_options" not in c]


def a_host_without_a_target_builds_there(r: Remote) -> None:
    r.stand_in("ssh", 'while [ "$1" = -o ]; do shift 2; done; shift; cd "$T/mac"; '
               'HOME="$T/mac" PATH="$T/mac/.local/bin:/usr/bin:/bin" exec bash -c "$*"')
    r.stand_in("cargo", 'mkdir -p target/release; cp ios/app target/release/vendetta; chmod +x target/release/vendetta')
    (r.repo / "integrations" / "sandbox").mkdir(parents=True)
    (r.repo / "integrations" / "sandbox" / "sources.sh").write_text("echo sources\n")
    r.commit("the checkout")
    res = run(["bash", str(SCRIPTS / "build_ssh.sh"), str(r.repo), "one", "", "", "~/src/vendetta-remote", "~/.local/bin",
               "vendetta"], env=r.env, timeout=30)
    assert res.returncode == 0 and "ssh-build-done" in res.stdout, res.stdout + res.stderr
    assert r.read("bin/.vendetta.new") == "the checkout", "the binary built there is not staged"


def the_round_verifies_every_host(r: Remote) -> None:
    cfg = {"hosts": {"one": {"role": "ssh", "ssh": "one"}}}

    def verify() -> str:
        res = r.round_step("step_verify", cfg)
        good = "none stale" in res.stdout
        assert good == (res.returncode == 0) == (r.read("bin/.vendetta-commit") == r.second), res.stdout + res.stderr
        return "" if good else res.stderr

    assert "vendetta cannot be compared" in verify()
    r.build_there().write_text("another build")
    assert "one: vendetta differs from the build" in verify()
    r.build_there()
    r.stand_in("pgrep", "exit 127")
    assert "one: cannot read what runs" in verify()
    r.stand_in("pgrep", STAND_INS["pgrep"])
    r.write("ssh.fails")
    error = verify()
    assert "no route to host" in error and "differ" not in error, error
    r.clear("ssh.fails")
    assert not verify()
    # The old proxy, its binary replaced, still answers its last requests.
    for name, waited in (("vendetta-claude-proxy", True), ("vendetta-app", False)):
        old = r.base / name
        # By a process of its own: a test forking meanwhile would hold a file open for writing here.
        run(["cp", "/usr/bin/sleep", str(old)], check=True)
        with subprocess.Popen([str(old), "300"]) as process:
            try:
                old.unlink()
                r.stand_in("pgrep", f"echo {process.pid}")
                r.stand_in("sleep", "")
                r.clear("bin/.vendetta-commit")
                stale = f"one: {process.pid} runs a replaced binary: "
                assert stale in verify()
                r.stand_in("sleep", f"kill {process.pid}")
                assert not verify() if waited else stale in verify()
                r.write("bin/.vendetta-commit")
            finally:
                process.kill()


def a_rollback_brings_back_what_the_install_removed(r: Remote) -> None:
    r.write("bin/vendetta-old", "old")
    res = r.round_step("step_stage_rollback", {"hosts": {}})
    assert res.returncode == 0, res.stdout + res.stderr
    # The round's install.sh removes a binary the new version no longer has.
    r.clear("bin/vendetta-old")
    res = r.round_step("step_rollback t1", {"hosts": {}})
    assert "rollback-done" in res.stdout and r.read("bin/vendetta-old") == "old", res.stdout + res.stderr


def a_rollback_names_what_failed(r: Remote) -> None:
    cfg = {"hosts": {"one": {"role": "ssh", "ssh": "one"}}}
    for folder in (r.state / "rollback-t1" / "bin", r.mac / ".cache" / "vendetta-deploy" / "rollback-t1"):
        folder.mkdir(parents=True)
        (folder / "vendetta-hud").write_text("old")

    def rollback(says: str, ok: bool = False) -> None:
        res = r.round_step("step_rollback t1", cfg)
        out = res.stdout + res.stderr
        assert (res.returncode == 0) == ("rollback-done" in out) == ok and says in out, f"not {says!r}: {out}"

    rollback("one: restored", ok=True)
    assert r.read("bin/vendetta-hud") == "old"
    here, there = "this host: restarting w.service", "one: failed: restarting vendetta-coordinator.service"
    r.write("restart.fails", "--user restart vendetta-coordinator.service\n")
    rollback(f"FAIL [rollback]: {there}\n")
    r.write("restart.fails", "--user restart vendetta-coordinator.service\n--user restart w.service\n")
    rollback(f"FAIL [rollback]: {here}; {there}\n")
    r.clear("restart.fails")
    r.write("ssh.fails")
    rollback("one: ssh: no route to host")


def a_check_that_reads_nothing_fails(r: Remote) -> None:
    r.write("down")
    res = r.round_step("step_after_install", {"hosts": {}})
    assert res.returncode != 0 and "cannot read the worker's status" in res.stderr, res.stdout + res.stderr
    r.write("stop")
    res = run([sys.executable, str(SCRIPTS / "watch_claude.py"), str(r.base / "stop"), str(os.getpid())], env=r.env, timeout=30)
    assert res.returncode == 1 and "no sample could be read" in res.stdout, res.stdout


def an_unreadable_proxy_is_not_quiet(r: Remote) -> None:
    for ps, ss, code, out in (0, 0, 0, "0 0"), (0, 1, 1, ""), (1, 0, 1, ""):
        r.stand_in("ps", f"echo 7 x/vendetta-claude-proxy; exit {ps}")
        r.stand_in("ss", f"exit {ss}")
        res = run(["bash", str(SCRIPTS / "remote_active.sh")], env=r.env, timeout=30)
        assert (res.returncode, res.stdout.strip()) == (code, out), f"{res.returncode} {res.stdout!r}"


def the_switch_takes_a_busy_moment_only_after_the_quiet_wait(r: Remote) -> None:
    # Each reading of the clock is 100 s later, each sample the next one; the last stays.
    r.stand_in("date", '[ "$1" = +%s ] || exec /usr/bin/date "$@"; '
               'n=$(($(cat "$T/clock") + 100)); echo $n | tee "$T/clock"')
    r.stand_in("sample", 'head -1 "$T/samples"; [ "$(wc -l < "$T/samples")" = 1 ] || sed -i 1d "$T/samples"')

    def gate(samples: str, most: int = 4) -> tuple[int, str]:
        r.write("clock", "0")
        r.write("samples", "".join(f"{s} 9\n" for s in samples.split()))
        res = run(["bash", str(SCRIPTS / "gate_then.sh"), "250", str(most), "300", "sample", "--", "echo", "switched"],
                  env=r.env, timeout=30)
        assert ("switched" in res.stdout.splitlines()) == (res.returncode == 0), res.stdout + res.stderr
        return res.returncode, res.stdout + res.stderr

    code, out = gate("9 0")
    assert code == 0 and " quiet window (0 9): " in out, out
    # 3 comes within the quiet wait, 5 is one too many.
    code, out = gate("9 3 5 4 0")
    assert code == 0 and " busy window (4 9, at most 4 active after 400s): " in out, out
    code, out = gate("9 3 5 6 7 8")
    assert code == 2 and "TIMEOUT [gate_then]" in out and "(least 3, last 8 9)" in out, out
    code, out = gate("9 3 5 1 1 0", most=0)
    assert code == 0 and " quiet window (0 9): " in out, out
    # The round is killed while it waits: nothing is switched, however quiet it gets.
    r.stand_in("sample", 'kill -KILL $ROUND 2>/dev/null; [[ "$(ps -o stat= -p $ROUND)" == [!Z]* ]] && echo 9 9 || echo 0 9')
    r.write("round", f"export ROUND=$$; bash {SCRIPTS}/gate_then.sh 9999999 4 1 sample -- echo switched; true\n")
    # Its parent reaps it at once, or, as `run` does, only once the gate has ended.
    for parent in (["bash", "-c", 'bash "$T/round"; true'], ["bash", str(r.base / "round")]):
        res = run(parent, env=r.env, timeout=30)
        assert "the round is gone" in res.stderr and "switched" not in res.stdout, res.stdout + res.stderr


def nothing_beside_a_round_outlives_it(r: Remote) -> None:
    """`step` waits for all a round leaves running: its watcher of Claude agents and its request probes."""
    cfg = {"hosts": {}, "probes": {"sockets": ["claude.sock"]}}
    r.stand_in("curl", 'echo asked >> "$T/requests"; printf 200')
    (r.base / "bin" / ".rename-stage").mkdir()

    def switch(call: str, code: int) -> None:
        r.write("bin/.rename-stage/vendetta-hud", "new")
        r.write("requests")
        try:
            # The round ends only once both run.
            res = r.round_step(call, cfg, before='echo $$ > "$T/round.pid"\n'
                               'both() { until [ -s "$T/requests" ] && [ -e "$LOG_DIR/watch-t1.log" ]; do :; done; }')
            assert res.returncode == code, f"{call}: {res.returncode} {res.stdout}{res.stderr}"
        finally:
            try:
                os.killpg(int(r.read("round.pid")), signal.SIGKILL)
            except ProcessLookupError:
                pass

    for call, code in (("step_switch; both", 0), ("step_switch; both; exit 1", 1),
                       ("step_switch; both; kill -TERM $$", -signal.SIGTERM),
                       ("step_switch; both; kill -KILL $$", -signal.SIGKILL)):
        switch(call, code)
    r.write("restart.fails", "--user restart w.service\n")
    switch("step_switch", 1)


def the_request_probes_rest_while_a_gate_waits(r: Remote) -> None:
    r.stand_in("curl", 'echo asked >> "$T/requests"; printf 200')
    r.write("requests")
    paused = r.state / "logs" / "requests-t1.stop.pause"
    # The worker's binary was replaced; the gate opens at its second look, and no request came between.
    r.stand_in("python3", 'echo "STALE 1 vendetta w.service x"; echo "0 current"')
    r.stand_in("sample", """
if [ -e "$T/looked" ]; then sleep 1; wc -l < "$T/requests" > "$T/second"; echo 0 1; exit; fi
[ -e "$PAUSE" ] && touch "$T/looked"; /usr/bin/sleep 1; wc -l < "$T/requests" > "$T/first"; echo 9 9""")
    r.env["PAUSE"] = str(paused)
    res = r.round_step(
        "combined_active_check() { echo sample; }; BUSY_WAIT=600\n"
        f"bash {SCRIPTS}/request_probe.sh $LOG_DIR/requests-t1.stop $$ m a.sock >$T/probes &\n"
        'until [ -s "$T/requests" ]; do :; done\nstep_after_install\n'
        'n=$(wc -l < "$T/requests"); until [ "$(wc -l < "$T/requests")" -gt "$n" ]; do :; done; echo asks again',
        {"hosts": {}})
    assert res.returncode == 0 and "asks again" in res.stdout, res.stdout + res.stderr
    assert r.read("first") == r.read("second"), f"asked while the gate waited: {r.read('first')}, {r.read('second')}"
    assert "--user restart w.service" in r.read("systemctl.calls") and not paused.exists()


def an_update_installs_only_over_a_worker_that_is_down(r: Remote) -> None:
    """The table in agent_after.sh, with a minute of 3 looks. `mute` has a process that lists nothing."""
    r.write("agents.json", '{"agents":[{"title":"x","state":"running"}]}')
    r.env["VENDETTA_TEST_WORKER_DOWN_MS"] = "15000"

    def update(name: str, turns: str, *texts: str, installs: bool = False) -> None:
        looks = turns.split()
        r.write("turns", "".join(f"{t}\n" for t in looks))
        r.write("looks", str(len(looks)))
        r.write("revision", r.first)
        r.write("installs")
        log = r.update(r.second, f"{system}-{name}", {"ssh": "mac-ssh"})
        left = r.read("turns").split()
        done = " ".join(looks[:len(looks) - len(left)])
        assert bool(r.read("installs")) == installs, f"{system}: installed: {not installs}, after {done!r}"
        # An install comes at the last look but one, not sooner or later.
        assert left == (["busy"] if installs else []), f"{system}: ended after {done!r}"
        expect(log, "agent-done 0" if installs else "agent-done 1", *texts)
        assert installs or "is not linked at" not in log[0], f"{system}: says it installed: {log[0]}"

    for system in ("Linux", "Darwin"):
        r.stand_in("uname", f"echo {system}")
        update("mute", "mute", "exit 14", "the worker runs, but does not list its agents (no answer in time)")
        update("unused", "silent unused", "exit 14", "the service manager does not answer or does not run the worker")
        # A hung worker's one restart; then each thing that starts the minute over.
        update("over", "mute mute mute down busy down down busy down down mute down down silent down down unused "
               "down down busy", "exit 14", "1 agents are still mid-turn")
        # Nothing but looks without a process count before a listing.
        update("before", "silent silent silent down down unused unused unused restart restart", "exit 14",
               "went down only just now")
        update("down", "down down down busy", "the worker does not run: installing", installs=True)
        update("loop", "restart mute restart mute mute restart busy", "the worker does not run: installing", installs=True)
    runtime = Path(f"/run/user/{os.getuid()}")
    assert r.read("install.runtime") == (str(runtime) if runtime.is_dir() else "")
    # A Mac whose worker was never installed as a service.
    (r.mac / "Library" / "LaunchAgents" / "dev.vendetta.notify.plist").unlink()
    update("no-plist", "down down down", "the service manager does not answer or does not run the worker")


def settings_that_cannot_be_read_are_said(r: Remote) -> None:
    for cmd, log in ((r.update_cmd(r.second, "t1", SSH), "agent--t1"), (r.testflight_cmd("t1", {}), "tf-t1")):
        # An earlier run's log is not this one's.
        (r.state / "logs").mkdir(parents=True, exist_ok=True)
        (r.state / "logs" / f"{log}.log").write_text("FAIL: something else\n")
        res = r.step([*cmd[:-2], "{", "start"])
        text, end = r.log(log)
        assert end.endswith("-done 1") and "something else" not in text, text
        assert "settings cannot be read" in res.stdout, res.stdout + res.stderr
    assert r.read("alerts").count("settings cannot be read") == 2, r.read("alerts")
    # An alert keeps to the length `vendetta alert` takes.
    r.step(r.update_cmd(r.second, "t2", {"place": "m" * 200, "cwd": "relative"}))
    assert len(r.read("alerts").splitlines()) == 3, r.read("alerts")


def testflight_runs_one_round_at_a_time(r: Remote) -> None:
    (r.repo / "README.md").write_text("more")
    git(r.repo, "add", "-A")
    git(r.repo, "commit", "-q", "-m", "third")
    third = git(r.repo, "rev-parse", "HEAD")
    for keys in ({"build_ssh": "mac-ssh"}, {"build_place": "mac"}):
        name = next(iter(keys))
        for file in ("hold", "started", "waiting"):
            os.mkfifo(r.base / file)
        hold, started, waiting = (os.open(r.base / f, os.O_RDWR) for f in ("hold", "started", "waiting"))
        first = subprocess.Popen(r.testflight_cmd(f"{name}1", keys), env=r.env)
        second = None
        try:
            assert select.select([started], [], [], 30)[0], "the first round never uploaded"
            # Nothing in ios/ changes in this one; it learns so once the first is done.
            second = subprocess.Popen(r.testflight_cmd(f"{name}2", keys, third, r.second), env=r.env,
                                      stdout=subprocess.PIPE, text=True)
            assert select.select([waiting], [], [], 10)[0], f"the second round did not wait: {r.log(f'tf-{name}2')[0]}"
        finally:
            os.write(hold, b"go\n")
            for process in (first, second):
                if process:
                    process.wait(30)
            with open(r.state / "testflight.lock", "a") as lock:
                fcntl.flock(lock, fcntl.LOCK_EX)  # until both steps end
            for fd, file in (hold, "held"), (started, "started"), (waiting, "waiting"):
                os.close(fd)
                (r.base / file).unlink()
        expect(r.log(f"tf-{name}1"), "tf-done 0")
        expect(r.log(f"tf-{name}2"), "tf-done 0", "waiting for another round", "no ios/ change")
        said = second.communicate()[0]
        assert "build_ssh" in keys or "waiting for another round" in said, f"the round does not say it waits: {said}"
        assert r.read("uploads") == f"ipa of {r.second}", r.read("uploads")
        # An older round that gets the lock last builds nothing over the newer one.
        (r.state / "testflight.commit").write_text(third)
        expect(r.testflight(f"{name}3", keys, r.first, r.first), "tf-done 0", "skipped")
        (r.state / "testflight.commit").unlink()
        r.clear("uploads")


def testflight_waits_and_runs_with_a_limit(r: Remote) -> None:
    keys = {"build_ssh": "mac-ssh"}
    r.state.mkdir()
    r.write("no-wait")
    with open(r.state / "testflight.lock", "a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        for name, build in ("ssh", keys), ("agent", {"build_place": "mac"}):
            expect(r.testflight(name, build), "tf-done 1", "another round's TestFlight step still ran after 2 h")
    for hangs, says in {"secret exec": "App Store Connect unreadable", "sign-ipa.sh": "signing failed",
                        "testflight-upload.py": "upload failed"}.items():
        r.write("hangs", hangs)
        expect(r.testflight(hangs[:4], keys), "tf-done 1", says)


def the_app_store_key_is_never_on_disk(r: Remote) -> None:
    # Fails once it has read the key, so nothing goes on to the network.
    r.stand_in("openssl", 'cat "${@: -1}" >> "$T/key.read"; ls -A "$TMPDIR" >> "$T/on-disk"; exit 1')
    (r.base / "tmp").mkdir()
    env = {**r.env, "TMPDIR": str(r.base / "tmp"), "ASC_KEY_ID": "k", "ASC_ISSUER_ID": "i", "ASC_KEY_P8": "the key\n"}
    asc_get = re.search(r"^asc_get\(\) \{\n(?:.*\n)*?\}\n", (SCRIPTS / "tf_after.sh").read_text(), re.M)[0]
    run(["bash", "-c", f'with_asc() {{ shift; "$@"; }}\n{asc_get}asc_get /'], env=env, timeout=30)
    upload = ROOT / "ios" / "scripts" / "testflight-upload.py"
    run([sys.executable, "-c", "import os, runpy, sys\n"
         "runpy.run_path(sys.argv[1])['Client']('k', 'i', os.environ['ASC_KEY_P8']).bearer()", str(upload)], env=env, timeout=30)
    assert r.read("key.read") == "the key\nthe key", r.read("key.read")
    assert not r.read("on-disk"), r.read("on-disk")


def testflight_makes_up_for_a_failed_setup(r: Remote) -> None:
    keys = {"build_ssh": "mac-ssh"}
    (r.base / "signing").rmdir()
    expect(r.testflight("t1", keys), "tf-done 1", "is not a folder")
    (r.base / "signing").mkdir()
    r.write("reads-stdin")
    expect(r.testflight("t2", keys, r.second, r.second), "tf-done 0", "checksum matches", "build 8: VALID")
    assert not r.read("kit.stdin")
    assert r.read("uploaded") == f"ipa of {r.second}"
    assert "ServerAliveInterval=" in r.read("ssh.calls")


def testflight_says_why_it_failed(r: Remote) -> None:
    keys = {"build_ssh": "mac-ssh"}
    r.write("asc.fails")
    expect(r.testflight("t1", keys), "tf-done 1", "was uploaded, but App Store Connect cannot be read")
    r.clear("asc.fails")
    r.write("tar.fails")
    expect(r.testflight("t2", keys), "tf-done 1", "cannot take ios/scripts out of")
    first, second = r.read("alerts").splitlines()
    assert "cannot be read" in first and "cannot take ios/scripts" in second, r.read("alerts")


def the_ios_checks_alert_on_every_failure(r: Remote) -> None:
    (r.repo / "tests").mkdir()
    (r.repo / "tests" / "run.py").write_text("import sys\nprint('failed: the check')\nsys.exit(3)\n")
    commit = r.commit("checks")
    worktree = r.base / "deploy-ios"

    def checks(tag: str, commit: str) -> tuple[str, str]:
        r.step(["bash", str(SCRIPTS / "ios_after.sh"), str(r.repo), str(worktree), commit, r.first, tag, str(r.state)])
        return r.log(f"ios-{tag}")

    expect(checks("t1", "0" * 40), "ios-done 1")
    expect(checks("t2", commit), "ios-done 3")
    expect(checks("t3", "0" * 40), "ios-done 1")
    (worktree / "dirty").write_text("x")
    expect(checks("t4", commit), "ios-done 1")
    alerts = r.read("alerts").splitlines()
    for alert, text in zip(alerts, ("cannot add", "the check", "cannot check out", "is not clean"), strict=True):
        assert alert.startswith("round-agent: Deploy t") and text in alert, alerts


def testflight_never_ships_a_stale_ipa(r: Remote) -> None:
    for name, keys in {"ssh": {"build_ssh": "mac-ssh"}, "agent": {"build_place": "mac"}}.items():
        # The IPA arrives but is not uploaded, so the next build takes the same number.
        r.write("upload.fails")
        expect(r.testflight(f"{name}1", keys), "tf-done 1", "upload failed")
        r.clear("upload.fails")
        r.write("kit.fails")
        for tag in (f"{name}1", f"{name}2"):
            log = r.testflight(tag, keys)
            assert not r.read("uploaded"), f"an earlier build's IPA was uploaded:\n{log[0]}"
            expect(log, "tf-done 1", "kit failed", "exit 24")
        r.clear("kit.fails")


def testflight_without_ssh_uses_an_agent(r: Remote) -> None:
    # An unquoted app_id is a number.
    expect(r.testflight("t1", {"build_place": "mac", "app_id": 1234567890}), "tf-done 0", "agent k1", "agent deleted")
    # The round's own unit ends with the round, and all in it.
    assert "--scope" in r.read("units.calls"), r.read("units.calls")
    assert r.read("uploaded") == f"ipa of {r.second}" and not r.read("ssh.calls")


REMOTE_TESTS = [
    update_succeeds,
    update_fails_after_the_worker_relinked,
    update_leaves_a_job_or_the_web_client_out,
    update_loses_the_connection,
    two_updates_at_once,
    the_lock_outlives_the_outer_shell,
    update_repairs_a_worker_left_down,
    an_agents_update_is_judged_by_its_exit_status,
    an_agent_that_never_says_is_left_alone,
    a_failed_testflight_build_is_made_up_for,
    the_round_says_what_did_not_start,
    the_round_reaches_every_host,
    a_push_fails_only_for_a_commit_the_branch_lacks,
    every_connection_has_the_shared_options,
    a_host_without_a_target_builds_there,
    the_round_verifies_every_host,
    a_rollback_brings_back_what_the_install_removed,
    a_rollback_names_what_failed,
    a_check_that_reads_nothing_fails,
    an_unreadable_proxy_is_not_quiet,
    the_switch_takes_a_busy_moment_only_after_the_quiet_wait,
    nothing_beside_a_round_outlives_it,
    the_request_probes_rest_while_a_gate_waits,
    an_update_installs_only_over_a_worker_that_is_down,
    settings_that_cannot_be_read_are_said,
    testflight_waits_and_runs_with_a_limit,
    testflight_runs_one_round_at_a_time,
    the_app_store_key_is_never_on_disk,
    testflight_makes_up_for_a_failed_setup,
    testflight_says_why_it_failed,
    the_ios_checks_alert_on_every_failure,
    testflight_never_ships_a_stale_ipa,
    testflight_without_ssh_uses_an_agent,
]


def run_remote(test, prepared: Remote) -> str:
    """Runs TEST in a folder of its own; what went wrong, or nothing."""
    # A failed test can leave a script running, still writing there.
    with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as tmp:
        try:
            test(Remote(Path(tmp), prepared))
        except (AssertionError, OSError, ValueError, subprocess.TimeoutExpired) as e:
            return f"{type(e).__name__}: {e}"
    return ""


def main() -> int:
    with tempfile.TemporaryDirectory() as tmp:
        base = Path(tmp)
        repo = base / "repo"
        wt_root = base / "repo-wt"
        wt = wt_root / "deploy"
        home = base / "home"
        bin_dir = home / ".local" / "bin"
        state_home = base / "state"
        repo.mkdir()
        bin_dir.mkdir(parents=True)
        # Round.sh asks it for the agent that runs the round: never this host's own.
        (bin_dir / "vendetta").write_text("#!/bin/sh\n")
        (bin_dir / "vendetta").chmod(0o755)

        env = {**os.environ, "HOME": str(home), "XDG_STATE_HOME": str(state_home)}

        git(repo, "init", "-b", "main")
        git(repo, "config", "user.name", "Test")
        git(repo, "config", "user.email", "test@example.com")
        (repo / "README.md").write_text("hi\n")
        git(repo, "add", "README.md")
        git(repo, "commit", "-m", "init")
        commit = git(repo, "rev-parse", "HEAD")
        git(repo, "worktree", "add", "--detach", str(wt), commit)

        cfg_path = base / "config.toml"
        cfg_path.write_text(f"""
[plugins.app]
port = 9999

[deploy]
repo = "{repo}"
busy_max_active = 2

[deploy.hosts.primary]
role = "local"
build = true
install = true
web = true

[deploy.hosts.remote_coord]
role = "ssh"
ssh = "user@coord.example"
target = "aarch64-unknown-linux-gnu"
glibc = "2.41"
packages = ["vendetta", "vendetta-app"]
web = true

[deploy.hosts.remote_builder]
role = "agent"
place = "build-mac"
provider = "test-provider"
login = "test-login"
cwd = "~/src/vendetta"
worker_id = "worker-placeholder"

[deploy.probes]
provider = "claude"
targets = [{{ name = "host", project = "vendetta", cwd = "{wt}" }}]

[deploy.people]
enabled = true

[deploy.testflight]
enabled = true
build_place = "build-mac"
ios_after_checks = true
""")

        # 1. Config check & dump-json (verifies derived worktree, bin_dir, web_url)
        res = run([sys.executable, str(SCRIPTS / "config.py"), "--config", str(cfg_path), "check"], env=env)
        assert res.returncode == 0, res.stderr
        res = run([sys.executable, str(SCRIPTS / "config.py"), "--config", str(cfg_path), "dump-json"], env=env)
        assert res.returncode == 0, res.stderr
        parsed = json.loads(res.stdout)
        assert set(parsed["hosts"].keys()) == {"primary", "remote_coord", "remote_builder"}
        assert parsed["worktree"] == str(wt)
        assert parsed["web_url"] == "http://127.0.0.1:9999/"

        # 2. Invalid config rejected
        bad_cfg = base / "bad.toml"
        bad_cfg.write_text('[deploy.hosts.x]\nrole = "ssh"\n')
        res = run([sys.executable, str(SCRIPTS / "config.py"), "--config", str(bad_cfg), "check"], env=env)
        assert res.returncode != 0
        assert "requires 'ssh'" in res.stderr
        bad_cfg.write_text('[deploy]\nbusy_max_active = "4"\n[deploy.hosts.x]\nrole = "local"\n')
        res = run([sys.executable, str(SCRIPTS / "config.py"), "--config", str(bad_cfg), "check"], env=env)
        assert res.returncode != 0 and "[deploy] busy_max_active must be a whole number" in res.stderr, res.stderr

        # 3. Full dry-run round
        res = run(["bash", str(SCRIPTS / "round.sh"), commit, "r1", "--config", str(cfg_path), "--dry-run"], env=env)
        assert res.returncode == 0, f"stdout:\n{res.stdout}\nstderr:\n{res.stderr}"
        for expected in (
            f"checkout ok: {commit}",
            "[dry-run] build_local.sh",
            "[dry-run] build_ssh.sh",
            "[dry-run] tests/run.py --tier deploy",
            "[dry-run] staged rollback dir",
            "[dry-run] gate_then.sh 300 2 1800 ",
            "remote_active.sh",
            "[dry-run] tests/slot ./install.sh",
            "[dry-run] tests/slot scripts/deploy-web.sh --url http://127.0.0.1:9999/",
            f"[dry-run] git -C {wt} push origin {commit}:refs/heads/main",
            "round-done r1",
        ):
            assert expected in res.stdout, f"missing {expected!r} in:\n{res.stdout}"

        # 4. Dry-run rollback
        res = run(["bash", str(SCRIPTS / "round.sh"), "--rollback", "r1", "--config", str(cfg_path), "--dry-run"], env=env)
        assert res.returncode == 0, res.stderr
        assert "rollback-done r1" in res.stdout

        # 5. Dirty worktree fails checkout check
        (wt / "dirty.txt").write_text("x\n")
        res = run(["bash", str(SCRIPTS / "round.sh"), commit, "r2", "--config", str(cfg_path), "--dry-run"], env=env)
        assert res.returncode != 0
        assert "FAIL [checkout]:" in res.stderr

        # 6. exe_check on empty bin_dir
        res = run([sys.executable, str(SCRIPTS / "exe_check.py"), "--bin-dir", str(bin_dir)], env=env)
        assert res.returncode == 0, res.stderr
        assert "0 current" in res.stdout

    print("deploy_round: all dry-run checks passed")
    with tempfile.TemporaryDirectory() as tmp, ThreadPoolExecutor(6) as pool:
        prepared = Remote(Path(tmp))
        (prepared.mac / ".local" / "bin").unlink()
        results = list(pool.map(lambda test: run_remote(test, prepared), REMOTE_TESTS))
    for test, error in zip(REMOTE_TESTS, results):
        print(f"FAIL {test.__name__}: {error}" if error else f"ok {test.__name__}")
    failed = any(results)
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
