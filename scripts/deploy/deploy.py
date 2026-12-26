#!/usr/bin/env python3
"""Installs what GitHub built and checked of one commit on the owner's machines, all at the same time
(docs/deploy.md):

    scripts/deploy/deploy.py [COMMIT] [--dry-run] [--host NAME[=SSH]]...

COMMIT is the newest on main whose `ci` and `after-merge` runs are green, which hold the build. Machines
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
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent.parent
HOST_SH = Path(__file__).resolve().parent / "host.sh"
CONFIG = Path(os.environ.get("XDG_CONFIG_HOME") or Path.home() / ".config") / "vendetta" / "config.toml"
CACHE = Path.home() / ".cache" / "vendetta-deploy" / "downloads"
SSH = "ssh -o BatchMode=yes -o ConnectTimeout=10 -o ServerAliveInterval=15 -o ServerAliveCountMax=4"
TARGETS = {
    "Linux x86_64": "x86_64-unknown-linux-gnu",
    "Linux aarch64": "aarch64-unknown-linux-gnu",
    "Darwin arm64": "aarch64-apple-darwin",
}
LINK = "crates/protocol/src/rpc/coordinator.rs"  # LINK_PROTOCOL, which worker and coordinator speak
SETTLE = float(os.environ.get("VENDETTA_TEST_DEPLOY_SETTLE_MS") or 90_000) / 1000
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
    states = {name: (runs[name]["conclusion"] or runs[name]["status"]) if name in runs else "did not run"
              for name in ("ci.yml", "after-merge.yml")}
    return ", ".join(f"{name}: {state}" for name, state in states.items() if state != "success")


def built(commit, run):
    """Whether the build of COMMIT is still kept with its after-merge RUN (5 days)."""
    kept = api(f"actions/runs/{run}/artifacts?name=vendetta-{commit}")["artifacts"]
    return any(not artifact["expired"] for artifact in kept)


def choose(asked):
    """The full commit to deploy and its after-merge run."""
    if asked:
        commit = api(f"commits/{asked}")["sha"]
        runs = runs_of(commit)
        if red := missing(runs):
            raise Failed(f"{commit[:9]} is not green on main: {red}")
        run = runs["after-merge.yml"]["id"]
        if not built(commit, run):
            raise Failed(f"GitHub keeps no build of {commit[:9]}: run its after-merge run again")
        return commit, run
    found = api("actions/workflows/after-merge.yml/runs?event=push&branch=main&status=success&per_page=20")
    for run in found["workflow_runs"]:
        if not missing(runs_of(run["head_sha"])) and built(run["head_sha"], run["id"]):
            return run["head_sha"], run["id"]
    raise Failed("no commit of main has green `ci` and `after-merge` runs and a build")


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


def link_protocol(commit):
    text = gh("api", "-H", "Accept: application/vnd.github.raw", f"repos/{{owner}}/{{repo}}/contents/{LINK}?ref={commit}")
    return re.findall(r"const LINK_PROTOCOL\w*: u32 = \d+", text)


# Machines


class Host:
    def __init__(self, name, ssh, ssh_command):
        self.name, self.ssh, self.command = name, ssh, shlex.split(ssh_command)
        self.before = {}

    def say(self, text):
        say(self.name, text)

    def shell(self, command, stdin=None, limit=60):
        """Runs COMMAND, words any login shell reads alike, on the machine."""
        argv = [*self.command, self.ssh, command] if self.ssh else ["bash", "-c", command]
        given = {"input": stdin} if stdin is not None else {"stdin": subprocess.DEVNULL}
        return subprocess.run(argv, capture_output=True, timeout=limit, **given)

    def facts(self, commit=""):
        done = self.shell(f"bash -s -- facts {commit}", HOST_SH.read_bytes(), 120)
        text = done.stdout.decode(errors="replace")
        if "@@end" not in text:
            raise Failed(done.stderr.decode(errors="replace").strip()[-300:] or "it did not say what runs there")
        facts = {key: value.strip() for key, value in re.findall(r"^@@(\w+)\n(.*?)(?=^@@)", text, re.S | re.M)}
        for key in ("link", "workers", "agents"):
            try:
                facts[key] = json.loads(facts.get(key) or "null")
            except ValueError:
                facts[key] = None
        for key in ("plugins", "pids", "replaced", "differs"):
            facts[key] = facts.get(key, "").split()
        return facts

    def reach(self):
        """Whether it answers; what runs there is kept in `before`."""
        try:
            if self.ssh and self.shell("true", limit=30).returncode:
                return False
        except subprocess.TimeoutExpired:
            return False
        self.before = self.facts()
        self.target = TARGETS.get(self.before["system"])
        if not self.target:
            raise Failed(f"nothing is built for {self.before['system']}")
        return True

    @property
    def coordinator(self):
        return bool(self.before["coordinator"])

    def step(self, name, commit, limit):
        done = self.shell(f"bash .cache/vendetta-deploy/{commit}/host.sh {name} {commit}", limit=limit)
        said = (done.stdout + done.stderr).decode(errors="replace").strip()
        if done.returncode:
            raise Failed(f"{name}: {said[-1500:] or f'exit {done.returncode}'}")
        return said

    def take(self, commit, folder):
        """Copies the commit beside the install and checks it there."""
        packed = io.BytesIO()
        with tarfile.open(fileobj=packed, mode="w") as tar:
            for name in ("SHA256SUMS", "vendetta-kit.tar.gz", f"vendetta-core-{self.target}.tar.gz",
                         f"vendetta-plugins-{self.target}.tar.gz"):
                tar.add(folder / name, name)
            tar.add(HOST_SH, "host.sh")
        there = f".cache/vendetta-deploy/{commit}"
        done = self.shell(f"mkdir -p {there} && tar -xf - -C {there}", packed.getvalue(), 900)
        if done.returncode:
            raise Failed(f"copy: {done.stderr.decode(errors='replace').strip()[-300:]}")
        self.step("take", commit, 180)
        self.say("copied and checked")

    def wrong(self, now):
        """What does not hold after the install, against `before`."""
        was, bad = self.before, []
        if now["differs"]:
            bad.append("not the commit's programs: " + " ".join(now["differs"]))
        if now["replaced"]:
            bad.append("still runs the old program: " + " ".join(now["replaced"]))
        # A worker names the state of each plugin it has on; a coordinator's are read from what runs.
        runs, listed = (dict(plugin.split("=") for plugin in facts["plugins"]) for facts in (was, now))
        if stopped := [name for name, state in runs.items() if state in ("running", "standby")
                       and listed.get(name, "" if self.coordinator else state) not in ("running", "standby")]:
            bad.append("plugins not running: " + " ".join(stopped))
        if self.coordinator:
            if now["active"] != "active":
                bad.append(f"the coordinator is {now['active']}")
            if now["workers"] is None:
                bad.append("the coordinator does not answer")
        else:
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
        until = time.monotonic() + SETTLE
        while (bad := self.wrong(now := self.facts(commit))) and time.monotonic() < until:
            time.sleep(min(3, SETTLE / 5))
        return now, bad

    def go_back(self, commit, reason):
        """Puts back what ran before, and raises why."""
        self.say(f"FAILED: {reason}")
        self.say("going back")
        try:
            self.step("back", commit, 360)
        except (Failed, subprocess.TimeoutExpired) as error:
            raise Failed(f"{reason}; and it could not go back: {error}") from None
        _, left = self.settled()
        raise Failed(f"{reason}; it is back on what it ran" + (f", but: {'; '.join(left)}" if left else ""))

    def install(self, commit):
        """Installs the commit and checks it; goes back and raises when a check fails."""
        try:
            self.step("install", commit, 660)
            now, bad = self.settled(commit)
            if bad:
                raise Failed("; ".join(bad))
        except (Failed, subprocess.TimeoutExpired) as error:
            self.go_back(commit, error)
        self.after = now
        ended = [a for key, a in own_agents(self.before).items() if key not in own_agents(now)]
        self.say(f"runs {commit[:9]}" + ("" if self.coordinator else f", {len(own_agents(now))} agents"))
        kept = {plugin.split("=")[0] for plugin in now["plugins"]}
        if off := sorted({plugin.split("=")[0] for plugin in self.before["plugins"]} - kept):
            self.say("plugins this version does not run here: " + ", ".join(off))
        if ended:
            self.say("agents that ended meanwhile: " + ", ".join(a.get("title") or a["provider"] for a in ended))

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
        self.step("people", commit, 3700)
        self.say("people updated")


def own_agents(facts):
    """The agents of this machine, by process; those in a sandbox live in a container of their own."""
    return {agent["process_key"]: agent for agent in (facts["agents"] or {}).get("agents", [])
            if not agent.get("worker") and not agent.get("sandbox")}


def machines(asked):
    config = tomllib.loads(CONFIG.read_text()).get("deploy", {}) if CONFIG.exists() else {}
    known = {name: host.get("ssh") for name, host in config.get("hosts", {}).items()}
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
    return [Host(name, ssh, config.get("ssh_command", SSH)) for name, ssh in chosen.items()]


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


def others(coordinator, workers, commit):
    """Why each of WORKERS the coordinator does not see on COMMIT is wrong, by name."""
    until = time.monotonic() + SETTLE
    while True:
        listed = coordinator.facts()["workers"] or []
        seen = {worker["id"]: worker for worker in (listed["workers"] if isinstance(listed, dict) else listed)}
        wrong = {}
        for host in workers:
            worker = seen.get((host.after["link"] or {}).get("worker_id"))
            if worker and (worker.get("state") != "linked" or worker.get("revision") != commit):
                wrong[host.name] = f"the coordinator sees it {worker.get('state')} on {(worker.get('revision') or '?')[:9]}"
        if not wrong or time.monotonic() > until:
            return wrong
        time.sleep(min(3, SETTLE / 5))


def deploy(args):
    hosts = machines(args.host)
    with ThreadPoolExecutor(1) as pool:  # beside the look at the machines
        chosen = None if args.archives or args.back else pool.submit(choose, args.commit)
        answers, failed = together(hosts, Host.reach)
        if failed:
            raise Failed("nothing changed anywhere")
        off = [host.name for host in hosts if not answers[host.name]]
        hosts = [host for host in hosts if answers[host.name]]
        for name in off:
            say(name, "does not answer: left out")
        if args.back:
            _, failed = together(hosts, lambda host: host.say(host.step("back", args.back, 360) or "went back"))
            return failed, off
        commit, run = chosen.result() if chosen else (args.commit, None)
    if not re.fullmatch("[0-9a-f]{40}", commit or ""):
        raise Failed("--archives needs the full COMMIT they were built from")
    for host in hosts:
        host.say(f"runs {host.before['commit'][:9] or 'an unknown commit'}, {host.target}"
                 + (", the coordinator" if host.coordinator else ""))
    hosts = [host for host in hosts if host.before["commit"] != commit or host.before["replaced"]]
    if not hosts:
        say("deploy", f"every machine that answers runs {commit[:9]} already")
        return {}, off

    # All together, unless the link between worker and coordinator changes: then the coordinator first.
    first = [host for host in hosts if host.coordinator]
    try:
        spoken = link_protocol(commit)
        same = all(host.before["commit"] and link_protocol(host.before["commit"]) == spoken for host in hosts)
    except Failed:
        same = False
    rounds = [hosts] if same or not first else [first, [host for host in hosts if not host.coordinator]]
    if not same and not first:
        say("deploy", "the link to the coordinator may have changed, and no coordinator is among these machines")
        if off:
            raise Failed("nothing changed anywhere: the coordinator goes first, and a machine does not answer")
    say("deploy", f"{commit[:9]}: " + ", then ".join(" + ".join(host.name for host in part) for part in rounds if part))
    if args.dry_run:
        return {}, off

    folder = Path(args.archives) if args.archives else download(commit, run)
    if bad := damaged(folder):
        raise Failed(f"{bad} does not match SHA256SUMS: nothing changed anywhere")
    say("deploy", "downloaded and checked")
    _, failed = together(hosts, lambda host: host.take(commit, folder))
    if failed:
        raise Failed("nothing installed anywhere")
    done = []
    for part in rounds:
        _, failed = together(part, lambda host: host.install(commit))
        done += [host for host in part if host.name not in failed]
        if failed:
            break

    unlike = {}  # by the coordinator's own word on what each linked worker runs
    for host in done:
        if host.coordinator:
            unlike = others(host, [other for other in done if not other.coordinator], commit)
    _, late = together([host for host in done if host.name in unlike], lambda host: host.go_back(commit, unlike[host.name]))
    failed |= late
    good = [host for host in done if host.name not in failed]
    together(good, lambda host: host.step("done", commit, 60))
    _, late = together([host for host in good if int(host.before["people"] or 0)], lambda host: host.people(commit))
    return failed | late, off


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("commit", nargs="?")
    parser.add_argument("--host", action="append", metavar="NAME[=SSH]", help="only this machine; empty SSH: this one")
    parser.add_argument("--dry-run", action="store_true", help="say what would be installed where; change nothing")
    parser.add_argument("--back", metavar="COMMIT", help="put back what ran before COMMIT was installed")
    parser.add_argument("--archives", metavar="FOLDER", help="install COMMIT's archives from FOLDER, not GitHub's")
    try:
        failed, off = deploy(parser.parse_args())
    except Failed as error:
        sys.exit(f"deploy: {error}")
    for name in off:
        say(name, "NOT DEPLOYED: it did not answer")
    if failed:
        sys.exit("deploy: failed on " + ", ".join(failed))
    say("deploy", "all done")


if __name__ == "__main__":
    main()
