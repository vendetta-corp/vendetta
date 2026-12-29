#!/usr/bin/env python3
"""Installs what GitHub built and checked of one commit on the owner's machines: the computers at the same time,
then their sandboxes, then the coordinator (docs/deploy.md):

    scripts/deploy/deploy.py [COMMIT] [--dry-run] [--host NAME[=SSH]]...

COMMIT is the newest on main whose `after-merge` run is green and that `build.yml` built. Machines
are the config's [deploy.hosts], or `--host`s. One that does not answer is left out and named; one that
fails a check goes back to what it ran. `host.sh` is each machine's side."""

import argparse
import hashlib
import io
import json
import os
import re
import shlex
import shutil
import subprocess
import sys
import tarfile
import threading
import time
import tomllib
import uuid
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent.parent
HOST_SH = Path(__file__).resolve().parent / "host.sh"
REPAIR = Path(__file__).resolve().parent / "repair.py"
CONFIG = Path(os.environ.get("XDG_CONFIG_HOME") or Path.home() / ".config") / "vendetta" / "config.toml"
CACHE = Path.home() / ".cache" / "vendetta-deploy-downloads"  # not in host.sh's folder, which it tidies
SSH = "ssh -o BatchMode=yes -o ConnectTimeout=10 -o ServerAliveInterval=15 -o ServerAliveCountMax=4"
TARGETS = {
    "Linux x86_64": "x86_64-unknown-linux-gnu",
    "Linux aarch64": "aarch64-unknown-linux-gnu",
    "Darwin arm64": "aarch64-apple-darwin",
}
# What two versions must agree on, by the file that says it.
LINK = "crates/protocol/src/rpc/coordinator.rs", r"const LINK_PROTOCOL: u32 = (\d+)"  # what a coordinator speaks at most
CALLS = LINK[0], r"const CALLS_PROTOCOL: u32 = (\d+)"  # what calls between computers need of all, the coordinator too
LOG = "crates/message-log/src/lib.rs", r"const FORMAT: i64 = \d+"  # the message log and its reader
SILENT = "it did not answer"
RUN = uuid.uuid4().hex  # this deploy, in each machine's state
MOVE = float(os.environ.get("VENDETTA_TEST_DEPLOY_MOVE_MS") or 900_000) / 1000  # sandboxes onto the new image
SETTLE = float(os.environ.get("VENDETTA_TEST_DEPLOY_SETTLE_MS") or 90_000) / 1000
LOOK = float(os.environ.get("VENDETTA_TEST_DEPLOY_ANSWER_MS") or 30_000) / 1000
began = time.monotonic()
printing = threading.Lock()


class Failed(Exception):
    """What went wrong, for the owner to read."""


def say(who, text):
    with printing:
        for line in str(text).splitlines():
            print(f"{time.monotonic() - began:5.0f}s  {who:<12} {line}", flush=True)


# GitHub


def gh(*args):
    done = subprocess.run(["gh", *args], cwd=ROOT, capture_output=True, text=True)
    if done.returncode:
        raise Failed(f"gh {' '.join(args[:2])}: {done.stderr.strip()}")
    return done.stdout


def api(path):
    return json.loads(gh("api", "repos/{owner}/{repo}/" + path))


def runs_of(commit):
    """The state of each workflow main's push of COMMIT ran, by its file. A fork's pull request can call
    its branch main too: only a push counts."""
    runs = api(f"actions/runs?head_sha={commit}&event=push&branch=main&per_page=100")["workflow_runs"]
    return {run["path"].split("/")[-1].split("@")[0]: run for run in reversed(runs)}


def missing(runs):
    """What keeps a commit with these runs from being deployed; nothing when it is green."""
    run = runs.get("after-merge.yml")
    state = (run["conclusion"] or run["status"]) if run else "did not run"
    return "" if state == "success" else f"after-merge.yml: {state}"


def built(commit, run):
    """Whether the build of COMMIT is still kept with its build.yml RUN (30 days)."""
    kept = api(f"actions/runs/{run}/artifacts?name=vendetta-{commit}")["artifacts"]
    return any(not artifact["expired"] for artifact in kept)


def build_runs():
    """Successful build.yml runs on main, newest first."""
    runs = api("actions/workflows/build.yml/runs?branch=main&status=success&per_page=50")["workflow_runs"]
    return [run for run in runs if run.get("event") != "pull_request"]


def run_commit(run):
    """The full commit a build.yml run built: from its title (`build SHA`), else its head_sha."""
    title = run.get("display_title") or ""
    if match := re.fullmatch(r"build ([0-9a-f]{40})", title):
        return match[1]
    return run.get("head_sha", "")


def build_of(commit, builds=None):
    """The id of a green build.yml run on main that still keeps vendetta-COMMIT, else None."""
    for run in (build_runs() if builds is None else builds):
        if run_commit(run) == commit and built(commit, run["id"]):
            return run["id"]
    return None


def choose(asked, require_green=True):
    """The full commit to deploy and its build.yml run."""
    if asked:
        commit = api(f"commits/{asked}")["sha"]
        if require_green and (red := missing(runs_of(commit))):
            raise Failed(f"{commit[:9]} is not green on main: {red}")
        if (run := build_of(commit)) is not None:
            return commit, run
        raise Failed(f"GitHub keeps no build of {commit[:9]}: gh workflow run build.yml --ref main -f commit={commit}")
    builds = build_runs()
    if not require_green:
        for run in builds:
            commit = run_commit(run)
            if re.fullmatch(r"[0-9a-f]{40}", commit) and built(commit, run["id"]):
                return commit, run["id"]
        raise Failed("no commit of main has a build: gh workflow run build.yml --ref main")
    found = api("actions/workflows/after-merge.yml/runs?event=push&branch=main&status=success&per_page=20")
    newest = None
    for run in found["workflow_runs"]:
        commit = run["head_sha"]
        if not missing(runs_of(commit)):
            newest = newest or commit
            if (build_id := build_of(commit, builds)) is not None:
                return commit, build_id
    if newest:
        raise Failed(f"no commit of main has a green `after-merge` run and a build (for {newest[:9]}: gh workflow run build.yml --ref main -f commit={newest})")
    raise Failed("no commit of main has a green `after-merge` run and a build")


def download(commit, run):
    folder = CACHE / commit
    if damaged(folder):  # not there, or a download that did not end
        shutil.rmtree(folder, ignore_errors=True)
        folder.mkdir(parents=True)
        gh("run", "download", str(run), "-n", f"vendetta-{commit}", "-D", str(folder))
    return folder


def damaged(folder):
    """The first file of FOLDER that is not what its SHA256SUMS says; nothing when all are."""
    if not (folder / "SHA256SUMS").exists():
        return "SHA256SUMS"
    for line in (folder / "SHA256SUMS").read_text().splitlines():
        digest, name = line.split(maxsplit=1)
        file = folder / name.lstrip("*")
        if not file.exists() or hashlib.sha256(file.read_bytes()).hexdigest() != digest:
            return file.name
    return ""


def says(commit, what):
    """The numbers COMMIT's source says of LINK, CALLS or LOG; None when that cannot be read."""
    path, wanted = what
    try:
        return re.findall(wanted, gh("api", "-H", "Accept: application/vnd.github.raw", f"repos/{{owner}}/{{repo}}/contents/{path}?ref={commit}"))
    except Failed:
        return None


def older(commit, running):
    """Whether COMMIT is not one that came after RUNNING on main."""
    try:
        return api(f"compare/{running}...{commit}")["status"] not in ("ahead", "identical")
    except Failed:
        return True


# Machines


class Host:
    def __init__(self, name, ssh, ssh_command):
        self.name, self.ssh, self.command = name, ssh, shlex.split(ssh_command)
        self.before = {}

    def say(self, text):
        say(self.name, text)

    def shell(self, command, stdin=None, limit=60):
        """Runs COMMAND, words any login shell reads alike, in the machine's home folder."""
        argv = [*self.command, self.ssh, command] if self.ssh else ["bash", "-c", command]
        given = {"input": stdin} if stdin is not None else {"stdin": subprocess.DEVNULL}
        return subprocess.run(argv, capture_output=True, timeout=limit, cwd=Path.home(), **given)

    def host_sh(self, step, commit, limit, *more, tries=4):
        """What a step of host.sh says. A call whose connection was lost is made again: the step waits for
        the one that still runs."""
        error = ""
        for attempt in range(tries):
            if attempt:
                time.sleep(min(3, SETTLE / 5) * attempt)
            try:
                done = self.shell(shlex.join(["bash", "-s", "--", step, commit, *more]), HOST_SH.read_bytes(), limit)
            except subprocess.TimeoutExpired:
                error = f"no answer in {limit:g} s"
                continue
            said, ended, code = done.stdout.decode(errors="replace").rpartition("@@ended ")
            error = done.stderr.decode(errors="replace").strip()
            if ended and code.strip() == "0":
                return said.strip()
            if ended:
                raise Failed(f"{step}: {(said.strip() + chr(10) + nameless(error)).strip()[-1500:]}")
        raise Failed(f"{step}: the connection was lost: {nameless(error)[-300:]}")

    def facts(self, commit=""):
        return parsed(self.host_sh("facts", commit, 120))

    def look(self):
        """Says what runs there, what a deploy is at and what the services told of in the last half hour.
        Asked once and briefly: the machines' own watch runs on while someone waits for the deploy's end."""
        try:
            said = self.host_sh("look", "", LOOK, tries=1)
            self.say(said)
            if "coordinator" not in said.partition("\n")[0]:
                return
            workers = parsed(self.host_sh("facts", "", LOOK, tries=1))["workers"]
            if workers is None:
                raise Failed("the coordinator does not say which computers it sees")
            for worker in workers:
                self.say(f"sees {worker.get('name') or worker['id']} {worker.get('state')} on {(worker.get('revision') or '?')[:9]}")
        except (Failed, OSError, subprocess.SubprocessError):
            raise
        except Exception as error:  # an answer of another shape ends no deploy
            raise Failed(f"look: an answer it can't read ({type(error).__name__})")

    def answers(self):
        try:
            return not self.ssh or self.shell("true", limit=30).returncode == 0
        except subprocess.TimeoutExpired:
            return False

    def reach(self):
        """Whether it answers; what runs there is kept in `before`."""
        if not self.answers():
            return False
        self.before = self.facts()
        self.after = self.before
        self.asked, _, self.open = self.before["state"].partition(" ")
        if self.open and (was := self.host_sh("was", self.asked, 60)):
            self.before = parsed(was)  # from before the install that did not end
        self.target = TARGETS.get(self.before["system"])
        if not self.target:
            raise Failed(f"nothing is built for {self.before['system']}")
        return True

    @property
    def coordinator(self):
        return bool(self.before["coordinator"])

    @property
    def worker(self):
        return bool(self.before["worker"]) if "worker" in self.before else not self.coordinator

    def free(self):
        """Says whether this machine can go back with nothing lost; raises when something has to be done first."""
        looked = self.shell("python3 - --look", REPAIR.read_bytes(), 300)
        self.say(looked.stdout.decode(errors="replace"))
        if looked.returncode:
            raise Failed(nameless(looked.stderr.decode(errors="replace").strip())[-500:] or "going back is not free")

    def step(self, name, commit, limit, *more):
        return self.host_sh(name, commit, limit, RUN, *more)

    def take(self, commit, folder, repair):
        """Copies the commit beside the install and checks it there."""
        packed = io.BytesIO()
        with tarfile.open(fileobj=packed, mode="w") as tar:
            for name in ("SHA256SUMS", "vendetta-kit.tar.gz", f"vendetta-core-{self.target}.tar.gz",
                         f"vendetta-plugins-{self.target}.tar.gz"):
                tar.add(folder / name, name)
            tar.add(HOST_SH, "host.sh")
            text = Path(repair).read_bytes()
            entry = tarfile.TarInfo("repair")
            entry.size, entry.mode = len(text), 0o755
            tar.addfile(entry, io.BytesIO(text))
        there = f".cache/vendetta-deploy/{commit}"
        for last in (False, True):
            done = self.shell(f"mkdir -p {there} && tar -xf - -C {there}", packed.getvalue(), 900)
            if done.returncode == 0:
                break
            if last:
                raise Failed(f"copy: {nameless(done.stderr.decode(errors='replace').strip())[-300:]}")
        # A copy of the message log needs the worker stopped: only when the version may change its format.
        was = self.before["commit"]
        self.log = [] if was and (form := says(commit, LOG)) is not None and says(was, LOG) == form else ["log"]
        self.step("take", commit, 600, *self.log)
        self.say("copied and checked")

    def wrong(self, now):
        """What does not hold after the install, against `before`."""
        was, bad = self.before, []
        if now["differs"]:
            bad.append("not the commit's programs: " + " ".join(now["differs"]))
        if down := sorted(set(services(was)) - set(services(now))):
            bad.append("not running: " + " ".join(down))
        if now["replaced"]:
            bad.append("still runs the old program: " + " ".join(now["replaced"]))
        if was.get("web") and not now.get("web"):
            bad.append("the web app does not answer")
        # A worker names the state of each plugin it has on; a coordinator's are read from what runs.
        runs, listed = (dict(plugin.split("=") for plugin in facts["plugins"]) for facts in (was, now))
        if stopped := [name for name, state in runs.items() if state in ("running", "standby")
                       and listed.get(name, "" if name.startswith("vendetta-") else state) not in ("running", "standby")]:
            bad.append("plugins not running: " + " ".join(stopped))
        if self.coordinator:
            if now["workers"] is None:
                bad.append("the coordinator does not answer")
            else:
                # One that speaks too old a link for calls is linked all the same.
                linked = [worker["id"] for worker in now["workers"] if worker.get("state") in ("linked", "needs_update")]
                if lost := [worker.get("name") or worker["id"] for worker in was["workers"] or []
                            if worker.get("state") in ("linked", "needs_update") and worker["id"] not in linked]:
                    bad.append("the coordinator no longer sees " + ", ".join(lost))
        if self.worker:
            was_linked, linked = ((facts["link"] or {}).get("state") == "linked" for facts in (was, now))
            if was_linked and not linked:
                bad.append("not linked to the coordinator")
            if now["agents"] is None:
                bad.append("the worker does not answer")
            elif lost := [a for key, a in own_agents(was).items()
                          if key not in own_agents(now) and str(a.get("pid")) in now["pids"]]:
                bad.append(f"{len(lost)} running agents are not listed")
        return bad

    def settled(self, commit=""):
        """What runs there once nothing is wrong, or its time is over, and what still is."""
        until, seen = time.monotonic() + SETTLE, None
        while True:
            bad = self.wrong(now := self.facts(commit))
            # Twice in the same processes: a service that ends as it starts is seen running at times.
            if not bad and services(now) == seen:
                return now, bad
            if time.monotonic() > until:
                return now, bad or ["its services keep starting again"]
            seen = services(now)
            time.sleep(min(3, SETTLE / 5))

    def go_back(self, commit, reason):
        """Puts back what ran before, and raises why."""
        self.say(f"FAILED: {reason}")
        self.say("going back")
        try:
            self.say(self.step("back", commit, 360))
        except Failed as error:
            raise Failed(f"{reason}; and it could not go back: {error}") from None
        _, left = self.settled()
        raise Failed(f"{reason}; it is back on what it ran" + (f", but: {'; '.join(left)}" if left else ""))

    def install(self, commit):
        """Installs the commit and checks it; goes back and raises when a check fails."""
        try:
            said = self.step("install", commit, 660, *self.log)
            now, bad = self.settled(commit)
            if bad:
                raise Failed("; ".join(bad))
        except Failed as error:
            self.go_back(commit, error)
        self.after = now
        ended = [a for key, a in own_agents(self.before).items() if key not in own_agents(now)]
        self.say(f"runs {commit[:9]}" + (f", {len(own_agents(now))} agents" if self.worker else ""))
        for line in said.splitlines():
            if line.startswith("vendetta plugin install"):
                self.say(line)
        listed = {plugin.split("=")[0] for plugin in now["plugins"]}
        if off := sorted({plugin.split("=")[0] for plugin in self.before["plugins"]} - listed):
            self.say("plugins this version does not run here: " + ", ".join(off))
        if ended:
            self.say("agents that ended meanwhile: " + ", ".join(a.get("title") or a.get("provider") or "one" for a in ended))

    def people(self, commit):
        """Brings people's workers and sandboxes to the install, once the commit's sandbox image is built."""
        self.say("people: waiting for the sandbox image")
        until = time.monotonic() + 1800
        while (run := runs_of(commit).get("sandbox-image.yml")) and run["status"] != "completed":
            if time.monotonic() > until:
                break
            time.sleep(30)
        if run and run["conclusion"] != "success":
            raise Failed(f"people not updated: the sandbox-image run is {run['conclusion'] or run['status']}")
        self.host_sh("people", commit, 3700, "any")  # an earlier run's deploy too, whose sandboxes were busy
        self.say("people updated")

    def boxes(self):
        """The sandboxes that run here: whose each is, whether its image is old, and its agents at work, None unknown."""
        found = []
        for whose, age, agents in re.findall(r"^@@box (\w+) (\w+)\n(.*)$", self.host_sh("boxes", "", 300) + "\n", re.M):
            try:
                busy = sum(agent["state"] not in ("idle", "exited") for agent in json.loads(agents)["agents"])
            except (ValueError, KeyError, TypeError):
                busy = None
            found.append((whose, age, busy))
        return found

    def rest(self, everyone):
        """Raises unless people's agents rest, with EVERYONE those in the owner's sandboxes too: from the install on
        until their sandboxes are moved, a message to one is refused."""
        busy = [busy for whose, _, busy in self.boxes() if everyone or whose != "own"]
        if None in busy:
            raise Failed("whether the agents in sandboxes rest is unknown: a sandbox does not say")
        if any(busy):
            whose = "" if everyone else "people's "
            raise Failed(f"{sum(busy)} agents in {whose}sandboxes are at work: deploy once they rest")

    def sandboxes(self, commit, installed, wait):
        """Brings people along after an install, and with WAIT stays until no sandbox runs an old image. Workers move
        a busy one once its agents rest."""
        old = [whose for whose, age, _ in self.boxes() if age == "old"] if wait else []
        if int(self.before["people"] or 0) and (installed or "person" in old):
            self.people(commit)
        until = time.monotonic() + MOVE
        while wait and (old := [whose for whose, age, _ in self.boxes() if age == "old"]):
            if time.monotonic() > until:
                raise Failed(f"{len(old)} sandboxes still run the old image, their agents at work")
            time.sleep(min(10, SETTLE / 5))


def nameless(error):
    """The end of what ssh said, without the addresses and home folders it named. A name of dots is a machine's,
    but for a file's or a service's."""
    if len(error) > 1500:
        error = re.sub(r"^\S+", "…", error[-1500:])
    error = re.sub(r"/(Users|home)/[^/\s]+", "~", error)
    return re.sub(r"\S*@\S+|\bhost(name)? \S+|\S*\b\d+(\.\d+){3}\b\S*|\S*(:[0-9a-f]*){3,}\S*"
                  r"|(?<![\w./-])(?!dev\.vendetta\.)(\w[\w-]*\.)+(?!(sh|py|toml|json|gz|db|log|service|plist|conf)\b)[a-z][a-z0-9-]+\b(?!\.\w)",
                  "…", error, flags=re.I)


def each(answers, name, *more):
    """Whether ANSWERS lists objects that each have a word for NAME, and for MORE a word or nothing."""
    return isinstance(answers, list) and all(
        isinstance(one, dict) and isinstance(one.get(name), str)
        and all(isinstance(one.get(key), str | None) for key in more) for one in answers)


def parsed(text):
    """What host.sh's `facts` said, by its headings."""
    if "@@end" not in text:
        raise Failed("it did not say what runs there")
    facts = {key: value.strip() for key, value in re.findall(r"^@@(\w+)\n(.*?)(?=^@@)", text, re.S | re.M)}
    for key in ("link", "workers", "agents"):
        try:
            facts[key] = json.loads(facts.get(key) or "null")
        except ValueError:
            facts[key] = None
    listed = facts["workers"].get("workers") if isinstance(facts["workers"], dict) else facts["workers"]
    facts["workers"] = listed if each(listed, "id", "revision") else None
    facts["link"] = facts["link"] if each([facts["link"]], "state", "worker_id") else None
    agents = facts["agents"].get("agents") if isinstance(facts["agents"], dict) else None
    facts["agents"] = facts["agents"] if each(agents, "process_key", "title", "provider") else None
    for key in ("plugins", "pids", "replaced", "differs", "services"):
        facts[key] = facts.get(key, "").split()
    return facts


def services(facts):
    return dict(service.rsplit("=", 1) for service in facts["services"])


def own_agents(facts):
    """The agents of this machine, by process; those in a sandbox live in a container of their own."""
    return {agent["process_key"]: agent for agent in (facts["agents"] or {}).get("agents", [])
            if not agent.get("worker") and not agent.get("sandbox")}


def machines(asked, ssh_command=None):
    if CONFIG.exists():
        own = tomllib.loads(CONFIG.read_text())
        shared_path = CONFIG.with_name("shared.toml")
        if "coordinator" in own and shared_path.is_file():
            try:
                shared = tomllib.loads(shared_path.read_text())
            except (OSError, tomllib.TOMLDecodeError) as error:
                print(
                    f"Warning: ignoring unreadable {shared_path}: {error}",
                    file=sys.stderr,
                )
                raw = own
            else:
                def _merge(base, over):
                    out = dict(base)
                    for k, v in over.items():
                        out[k] = _merge(out[k], v) if isinstance(out.get(k), dict) and isinstance(v, dict) else v
                    return out
                raw = _merge(shared, own)
        else:
            raw = own
        config = raw.get("deploy", {})
    else:
        config = {}
    known = {
        name: None if host.get("role") == "local" else host.get("ssh")
        for name, host in config.get("hosts", {}).items()
    }
    chosen = known
    if asked:
        chosen = {}
        for host in asked:
            name, given, ssh = host.partition("=")
            if not given and name not in known:
                raise Failed(f"[deploy.hosts] has no {name}: --host {name}=SSH, or --host {name}= for this machine")
            chosen[name] = ssh if given else known[name]
    if not chosen:
        raise Failed(f"no machines: name them in [deploy.hosts] of {CONFIG} or with --host NAME=SSH")
    return [Host(name, ssh, ssh_command or config.get("ssh_command", SSH)) for name, ssh in chosen.items()]


def together(hosts, work):
    """Runs WORK on every host at the same time; the reason of each that failed, by name."""
    failed = {}

    def one(host):
        try:
            return work(host)
        except (Failed, subprocess.TimeoutExpired, OSError, KeyError) as error:
            failed[host.name] = str(error) or repr(error)
            host.say(f"FAILED: {failed[host.name]}")

    with ThreadPoolExecutor(max(1, len(hosts))) as pool:
        return dict(zip([host.name for host in hosts], pool.map(one, hosts))), failed


def old_ones(seen, commit, gone, but=()):
    """The computers in SEEN, a coordinator's list, that run neither COMMIT nor a later one, BUT for these ids, and
    for those GONE, by name, unless one is linked or was as the coordinator last stopped."""
    return [f"{worker.get('name') or worker['id']} runs {(worker.get('revision') or 'an unknown commit')[:9]}"
            for worker in seen if worker.get("revision") != commit and worker["id"] not in but
            and not (worker.get("name") in gone and worker.get("state") == "unreachable" and not worker.get("awaited"))
            and (not worker.get("revision") or older(worker["revision"], commit))]


def behind(coordinator, computers, commit, gone):
    """Why COORDINATOR has to stay as it is: a computer it knows runs neither COMMIT nor a later one, and would
    refuse the messages a newer coordinator sends. Nothing when none does."""
    until = time.monotonic() + SETTLE
    while True:
        now = coordinator.facts()
        if now["workers"] is None:
            if not any("coordinator" in service for service in services(now)):
                return ""  # it is down, and sends nothing
            left = ["the coordinator does not say which computers it sees"]
        else:
            coordinator.before["workers"] = now["workers"]
            seen = {worker["id"] for worker in now["workers"]}
            left = old_ones(now["workers"], commit, gone, {(now["link"] or {}).get("worker_id")})  # but the one beside it, updated with it
            left += [f"the coordinator does not list {host.name}" for host in computers
                     if (link := host.after["link"] or {}).get("state") == "linked" and link["worker_id"] not in seen]
        if not left or time.monotonic() > until:
            return ", ".join(left)
        time.sleep(min(3, SETTLE / 5))


def cut_off(commit, runs):
    """Whether calls between computers on COMMIT are refused while the coordinator stays on what RUNS run."""
    calls = says(commit, CALLS)
    if calls == []:
        return False  # it has no such limit
    spoken = [says(host.before["commit"], LINK) if host.before["commit"] else None for host in runs]
    return not calls or any(not one or int(one[0]) < int(calls[0]) for one in spoken)


def left_apart(hosts, off, commit, gone):
    """Why COMMIT, which only calls through a coordinator as new, would leave a computer that no other can call:
    all of them and the coordinator have to be in this run. Nothing when none would be."""
    if off:
        return f"{', '.join(off)} did not answer"
    coordinators = [host for host in hosts if host.coordinator]
    if not coordinators:
        return "the coordinator's machine is not in this run: name it with --host too"
    here = {(host.after["link"] or {}).get("worker_id") for host in hosts}
    for host in coordinators:
        if host.after["workers"] is None:
            return "the coordinator does not say which computers it sees"
        if left := old_ones(host.after["workers"], commit, gone, here):
            if silent := [host.name for host in hosts if host.worker and host.after["link"] is None]:
                return f"the worker of {', '.join(silent)} does not answer, so which of the coordinator's computers it is is unknown: start it first"
            return f"{', '.join(left)} and is not in this run: update it with the others, or remove it from the coordinator"
    return ""


def back(hosts, commit, off, look):
    """Puts back what ran before COMMIT, the coordinator first: beside older computers a newer one's messages are
    refused. With LOOK only says whether that is free."""
    def one(host):
        if len(commit) < 7 or not host.asked.startswith(commit):
            raise Failed(f"the last deploy here was {host.asked[:9] or 'none'}")
        if was := host.host_sh("was", host.asked, 60):
            # The agents and computers of now must go on.
            host.before = {**parsed(was), "agents": host.before["agents"], "workers": host.before["workers"]}
        host.say(host.host_sh("back", host.asked, 360, "any") or "went back")
        _, left = host.settled()
        if left:
            raise Failed(f"it went back, but: {'; '.join(left)}")

    if look:
        return together(hosts, Host.free)[1], off
    computers = [host for host in hosts if not host.coordinator]
    # One that never got COMMIT has nothing to put back, and holds up no computer.
    first = [host for host in hosts if host.coordinator
             and (not computers or host.asked.startswith(commit) or host.before["commit"].startswith(commit))]
    if off and computers and len(computers) == len(hosts):
        raise Failed(f"nothing changed anywhere: {', '.join(off)} did not answer, and the coordinator, which goes back first, is not among the rest")
    for host in hosts:
        if host.coordinator and host not in first:
            host.say(f"never got {commit[:9]}: left alone")
    _, failed = together(first, one)
    if failed:
        return failed, off | {host.name: "the coordinator goes back first" for host in computers}
    return together(computers, one)[1], off


def deploy(args):
    hosts = machines(args.host, args.ssh)
    if args.look:
        answers, failed = together(hosts, Host.answers)
        _, late = together([host for host in hosts if answers[host.name]], Host.look)
        return failed | late, {host.name: SILENT for host in hosts if answers[host.name] is False}
    with ThreadPoolExecutor(1) as pool:  # beside the look at the machines
        chosen = None if args.archives or args.back else pool.submit(choose, args.commit)
        answers, failed = together(hosts, Host.reach)
        if failed:
            raise Failed("nothing changed anywhere")
        off = {host.name: SILENT for host in hosts if not answers[host.name]}
        hosts = [host for host in hosts if answers[host.name]]
        for name in off:
            say(name, "does not answer: left out")
        if args.back:
            return back(hosts, args.back, off, args.dry_run)
        commit, run = chosen.result() if chosen else (args.commit, None)
    if not re.fullmatch("[0-9a-f]{40}", commit or ""):
        raise Failed("--archives needs the full COMMIT they were built from")
    for host in hosts:
        role = ", the coordinator and worker" if host.coordinator and host.worker else (", the coordinator" if host.coordinator else "")
        host.say(f"runs {host.before['commit'][:9] or 'an unknown commit'}, {host.target}{role}")
        if host.open and host.asked != commit:
            raise Failed(f"a deploy of {host.asked[:9]} did not end on {host.name}: deploy.py {host.asked[:9]}, or --back {host.asked[:9]}")
        if host.open:
            host.say("a deploy did not end here: it is done again, and checked")
    everyone, computers = hosts, [host for host in hosts if not host.coordinator]
    # Whether the computers, unless none has a coordinator, cannot call each other from their install on until its own.
    coordinators = [host for host in hosts if host.coordinator]
    linked = coordinators or any((host.after["link"] or {}).get("state") != "off" for host in hosts)
    apart = bool(linked) and cut_off(commit, coordinators or hosts)
    hosts = [host for host in hosts if host.before["commit"] != commit or host.before["replaced"] or host.open]
    if not args.commit:
        for host in [host for host in hosts if host.before["commit"] and not host.open and older(commit, host.before["commit"])]:
            host.say(f"left alone: {commit[:9]} did not come after what it runs; name the commit to install it")
            hosts.remove(host)
    if not hosts:
        say("deploy", f"nothing to do for {commit[:9]}")
        return {}, off

    # The computers, their sandboxes, and the coordinator once none is old: an old worker refuses what a new
    # coordinator sends. A computer that speaks a newer link speaks an older one to an old coordinator.
    parts = [[host for host in hosts if not host.coordinator], [host for host in hosts if host.coordinator]]
    if apart and (why := left_apart(everyone, off, commit, args.gone)):
        raise Failed(f"nothing changed anywhere: from {commit[:9]} on, computers call each other only through a coordinator as new, and {why}")
    if off and parts[1]:
        off |= {host.name: f"the coordinator goes last, and {', '.join(off)} did not answer" for host in parts[1]}
        hosts = parts[0]
        parts[1] = []
    say("deploy", f"{commit[:9]}: " + (", then ".join(" + ".join(host.name for host in part) for part in parts if part) or "nothing to do"))
    if args.dry_run or not hosts:
        return {}, off

    folder = Path(args.archives) if args.archives else download(commit, run)
    if bad := damaged(folder):
        raise Failed(f"{bad} does not match SHA256SUMS: nothing changed anywhere")
    say("deploy", "downloaded and checked")
    asked = [host for host in hosts if host.worker and (apart or int(host.before["people"] or 0))]
    if together(asked, lambda host: host.rest(apart))[1]:
        raise Failed("nothing installed anywhere")
    _, failed = together(hosts, lambda host: host.take(commit, folder, args.repair or REPAIR))
    if failed:
        raise Failed("nothing installed anywhere")
    if together(asked, lambda host: host.rest(apart))[1]:  # once more, as copying takes its time
        raise Failed("nothing installed anywhere")

    done = []

    def install(host):
        host.install(commit)
        host.step("done", commit, 420)
        done.append(host)

    _, failed = together(parts[0], install)
    _, late = together([host for host in (computers if parts[1] else done) if host.name not in failed],
                       lambda host: host.sandboxes(commit, host in done, bool(parts[1]) and not failed))
    failed |= late
    for host in parts[1]:
        try:
            why = ", ".join(f"{name} is not done" for name in failed) or behind(host, computers, commit, args.gone)
        except (Failed, OSError) as error:
            why = str(error)
        if why:
            off[host.name] = f"the coordinator goes last: {why}"
        else:
            _, one_failed = together([host], install)
            failed |= one_failed
    _, late_coord = together([host for host in parts[1] if host.worker and host in done and host.name not in failed],
                             lambda host: host.sandboxes(commit, True, False))
    failed |= late_coord
    held = [host.name for host in parts[1] if host not in done]
    if apart and held and any(host in done or host.before["commit"] == commit for host in computers):
        say("deploy", f"the computers on {commit[:9]} cannot call each other until {held[0]} is on it too: run this again, or go back with --back {commit[:9]}")
    together(hosts, Host.look)  # its own failure is said, and fails nothing
    if not (failed or off) and not args.archives:
        for old in CACHE.iterdir():
            if old.name != commit:
                shutil.rmtree(old)
    return failed, off


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("commit", nargs="?")
    parser.add_argument("--host", action="append", metavar="NAME[=SSH]", help="only this machine; empty SSH: this one")
    parser.add_argument("--ssh", metavar="COMMAND", help="in place of [deploy] ssh_command, as 'tailscale ssh'")
    parser.add_argument("--gone", action="append", default=[], metavar="COMPUTER", help="a computer the coordinator still lists that won't come back: "
                        "while it is unreachable, the coordinator doesn't wait for it")
    parser.add_argument("--dry-run", action="store_true", help="say what would be installed where, or with --back whether going back is free; change nothing")
    parser.add_argument("--look", action="store_true", help="say what runs, what a deploy is at and what the services told of; change nothing")
    parser.add_argument("--back", metavar="COMMIT", help="put back what ran before COMMIT, the last deploy, was installed")
    parser.add_argument("--download", action="store_true", help="only download the commit's build, check it and print its folder, as a GitHub run does")
    parser.add_argument("--any-build", action="store_true", help="with --download: take the newest build.yml build of main without requiring after-merge")
    parser.add_argument("--archives", metavar="FOLDER", help="install COMMIT's archives from FOLDER, not GitHub's")
    parser.add_argument("--repair", metavar="PROGRAM", help="in place of repair.py, which makes what COMMIT saved readable for the "
                        "version before: run by a machine that goes back, its services stopped; with --try it changes nothing")
    args = parser.parse_args()
    if args.look and (args.commit or args.back or args.archives or args.repair or args.dry_run):
        parser.error("--look only looks: it goes with --host and --ssh")
    if args.repair and not Path(args.repair).is_file():
        parser.error(f"no file {args.repair}")
    if args.download:
        try:
            folder = download(*choose(args.commit, require_green=not args.any_build))
        except Failed as error:
            sys.exit(f"deploy: {error}")
        if bad := damaged(folder):
            sys.exit(f"deploy: {bad} does not match SHA256SUMS")
        return print(folder)
    if sys.platform == "darwin":
        subprocess.Popen(["caffeinate", "-is", "-w", str(os.getpid())])
    try:
        failed, off = deploy(args)
    except Failed as error:
        sys.exit(f"deploy: {error}")
    for name, why in off.items():
        say(name, ("NOT SEEN" if args.look or args.back and args.dry_run else "NOT PUT BACK" if args.back else "NOT DEPLOYED") + f": {why}")
    if failed or off:
        sys.exit("deploy: " + "; ".join(filter(None, (failed and "failed on " + ", ".join(failed), off and "left out " + ", ".join(off)))))
    say("deploy", "looked" if args.look or args.back and args.dry_run else "all done")


if __name__ == "__main__":
    main()
