#!/usr/bin/env python3
"""The action that makes a GitHub Actions job a run (integrations/github-action), its script run
here with a stand-in `vendetta`, installer and `claude`, and a tmux server of its own: what Vendetta
sent is masked before anything else and never printed; the release asked for is installed, else GitHub's
build of the commit asked for, else its newest of main, with a stand-in `gh`, or why not is said; the worker is
stopped until it joined; the code goes on stdin; the first agent's exit code decides the job, and
the fleet's agents hold no runner; it leaves once. No agent gets the job's own files or OIDC token.

Run: python3 tests/github_action.py
"""
from concurrent.futures import ProcessPoolExecutor
import hashlib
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
    "coordinator status --json") cat "$STAND/link" ;;
    "agent list") cat "$STAND/agents.json" ;;
esac
'''
COMMIT = "1e041af52" + "7" * 31
NEWEST = "2f11a2ea4" + "8" * 31
# GitHub's answers about COMMIT and NEWEST, main's newest: each one's green run on main, and that run's build,
# whose archive is `kit`. With a file `commit-gone` COMMIT has no build, or is unknown as the file says.
GH = r'''#!/bin/sh
echo "gh $GH_REPO $GH_TOKEN $*" >>"$STAND/gh-log"
[ ! -e "$STAND/gh-fails" ] || { cat "$STAND/gh-fails" >&2; exit 1; }
for last; do :; done
case "$*" in
    "run download"*) cp "$STAND/build/"* "$last" ;;
    *head_sha=*) echo '{"workflow_runs": [{"id": 7, "path": ".github/workflows/after-merge.yml", "conclusion": "success"}]}' ;;
    *workflows/after-merge.yml/runs*) echo '{"workflow_runs": [{"id": 8, "head_sha": "NEWEST"}]}' ;;
    *artifacts*COMMIT) if [ -e "$STAND/commit-gone" ]; then echo '{"artifacts": []}'; else cat "$STAND/artifacts"; fi ;;
    *artifacts*) cat "$STAND/artifacts" ;;
    *commits/COMMIT) [ ! -s "$STAND/commit-gone" ] || { cat "$STAND/commit-gone" >&2; exit 1; }; echo '{"sha": "COMMIT"}' ;;
esac
'''.replace("COMMIT", COMMIT).replace("NEWEST", NEWEST)
GET = r'''echo "get $VENDETTA_VERSION${VENDETTA_RELEASE_URL:+ from $VENDETTA_RELEASE_URL} $*" >>"$STAND/log"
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
        (self.root / "scripts/deploy").mkdir(parents=True)
        shutil.copy(ROOT / "scripts/deploy/deploy.py", self.root / "scripts/deploy")
        self.program("vendetta", VENDETTA)
        self.program("bin/claude", "#!/bin/sh\n")
        self.program("bin/gh", GH)
        (self.root / "artifacts").write_text('{"artifacts": [{"expired": false}]}')
        (self.root / "build").mkdir()
        (self.root / "build/vendetta-kit.tar.gz").write_text("kit")
        (self.root / "build/SHA256SUMS").write_text(f"{hashlib.sha256(b'kit').hexdigest()}  vendetta-kit.tar.gz\n")
        # No service manager: the worker is `vendetta notify`'s.
        self.program("bin/systemctl", "#!/bin/sh\nexit 1\n")
        self.agents([])
        (self.root / "link").write_text('{"state": "linked"}')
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

    def asks(self, commit):
        """Vendetta is no release: built from COMMIT, or from changed source."""
        self.spec.pop("version", None)
        self.spec.pop("commit", None)
        if commit:
            self.spec["commit"] = commit
        self.event({"name": "github-login", "run": json.dumps(self.spec)})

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


def installs_githubs_build_of_the_commit_asked_for(job):
    job.asks(COMMIT)
    assert job.step("install", GH_TOKEN="jobs-own") == (
        "Taking GitHub's build main-1e041af52: the Vendetta that started this run runs it.\n"
        "Vendetta main-1e041af52 is installed.\n")
    folder = job.home / ".cache/vendetta-deploy-downloads" / COMMIT
    assert job.log()[0] == f"get main-1e041af52 from file://{folder} --plugins tmux --yes", job.log()
    assert (folder / "vendetta-kit.tar.gz").read_text() == "kit"
    asked = (job.root / "gh-log").read_text().splitlines()
    assert all(line.startswith("gh vendetta-corp/vendetta jobs-own ") for line in asked), asked


def installs_the_newest_build_without_that_one(job):
    folder = job.home / ".cache/vendetta-deploy-downloads" / NEWEST
    for commit, gone, why in (
            (None, "", "the Vendetta that started this run names neither a release nor a commit"),
            (COMMIT, "", "(GitHub keeps no build of 1e041af52: "),
            (COMMIT, f"gh: No commit found for SHA: {COMMIT} (HTTP 422)", "(No commit found for SHA: 1e041af52"),
            (COMMIT, "gh: Bad Gateway (HTTP 502)", "runs (Bad Gateway (HTTP 502))."),
    ):
        job.asks(commit)
        (job.root / "commit-gone").write_text(gone)
        first, last = job.step("install").splitlines()
        assert first.startswith("Taking GitHub's build main-2f11a2ea4: ") and why in first, first
        assert last == "Vendetta main-2f11a2ea4 is installed.", last
        assert job.log()[-2] == f"get main-2f11a2ea4 from file://{folder} --plugins tmux --yes", job.log()


def says_what_to_do_without_any_build(job):
    def says(*words, later=False):
        said = job.step("install", success=False)
        errors = [line for line in said.splitlines() if line.startswith("::error::")]
        assert len(errors) == 1 and len(errors[0]) <= 309, said  # what the worker shows of it
        assert all(word in errors[0] for word in words), said
        todo = "start it again in a while" if later else "install a release of Vendetta on the computer that started it"
        assert errors[0].endswith(f"): {todo}"), said
        assert not job.log(), "nothing is installed"

    for commit in (None, COMMIT):
        job.asks(commit)
        (job.root / "artifacts").write_text('{"artifacts": [{"expired": true}]}')
        says("no commit of main has a green `after-merge` run and a build")
        (job.root / "artifacts").write_text('{"artifacts": [{"expired": false}]}')
        (job.root / "build/SHA256SUMS").write_text("0" * 64 + "  vendetta-kit.tar.gz\n")
        says("vendetta-kit.tar.gz does not match SHA256SUMS", later=True)
        for down in ("gh: Bad Gateway (HTTP 502)", "gh: API rate limit exceeded for installation. (HTTP 403)",
                     "error connecting to api.github.com\ncheck your internet connection or https://githubstatus.com"):
            (job.root / "gh-fails").write_text(down)
            says(down.splitlines()[-1].removeprefix("gh: "), later=True)
        # The cause comes last, after a long address or anything else.
        runs = "https://api.github.com/repos/vendetta-corp/vendetta/actions/workflows/after-merge.yml/runs?event=push&branch=main"
        (job.root / "gh-fails").write_text(f'Get "{runs}&status=success&per_page=20": dial tcp 192.0.2.6:443: i/o timeout')
        says("from GitHub (dial tcp 192.0.2.6:443: i/o timeout)", later=True)
        (job.root / "gh-fails").write_text("x" * 200 + ": unexpected EOF")
        says("from GitHub (", later=True)
        (job.root / "gh-fails").write_text("gh: one\ngh: Resource not accessible by integration (HTTP 403) " + "x" * 300)
        says("not accessible by integration (HTTP 403)")
        (job.root / "gh-fails").unlink()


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


def ends_when_it_never_links(job):
    job.step("install")
    link = job.root / "link"
    for state in ('{"state": "unreachable"}', None):  # none: the status command fails
        link.unlink()
        if state:
            link.write_text(state)
        said = job.step("agents", success=False, VENDETTA_TEST_RUN_LINK_S="1")
        error = next(line for line in said.splitlines() if line.startswith("::error::"))
        assert "did not link it within 1 seconds: it was away, or may be too old" in error and len(error) <= 309, said
        assert "Start the agent again" in error and "waiting for an agent" not in said, said
        job.close()
        link.touch()


def waits_until_it_links(job):
    job.step("install")
    link, asked = job.root / "link", lambda: job.log().count("vendetta coordinator status --json")
    link.unlink()
    process = job.start("agents", VENDETTA_TEST_RUN_FIRST_S="1")
    try:
        until("a status that failed is asked for again", lambda: asked() > 2)
        link.write_text('{"state": "linking"}')
        seen = asked()
        until("a link being made is asked for again", lambda: asked() > seen + 2)
        assert process.poll() is None and "vendetta agent list" not in job.log(), "it waits for its link first"
        link.write_text('{"state": "linked"}')
        output, _ = process.communicate(timeout=20)
    finally:
        process.kill()
    assert "Joined: waiting for an agent." in output and "No agent started here" in output, output


CHECKS = [hides_all_of_it, installs_the_release_asked_for, installs_githubs_build_of_the_commit_asked_for,
          installs_the_newest_build_without_that_one, says_what_to_do_without_any_build,
          one_agent("0", 0, "The agent is done."), one_agent("3", 1, "exit code 3"),
          one_agent("TERM", 0, "The agent was stopped."), tells_how_an_agent_ended_that_no_look_saw,
          tells_how_an_agent_ended_whose_output_waits, has_tmux_look_for_an_end_it_missed,
          says_what_tmux_knows_of_an_end_it_cannot_tell,
          ends_when_no_agent_comes, ends_when_it_cannot_join, ends_when_it_never_links,
          waits_until_it_links]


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
