#!/usr/bin/env python3
"""scripts/deploy/deploy.py and host.sh whole, with stand-ins for ssh, gh, systemctl and vendetta: each
machine is a folder. No network, no login, and never this host's own install."""

import hashlib
import importlib.util
import json
import os
import re
import shutil
import signal
import sqlite3
import subprocess
import sys
import tarfile
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
OLD, NEW, BAD, RED = "a" * 40, "b" * 40, "c" * 40, "d" * 40
TARGETS = "x86_64-unknown-linux-gnu", "aarch64-apple-darwin"
NOTIFY, SCHEDULE, ANN = "vendetta-notify.service", "vendetta-schedule.service", "vendetta-person-notify@ann.service"
WEB = "vendetta-web.service"
VM = "vendetta-microvm@groceries.service"

# A file `drop` names the step whose connection is lost once: what it started goes on without it.
SSH = """#!/bin/bash
[ -d "$T/$1" ] || exit 255
export HOME="$T/$1" XDG_RUNTIME_DIR="$T"
case "$2" in *" $(cat "$T/drop" 2>/dev/null || echo none) "*)
    rm "$T/drop"; bash -c "cd; $2" >/dev/null 2>&1 & sleep 1; kill -9 $!; exit 255;; esac
[ ! -e "$T/gone" ] || [ "$1" != edge ] || ! grep -q "built from bbb" "$T/lap/.local/bin/vendetta" || exit 255
[ ! -e "$T/refuse" ] || { echo "ssh: connect to host 100.64.0.7 port 22: Connection refused by me@lap.net" >&2; [ "$2" = true ] || exit 255; }
case "$2" in *" look "*) [ ! -e "$T/hang" ] || { echo "$1" >> "$T/hung"; exec sleep 60; };; esac  # sleep-ok: hangs until it is given up
exec bash -c "cd; $2"
"""
UNAME = """#!/bin/bash
[ "${HOME##*/}" != air ] && on="Linux x86_64" || on="Darwin arm64"
case "$1" in -sm) echo "$on";; -m) echo "${on#* }";; *) echo "${on% *}";; esac
"""
# A running service is a file in units/: its process and the program it started from.
SYSTEMCTL = """#!/bin/bash
echo "$*" >> "$HOME/calls"; cd "$HOME/units" || exit 1; shift
case "$1" in
    list-units) for unit in *; do for name in "$@"; do [[ "$unit" != $name ]] || echo "$unit loaded active running"; done; done;;
    is-enabled) [ -e "$2" ];;
    show) cut -d' ' -f1 "$2";;
    stop) [ -e "$T/stays up" ] || rm "${@: -1}";;
    disable) rm "$3";;
    restart) [ ! -e "$T/cut" ] || { rm "$T/cut"; kill -9 -- "-$(ps -o pgid= -p $$ | tr -d ' ')"; }
        rm -f "$2"; [ ! -e "$T/dead" ] || exit 1; [[ "$2" == *schedule* ]] && grep -q CRASHES ../.local/bin/vendetta || echo "$RANDOM$RANDOM $(ls -i ../.local/bin/vendetta | awk '{ print $1 }')" > "$2";;
esac
"""
SYSTEMD_RUN = """#!/bin/bash
echo "$*" >> "$HOME/scopes"
while [[ "$1" == --* ]]; do shift; done
exec "$@"
"""
# `broken` holds the seconds until it fails.
SQLITE = """#!/bin/bash
[ ! -e "$T/broken" ] || { touch "$T/began"; sleep "$(cat "$T/broken")"; exit 1; }
exec REAL "$@"
"""
READLINK = """#!/bin/bash
[[ "$1" == /proc/* ]] || exec /usr/bin/readlink "$@"
pid="${1#/proc/}"; now="$(ls -i "$HOME/.local/bin/vendetta" | awk '{ print $1 }')"
grep -h "^${pid%/exe} " "$HOME"/units/* | while read -r _ from; do [ "$from" = "$now" ] || echo "$HOME/.local/bin/vendetta (deleted)"; done
"""
# A sandbox is a file in boxes/: whose it is, the image's sources, and what its agent is at.
PODMAN = """#!/bin/bash
mkdir -p "$HOME/boxes"; cd "$HOME/boxes" || exit 1
case "$1" in
    ps) [ ! -e "$T/no podman" ] || exit 1; ls;;
    inspect) cut -d' ' -f1,2 "${@: -1}";;
    exec) [ ! -e "$T/no word" ] || exit 1; printf '{"agents": [\n{"state": "%s"}]}' "$(cut -d' ' -f3 "$2")";;
esac
"""
CURL = """#!/bin/bash
! { [ -e "$T/no web" ] && grep -q "$(cat "$T/no web")" "$HOME/.local/bin/vendetta-web"; } && { [ -e "$HOME/units/vendetta-web.service" ] || [ -e "$HOME/units/web" ]; }
"""
# launchd forgets a job at `bootout`: nothing but `bootstrap` with its plist brings it back.
LAUNCHCTL = """#!/bin/bash
echo "$*" >> "$HOME/calls"; job="$HOME/units/${2##*.}"
case "$1" in
    print) [ -e "$job" ] && printf '\\tstate = running\\n\\tpid = %s\\n' "$(cut -d' ' -f1 "$job")";;
    bootout) rm "$job";;
    bootstrap) job="${3%.plist}"; job="$HOME/units/${job##*.}"; [ -e "$3" ] && [ ! -e "$job" ] && echo "$RANDOM$RANDOM" > "$job";;
    kickstart) job="$HOME/units/${3##*.}"; [ -e "$job" ] && echo "$RANDOM$RANDOM" > "$job";;
esac
"""
JOURNALCTL = """#!/bin/bash
[ ! -e "$T/no journal" ] || exit 1
printf '%s\n' "A chat's history could not be read (refused), read again in 4 s" "A chat's history could not be read (refused), read again in 9 s" \
    "Not resumed Dentist letter (claude:0a1b): its turn could not be read" "chat 14 sent" \
    "vendetta-tools: could not start" "vendetta-dentist: could not start" "Plugin dentist exited; it failed" \
    "Owner: agent_stop for Dentist letter (claude:0a1b), allowed on its card, failed" "Dentist letter: message log: disk full"
"""
DF = """#!/bin/bash
echo head; echo "disk 0 0 $([ -e "$T/full" ] && echo 100 || echo 99999999) 0 /"
"""
VENDETTA = """#!/bin/bash
# built from COMMIT
# image SOURCES
[ ! -e "$T/stuck" ] || exec sleep 60  # sleep-ok: a worker that answers nothing
[ "$*" != "coordinator workers --json" ] || [ ! -e "$T/odd" ] || { cat "$T/odd"; exit; }
case "$*" in
    "coordinator status --json") ! { [ -e "$T/no link" ] && [ "${HOME##*/}" = lap ]; } || exit 1; [ ! -e "$T/alone" ] || { echo '{"state": "off"}'; exit; }; printf '{"state": "linked", "worker_id": "%s"}' "${HOME##*/}";;
    "coordinator workers --json")
        ! { [ -e "$T/mute" ] && grep -q "built from $(cat "$T/mute")" "$0"; } || exit 1
        printf '['; for h in desk lap air me; do
            printf '%s{"id": "%s", "state": "%s", "revision": "%s"}' "$c" $h "$([ -e "$T/old link" ] && echo needs_update || echo linked)" "$(sed -n 's/^# built from //p' "$T/$h/.local/bin/vendetta")"; c=,
        done; printf ']';;
    "notify status") echo "running (PID 1; plugins: app=STATE)";;
    "agent list") echo '{"agents": [{"process_key": "k", "pid": 1, "provider": "codex"}]}';;
    "people update") echo updated >> "$HOME/people.calls"; [ -e "$T/stays" ] || for box in "$HOME"/boxes/*; do echo "person SOURCES idle" > "$box"; done;;
esac
"""
COORDINATOR_UNIT = ".config/systemd/user/vendetta-coordinator.service"
INSTALL = """#!/bin/bash
install_marketplace() { local to="$HOME/.local/share/vendetta/marketplace/vendetta"; rm -rf "$to"; mkdir -p "$to"; cp "$1/"* "$to/"; }
save_record() { printf 'plugins = "%s"\\nsource = "%s"\\nrevision = "%s"\\n' "$2" "$3" "$4" > "$1"; }
install_launch_agent() { echo "$RANDOM$RANDOM" > "$HOME/units/$1"; }
record_value() { ! grep -q '#' "$1" || { echo "cannot read plugins" >&2; return 1; }; }
if [[ "${BASH_SOURCE[0]}" == "$0" ]]; then
    set -e; from="${VENDETTA_RELEASE_URL#file://}"; new="$HOME/.local/new"; mkdir "$new"
    tar -xzf "$from"/vendetta-core-*.tar.gz -C "$new"; mv "$new/vendetta" "$HOME/.local/bin/vendetta"; rmdir "$new"
    [ ! -e "$HOME/.local/bin/vendetta-web" ] || tar -xzOf "$from"/vendetta-plugins-*.tar.gz web/vendetta-web > "$HOME/.local/bin/vendetta-web"
    [ ! -e "$T/slow" ] || { touch "$T/began"; sleep 3; }  # sleep-ok: an install that takes its time
    if [[ "$(uname -s)" == Darwin ]]; then install_launch_agent notify; install_launch_agent schedule; else systemctl --user restart vendetta-schedule.service; fi
    install_marketplace marketplace; printf 'plugins = "app"\\nsource = "%s"\\nrelease = "%s"\\n' "$PWD" "$2" > "$HOME/.config/vendetta/install.toml"
fi
"""
# Refuses to run beside a service that could still write.
REPAIR = """#!/bin/bash
if [ "$1" = --try ]; then [ ! -e "$T/fails to try" ]; exit; fi
[ ! -e "$T/fails" ] || { echo "NOT REPAIRED: chats: disk full"; exit 1; }
[ -z "$(ls "$HOME/units")" ] || exit 1
[ ! -e "$T/dies" ] || { rm "$T/dies"; kill -9 -- "-$(ps -o pgid= -p $$ | tr -d ' ')"; }
touch "$T/repairing"; [ ! -e "$T/slow repair" ] || sleep 3  # sleep-ok: one that takes its time
printf 'read by the old one' > "$HOME/.local/state/vendetta/notifications/messaging-1.json"
"""
GH = """#!/usr/bin/env python3
import json, os, shutil, sys
t = os.environ["T"]; said = json.load(open(t + "/gh.json")); path = sys.argv[-1]
if sys.argv[1] == "run":
    name = sys.argv[sys.argv.index("-n") + 1]; to = sys.argv[-1]
    open(t + "/downloads", "a").write(sys.argv[3] + " " + name + "\\n"); shutil.copytree(t + "/" + name, to, dirs_exist_ok=True)
elif "/message-log/" in path: print(f"const FORMAT: i64 = {2 if path[-40:] in said['log2'] else 1};")
elif "/coordinator.rs" in path and path[-40:] in said["calls"]: print("pub const LINK_PROTOCOL: u32 = 8;\\npub const CALLS_PROTOCOL: u32 = 8;")
elif "/contents/" in path: print("pub const LINK_PROTOCOL: u32 = 7;")
elif "/compare/" in path: old, new = path.split("/")[-1].split("..."); print(json.dumps({"status": "ahead" if old < new else "behind"}))
elif "head_sha=" in path: print(json.dumps({"workflow_runs": said["runs"][path.split("head_sha=")[1][:40]]}))
elif "/artifacts" in path: print(json.dumps({"artifacts": [{"expired": path[-40:] in said["expired"]}]}))
elif "/workflows/build.yml/runs" in path: print(json.dumps({"workflow_runs": [{"id": i, "display_title": "build " + c, "head_sha": c} for c, i in said["built"]]}))
elif "/workflows/" in path: print(json.dumps({"workflow_runs": [{"head_sha": c, "id": i} for c, i in said["merged"]]}))
elif "/commits/" in path: print(json.dumps({"sha": path[-40:]}))
"""


def write(path: Path, text: str) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text)
    path.chmod(0o755)


def sources(commit: str) -> str:
    return commit[::-1] + "0" * 24


def worker(commit: str) -> str:
    return VENDETTA.replace("COMMIT", commit).replace("SOURCES", sources(commit)).replace("STATE", "failed" if commit == BAD else "running")


def archives(top: Path, commit: str, text: str = "") -> None:
    made, folder = top / "made" / commit, top / f"vendetta-{commit}"
    shutil.rmtree(folder, ignore_errors=True)
    write(made / "core/vendetta", worker(commit) + text)
    write(made / "plugins/app/vendetta-app", f"app of {commit}")
    write(made / "plugins/web/vendetta-web", f"web app of {commit}")
    write(made / "kit/install.sh", INSTALL)
    write(made / "kit/marketplace/apps.json", commit)
    write(made / "kit/integrations/vendetta-coordinator.service", commit)
    folder.mkdir()
    for name, part in (("kit", "kit"), *((f"{part}-{target}", part) for target in TARGETS for part in ("core", "plugins"))):
        with tarfile.open(folder / f"vendetta-{name}.tar.gz", "w:gz") as tar:
            for file in sorted((made / part).iterdir()):
                tar.add(file, file.name)
    (folder / "SHA256SUMS").write_text("".join(
        f"{hashlib.sha256(file.read_bytes()).hexdigest()}  {file.name}\n" for file in sorted(folder.glob("*.gz"))))


def machine(top: Path, name: str) -> Path:
    home = top / name
    write(home / ".local/bin/vendetta", worker(OLD))
    write(home / ".local/share/vendetta/marketplace/vendetta/apps.json", OLD)
    write(home / ".local/share/vendetta/web/index.html", OLD)  # served by versions before vendetta-web
    write(home / ".local/bin/.vendetta-commit", OLD)
    if name in ("edge", "air"):  # with the web app at an address of its own
        write(home / ".local/bin/vendetta-web", OLD)
    started = f"{{}} {(home / '.local/bin/vendetta').stat().st_ino}\n"
    if name == "edge":
        (home / ".local/state/vendetta-coordinator").mkdir(parents=True)
        write(home / "units/vendetta-coordinator.service", started.format(11))
        write(home / COORDINATOR_UNIT, OLD)
        write(home / ".local/state/vendetta-coordinator/plugins/vendetta/notifications/app-topics.json", "chats")
        write(home / f"units/{WEB}", started.format(12))
        return home
    if name == "desk":  # it was the coordinator once
        (home / ".local/state/vendetta-coordinator").mkdir(parents=True)
    if name == "air":  # a Mac
        for tool, text in (("podman", PODMAN), ("docker", "#!/bin/bash\nexit 1\n"), ("curl", CURL)):
            write(home / ".local/bin" / tool, text)  # before Homebrew's on its PATH
        write(home / "Library/LaunchAgents/dev.vendetta.web.plist", "")
    for pid, unit in enumerate(("notify", "schedule", "web") if name == "air" else (NOTIFY, SCHEDULE), 21):
        write(home / "units" / unit, started.format(pid))
    write(home / ".config/vendetta/install.toml", f'plugins = "app"\nsource = "/none"\nrevision = "{OLD}"\n')
    write(home / ".config/systemd/user/vendetta-notify.service", f'Environment="PATH={os.environ["PATH"]}"\n')
    write(home / ".local/state/vendetta/notifications/messaging-1.json", "chats")
    return home


def main() -> None:
    with tempfile.TemporaryDirectory(prefix="vendetta-deploy-") as folder:
        top = Path(folder).resolve()
        for name, text in (("ssh", SSH), ("uname", UNAME), ("systemctl", SYSTEMCTL), ("readlink", READLINK), ("gh", GH),
                           ("launchctl", LAUNCHCTL), ("df", DF), ("journalctl", JOURNALCTL), ("systemd-run", SYSTEMD_RUN),
                           ("podman", PODMAN), ("docker", "#!/bin/bash\nexit 1\n"), ("curl", CURL), ("caffeinate", "#!/bin/bash\n"),
                           ("sqlite3", SQLITE.replace("REAL", shutil.which("sqlite3") or "sqlite3-is-missing")), ("ldd", "#!/bin/bash\n")):
            write(top / "bin" / name, text)
        os.environ.update(T=str(top), PATH=f"{top}/bin:{os.environ['PATH']}", XDG_CONFIG_HOME=str(top / "config"),
                          HOME=str(top / "me"), VENDETTA_TEST_DEPLOY_SETTLE_MS="1500", VENDETTA_TEST_DEPLOY_LOOK_MS="1000",
                          VENDETTA_TEST_DEPLOY_MOVE_MS="1000")
        write(top / "config/vendetta/config.toml", f'[deploy]\nssh_command = "{top}/bin/ssh"\n[deploy.hosts.me]\n' + "".join(
            f'[deploy.hosts.{name}]\nssh = "{name}"\n' for name in ("edge", "desk", "lap", "air", "asleep")))
        names = ("me", "edge", "desk", "lap", "air")
        homes = {name: machine(top, name) for name in names}
        desk, lap, air = homes["desk"], homes["lap"], homes["air"]
        # On desk a person and a micro VM, whose program an install replaces too.
        (desk / ".local/state/vendetta/people/ann/state").mkdir(parents=True)
        for pid, unit in ((31, ANN), (32, VM)):
            write(desk / "units" / unit, f"{pid} 1\n")
        vm = (desk / "units" / VM).read_text()
        box = desk / "boxes/chats"
        write(box, f"person {sources(OLD)} idle\n")
        # On lap the checkout plugins are built from is on a branch: someone works in it.
        subprocess.run(["git", "init", "-q", str(top / "checkout")], check=True)
        write(lap / ".config/vendetta/install.toml", f'plugins = "app"\nsource = "{top}/checkout"\nrevision = "{OLD}"\n')
        log = lap / ".local/state/vendetta/log/log.db"
        log.parent.mkdir()
        with sqlite3.connect(log) as db:
            db.executescript("CREATE TABLE row (id, chat, state, request, data, text); INSERT INTO row (text) VALUES ('kept')")
        db.close()
        for commit in (OLD, NEW, BAD):
            archives(top, commit)

        def said(log2=(), calls=(), checks="success", merged=((RED, 1), (NEW, 2)), built=None, image="success", expired=()):
            def runs(checks):
                return [{"path": f".github/workflows/{name}.yml", "status": "completed", "conclusion": state, "id": 2}
                        for name, state in (("after-merge", checks), ("sandbox-image", image))]
            if built is None:
                built = ((NEW, 12), (OLD, 11), (BAD, 13))
            (top / "gh.json").write_text(json.dumps({"log2": log2, "calls": calls, "expired": expired, "merged": merged, "built": built, "runs": {
                OLD: runs("success"), NEW: runs(checks), BAD: runs("success"), RED: runs("failure")}}))

        def deploy(*args, ok=True):
            done = subprocess.run([sys.executable, str(ROOT / "scripts/deploy/deploy.py"), *args], cwd=ROOT,
                                  capture_output=True, text=True, timeout=90)
            said = done.stdout + done.stderr
            if ok and "--host" not in args:  # one of the config's machines is asleep, which is no success
                assert done.returncode and re.search(r"\ndeploy: left out asleep(, edge)?\n$", said), said
            else:
                assert (done.returncode == 0) == ok, said
            return said

        awake = [word for name in names for word in ("--host", name)]
        edge = homes["edge"]

        def ends(at, *args):
            """deploy.py with ARGS, killed once AT holds: its session, and with it all it left there, is gone."""
            begun = subprocess.Popen([sys.executable, str(ROOT / "scripts/deploy/deploy.py"), *args],
                                     stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, start_new_session=True)
            wait(at)
            os.killpg(begun.pid, signal.SIGKILL)
            begun.wait()

        def running(home):
            return next(c for c in (OLD, NEW, BAD) if c in (home / ".local/bin/vendetta").read_text())

        def all_run(commit, coordinator=""):
            runs = {**dict.fromkeys(homes, commit), "edge": coordinator or commit}
            assert {name: running(home) for name, home in homes.items()} == runs
            assert all((home / ".local/share/vendetta/marketplace/vendetta/apps.json").read_text() == commit for name, home in homes.items() if name != "edge")
            assert all((home / ".local/share/vendetta/web/index.html").read_text() == OLD for home in homes.values())
            assert {name: len(list((home / "units").iterdir())) for name, home in homes.items()} == {"me": 2, "edge": 2, "desk": 4, "lap": 2, "air": 3}

        def state(home):
            return (home / ".cache/vendetta-deploy/state").read_text()

        def back_to_old():
            out = deploy("--back", NEW[:9])
            assert [line.split()[1] for line in out.splitlines() if "restarted" in line][0] == "edge", out
            all_run(OLD)

        said()
        out = deploy("--dry-run")
        assert f"{NEW[:9]}: me + desk + lap + air\n" in out, out
        assert "asleep       NOT DEPLOYED: it did not answer" in out and "edge         NOT DEPLOYED: the coordinator goes last" in out, out
        assert f"{NEW[:9]}: me + desk + lap + air, then edge\n" in deploy("--dry-run", *awake)
        assert not list(top.glob("*/.cache")), "a dry run copied something"
        assert "is not green on main: after-merge.yml: failure" in deploy(RED, ok=False)
        said(checks="failure")
        assert "no commit of main has a green" in deploy(ok=False)
        said(expired=[NEW])
        assert f"gh workflow run build.yml --ref main -f commit={NEW}" in deploy(ok=False)
        assert f"GitHub keeps no build of {NEW[:9]}: gh workflow run build.yml --ref main -f commit={NEW}" in deploy(NEW, ok=False)
        said(built=())
        assert f"gh workflow run build.yml --ref main -f commit={NEW}" in deploy(NEW, ok=False)
        all_run(OLD)

        # A damaged archive, or a full disk: nothing is installed anywhere.
        said()
        packed = top / f"vendetta-{NEW}/vendetta-kit.tar.gz"
        whole = packed.read_bytes()
        packed.write_bytes(whole[:-1] + b"x")
        assert "does not match" in deploy(ok=False)
        packed.write_bytes(whole)
        (top / "full").touch()
        assert "the disk is too full" in deploy(ok=False)
        (top / "full").unlink()
        record = lap / ".config/vendetta/install.toml"
        text = record.read_text()
        record.write_text(text.replace('"app"', '"app" # note'))
        assert "cannot read plugins" in deploy(ok=False)
        record.write_text(text)
        # A person's agent is at work, or is not known to rest: between the install and its sandbox's move a message
        # to it would be refused.
        box.write_text(f"person {sources(OLD)} running\n")
        assert "1 agents in people's sandboxes are at work" in deploy(ok=False)
        box.write_text(f"person {sources(OLD)} idle\n")
        for silent, says in (("no word", "a sandbox does not say"), ("no podman", "podman does not answer")):
            (top / silent).touch()
            out = deploy(ok=False)
            assert says in out and "nothing installed anywhere" in out, out
            (top / silent).unlink()
        all_run(OLD)

        # A version whose plugin fails: every machine goes back, and what it installed is gone.
        out = deploy(BAD, ok=False)
        assert out.count("it is back on what it ran\n") >= 4 and "plugins not running: app" in out, out
        assert running(desk) == running(lap) == running(air) == OLD
        assert f'revision = "{OLD}"' in (desk / ".config/vendetta/install.toml").read_text()
        assert (desk / ".local/bin/.vendetta-commit").read_text() == OLD
        assert (desk / f".cache/vendetta-deploy/{BAD}/before/chats/notifications_messaging-1.json").read_text() == "chats"
        assert "did not come" not in out and "open=''" in state(desk), state(desk)
        assert "the last deploy here was" in deploy("--back", NEW, "--host", "edge", ok=False)
        assert "asked" not in out and not (edge / ".cache/vendetta-deploy/state").exists(), "the coordinator goes last"
        all_run(OLD)

        # One whose scheduler ends as it starts goes back too.
        archives(top, NEW, "# CRASHES")
        shutil.rmtree(top / f"me/.cache/vendetta-deploy-downloads/{NEW}")
        out = deploy(NEW, "--host", "desk", ok=False)
        assert f"not running: {SCHEDULE}; it is back on what it ran\n" in out, out
        archives(top, NEW)
        shutil.rmtree(top / f"me/.cache/vendetta-deploy-downloads/{NEW}")
        all_run(OLD)

        # The newest green commit, everywhere that answers, through a lost connection; then nothing is left to do.
        (top / "drop").write_text("install")
        out = deploy()
        assert "asleep       NOT DEPLOYED" in out and "people updated" in out and "going back" not in out, out
        # A computer that is off stays old, and so does the coordinator, whose messages it would refuse.
        all_run(NEW, OLD)
        assert "asleep did not answer" in out and "nothing to do" in deploy(), out
        assert "edge         never got" in deploy("--back", NEW, *awake)
        all_run(OLD)
        whole = deploy()
        # A sandbox on the old image would refuse them too: a person's is brought along again, an own one waited for.
        box.write_text(f"person {sources(OLD)} idle\n")
        own = lap / "boxes/groceries"
        write(own, f"own {sources(OLD)}\n")
        out = deploy(*awake, ok=False)
        assert "1 sandboxes still run the old image" in out and "the coordinator goes last: lap is not done" in out, out
        assert sources(NEW) in box.read_text() and "people updated" in out, out
        all_run(NEW, OLD)
        own.write_text(f"own {sources(NEW)}\n")
        # Its connection is lost by then: it is named, and the others are looked at all the same.
        (top / "gone").touch()
        deploy("--back", NEW, "--host", "lap")
        out = deploy(*awake, ok=False)
        assert "edge         NOT DEPLOYED: the coordinator goes last: facts: the connection was lost" in out, out
        assert f"lap          no deploy is open; the last, {NEW[:9]}: install ended" in out, out
        (top / "gone").unlink()
        # So would a computer the coordinator sees that no one asked for, and one it does not list.
        write(top / "odd", f'[{{"id": "x", "name": "old one", "state": "offline", "revision": "{OLD}"}},'
              f'{{"id": "edge", "name": "beside it", "state": "linked", "revision": "{OLD}"}}]')
        out = deploy("--host", "edge", "--host", "me", ok=False)
        assert "beside it runs" not in out, out
        assert f"old one runs {OLD[:9]}" in out and "does not list me" in out, out
        # One that won't come back is not waited for, unless it is linked after all, or was until the coordinator's restart.
        write(top / "odd", json.dumps([{"id": name, "name": name, "state": state, "awaited": awaited, "revision": OLD}
                                       for name, state, awaited in (("w", "unreachable", False), ("x", "linked", False), ("y", "unreachable", True))]))
        out = deploy("--host", "edge", "--gone", "w", "--gone", "x", "--gone", "y", ok=False)
        assert f"the coordinator goes last: x runs {OLD[:9]}, y runs {OLD[:9]}\n" in out, out
        (top / "odd").unlink()
        write(top / "mute", OLD)
        assert "does not say which computers it sees" in deploy("--host", "edge", ok=False)
        # A new one that says nothing, or whose web app does not answer, goes back.
        for silent, says in (("mute", "the coordinator does not answer"), ("no web", "the web app does not answer")):
            write(top / silent, NEW)
            out = deploy("--host", "edge", ok=False)
            assert f"{says}; it is back on what it ran" in out and "deploy: failed on edge" in out, out
            (top / silent).unlink()
            all_run(NEW, OLD)
        kept = f".cache/vendetta-deploy/{NEW}/before/chats"
        assert [file.read_text() for file in (edge / kept).glob("*app-topics.json")] == ["chats"], list((edge / kept).iterdir())
        assert (edge / COORDINATOR_UNIT).read_text() == OLD
        out = deploy(*awake)
        assert "all done" in out, out
        out += whole
        assert (edge / ".local/bin/vendetta-web").read_text() == f"web app of {NEW}"
        assert f"vendetta plugin install needs a clean checkout at {NEW[:9]}, which {top}/checkout is not" in out, out
        all_run(NEW)
        assert (edge / COORDINATOR_UNIT).read_text() == NEW
        assert [folder.name for folder in (top / "me/.cache/vendetta-deploy-downloads").iterdir()] == [NEW]
        assert (desk / "people.calls").exists() and not (lap / "people.calls").exists()
        assert "nothing to do" in deploy()
        # What each says of itself and, with a log, its faults, counted: after a deploy, and when only looked at.
        for said_by in (out, deploy("--look", ok=False)):
            assert f"no deploy is open; the last, {NEW[:9]}: install ended" in said_by, said_by
            for told in ("2 A chat's history: could not be read", "1 Not resumed: failed", "1 Owner: failed", "1 vendetta-tools: could not start",
                         "1 another line: could not start", "1 another line: failed", "1 another line: message log"):
                assert told in said_by, said_by
            assert "sent" not in said_by and "dentist" not in said_by.lower() and "0a1b" not in said_by, said_by
            assert f"sees desk linked on {NEW[:9]}" in said_by, said_by
        assert "asleep       NOT SEEN" in said_by, said_by
        (top / "no journal").touch()
        assert "its journal could not be read" in deploy("--look", ok=False)
        (top / "no journal").unlink()
        assert "--look only looks" in deploy("--look", "--back", NEW, "--host", "lap", ok=False)
        # One that hangs once it was reached is asked once, and holds no one up.
        (top / "hang").touch()
        os.environ["VENDETTA_TEST_DEPLOY_ANSWER_MS"] = "2000"
        assert "FAILED: look: the connection was lost: no answer in 2 s" in deploy("--look", "--host", "lap", ok=False)
        assert (top / "hung").read_text() == "lap\n", "a look is tried once"
        (top / "hang").unlink()
        # A worker that hangs answers nothing, and its machine's deploy and faults are said at once all the same.
        (top / "stuck").touch()
        said_by = deploy("--look", "--host", "desk")
        assert "no deploy is open" in said_by and "1 Not resumed: failed" in said_by, said_by
        said_by = deploy("--look", "--host", "edge", ok=False)
        assert "1 Not resumed: failed" in said_by and "FAILED: facts: the connection was lost: no answer in 2 s" in said_by, said_by
        (top / "stuck").unlink()
        # An answer of another shape, and ssh's own error, which names the address.
        for odd in ('["desk"]', '{"workers": 3}', '7', 'no JSON', '[{"id": "desk", "revision": 7}]', '[{"id": ["desk"]}]'):
            (top / "odd").write_text(odd)
            said_by = deploy("--look", "--host", "edge", ok=False)
            assert "no deploy is open" in said_by and "FAILED: the coordinator does not say" in said_by, said_by
        (top / "odd").unlink()
        (top / "refuse").touch()
        said_by = deploy("--look", "--host", "lap", ok=False)
        assert "Connection refused" in said_by and "100.64" not in said_by and "lap.net" not in said_by, said_by
        (top / "refuse").unlink()
        spec = importlib.util.spec_from_file_location("deploy_py", ROOT / "scripts/deploy/deploy.py")
        deploy_py = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(deploy_py)
        for told, says in (("Offending key in /Users/ann/.ssh/known_hosts:5", "Offending key in ~/.ssh/known_hosts:5"),
                           ("ssh: box.corp.example: Name or service not known", "ssh: …: Name or service not known"),
                           ("no install.toml, kit.tar.gz; dev.vendetta.notify failed", "no install.toml, kit.tar.gz; dev.vendetta.notify failed"),
                           ("x" * 60_000 + " lost", "… lost")):
            assert deploy_py.nameless(told) == says, deploy_py.nameless(told)[:200]
        for agents in ('{"agents": 3}', '{"agents": ["k"]}', '{"agents": [{"pid": 1}]}', '7'):
            assert deploy_py.parsed(f"@@agents\n{agents}\n@@end\n")["agents"] is None, agents
        assert deploy_py.parsed('@@link\n{"state": "linked", "worker_id": ["a"]}\n@@end\n')["link"] is None
        programs = re.findall(r"^bin vendetta-([a-z-]+)", (ROOT / "integrations/binaries.txt").read_text(), re.M)
        known = re.search(r'^known="(.*?)"', (ROOT / "scripts/deploy/host.sh").read_text(), re.M | re.S)[1]
        assert set(known.replace("\\\n", "").split()) == set(programs), "host.sh's `known` is not binaries.txt's"
        del os.environ["VENDETTA_TEST_DEPLOY_ANSWER_MS"]
        # What it may restart, and no other: a micro VM ends with every agent in it.
        assert (desk / "units" / VM).read_text() == vm and VM not in (desk / "calls").read_text()
        assert (desk / "units" / ANN).read_text() != "31 1\n"
        assert f"--user restart {WEB}" in (homes["edge"] / "calls").read_text()
        # No release the plugins would be asked of; the checkout someone works in stays named, and untouched.
        record = (lap / ".config/vendetta/install.toml").read_text()
        assert record == f'plugins = "app"\nsource = "{top}/checkout"\nrevision = "{NEW}"\n', record
        assert not list((lap / ".cache").rglob("*log.db")), "the log was copied for a version of the same format"

        # An older commit only when it is named.
        said(merged=((OLD, 1),))
        assert "left alone" in deploy()
        all_run(NEW)

        # A deploy that installs nothing leaves the way back from the one before.
        said()
        box.write_text(f"person {sources(NEW)} running\n")
        assert "nothing installed anywhere" in deploy(BAD, *awake, ok=False)
        box.write_text(f"person {sources(NEW)} idle\n")
        (top / "full").touch()
        assert "the disk is too full" in deploy(BAD, *awake, ok=False)
        (top / "full").unlink()
        back_to_old()
        # From NEW on, computers call each other only through a coordinator as new: all machines are on and every
        # sandbox rests, or nothing changes; and one that ends without the coordinator says what that means.
        said(calls=[NEW])
        out = deploy(ok=False)
        assert "computers call each other only through a coordinator as new, and asleep did not answer" in out, out
        # So are the coordinator, and every computer it knows: else nothing is installed, not even downloaded.
        shutil.rmtree(top / f"me/.cache/vendetta-deploy-downloads/{NEW}", ignore_errors=True)
        out = deploy("--host", "lap", ok=False)
        assert "the coordinator's machine is not in this run" in out, out
        listed = [{"id": name, "state": "linked", "revision": OLD} for name in names if name != "edge"]
        away = {"id": "x", "name": "old one", "state": "unreachable", "revision": OLD}
        write(top / "odd", json.dumps([*listed, away]))
        out = deploy(*awake, ok=False)
        assert f"old one runs {OLD[:9]} and is not in this run: update it with the others, or remove it" in out, out
        assert f"{NEW[:9]}: me + desk + lap + air, then edge\n" in deploy(*awake, "--gone", "old one", "--dry-run")
        # One of this run whose worker does not answer is named as that, not as missing.
        write(top / "odd", json.dumps(listed))
        (top / "no link").touch()
        out = deploy(*awake, ok=False)
        assert "the worker of lap does not answer" in out and "not in this run" not in out, out
        (top / "no link").unlink()
        write(top / "odd", json.dumps([*listed, {**away, "revision": NEW}]))
        assert f"{NEW[:9]}: me + desk + lap + air, then edge\n" in deploy(*awake, "--dry-run")
        write(top / "odd", "7")
        assert "does not say which computers it sees" in deploy(*awake, ok=False)
        (top / "odd").unlink()
        assert not (top / f"me/.cache/vendetta-deploy-downloads/{NEW}").exists()
        # A computer that has no coordinator calls no other.
        (top / "alone").touch()
        assert f"{NEW[:9]}: lap\n" in deploy("--host", "lap", "--dry-run")
        (top / "alone").unlink()
        all_run(OLD)
        own.write_text(f"own {sources(OLD)} running\n")
        assert "1 agents in sandboxes are at work" in deploy(*awake, ok=False)
        all_run(OLD)
        own.write_text(f"own {sources(OLD)} idle\n")
        out = deploy(*awake, ok=False)
        assert f"cannot call each other until edge is on it too: run this again, or go back with --back {NEW[:9]}" in out, out
        all_run(NEW, OLD)
        # A coordinator that calls them linked, but too old for calls, sees them all the same.
        own.write_text(f"own {sources(NEW)} idle\n")
        (top / "old link").touch()
        assert "all done" in deploy(*awake)
        (top / "old link").unlink()
        said()
        # A version that may change the message log's format: SQLite's copy, made with the worker stopped.
        back_to_old()
        said(log2=[NEW])
        (lap / "calls").unlink()
        deploy("--host", "lap")
        with sqlite3.connect(lap / f".cache/vendetta-deploy/{NEW}/before/chats/log_log.db") as db:
            assert db.execute("SELECT text FROM row").fetchall() == [("kept",)]
        db.close()
        assert f"stop --job-mode=ignore-dependencies {NOTIFY}" in (lap / "calls").read_text()
        said()
        # The web app came after it: going back takes its program, and the service that would look for it.
        write(lap / ".local/bin/vendetta-web", NEW)
        write(lap / "units" / WEB, "41 1\n")
        deploy("--back", NEW, "--host", "lap")
        assert f"--user disable --now {WEB}" in (lap / "calls").read_text() and not (lap / ".local/bin/vendetta-web").exists()
        all_run(OLD)

        # The copy fails with no deploy.py left to go back: the services stopped for it run again.
        os.environ["VENDETTA_TEST_DEPLOY_LOOK_MS"] = "60000"
        said(log2=[NEW])
        (top / "broken").write_text("2")
        begun = subprocess.Popen([sys.executable, str(ROOT / "scripts/deploy/deploy.py"), "--host", "lap"],
                                 stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, start_new_session=True)
        wait(lambda: (top / "began").exists())
        assert not (lap / "units" / NOTIFY).exists()
        os.killpg(begun.pid, signal.SIGKILL)
        begun.wait()
        wait(lambda: (lap / "units" / NOTIFY).exists() and (lap / "units" / SCHEDULE).exists())
        assert "--scope" in (lap / "scopes").read_text(), "an install in its caller's pane ends with it"
        for left in ("broken", "began"):
            (top / left).unlink()
        said()

        # Going back is cut short, and the same commit comes again before the machine's own watch looks: what is
        # left of before/ is put back first.
        (top / "cut").touch()
        deploy("--back", NEW, "--host", "lap", ok=False)
        assert "reached=back\n" in state(lap) and "open=1" in state(lap), state(lap)
        deploy("--host", "lap")
        assert running(lap) == NEW
        os.environ["VENDETTA_TEST_DEPLOY_LOOK_MS"] = "1000"

        # Going back by hand is checked too.
        (top / "dead").touch()
        out = deploy("--back", NEW, "--host", "lap", ok=False)
        assert f"it went back, but: not running: {NOTIFY} {SCHEDULE}" in out and "all done" not in out, out
        (top / "dead").unlink()
        for unit in (NOTIFY, SCHEDULE):
            subprocess.run(["systemctl", "--user", "restart", unit], env={**os.environ, "HOME": str(lap)}, check=True)
        calls = (lap / "calls").read_text().splitlines()
        assert f"--user reset-failed {NOTIFY}" in calls, calls
        all_run(OLD)

        # deploy.py ends while a Mac installs: the install does not. Another commit waits for it to be
        # checked, and the same one checks it against what ran before.
        (top / "slow").touch()
        begun = subprocess.Popen([sys.executable, str(ROOT / "scripts/deploy/deploy.py"), "--host", "air"],
                                 stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, start_new_session=True)
        wait(lambda: (top / "began").exists())
        os.killpg(begun.pid, signal.SIGKILL)
        begun.wait()
        assert "did not end on air" in deploy(BAD, "--host", "air", ok=False)
        wait(lambda: "install\\ ended" in state(air))
        (top / "slow").unlink()
        # A kit that does not unpack leaves the one going back needs.
        there = air / f".cache/vendetta-deploy/{NEW}"
        (there / "vendetta-kit.tar.gz").write_bytes(b"no archive")
        for part in ("core", "plugins"):
            shutil.copy(top / f"vendetta-{NEW}/vendetta-{part}-{TARGETS[1]}.tar.gz", there)
        (there / "SHA256SUMS").write_text("".join(
            f"{hashlib.sha256(file.read_bytes()).hexdigest()}  {file.name}\n" for file in there.glob("*.gz")))
        taken = subprocess.run(["bash", str(ROOT / "scripts/deploy/host.sh"), "take", NEW, "again"],
                               env={**os.environ, "HOME": str(air)}, capture_output=True, text=True)
        assert taken.returncode and (there / "kit/install.sh").exists(), taken.stdout + taken.stderr
        assert running(air) == NEW and len(list((air / "units").iterdir())) == 3
        assert "it is done again, and checked" in deploy("--host", "air")
        assert "open=''" in state(air) and "nothing to do" in deploy("--host", "air")
        deploy("--back", NEW, "--host", "air")

        # Going back while an install runs stops it first.
        (top / "slow").touch()
        (top / "began").unlink()
        begun = subprocess.Popen([sys.executable, str(ROOT / "scripts/deploy/deploy.py"), "--host", "desk"],
                                 stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        wait(lambda: (top / "began").exists())
        deploy("--back", NEW, "--host", "desk")
        begun.wait(60)
        (top / "slow").unlink()
        all_run(OLD)
        assert (desk / "units" / VM).read_text() == vm

        # Where the coordinator is may be unknown, and it goes back first.
        deploy("--host", "me")
        assert "which goes back first, is not among the rest" in deploy("--back", NEW, "--host", "me", "--host", "asleep", ok=False)
        deploy("--back", NEW, "--host", "me")
        # Whether that is free is only looked at.
        assert "going back is free" in deploy("--back", NEW, "--dry-run", "--host", "me", "--host", "desk")
        write(edge / ".config/vendetta/coordinator.toml", "[[shared]]\n[shared.settings.harnesses.codex]\nargs = ['x']\n")
        out = deploy("--back", NEW, "--dry-run", "--host", "edge", ok=False)
        assert "harnesses.codex.args" in out and "failed on edge" in out, out
        write(edge / ".config/vendetta/coordinator.toml", "[plugins.speech]\nenabled = true\n")
        out = deploy("--back", NEW, "--dry-run", "--host", "edge", ok=False)
        assert "speech" in out and "failed on edge" in out, out
        (edge / ".config/vendetta/coordinator.toml").unlink()
        all_run(OLD)
        # Going back takes out what the old version can't read, with no word of anyone's.
        deploy(NEW, "--host", "lap")
        chat = lap / ".local/state/vendetta/notifications/messaging-app-native-owner.json"
        write(chat, '{"topics":[],"owed":[{"request":"r","sequence":1,"destination":{},"message":"m"}],"generation":1}')
        assert "takes out 1 messages" in deploy("--back", NEW, "--host", "lap")
        assert chat.read_text() == '{"topics":[],"generation":1}' and len(list(chat.parent.glob(chat.name + ".before-back-*"))) == 1
        # One that is asleep was not put back.
        assert "NOT PUT BACK" in deploy("--back", NEW, "--host", "asleep", ok=False)

        # What the new version saved is made readable for the old one: on going back, with every service stopped.
        chats = lap / ".local/state/vendetta/notifications/messaging-1.json"
        repair = top / "repair"
        write(repair, REPAIR)
        for step in ("fails to try", "fails"):
            (top / step).touch()
            out = deploy(NEW, "--host", "lap", "--repair", str(repair), ok=step == "fails")
            if step == "fails to try":
                assert "the repair for going back does not run here" in out and running(lap) == OLD, out
            (top / step).unlink()
        assert running(lap) == NEW and chats.read_text() == "chats"
        # One that fails, takes too long or would run beside a service leaves the services up and going back open.
        # The machine tries once more, says why, and it can be done again.
        os.environ |= {"VENDETTA_TEST_DEPLOY_REPAIR_MS": "1000", "VENDETTA_TEST_DEPLOY_STOP_MS": "1000"}
        for how, why in (("fails", "chats: disk full"), ("slow repair", "it did not end"), ("stays up", "a service did not stop in 1 s")):
            # Anew: a watch of a round before may wake and finish that one's way back.
            deploy(NEW, "--host", "lap", "--repair", str(repair))
            chats.write_text("chats")
            (top / how).touch()
            assert why in deploy("--back", NEW, "--host", "lap", ok=False)
            wait(lambda: set(unit.name for unit in (lap / "units").iterdir()) == {NOTIFY, SCHEDULE})
            said = deploy("--look", "--host", "lap")
            assert "FAILED: " in said and why in said and "goes back by itself" not in said, said
            (top / how).unlink()
        del os.environ["VENDETTA_TEST_DEPLOY_REPAIR_MS"], os.environ["VENDETTA_TEST_DEPLOY_STOP_MS"]
        deploy("--back", NEW, "--host", "lap")
        assert "no deploy is open" in deploy("--look", "--host", "lap") and "failed=''" in state(lap)
        assert running(lap) == OLD and chats.read_text() == "read by the old one", chats.read_text()
        chats.write_text("chats")

        # deploy.py ends as going back begins: it goes on, and the old version finds its chats.
        deploy(NEW, "--host", "lap", "--repair", str(repair))
        (top / "slow repair").touch()
        (top / "repairing").unlink()
        ends(lambda: (top / "repairing").exists(), "--back", NEW, "--host", "lap")
        wait(lambda: "open=''" in state(lap))
        (top / "slow repair").unlink()
        assert running(lap) == OLD and chats.read_text() == "read by the old one"
        assert set(unit.name for unit in (lap / "units").iterdir()) == {NOTIFY, SCHEDULE}
        # Going back itself is killed with the services stopped: the machine's watch finishes it.
        deploy(NEW, "--host", "lap", "--repair", str(repair))
        chats.write_text("chats")
        (top / "dies").touch()
        deploy("--back", NEW, "--host", "lap", ok=False)
        wait(lambda: "open=''" in state(lap))
        assert running(lap) == OLD and chats.read_text() == "read by the old one"
        assert set(unit.name for unit in (lap / "units").iterdir()) == {NOTIFY, SCHEDULE}

        # deploy.py ends before its checks, during the install or as they begin, on Linux and on a Mac: with no word
        # that all is well the machine goes back by itself, and a late one changes nothing.
        os.environ["VENDETTA_TEST_DEPLOY_WATCH_MS"] = "6000"
        # Its computers as if on BAD, so that the coordinator installs it.
        write(top / "odd", json.dumps([{"id": name, "state": "linked", "revision": BAD} for name in names if name != "edge"]))
        for begins, those in ((False, (lap, air)), (True, (lap, air)), (True, (edge,))):
            if not begins:
                (top / "began").unlink(missing_ok=True)
                (top / "slow").touch()
            ends(lambda: all(running(home) == BAD and "install\\ ended" in state(home) for home in those) if begins
                 else (top / "began").exists(), BAD, *(word for home in those for word in ("--host", home.name)))
            (top / "slow").unlink(missing_ok=True)
            wait(lambda: all("back\\ ended" in state(home) and "open=''" in state(home) for home in those))
            for home in those:
                late = subprocess.run(["bash", str(ROOT / "scripts/deploy/host.sh"), "done", BAD, "any"],
                                      env={**os.environ, "HOME": str(home)}, capture_output=True, text=True)
                assert late.returncode and "it did not stay" in late.stdout and running(home) == OLD, late.stdout
        (top / "odd").unlink()
        all_run(OLD)
        # One that deploy.py found good stays when that time is over.
        os.environ["VENDETTA_TEST_DEPLOY_WATCH_MS"] = "10000"
        deploy(NEW, "--host", "air")
        over = int(re.search(r"limit=(\d+)", state(air)).group(1)) + 2
        wait(lambda: time.time() > over)
        assert running(air) == NEW and "install\\ ended" in state(air), state(air)
        deploy("--back", NEW, "--host", "air")
        all_run(OLD)

        # A computer running both coordinator and worker at once: installs with install.sh,
        # checks both coordinator and worker facts, restarts coordinator before worker,
        # stops worker before coordinator on --back, and restores install.toml.
        for unit in (NOTIFY, SCHEDULE):
            write(edge / "units" / unit, f"77 {(edge / '.local/bin/vendetta').stat().st_ino}")
        write(edge / ".config/vendetta/install.toml", f'plugins = "app"\nrevision = "{OLD}"\n')
        write(edge / ".config/vendetta/config.toml", '[coordinator]\nurl = "http://127.0.0.1:8760"\n')
        write(top / "odd", json.dumps([{"id": name, "state": "linked", "revision": NEW} for name in names if name != "edge"]))
        (edge / "calls").unlink(missing_ok=True)
        out = deploy(NEW, "--host", "edge")
        assert "the coordinator and worker" in out and "1 agents" in out, out
        assert running(edge) == NEW and f'revision = "{NEW}"' in (edge / ".config/vendetta/install.toml").read_text()
        assert "runs " in deploy("--look", "--host", "edge")
        calls = (edge / "calls").read_text().splitlines()
        restarts = [line.split()[-1] for line in calls if " restart " in line]
        assert restarts.index("vendetta-coordinator.service") < restarts.index(NOTIFY), calls
        (edge / "calls").unlink(missing_ok=True)
        deploy("--back", NEW, "--host", "edge")
        (top / "odd").unlink()
        assert running(edge) == OLD
        back_calls = (edge / "calls").read_text().splitlines()
        stops = [line.split()[-1] for line in back_calls if " stop " in line]
        restarts = [line.split()[-1] for line in back_calls if " restart " in line]
        assert stops.index(NOTIFY) < stops.index("vendetta-coordinator.service"), back_calls
        # A plain stop would end the panes of a tmux server that lives in the service.
        assert all("--job-mode=ignore-dependencies" in line for line in back_calls if " stop " in line), back_calls
        assert restarts.index("vendetta-coordinator.service") < restarts.index(NOTIFY), back_calls
        assert f'revision = "{OLD}"' in (edge / ".config/vendetta/install.toml").read_text()

        # A coordinator that brought its worker up by itself has no install.toml:
        # updates only the programs already in ~/.local/bin, never runs install.sh or creates install.toml.
        (edge / ".config/vendetta/install.toml").unlink()
        write(edge / ".local/bin/vendetta-web", f"# old web {OLD}\n")
        before_bins = sorted(p.name for p in (edge / ".local/bin").iterdir() if not p.name.startswith("."))
        write(top / "odd", json.dumps([{"id": name, "state": "linked", "revision": NEW} for name in names if name != "edge"]))
        out = deploy(NEW, "--host", "edge")
        assert "the coordinator and worker" in out and running(edge) == NEW, out
        assert not (edge / ".config/vendetta/install.toml").exists(), "install.toml must not be created"
        after_bins = sorted(p.name for p in (edge / ".local/bin").iterdir() if not p.name.startswith("."))
        assert after_bins == before_bins, (before_bins, after_bins)
        assert NEW in (edge / ".local/bin/vendetta-web").read_text()
        deploy("--back", NEW, "--host", "edge")
        (top / "odd").unlink()
        assert running(edge) == OLD and OLD in (edge / ".local/bin/vendetta-web").read_text()
        assert not (edge / ".config/vendetta/install.toml").exists()
    print("deploy_commit: ok")


def wait(true) -> None:
    until = time.monotonic() + 30
    while not true():
        assert time.monotonic() < until, "waited 30 s"
        time.sleep(0.05)  # sleep-ok: looks again


if __name__ == "__main__":
    main()
