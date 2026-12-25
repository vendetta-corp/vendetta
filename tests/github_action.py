#!/usr/bin/env python3
"""The action that makes a GitHub Actions job a run (integrations/github-action), its script run
here with a stand-in `vendetta`, installer and `claude`, and a tmux server of its own: what Vendetta
sent is masked before anything else and never printed; the release asked for is installed, the worker
stopped until it joined; the code goes on stdin; the first agent's exit code decides the job, and
the fleet's agents hold no runner; it leaves once. No agent gets the job's own files or OIDC token.

Run: python3 tests/github_action.py
"""
from concurrent.futures import ProcessPoolExecutor
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import time

ROOT = Path(__file__).resolve().parents[1]
CODE = "ABCDEFGHJKLMNPQRSTUV"
URL = "https://desk.example.ts.net:8760"
# What an agent must not get: the files a job's steps write to, and what mints its OIDC token.
JOBS_OWN = ("GITHUB_ARTIFACTS", "GITHUB_ENV", "GITHUB_OUTPUT", "GITHUB_PATH", "GITHUB_STATE", "GITHUB_STEP_SUMMARY",
            "ACTIONS_ID_TOKEN_REQUEST_URL", "ACTIONS_ID_TOKEN_REQUEST_TOKEN")
FLEETS = {"process_key": "far", "pane": "", "worker": {"name": "desk"}}

VENDETTA = r'''#!/bin/sh
echo "vendetta $*" >>"$STAND/log"
case "$*" in
    "coordinator join"*)
        cat >"$STAND/joined"
        [ ! -e "$STAND/join-says" ] || { cat "$STAND/join-says"; exit 1; }
        echo "Joined $3 as worker w1" ;;
    "coordinator leave") echo "tools is not installed: it does not run"; echo "Left the coordinator; this worker works alone." ;;
    "notify start") env >"$STAND/worker-env" ;;
    "agent list") cat "$STAND/agents.json" ;;
esac
'''
GET = r'''echo "get $VENDETTA_VERSION $*" >>"$STAND/log"
command -v claude >/dev/null || exit 1
[ ! -e "$STAND/get-fails" ] || { echo "no such release"; exit 1; }
mkdir -p "$HOME/.local/bin"
cp "$STAND/vendetta" "$HOME/.local/bin/vendetta"
'''


class Job:
    """One job on a machine of its own: HOME, PATH, the action's files, a tmux server."""

    def __init__(self, folder, **changed):
        self.root = Path(folder)
        self.home, self.work = self.root / "home", self.root / "shop"
        action = self.root / "integrations/github-action"
        for path in (self.home, self.work, action, self.root / "bin", self.root / "t"):
            path.mkdir(parents=True)
        shutil.copy(ROOT / "integrations/github-action/run.sh", action)
        (self.root / "integrations/get.sh").write_text(GET)
        self.program("vendetta", VENDETTA)
        self.program("bin/claude", "#!/bin/sh\n")
        # No service manager: the worker is `vendetta notify`'s.
        self.program("bin/systemctl", "#!/bin/sh\nexit 1\n")
        self.agents([])
        self.spec = {"name": "github-login", "repository": "https://github.com/acme/shop.git",
                     "version": "v1.2.3", "config": "[plugins.terminal-tmux]\n",
                     "enroll": {"url": URL, "code": CODE, "worker_name": "github-login", "tags": []},
                     "host_loopback": False, **changed}
        self.event({"name": "github-login", "run": json.dumps(self.spec)})
        (self.root / "path").touch()
        self.script = action / "run.sh"
        self.env = {
            **{name: str(self.root / "jobs-own") for name in JOBS_OWN},
            "PATH": f"{self.home}/.local/bin:{self.root}/bin:{os.environ['PATH']}", "HOME": str(self.home),
            "STAND": str(self.root), "TMUX_TMPDIR": str(self.root / "t"), "SHELL": "/bin/sh", "TERM": "xterm",
            "GITHUB_EVENT_PATH": str(self.root / "event.json"), "GITHUB_PATH": str(self.root / "path"),
            "GITHUB_REPOSITORY": "acme/shop", "GITHUB_WORKSPACE": str(self.work), "GH_TOKEN": "projects-own",
            "VENDETTA_TEST_RUN_EVERY_S": "0.1", "VENDETTA_TEST_RUN_IDLE_S": "1", "VENDETTA_TEST_RUN_FIRST_S": "30",
        }

    def program(self, name, text):
        (self.root / name).write_text(text)
        (self.root / name).chmod(0o755)

    def event(self, inputs):
        (self.root / "event.json").write_text(json.dumps({"inputs": inputs}))

    def agents(self, listed):
        new = self.root / "agents.new"
        new.write_text(json.dumps({"agents": listed}))
        new.rename(self.root / "agents.json")

    def log(self):
        path = self.root / "log"
        return path.read_text().splitlines() if path.exists() else []

    def start(self, step, **env):
        return subprocess.Popen([str(self.script), step], env={**self.env, **env}, text=True,
                                stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)

    def step(self, step, success=True, **env):
        process = self.start(step, **env)
        said, _ = process.communicate(timeout=30)
        assert (process.returncode == 0) == success, (step, process.returncode, said)
        if step != "hide":
            silent(said)
        return said

    def tmux(self, *arguments):
        return subprocess.run(["tmux", "-f", "/dev/null", *arguments], env=self.env, check=True,
                              capture_output=True, text=True).stdout.strip()

    def launched(self, pane):
        """Marks PANE as Vendetta does: its window's option, then the pane's."""
        self.tmux("set-option", "-w", "-t", pane, "remain-on-exit", "off", ";",
                  "set-option", "-p", "-t", pane, "@vendetta_launch", "{}")

    def close(self):
        subprocess.run(["tmux", "kill-server"], env=self.env, capture_output=True)


def silent(said):
    for secret in (CODE, URL, "desk.example.ts.net"):
        assert secret not in said, said


def until(what, done):
    end = time.monotonic() + 20
    while not (found := done()):
        assert time.monotonic() < end, f"never: {what}"
        time.sleep(0.05)
    return found


def hides_all_of_it(job):
    lines = job.step("hide").splitlines()
    assert all(line.startswith("::add-mask::") for line in lines), lines
    masked = [line.removeprefix("::add-mask::").replace("%25", "%") for line in lines]
    assert masked[0] == json.dumps(job.spec), "the whole value first"
    assert masked[1:] == [CODE, URL, "desk.example.ts.net:8760", "desk.example.ts.net"], masked
    job.event({"name": "by hand", "run": ""})
    assert "Vendetta starts this workflow" in job.step("hide", success=False)
    job.event({"name": "cut", "run": '{"enroll": {"code": "' + CODE})
    silent(job.step("install", success=False))


def installs_the_release_asked_for(job):
    settings = job.home / ".claude/settings.json"
    settings.parent.mkdir()
    settings.write_text('{"theme": "dark"}')
    assert job.step("install") == "Vendetta v1.2.3 is installed.\n"
    assert job.log() == ["get v1.2.3 --plugins tmux --yes", "vendetta notify stop"], job.log()
    assert (job.home / ".config/vendetta/config.toml").read_text().strip() == "[plugins.terminal-tmux]"
    kept = json.loads(settings.read_text())
    assert kept["theme"] == "dark" and kept["permissions"]["defaultMode"] == "bypassPermissions", kept
    assert (job.root / "path").read_text().strip() == f"{job.home}/.local/bin"
    (job.root / "get-fails").touch()
    said = job.step("install", success=False)
    assert "no such release" in said and "Vendetta v1.2.3 could not be installed" in said, said


def takes_its_own_release_when_none_is_asked_for(job):
    del job.spec["version"]
    job.event({"name": "github-login", "run": json.dumps(job.spec)})
    job.step("install", ACTION_REF="v4.5.6")
    assert job.log()[0].startswith("get v4.5.6 "), job.log()
    assert "no release" in job.step("install", success=False, ACTION_REF="main")


def one_agent(end, code, said):
    """An agent that ends by END; the step ends with CODE and says SAID."""
    def check(job):
        job.step("install")
        installed = len(job.log())
        process = job.start("agents")
        try:
            until("it joined", lambda: "vendetta agent list" in job.log())
            assert job.log()[installed] == f"vendetta coordinator join {URL} - --name github-login"
            assert (job.root / "joined").read_text().strip() == CODE
            folder = job.tmux("display-message", "-p", "-t", "shop", "#{pane_current_path}")
            assert Path(folder).resolve() == job.work.resolve(), folder
            for given in (job.tmux("show-environment", "-g"), (job.root / "worker-env").read_text()):
                names = {line.partition("=")[0] for line in given.splitlines()}
                assert "GH_TOKEN=projects-own" in given and not names & set(JOBS_OWN), names
            pane = job.tmux("new-window", "-d", "-P", "-F", "#{pane_id}", "-t", "shop:",
                            "read code; exit $code")
            job.tmux("set-hook", "-g", "after-new-window[112]", "display-message plugins-own")
            job.launched(pane)
            agent = {"process_key": "a", "pane": pane}
            second = {"process_key": "b", "pane": "%99"}
            job.agents([FLEETS, second, agent])
            until("the first is known", lambda: not job.tmux("show-hooks", "-g", "after-new-window").count("remain"))
            assert "[112] display-message plugins-own" in job.tmux("show-hooks", "-g", "after-new-window")
            later = job.tmux("new-window", "-d", "-P", "-F", "#{pane_id}", "-t", "shop:", "exit 9")
            until("later panes go", lambda: later not in job.tmux("list-panes", "-a", "-F", "#{pane_id}").split())
            if end == "TERM":
                os.kill(int(job.tmux("display-message", "-p", "-t", pane, "#{pane_pid}")), 15)
            else:
                job.tmux("send-keys", "-t", pane, end, "Enter")
            until("it ended", lambda: job.tmux("display-message", "-p", "-t", pane, "#{pane_dead}") == "1")
            job.agents([FLEETS, second])
            # Looked at for longer than IDLE: another agent keeps the machine.
            looks = job.log().count("vendetta agent list")
            until("it looked on", lambda: job.log().count("vendetta agent list") > looks + 15)
            assert process.poll() is None, "it ended with an agent running"
            job.agents([FLEETS])
            output, _ = process.communicate(timeout=20)
        finally:
            process.kill()
        assert (process.returncode == 0) == (code == 0) and said in output, output
        silent(output)
        before = len(job.log())
        assert job.step("leave") == "Left the coordinator.\n"
        assert job.log()[before:] == ["vendetta notify stop", "vendetta coordinator leave"]
    check.__name__ = f"an_agent_that_ended_by_{end}"
    return check


def tells_how_an_agent_ended_that_no_look_saw(job):
    job.step("install")
    process = job.start("agents")
    try:
        until("it joined", lambda: "vendetta agent list" in job.log())
        pane = job.tmux("new-session", "-d", "-P", "-F", "#{pane_id}", "-s", "quick", "read code; exit $code")
        job.tmux("send-keys", "-t", pane, "0", "Enter")
        until("it ended", lambda: job.tmux("display-message", "-p", "-t", pane, "#{pane_dead}") == "1")
        job.launched(pane)
        output, _ = process.communicate(timeout=20)
    finally:
        process.kill()
    assert process.returncode == 0 and "The agent is done." in output, output


def tells_how_an_agent_ended_whose_output_waits(job):
    """Its pane's pipe is not read, so the pane is never dead; tmux has its status all the same."""
    job.step("install")
    process = job.start("agents")
    try:
        until("it joined", lambda: "vendetta agent list" in job.log())
        pane = job.tmux("new-window", "-d", "-P", "-F", "#{pane_id}", "-t", "shop:",
                        "read code; head -c 1000000 /dev/zero | tr '\\0' x; exit $code")
        job.tmux("pipe-pane", "-O", "-t", pane, "exec sleep 40")
        job.tmux("send-keys", "-t", pane, "0", "Enter")
        until("it ended", lambda: job.tmux("display-message", "-p", "-t", pane, "#{pane_dead}:#{pane_dead_status}") == "0:0")
        job.launched(pane)
        output, _ = process.communicate(timeout=20)
    finally:
        process.kill()
    assert process.returncode == 0 and "The agent is done." in output, output


def has_tmux_look_for_an_end_it_missed(job):
    """A tmux that knows of the end only once its server got another SIGCHLD, as 3.4 with libutempter."""
    server = subprocess.Popen([sys.executable, "-c", "import pathlib, signal, sys, time; "
                               "signal.signal(signal.SIGCHLD, lambda *_: pathlib.Path(sys.argv[1]).touch()); "
                               "print(flush=True); time.sleep(60)", str(job.root / "looked")],
                              stdout=subprocess.PIPE)
    server.stdout.readline()
    job.program("bin/tmux", f"""#!/bin/sh
case "$*" in
    *pane_dead_status*) [ -e "$STAND/looked" ] || {{ echo 1::; exit; }} ;;
    *'#{{pid}}'*) echo {server.pid}; exit ;;
esac
exec {shutil.which("tmux")} "$@"
""")
    try:
        tells_how_an_agent_ended_that_no_look_saw(job)
    finally:
        server.kill()
        server.wait()


def says_what_tmux_knows_of_an_end_it_cannot_tell(job):
    job.step("install")
    job.program("bin/tmux", f"""#!/bin/sh
case "$*" in *pane_dead_status*) echo 1::; exit ;; esac
exec {shutil.which("tmux")} "$@"
""")
    process = job.start("agents")
    try:
        until("it joined", lambda: "vendetta agent list" in job.log())
        pane = job.tmux("new-window", "-d", "-P", "-F", "#{pane_id}", "-t", "shop:", "sleep 40")
        job.launched(pane)
        job.agents([{"process_key": "a", "pane": pane}])
        until("the first is known", lambda: not job.tmux("show-hooks", "-g", "after-new-window").count("remain"))
        looks = job.log().count("vendetta agent list")
        until("it was seen", lambda: job.log().count("vendetta agent list") > looks + 2)
        job.agents([])
        output, _ = process.communicate(timeout=20)
    finally:
        process.kill()
    assert process.returncode == 1 and "how is not known (tmux: dead 1, status ?, signal ?)" in output, output


def ends_when_no_agent_comes(job):
    job.step("install")
    job.agents([FLEETS])
    assert "No agent started here" in job.step("agents", success=False, VENDETTA_TEST_RUN_FIRST_S="1")


def ends_when_it_cannot_join(job):
    job.step("install")
    for said, shown in (("Error: The coordinator refused: a used code\n", "The coordinator refused this run"),
                        (f"Error: {URL} did not answer\n", "did not reach the coordinator")):
        (job.root / "join-says").write_text(said)
        assert shown in job.step("agents", success=False)
        job.close()
    assert "vendetta notify start" not in job.log()


CHECKS = [hides_all_of_it, installs_the_release_asked_for, takes_its_own_release_when_none_is_asked_for,
          one_agent("0", 0, "The agent is done."), one_agent("3", 1, "exit code 3"),
          one_agent("TERM", 0, "The agent was stopped."), tells_how_an_agent_ended_that_no_look_saw,
          tells_how_an_agent_ended_whose_output_waits, has_tmux_look_for_an_end_it_missed,
          says_what_tmux_knows_of_an_end_it_cannot_tell,
          ends_when_no_agent_comes, ends_when_it_cannot_join]


def run(at):
    with tempfile.TemporaryDirectory(prefix="vt-ga-") as folder:
        job = Job(folder)
        try:
            CHECKS[at](job)
        finally:
            job.close()
    print(f"PASS {CHECKS[at].__name__}", flush=True)


def main():
    # A process each: a program one thread is writing cannot be run (ETXTBSY)
    # while a child another thread just forked still has it open.
    with ProcessPoolExecutor(len(CHECKS)) as pool:
        list(pool.map(run, range(len(CHECKS))))


if __name__ == "__main__":
    main()
