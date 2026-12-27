#!/usr/bin/env python3
"""Installs what GitHub built and checked of one commit on the owner's machines, all at the same time
(docs/deploy.md):

    scripts/deploy/deploy.py [COMMIT] [--dry-run] [--host NAME[=SSH]]...

COMMIT is the newest on main whose `after-merge` run is green, which holds the build. Machines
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
CONFIG = Path(os.environ.get("XDG_CONFIG_HOME") or Path.home() / ".config") / "vendetta" / "config.toml"
CACHE = Path.home() / ".cache" / "vendetta-deploy-downloads"  # not in host.sh's folder, which it tidies
SSH = "ssh -o BatchMode=yes -o ConnectTimeout=10 -o ServerAliveInterval=15 -o ServerAliveCountMax=4"
TARGETS = {
    "Linux x86_64": "x86_64-unknown-linux-gnu",
    "Linux aarch64": "aarch64-unknown-linux-gnu",
    "Darwin arm64": "aarch64-apple-darwin",
}
# What two versions must agree on, by the file that says it.
LINK = "crates/protocol/src/rpc/coordinator.rs", r"const LINK_PROTOCOL\w*: u32 = \d+"  # worker and coordinator
LOG = "crates/message-log/src/lib.rs", r"const FORMAT: i64 = \d+"  # the message log and its reader
RUN = uuid.uuid4().hex  # this deploy, in each machine's state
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
    """The numbers COMMIT's source says of LINK or LOG; None when that cannot be read."""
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

    def step(self, name, commit, limit, *more):
        return self.host_sh(name, commit, limit, RUN, *more)

    def take(self, commit, folder, repair=None):
        """Copies the commit beside the install and checks it there."""
        packed = io.BytesIO()
        with tarfile.open(fileobj=packed, mode="w") as tar:
            for name in ("SHA256SUMS", "vendetta-kit.tar.gz", f"vendetta-core-{self.target}.tar.gz",
                         f"vendetta-plugins-{self.target}.tar.gz"):
                tar.add(folder / name, name)
            tar.add(HOST_SH, "host.sh")
            # Always there, as an earlier try's would stay: empty for none.
            text = Path(repair).read_bytes() if repair else b""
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
        # A worker names the state of each plugin it has on; a coordinator's are read from what runs.
        runs, listed = (dict(plugin.split("=") for plugin in facts["plugins"]) for facts in (was, now))
        if stopped := [name for name, state in runs.items() if state in ("running", "standby")
                       and listed.get(name, "" if self.coordinator else state) not in ("running", "standby")]:
            bad.append("plugins not running: " + " ".join(stopped))
        if self.coordinator:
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
            self.step("back", commit, 360)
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
        self.say(f"runs {commit[:9]}" + ("" if self.coordinator else f", {len(own_agents(now))} agents"))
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
        self.step("people", commit, 3700)
        self.say("people updated")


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


def others(coordinator, workers, commit):
    """Why each of WORKERS the coordinator does not see on COMMIT is wrong, by name; and what the coordinator
    does not say."""
    until = time.monotonic() + SETTLE
    while True:
        listed = coordinator.facts()["workers"]
        seen = {worker["id"]: worker for worker in listed or []}
        wrong, unsaid = {}, "the coordinator does not say what its workers run" if listed is None else ""
        for host in workers:
            link = host.after["link"] or {}
            worker = seen.get(link.get("worker_id"))
            if worker and (worker.get("state") != "linked" or worker.get("revision") != commit):
                wrong[host.name] = f"the coordinator sees it {worker.get('state')} on {(worker.get('revision') or '?')[:9]}"
            elif not worker and link.get("state") == "linked":
                unsaid = unsaid or f"the coordinator does not say what {host.name} runs"
        if not (wrong or unsaid) or time.monotonic() > until:
            return wrong, unsaid
        time.sleep(min(3, SETTLE / 5))


def deploy(args):
    hosts = machines(args.host, args.ssh)
    if args.look:
        answers, failed = together(hosts, Host.answers)
        _, late = together([host for host in hosts if answers[host.name]], Host.look)
        return failed | late, [host.name for host in hosts if answers[host.name] is False]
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
            def back(host):
                if len(args.back) < 7 or not host.asked.startswith(args.back):
                    raise Failed(f"the last deploy here was {host.asked[:9] or 'none'}")
                if was := host.host_sh("was", host.asked, 60):
                    host.before = {**parsed(was), "agents": host.before["agents"]}  # those of now must go on
                host.say(host.host_sh("back", host.asked, 360, "any") or "went back")
                _, left = host.settled()
                if left:
                    raise Failed(f"it went back, but: {'; '.join(left)}")

            _, failed = together(hosts, back)
            return failed, off
        commit, run = chosen.result() if chosen else (args.commit, None)
    if not re.fullmatch("[0-9a-f]{40}", commit or ""):
        raise Failed("--archives needs the full COMMIT they were built from")
    for host in hosts:
        host.say(f"runs {host.before['commit'][:9] or 'an unknown commit'}, {host.target}"
                 + (", the coordinator" if host.coordinator else ""))
        if host.open and host.asked != commit:
            raise Failed(f"a deploy of {host.asked[:9]} did not end on {host.name}: deploy.py {host.asked[:9]}, or --back {host.asked[:9]}")
        if host.open:
            host.say("a deploy did not end here: it is done again, and checked")
    hosts = [host for host in hosts if host.before["commit"] != commit or host.before["replaced"] or host.open]
    if not args.commit:
        for host in [host for host in hosts if host.before["commit"] and not host.open and older(commit, host.before["commit"])]:
            host.say(f"left alone: {commit[:9]} did not come after what it runs; name the commit to install it")
            hosts.remove(host)
    if not hosts:
        say("deploy", f"nothing to do for {commit[:9]}")
        return {}, off

    # All together, unless the link between worker and coordinator changes: then the coordinator first.
    first = [host for host in hosts if host.coordinator]
    spoken = says(commit, LINK)
    same = spoken is not None and all(host.before["commit"] and says(host.before["commit"], LINK) == spoken for host in hosts)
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
    _, failed = together(hosts, lambda host: host.take(commit, folder, args.repair))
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
            try:
                unlike, unsaid = others(host, [other for other in done if not other.coordinator], commit)
            except Failed as error:
                unsaid = str(error)
            if unsaid:  # its deploy stays open: the next one checks it again
                failed[host.name] = unsaid
                host.say(f"FAILED: {unsaid}; it goes back by itself unless it is deployed again")
    _, late = together([host for host in done if host.name in unlike], lambda host: host.go_back(commit, unlike[host.name]))
    failed |= late
    good = [host for host in done if host.name not in failed]
    _, late = together(good, lambda host: host.step("done", commit, 420))
    failed |= late
    _, late = together([host for host in good if int(host.before["people"] or 0)], lambda host: host.people(commit))
    together(hosts, Host.look)  # its own failure is said, and fails nothing
    if not failed and not args.archives:
        for old in CACHE.iterdir():
            if old.name != commit:
                shutil.rmtree(old)
    return failed | late, off


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("commit", nargs="?")
    parser.add_argument("--host", action="append", metavar="NAME[=SSH]", help="only this machine; empty SSH: this one")
    parser.add_argument("--ssh", metavar="COMMAND", help="in place of [deploy] ssh_command, as 'tailscale ssh'")
    parser.add_argument("--dry-run", action="store_true", help="say what would be installed where; change nothing")
    parser.add_argument("--look", action="store_true", help="say what runs, what a deploy is at and what the services told of; change nothing")
    parser.add_argument("--back", metavar="COMMIT", help="put back what ran before COMMIT, the last deploy, was installed")
    parser.add_argument("--archives", metavar="FOLDER", help="install COMMIT's archives from FOLDER, not GitHub's")
    parser.add_argument("--repair", metavar="PROGRAM", help="makes what COMMIT saved readable for the version before: run "
                        "by a machine that goes back, its services stopped; with --try it changes nothing")
    args = parser.parse_args()
    if args.look and (args.commit or args.back or args.archives or args.repair or args.dry_run):
        parser.error("--look only looks: it goes with --host and --ssh")
    if args.back and args.dry_run:
        parser.error("--back has no --dry-run: it goes back")
    if args.repair and not Path(args.repair).is_file():
        parser.error(f"no file {args.repair}")
    try:
        failed, off = deploy(args)
    except Failed as error:
        sys.exit(f"deploy: {error}")
    for name in off:
        say(name, ("NOT PUT BACK" if args.back else "NOT SEEN" if args.look else "NOT DEPLOYED") + ": it did not answer")
    if failed or off:
        sys.exit("deploy: " + "; ".join(filter(None, (failed and "failed on " + ", ".join(failed),
                                                      off and "no answer from " + ", ".join(off)))))
    say("deploy", "looked" if args.look else "all done")


if __name__ == "__main__":
    main()
