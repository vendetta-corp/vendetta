#!/usr/bin/env python3
"""scripts/deploy/deploy.py and host.sh whole, with stand-ins for ssh, gh, systemctl and vendetta: each
machine is a folder. No network, no login, and never this host's own install."""

import hashlib
import json
import os
import subprocess
import sys
import tarfile
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
OLD, NEW, BAD, RED = "a" * 40, "b" * 40, "c" * 40, "d" * 40
TARGET = "x86_64-unknown-linux-gnu"

SSH = """#!/bin/bash
[ -d "$T/$1" ] || exit 255
exec env HOME="$T/$1" XDG_RUNTIME_DIR="$T" bash -c "cd; $2"
"""
UNAME = """#!/bin/bash
case "$1" in -sm) echo Linux x86_64;; -m) echo x86_64;; *) echo Linux;; esac
"""
SYSTEMCTL = """#!/bin/bash
echo "$*" >> "$HOME/systemctl.calls"
case "$*" in *show-environment*) exit 1;; *is-active*) echo active;; *MainPID*) echo 0;; esac
"""
VENDETTA = """#!/bin/bash
# built from COMMIT
case "$*" in
    "coordinator status --json") printf '{"state": "linked", "worker_id": "%s"}' "${HOME##*/}";;
    "coordinator workers --json")
        printf '['; for h in desk lap; do
            printf '%s{"id": "%s", "state": "linked", "revision": "%s"}' "$c" $h "$(sed -n 's/^# built from //p' "$T/$h/.local/bin/vendetta")"; c=,
        done; printf ']';;
    "notify status") echo "running (PID 1; plugins: app=STATE)";;
    "agent list") echo '{"agents": [{"process_key": "k", "pid": 1, "provider": "codex"}]}';;
    "people update") echo updated >> "$HOME/people.calls";;
esac
"""
INSTALL = """#!/bin/bash
install_web() { mkdir -p "$HOME/.local/share/vendetta/web"; cp "$1/dist/"* "$HOME/.local/share/vendetta/web/"; }
save_record() { printf 'plugins = "%s"\\nsource = "%s"\\nrevision = "%s"\\n' "$2" "$3" "$4" > "$1"; }
if [[ "${BASH_SOURCE[0]}" == "$0" ]]; then
    set -e; from="${VENDETTA_RELEASE_URL#file://}"
    tar -xzf "$from/vendetta-core-x86_64-unknown-linux-gnu.tar.gz" -C "$HOME/.local/bin"
    install_web web; printf 'plugins = "app"\\nsource = "%s"\\nrelease = "%s"\\n' "$PWD" "$2" > "$HOME/.config/vendetta/install.toml"
fi
"""
GH = """#!/usr/bin/env python3
import json, os, shutil, sys
t = os.environ["T"]; said = json.load(open(t + "/gh.json")); path = sys.argv[-1]
if sys.argv[1] == "run":
    name = sys.argv[sys.argv.index("-n") + 1]; to = sys.argv[-1]
    open(t + "/downloads", "a").write(sys.argv[3] + " " + name + "\\n"); shutil.copytree(t + "/" + name, to, dirs_exist_ok=True)
elif "/contents/" in path: print("pub const LINK_PROTOCOL: u32 = 7;" if path[-40:] not in said["link8"] else "pub const LINK_PROTOCOL: u32 = 8;")
elif "head_sha=" in path: print(json.dumps({"workflow_runs": said["runs"][path.split("head_sha=")[1][:40]]}))
elif "/artifacts" in path: print(json.dumps({"artifacts": [{"expired": path[-40:] in said["expired"]}]}))
elif "/workflows/" in path: print(json.dumps({"workflow_runs": [{"head_sha": c, "id": i} for c, i in said["merged"]]}))
elif "/commits/" in path: print(json.dumps({"sha": path[-40:]}))
"""


def write(path: Path, text: str) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text)
    path.chmod(0o755)


def worker(commit: str) -> str:
    return VENDETTA.replace("COMMIT", commit).replace("STATE", "failed" if commit == BAD else "running")


def archives(top: Path, commit: str) -> None:
    made, folder = top / "made" / commit, top / f"vendetta-{commit}"
    write(made / "core/vendetta", worker(commit))
    write(made / "plugins/app/vendetta-app", f"app of {commit}")
    write(made / "kit/install.sh", INSTALL)
    write(made / "kit/web/dist/index.html", commit)
    folder.mkdir()
    for name, part in (("kit", "kit"), (f"core-{TARGET}", "core"), (f"plugins-{TARGET}", "plugins")):
        with tarfile.open(folder / f"vendetta-{name}.tar.gz", "w:gz") as tar:
            for file in sorted((made / part).iterdir()):
                tar.add(file, file.name)
    (folder / "SHA256SUMS").write_text("".join(
        f"{hashlib.sha256(file.read_bytes()).hexdigest()}  {file.name}\n" for file in sorted(folder.glob("*.gz"))))


def machine(top: Path, name: str) -> Path:
    home = top / name
    write(home / ".local/bin/vendetta", worker(OLD))
    write(home / ".local/share/vendetta/web/index.html", OLD)
    if name == "edge":
        (home / ".local/state/vendetta-coordinator").mkdir(parents=True)
        write(home / ".local/bin/.vendetta-commit", OLD)
    write(home / ".config/vendetta/install.toml", f'plugins = "app"\nsource = "/none"\nrevision = "{OLD}"\n')
    write(home / ".config/systemd/user/vendetta-notify.service", f'Environment="PATH={os.environ["PATH"]}"\n')
    return home


def main() -> None:
    with tempfile.TemporaryDirectory(prefix="vendetta-deploy-") as folder:
        top = Path(folder).resolve()
        for name, text in (("ssh", SSH), ("uname", UNAME), ("systemctl", SYSTEMCTL), ("gh", GH), ("ldd", "#!/bin/bash\n")):
            write(top / "bin" / name, text)
        os.environ.update(T=str(top), PATH=f"{top}/bin:{os.environ['PATH']}", XDG_CONFIG_HOME=str(top / "config"),
                          HOME=str(top / "me"), VENDETTA_TEST_DEPLOY_SETTLE_MS="500")
        write(top / "config/vendetta/config.toml", f'[deploy]\nssh_command = "{top}/bin/ssh"\n' + "".join(
            f'[deploy.hosts.{name}]\nssh = "{name}"\n' for name in ("edge", "desk", "lap", "asleep")))
        homes = {name: machine(top, name) for name in ("edge", "desk", "lap")}
        (homes["desk"] / ".local/state/vendetta/people/ann/state").mkdir(parents=True)
        for commit in (OLD, NEW, BAD):
            archives(top, commit)

        def said(link8=(), ci="success", merged=((RED, 1), (NEW, 2)), image="success", expired=()):
            def runs(ci):
                return [{"path": f".github/workflows/{name}.yml", "status": "completed", "conclusion": state, "id": 2}
                        for name, state in (("ci", ci), ("after-merge", "success"), ("sandbox-image", image))]
            (top / "gh.json").write_text(json.dumps({
                "link8": link8, "expired": expired, "merged": merged, "runs": {OLD: runs("success"), NEW: runs(ci), BAD: runs("success"), RED: runs("failure")}}))

        def deploy(*args, ok=True):
            done = subprocess.run([sys.executable, str(ROOT / "scripts/deploy/deploy.py"), *args], capture_output=True, text=True, timeout=60)
            assert (done.returncode == 0) == ok, done.stdout + done.stderr
            return done.stdout + done.stderr

        def running(home):
            return next(c for c in (OLD, NEW, BAD) if c in (home / ".local/bin/vendetta").read_text())

        def all_run(commit):
            assert {name: running(home) for name, home in homes.items()} == dict.fromkeys(homes, commit)
            assert all((home / ".local/share/vendetta/web/index.html").read_text() == commit for home in homes.values())

        said()
        out = deploy("--dry-run")
        assert f"{NEW[:9]}: edge + desk + lap" in out and "asleep" in out, out
        assert not list(top.glob("*/.cache")), "a dry run copied something"
        assert "is not green on main: ci.yml: failure" in deploy(RED, ok=False)
        said(ci="failure")
        assert "no commit of main has green" in deploy(ok=False)
        said(expired=[NEW])
        assert "no commit of main has green" in deploy(ok=False)
        assert "keeps no build" in deploy(NEW, ok=False)
        said(link8=[NEW])
        assert f"{NEW[:9]}: edge, then desk + lap" in deploy("--dry-run")
        all_run(OLD)

        # A damaged archive on its way: nothing is installed anywhere.
        said()
        packed = top / f"vendetta-{NEW}/vendetta-kit.tar.gz"
        whole = packed.read_bytes()
        packed.write_bytes(whole[:-1] + b"x")
        assert "does not match" in deploy(ok=False)
        all_run(OLD)
        packed.write_bytes(whole)

        # A version whose plugin fails: every machine goes back, and what it installed is gone.
        out = deploy(BAD, ok=False)
        assert out.count("it is back on what it ran") >= 2 and "plugins not running: app" in out, out
        assert running(homes["desk"]) == running(homes["lap"]) == OLD
        assert f'revision = "{OLD}"' in (homes["desk"] / ".config/vendetta/install.toml").read_text()
        assert not (homes["desk"] / ".local/bin/.vendetta-commit").exists()
        assert not (homes["desk"] / ".cache/vendetta-deploy/installing").exists()
        deploy("--back", BAD, "--host", "edge")
        all_run(OLD)

        # The newest green commit, everywhere that answers; then nothing is left to do.
        out = deploy()
        assert "asleep       NOT DEPLOYED" in out and "people updated" in out, out
        all_run(NEW)
        assert (top / "downloads").read_text().splitlines() == [f"2 vendetta-{c}" for c in (NEW, BAD, NEW)]
        assert (homes["desk"] / "people.calls").exists() and not (homes["lap"] / "people.calls").exists()
        assert "restart vendetta-coordinator.service" in (homes["edge"] / "systemctl.calls").read_text()
        assert "already" in deploy()

        # A deploy that ended half way blocks another commit's, not its own.
        (homes["lap"] / ".cache/vendetta-deploy/installing").write_text(NEW)
        assert "did not end here" in deploy(OLD, ok=False)
        all_run(NEW)
    print("deploy_commit: ok")


if __name__ == "__main__":
    main()
