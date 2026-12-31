#!/usr/bin/env python3
"""The checks a change needs, from tests/map.toml.

    python3 tests/run.py --changed [BASE]   the gate: what the diff from BASE (default main) needs, light, about a minute
    python3 tests/run.py PATH...            the gate for changing these files
    python3 tests/run.py --tier deploy --changed LAST
                                            Deploy, once a round: the gate's checks for the round's diff and the deploy
                                            smoke, a few minutes
    python3 tests/run.py --tier nightly     every mapped check (--all); .github/workflows/nightly.yml runs it on
                                            GitHub's runners in jobs: --hosted --group GROUP --shard K/N
    python3 tests/run.py --tier nightly --after-gate --changed BASE
                                            what the gate left of them: after-merge.yml, or nightly.yml for a branch
    python3 tests/run.py ... --run          run them through tests/slot, which shares build slots between checkouts
    python3 tests/run.py --check            the map covers every test and its globs match files
    python3 tests/run.py --trend            the last Deploy round against the rounds before it
    python3 tests/run.py ... --round        a Deploy round's run (round.sh: --tier deploy --changed LAST): kept as a round
    python3 tests/run.py ... --after        only the deploy checks with `deploy = "after"`, which the round runs after its push

Each map entry has a `tier`: `gate` (the default), `deploy`, or `nightly`. Paths select from the
gate, or with `--tier deploy` from the gate and deploy tiers; `--tier nightly` adds every tier.
With no paths, `--tier deploy` runs every gate and deploy check, `nightly` all. With paths, Deploy
runs every deploy check, those with `hosted = false` only when their paths match, and leaves out
checks with `deploy = false` (the gate ran them on each branch) and `deploy = "after"` (they gate no
server ship: the iOS app's Linux checks; `--after` runs them alone). `--hosted` leaves out those with
`hosted = false`, which need the owner's host; `--group` keeps one job's checks (run.py's GROUPS; give it
again for more), `--shard K/N` the Kth of N parts of them (in_shard). `--plan FILE` lists the checks,
names those the change selects that a hosted gate leaves out, and writes FILE for ci.yml: the groups
with checks, and those left (plan). The gate and Deploy skip
`[quarantine]`'s checks, load flakes nightly still runs. A check whose `needs` is one
program's name (`Swift`, `bwrap`) is skipped, said, where that program is not installed. A check
that cannot run here now (every monitor asleep) prints `SKIP <why>` and exits 77: listed as
skipped, not failed.

The gate narrows its Rust and web checks to what changed: rustfmt on the changed Rust files;
clippy and `tests/rust-tests` on the packages holding a changed file and their direct dependents
(cargo metadata), the whole workspace's clippy alone for Cargo.lock or the workspace manifest;
the web's unit tests importing a changed web/src file (vitest related). Deploy narrows them the
same way to the round's diff; nightly runs them over the whole workspace.

`--run` times each command: how long it ran, apart from any wait for its slot, and the load
average as it ended. It prints a summary, slowest first, and appends each timing to
`timings.tsv` beside the slot locks (VENDETTA_TIMINGS names another file). It stops whatever a
check leaves running, and before and after the run, fixture tmux servers whose /tmp/vendetta-* or /tmp/vt-*
folder is gone (tests/fixtures/reaper.py).

`--changed` counts committed, staged, unstaged, and untracked changes. A map entry with
`impact = true` (the web e2e) runs, with paths, only the specs whose recorded coverage the change touches
(web/scripts/impact.ts, from web/e2e/impact.jsonl), or none, on Chrome; at most IMPACT_SPECS of them,
those the change touches most, and the core specs when the map cannot tell; `--record-impact` records what those specs run into the tracked web/e2e/impact.jsonl
(E2E_IMPACT=1), which a plain run never writes; `impact = "isim"` (the iOS app's VendettaTests) likewise runs only the tests that ran what
changed (ios/scripts/isim-impact.py), or the build alone; `--all` runs all. A test with no
paths in the map is run by hand and never selected. `--run` runs the `before` commands one
by one and each test as soon as its own are built, several at once (`--jobs`, default
VENDETTA_INTEGRATION_SLOTS or 6; tests/slot caps how many run across checkouts and runs a map
entry with `exclusive = true` alone among its kind: web, iOS, the others; one whose `exclusive = "NAME"` another of its checks holds
waits for it here, leaving its place to one that can run), the longest expected first by the timings file; the
cargo checks wait for every build. A test's output prints when it ends. It goes on past
failures, and stops a check running past its time limit (its entry's `timeout = SECONDS`, else three
times its usual time and at least 30 minutes), which fails; then it runs each failed check once more, alone among its kind (its entry's
`rerun` command instead when it has one: the tests that failed, not the whole suite again; a gate whose tests
are over their time budget not at all, as it measured them again itself): one that passes is reported as a flake
(add it to `[quarantine]` with its issue), one that fails again fails the run.

`--after-gate`, with `--tier nightly` and a change, leaves out what the gate ran (its checks, and the
Rust tests of packages with none marked slow) and `[quarantine]`'s, only names what is over a limit, and
runs every web e2e spec the change needs. `--plan` then lists the jobs too.

The limits (docs/dev/gate.md): a light check over 20 s, or its entry's `budget`, and a Rust test of 2 s or
more. The gate names what is over one and passes. Nightly runs it again alone and fails if its own time,
without its waits for a CPU or the disk, is over there too (tests/fixtures/own_time.py; one that fails
there is a flake); VENDETTA_LIMITS=fail tells the checks that hold limits of their own. Each run is kept for the trend (tests/fixtures/trend.py),
with its checks' times in the run, not in reruns; a Deploy round (a whole `--tier deploy` run, or
one with `--round`) ends with `slower:` lines for what grew 20% or more over the median of recent rounds.
"""

import argparse
import ast
import contextlib
import json
import os
import re
import shutil
import shlex
import signal
import statistics
import subprocess
import sys
import tempfile
import threading
import time
import tomllib
import uuid
from datetime import datetime, timezone
from pathlib import Path

from fixtures import gate_budget, own_time, reaper, real_harness, relay, trend

ROOT = Path(__file__).resolve().parents[1]
MAP = ROOT / 'tests/map.toml'
TIERS = ('gate', 'deploy', 'nightly')
# The only [before] commands a gate check may need: installs, no builds.
LIGHT_BEFORE = {'bun', 'web'}
# The gate's Rust checks, which it cuts to what changed (narrow_rust).
RUST_NARROWED = ('cargo fmt --all --check', 'tests/rust-tests', 'cargo clippy --workspace --all-targets --locked -- -D warnings')
RUST_GATE = 'tests/rust-tests --gate'
# Every unit test of the web without the gate's file names (narrow_web).
WEB_RELATED = 'cd web && bun run test:related'
DOC_TESTS = 'cargo test --workspace --locked --doc'
IMPACT_SPECS = 10
# After the gate, web e2e specs of more than E2E_LONG seconds of test time go into E2E_JOBS jobs.
E2E_LONG, E2E_JOBS = 600, 4
# The lint of fixed sleeps in test code, given the change's base.
SLEEPS = 'python3 tests/sleeps.py'
# A light gate check (not cargo's) taking longer than this is over the limit, unless its map entry
# gives its own `budget`: the gate says so, nightly fails when it is over it alone too, by its own time.
LIGHT_BUDGET = float(os.environ.get('VENDETTA_GATE_CHECK_BUDGET') or 20)


def load():
    with MAP.open('rb') as file:
        return tomllib.load(file)


def pattern(glob):
    """A glob as a regex: `*` within a folder, `**` across, `{a,b}` either. A module's
    glob with no wildcard (`x.rs`) also matches its folder of submodules and tests (`x/`)."""
    if glob.endswith('.rs') and not any(c in glob for c in '*?{'):
        return re.compile(f'(?:{source(glob)}|{source(glob[:-3])}/.*)\\Z')
    return re.compile(source(glob) + r'(?:/.*)?\Z')


def source(glob):
    out, i = '', 0
    while i < len(glob):
        c = glob[i]
        if glob.startswith('**/', i):
            out += '(?:.*/)?'
            i += 3
            continue
        if glob.startswith('**', i):
            out += '.*'
            i += 2
            continue
        if c == '*':
            out += '[^/]*'
        elif c == '?':
            out += '[^/]'
        elif c == '{':
            end = glob.index('}', i)
            out += '(?:' + '|'.join(re.escape(part) for part in glob[i + 1:end].split(',')) + ')'
            i = end
        else:
            out += re.escape(c)
        i += 1
    return out


def git(*args):
    return subprocess.run(['git', *args], cwd=ROOT, check=True, capture_output=True, text=True).stdout.split('\n')


def changed(base):
    merge_base = git('merge-base', base, 'HEAD')[0]
    files = set(git('diff', '--name-only', merge_base))
    files |= set(git('ls-files', '--others', '--exclude-standard'))
    return sorted(f for f in files if f)


def importers(helper, tests):
    """The tests that import a helper module, directly or through another helper."""
    name = Path(helper).stem
    found = set()
    for path in sorted((ROOT / 'tests').glob('*.py')):
        text = path.read_text()
        imported = (rf'^\s*(?:import|from)\s+{re.escape(name)}\b',
                    rf'^\s*from\s+fixtures(?:\.{re.escape(name)}\s+import|\s+import\s[^\n]*\b{re.escape(name)}\b)')
        if any(re.search(form, text, re.M) for form in imported) or f'{name}.py' in text or f'{name}.ts' in text:
            found.add(f'tests/{path.name}')
    found.discard(helper)
    return found


def test_files(entry):
    return [word for word in shlex.split(entry['run']) if word.startswith('tests/') and word.endswith(('.py', '.ts'))]


def test_file(entry):
    return next(iter(test_files(entry)), None)


def rust_test_only(path):
    """A Rust file compiled only into tests: a `tests.rs` or `tests/` module (always behind
    `#[cfg(test)]`) or a crate's `tests/` folder."""
    parts = path.split('/')
    return path.endswith('.rs') and (parts[-1] == 'tests.rs' or 'tests' in parts[:-1])


def builds_rust_tests(entry):
    return entry['run'].startswith(('cargo ', 'tests/rust-tests'))


def matches(entry, path):
    """Whether changing `path` needs `entry`: one of its `paths` matches and none of its
    `except`. A Rust test-only file needs only the Rust checks, and an entry that names it."""
    if any(pattern(glob).match(path) for glob in entry.get('except', [])):
        return False
    if rust_test_only(path) and not builds_rust_tests(entry) and not entry.get('test_code'):
        return path in entry['paths']
    return any(pattern(glob).match(path) for glob in entry['paths'])


def hub_checks(path, config):
    """The checks [hubs] limits a change to `path` to, or None."""
    hubs = config.get('hubs', {})
    glob = most_exact((glob for glob in hubs if pattern(glob).match(path)), path)
    return glob and hubs[glob]


def most_exact(globs, path):
    """The one of `globs`, all matching `path`, that names it most exactly: the file itself, else the
    longest, so a file's before its module's. Of `{a,b}` the longer counts. None of none."""
    def exact(glob):
        return glob == path, len(re.sub(r'\{([^}]*)\}', lambda either: max(either[1].split(','), key=len), glob))
    return max(globs, key=exact, default=None)


def select(paths, config):
    tests = config['test']
    by_file = {}
    for entry in tests:
        for name in test_files(entry):
            by_file.setdefault(name, []).append(entry)
    helpers = set(config['helpers']['files'])
    chosen = {}

    def add(entry, why):
        chosen.setdefault(entry['run'], (entry, []))[1].append(why)

    pending = [(path, path) for path in paths]
    seen = set()
    while pending:
        path, origin = pending.pop()
        if path in seen:
            continue
        seen.add(path)
        hub = hub_checks(path, config)
        for entry in tests:
            if matches(entry, path) and (hub is None or entry['run'] in hub or not test_files(entry) or entry.get('test_code')):
                add(entry, origin)
        for entry in by_file.get(path, []):
            add(entry, origin)
        if path in helpers:
            pending.extend((user, origin) for user in importers(path, tests) - seen)
    order = [entry['run'] for entry in tests]
    return sorted(chosen.values(), key=lambda chosen: order.index(chosen[0]['run']))


def narrow(entry, base, paths, others, core, quarantined, whole=False):
    """The web e2e entry cut to the specs the change needs (web/scripts/impact.ts), or None for none:
    on Chrome, at most IMPACT_SPECS, those the change reaches most; `core` when the map cannot tell. With
    `whole`, all it needs, and every spec when the map cannot tell, in `parts` for as many jobs when long.
    Specs another selected entry runs (diff.spec.ts), quarantined ones and the -perf ones, which run alone by
    hand, are left out."""
    web = ROOT / 'web'
    if not (web / 'node_modules/rolldown').exists():
        subprocess.run(['bun', 'install', '--frozen-lockfile'], cwd=web, check=True, capture_output=True)
    argv = ['bun', 'scripts/impact.ts', 'select', base, '-', *paths]
    done = subprocess.run(argv, cwd=web, capture_output=True, text=True)
    taken = {word for other in others for word in shlex.split(other['run']) if word.endswith('.spec.ts')}
    taken |= {spec.removeprefix('web/') for spec in quarantined}
    chosen = json.loads(done.stdout) if not done.returncode else None
    if chosen is None or chosen['full']:
        why = (f'the impact selection failed ({done.stderr.strip().splitlines()[-1:] or "?"})' if chosen is None
               else chosen['full'])
        if chosen is None:
            sys.stderr.write(done.stderr)
        if whole:
            # Named, a spec leaves the others out, and the -perf ones in (web/playwright.config.ts).
            kept = [f'e2e/{path.name}' for path in sorted((web / 'e2e').glob('*.spec.ts'))
                    if f'web/e2e/{path.name}' not in quarantined and not path.name.endswith('-perf.spec.ts')]
            run_ = entry['run'].replace('bun run e2e', f'bun run e2e {" ".join(kept)}') if quarantined else entry['run']
            return {**entry, 'run': run_, 'impact': f'every spec ({why})', 'parts': E2E_JOBS}
        specs = [spec for spec in core if spec not in taken]
        return {**entry, 'run': entry['run'].replace('bun run e2e', f'E2E_SHARDS=2 bun run e2e {" ".join(specs)} --project=chrome'),
                'impact': f'the core specs on Chrome ({why}); nightly runs every spec'}
    specs = [spec for spec in chosen['specs'] if spec not in taken and not spec.endswith('-perf.spec.ts')]
    if not specs:
        return None
    left = ''
    if len(specs) > IMPACT_SPECS and not whole:
        # A changed spec first, then those the change reaches through the most of what they ran, core ones first.
        reach = lambda spec: sum(len(why.split(', ')) for why in chosen['why'][spec])
        specs = sorted(specs, key=lambda spec: ('changed' not in chosen['why'][spec], -reach(spec), spec not in core))[:IMPACT_SPECS]
        left = f'; {len(chosen["specs"]) - IMPACT_SPECS} more run nightly'
    seconds = chosen['seconds'] * len(specs) / max(1, len(chosen['specs']))
    if whole and seconds > E2E_LONG:
        return {**entry, 'run': entry['run'].replace('bun run e2e', f'bun run e2e {" ".join(specs)} --project=chrome'),
                'impact': f'{len(specs)} of the specs on Chrome (about {seconds / 60:.1f} min of test time)', 'parts': E2E_JOBS}
    # Each shard starts its own mock and dev server: a few specs need one or two.
    shards = min(2 if whole else 4, max(1, -(-int(seconds) // 120)))
    return {**entry, 'run': entry['run'].replace('bun run e2e', f'E2E_SHARDS={shards} bun run e2e {" ".join(specs)} --project=chrome'),
            'impact': f'{len(specs)} of the specs on Chrome (about {seconds / 60:.1f} min of test time{left}): '
                      + '; '.join(f'{spec[4:-8]} ({chosen["why"][spec][0]})' for spec in specs[:4]) + (' …' if len(specs) > 4 else '')}


_WORKSPACE = []


def workspace():
    """The workspace's packages from cargo metadata: {name: (home, edition)}, {name: direct
    dependents} and the names of those with a library, or None when cargo cannot tell."""
    if not _WORKSPACE:
        done = shutil.which('cargo') and subprocess.run(
            ['cargo', 'metadata', '--format-version', '1', '--no-deps', '--locked', '--offline'],
            cwd=ROOT, capture_output=True, text=True)
        if not done or done.returncode:
            _WORKSPACE.append(None)
        else:
            packages = json.loads(done.stdout)['packages']
            homes = {p['name']: (Path(p['manifest_path']).parent.relative_to(ROOT).as_posix(), p['edition'])
                     for p in packages}
            users = {}
            for p in packages:
                for dep in p['dependencies']:
                    if dep.get('path') and dep['name'] in homes:
                        users.setdefault(dep['name'], set()).add(p['name'])
            libraries = {p['name'] for p in packages for target in p['targets']
                         if {'lib', 'rlib', 'proc-macro'} & set(target['kind'])}
            _WORKSPACE.append((homes, users, libraries))
    return _WORKSPACE[0]


def home_of(path, homes):
    """The package holding `path`: the one whose folder is the longest prefix of it."""
    found = [name for name, (home, _) in homes.items() if home == '.' or path.startswith(home + '/')]
    return max(found, key=lambda name: len(homes[name][0]) if homes[name][0] != '.' else 0, default=None)


def rust_scope(paths):
    """The packages changing `paths` touches, and whether it touches the whole workspace (the
    workspace manifest, Cargo.lock), or None when cargo cannot tell. A fixture folder, and a file
    generated for the apps, touches the packages whose Rust code names it."""
    known = workspace()
    if known is None:
        return None
    homes = known[0]
    changed, whole = set(), False
    for path in paths:
        if path in ('Cargo.toml', 'Cargo.lock'):
            whole = True
        elif path.startswith('fixtures/') or path.endswith(('.ts', '.swift')):
            named = '/'.join(path.split('/')[:2]) if path.startswith('fixtures/') else path
            for user in git('grep', '-l', '-F', named, '--', '*.rs'):
                if user and (name := home_of(user, homes)):
                    changed.add(name)
        elif path.endswith('.rs') or path.endswith('/Cargo.toml'):
            if (name := home_of(path, homes)) is not None:
                changed.add(name)
    return changed, whole


def narrow_rust(entry, paths):
    """A gate Rust check cut to what the change reaches, or None when it reaches nothing:
    rustfmt on the changed files; clippy and tests on the changed packages and their direct
    dependents (clippy over the whole workspace for Cargo.lock or the workspace manifest, whose
    tests nightly runs)."""
    rust = [path for path in paths if matches(entry, path)]
    if entry['run'] == 'cargo fmt --all --check':
        known = workspace()
        files = [path for path in rust if path.endswith('.rs') and (ROOT / path).is_file()]
        if known is None or not files:
            return None if not files else entry
        editions = {}
        for path in files:
            name = home_of(path, known[0])
            editions.setdefault(known[0][name][1] if name else '2024', []).append(path)
        run = ' && '.join(f'rustfmt --check --edition {edition} ' + ' '.join(shlex.quote(f) for f in sorted(group))
                          for edition, group in sorted(editions.items()))
        return {**entry, 'run': run, 'impact': f'{len(files)} changed files'}
    scope = rust_scope(rust)
    if scope is None:
        return {**entry, 'impact': 'every package: cargo metadata failed'}
    changed, whole = scope
    users = workspace()[1]
    packages = sorted(changed | {user for name in changed for user in users.get(name, ())})
    clippy = entry['run'].startswith('cargo clippy')
    if clippy and whole:
        return {**entry, 'impact': 'every package: Cargo.lock or the workspace manifest changed'}
    if not packages:
        return None
    flags = ''.join(f' -p {name}' for name in packages)
    why = f'{len(packages)} packages: {len(changed)} changed and their direct dependents'
    if clippy:
        return {**entry, 'run': f'cargo clippy --locked --all-targets{flags} -- -D warnings', 'impact': why}
    return {**entry, 'run': RUST_GATE + flags,
            'impact': why + '; tests of 2 s or more run nightly (.config/nextest.toml)'}


def split_rust(entry):
    """Splits `tests/rust-tests` across up to 3 jobs when `vendetta` (over half the workspace's tests)
    is included: two hash partitions of `vendetta`, plus a third job for all other selected packages."""
    run_ = entry['run']
    if not run_.startswith('tests/rust-tests'):
        return [entry]
    words = shlex.split(run_)
    packages = []
    i = 0
    while i < len(words):
        if words[i] in ('-p', '--package') and i + 1 < len(words):
            packages.append(words[i + 1])
            i += 2
            continue
        if words[i].startswith('--package='):
            packages.append(words[i].split('=', 1)[1])
        i += 1
    if not packages:
        known = workspace()
        if known is None:
            return [entry]
        packages = sorted(known[0])
    if 'vendetta' not in packages:
        return [entry]
    base = RUST_GATE if run_.startswith(RUST_GATE) else 'tests/rust-tests'
    others = [p for p in packages if p != 'vendetta']
    cmds = [f'{base} -p vendetta --partition hash:1/2', f'{base} -p vendetta --partition hash:2/2']
    if others:
        cmds.append(base + ''.join(f' -p {p}' for p in others))
    return [{**entry, 'run': cmd} for cmd in cmds]


def narrow_after_gate(entry, paths):
    """A nightly cargo check cut to the packages the change reaches, or None: the doc tests of those with
    a library; every test of those with one the gate leaves out as slow. The whole workspace for Cargo.lock
    or the workspace manifest, of which the gate runs no test."""
    scope = rust_scope([path for path in paths if matches(entry, path)])
    if scope is None or scope[1]:
        return entry
    changed, (_, users, libraries) = scope[0], workspace()
    if entry['run'] == DOC_TESTS:
        packages, command = changed & libraries, 'cargo test --locked --doc'
    else:
        slow = {binary.split('::')[0] for binary, _ in trend.slow_list(ROOT / '.config/nextest.toml')}
        packages = (changed | {user for name in changed for user in users.get(name, ())}) & slow
        command = 'tests/rust-tests'
    if not packages:
        return None
    return {**entry, 'run': command + ''.join(f' -p {name}' for name in sorted(packages)),
            'impact': f'{len(packages)} packages the change reaches'}


def narrow_web(entry, paths):
    """The web's unit tests cut to those importing a changed web/src file (vitest related), or
    all of them when the kit or its fixtures changed."""
    web = [path.removeprefix('web/') for path in paths if path.startswith('web/src/') and (ROOT / path).is_file()]
    if any(matches(entry, path) and not path.startswith('web/') for path in paths):
        return {**entry, 'impact': 'every unit test: the kit or its fixtures changed'}
    if not web:
        return None
    return {**entry, 'run': entry['run'] + ' ' + ' '.join(shlex.quote(path) for path in sorted(web)),
            'impact': f'the unit tests importing {len(web)} changed files'}


def narrow_isim(entry, base, paths):
    """The isim VendettaTests entry cut to the tests that ran what changed (ios/scripts/isim-impact.py),
    or to the build alone when none did. Its runs record what each test ran."""
    argv = [sys.executable, 'ios/scripts/isim-impact.py', 'select', base, *(['--', *paths] if paths else [])]
    done = subprocess.run(argv, cwd=ROOT, capture_output=True, text=True)
    if done.returncode:
        sys.stderr.write(done.stderr)
        return {**entry, 'impact': f'the impact selection failed ({done.stderr.strip().splitlines()[-1:] or "?"}): every test'}
    chosen = json.loads(done.stdout)
    if chosen['full']:
        return {**entry, 'impact': f'every test: {chosen["full"]}'}
    if not chosen['tests']:
        return {**entry, 'run': entry['run'].replace(' --isim', ''), 'impact': 'the build alone: no test ran what changed'}
    tests = chosen['tests']
    return {**entry, 'run': entry['run'] + ' ' + ' '.join(f'VendettaTests/{test}' for test in tests),
            'impact': f'{len(tests)} of the tests (about {chosen["seconds"]:.0f} s of test time): '
                      + '; '.join(f'{test.split("/")[-1]} ({chosen["why"][test][0]})' for test in tests[:3]) + (' …' if len(tests) > 3 else '')}


def first_line(entry):
    name = test_file(entry)
    if not name or not name.endswith('.py'):
        return ''
    doc = ast.get_docstring(ast.parse((ROOT / name).read_text())) or ''
    return doc.split('\n')[0]


def slot():
    return os.environ.get('VENDETTA_SLOT') or str(ROOT / 'tests' / 'slot')


PRINTING = threading.Lock()


def timings_file():
    if os.environ.get('VENDETTA_TIMINGS'):
        return Path(os.environ['VENDETTA_TIMINGS'])
    locks = os.environ.get('VENDETTA_SLOT_LOCKS') or Path(os.environ.get('XDG_RUNTIME_DIR', '/tmp')) / 'vendetta-slots'
    return Path(locks) / 'timings.tsv'


# The exit code of a check that cannot run here now: it printed `SKIP <why>`.
SKIPPED = 77


# Seconds since the epoch, to the nanosecond: BSD date (macOS) has no %N.
STAMP = 'date +%s.%N' if sys.platform == 'linux' else 'python3 -c "import time; print(time.time())"'


# A check still running this long after its slot let it start is stopped as failed: its map
# entry's `timeout = SECONDS`, else three times its usual time, at least TIMEOUT_FLOOR.
TIMEOUT_FLOOR = 1800
TIMED_OUT = 124
# Seconds a check asked to end, by its limit or a signal to this process, has before it is killed.
ENDING = float(os.environ.get('VENDETTA_TEST_ENDING_MS', '10000')) / 1000


def time_limit(entry, seconds):
    return float(entry.get('timeout') or max(TIMEOUT_FLOOR, 3 * seconds.get(entry['run'], 0.0)))


def held(entry, running):
    """Whether another running check (command -> its `exclusive`) holds `entry`'s resource."""
    resource = entry.get('exclusive')
    return isinstance(resource, str) and resource in running.values()


def run(command, integration, timings, exclusive=False, capture=False, real_dirs=False, light=None, timeout=None, own=False):
    """Runs `command` in a slot; returns its timing (`code`, `seconds`) and records it. The time
    counts from when the slot let it start, so waiting behind other checkouts is apart, as does
    `timeout`, past which what it runs is stopped and it fails. With `own`, its timing has its own
    seconds too, less its waits for a CPU or the disk (tests/fixtures/own_time.py), where they can be measured.
    Once this process is signalled it starts nothing, and what runs is sent the signal and waited for."""
    relay.stop_if_heard()
    handle, name = tempfile.mkstemp(prefix='vendetta-run-')
    os.close(handle)
    started = Path(name)
    # The trap keeps bash until the command, sent the signal too, has cleaned up.
    trap = 'trap "exit 143" TERM HUP; '
    marked = f'{trap}{STAMP} > {shlex.quote(str(started))}; '
    folder = tempfile.mkdtemp(prefix='vendetta-own-time-') if own else None
    marked += shlex.join([sys.executable, own_time.__file__, folder, 'bash', '-c', trap + command]) if own else command
    flags = ['--light'] if light == 'light' else ['--gate'] if light == 'gate' else ['--integration', *([f'--exclusive={exclusive}' if isinstance(exclusive, str) else '--exclusive'] if exclusive else []),
             *(['--real-dirs'] if real_dirs else [])] if integration else []
    argv = [slot(), *flags, 'bash', '-c', marked]
    if not capture:
        print(f'\n$ {command}', flush=True)
    asked = time.time()
    # tests/slot marks the check with it, and ends what the check leaves before its slot is free.
    token = uuid.uuid4().hex
    timed_out, killed, told, ending, waits = False, False, 0, None, ''
    process = subprocess.Popen(argv, cwd=ROOT, stdin=subprocess.DEVNULL, env={**os.environ, 'VENDETTA_SLOT_TOKEN': token, 'VENDETTA_SLOT_SAYS': str(started), 'PYTHONUNBUFFERED': '1'}, start_new_session=True,
                               **({'stdout': subprocess.PIPE, 'stderr': subprocess.STDOUT} if capture else {}))
    began, own_seconds = asked, None
    try:
        while True:
            try:
                output, _ = process.communicate(timeout=0.5)
                break
            except subprocess.TimeoutExpired:
                now = time.time()
                # What tests/slot waits for, until the command writes when it started.
                with contextlib.suppress(OSError):
                    says = started.read_text()
                    try:
                        late = timeout and ending is None and now - float(says) > timeout
                    except ValueError:
                        late = False
                        if says not in ('', waits):
                            with PRINTING:
                                print(f'(waiting for {says}: {command})', flush=True)
                            waits = says
                    if late:
                        relay.send(process, signal.SIGTERM)
                        timed_out, ending = True, now
                if told < (told := relay.pass_on(process, told)):
                    ending = ending or now
                # tests/slot ends what it leaves.
                if ending and now - ending > ENDING:
                    relay.send(process, signal.SIGKILL)
                    killed = True
        # What a stopped check said as well, before this process ends of the signal.
        with PRINTING:
            if capture:
                print(f'\n$ {command}', flush=True)
                sys.stdout.buffer.write(output)
            if timed_out:
                print(f'(stopped {command!r}: still running after {timeout:.0f} s, its time limit)')
            if killed:
                print(f'(killed {command!r}: still running {ENDING:.0f} s after it was told to end)')
            sys.stdout.flush()
        relay.stop_if_heard()
        with contextlib.suppress(OSError, ValueError):
            began = float(started.read_text())
        for path in Path(folder).glob('*.json') if own else ():
            own_seconds = json.loads(path.read_text())['seconds']
    finally:
        started.unlink(missing_ok=True)
        if own:
            shutil.rmtree(folder, ignore_errors=True)
    code = TIMED_OUT if timed_out else process.returncode
    ended = time.time()
    timing = {'command': command, 'seconds': ended - began, 'waited': max(0.0, began - asked),
              'code': code, 'load': os.getloadavg()[0]}
    if own_seconds is not None:
        timing['own'] = own_seconds
    with PRINTING:
        timings.append(timing)
        outcome = 'ok' if code == 0 else 'skipped' if code == SKIPPED else f'exit {code}'
        print(f'[{timing["seconds"]:.1f}s{f", waited {timing["waited"]:.0f}s" if timing["waited"] >= 1 else ""}'
          f', load {timing["load"]:.1f}] {outcome}: {command}', flush=True)
        record(timing)
    return timing


def record(timing):
    """Appends one timing: when, checkout, branch, seconds, waited, exit code, load, command."""
    path = timings_file()
    try:
        path.parent.mkdir(parents=True, exist_ok=True)
        new = not path.exists()
        branch = git('rev-parse', '--abbrev-ref', 'HEAD')[0]
        with path.open('a') as file:
            if new:
                file.write('when\tcheckout\tbranch\tseconds\twaited\tcode\tload\tcommand\n')
            file.write('\t'.join([datetime.now(timezone.utc).strftime('%Y-%m-%dT%H:%M:%SZ'), ROOT.name, branch,
                                   f'{timing["seconds"]:.1f}', f'{timing["waited"]:.1f}', str(timing['code']),
                                   f'{timing["load"]:.2f}', timing['command']]) + '\n')
    except OSError as error:
        print(f'(timing not recorded: {error})', file=sys.stderr)


def sweep():
    """Stops fixture tmux servers and SSH masters of tests killed elsewhere, whose /tmp/vendetta-* or
    /tmp/vt-* folder is gone."""
    for pid, socket in reaper.sweep():
        print(f'(stopped orphaned fixture process {pid}: {socket})', flush=True)


def expected(timings_path=None):
    """Each command's average passing time from the timings file, its last 20 runs."""
    runs = {}
    try:
        with (timings_path or timings_file()).open() as file:
            for line in file:
                fields = line.rstrip('\n').split('\t')
                if len(fields) == 8 and fields[5] == '0':
                    runs.setdefault(fields[7], []).append(float(fields[3]))
    except (OSError, ValueError):
        pass
    return {command: sum(times[-20:]) / len(times[-20:]) for command, times in runs.items()}


def order_tests(selected, config):
    """Longest expected first; checks sharing a resource by the time of all of them, since
    they run one after another. Unknown ones count a minute."""
    seconds = expected()
    time_of = lambda entry: seconds.get(entry['run'], 60.0)
    chains = {}
    for entry, _ in selected:
        if isinstance(entry.get('exclusive'), str):
            chains[entry['exclusive']] = chains.get(entry['exclusive'], 0.0) + time_of(entry)
    selected.sort(key=lambda chosen: -(chains.get(chosen[0].get('exclusive'), 0.0)
                                       if isinstance(chosen[0].get('exclusive'), str) else time_of(chosen[0])))


def summary(timings):
    if not timings:
        return
    total = sum(timing['seconds'] for timing in timings)
    waited = sum(timing['waited'] for timing in timings)
    print(f'\nTimes, slowest first ({total / 60:.1f} min running'
          f'{f", {waited / 60:.1f} min waiting for slots" if waited >= 1 else ""}):')
    for timing in sorted(timings, key=lambda timing: -timing['seconds']):
        mark = '' if timing['code'] == 0 else '  skipped' if timing['code'] == SKIPPED else '  FAILED'
        print(f'  {timing["seconds"]:7.1f}s  {timing["command"]}{mark}')


def matching(glob, listing):
    """The files in `listing`, one path per line, that `glob` matches."""
    source = pattern(glob).pattern.removesuffix(r'\Z')
    return (found[0] for found in re.finditer(f'(?m)^(?:{source})$', listing))


def matches_none(glob, listing):
    return next(matching(glob, listing), None) is None


def check(config):
    problems = []
    named = {name for entry in config['test'] for name in test_files(entry)} | set(config['helpers']['files'])
    for path in sorted((ROOT / 'tests').iterdir()):
        name = f'tests/{path.name}'
        if path.suffix in ('.py', '.ts') and name not in named and name != 'tests/run.py':
            problems.append(f'{name} is not in tests/map.toml')
    files = [f for f in git('ls-files', '--cached', '--others', '--exclude-standard') if f]
    listing = '\n'.join(files)
    befores = config['before']
    for entry in config['test']:
        for glob in entry['paths'] + entry.get('except', []):
            if matches_none(glob, listing):
                problems.append(f'{entry["run"]}: {glob} matches no file')
        for name in entry.get('before', []):
            if name not in befores:
                problems.append(f'{entry["run"]}: no [before] {name}')
        if entry.get('within') and entry['within'] not in {other['run'] for other in config['test']}:
            problems.append(f'{entry["run"]}: within names no entry')
        if 'rerun' in entry and not entry['rerun'].startswith(entry['run'].split(' && ')[0]):
            problems.append(f'{entry["run"]}: rerun runs the same check, its failures alone')
        if 'timeout' in entry and (not isinstance(entry['timeout'], (int, float)) or entry['timeout'] <= 0):
            problems.append(f'{entry["run"]}: timeout is seconds')
        if 'budget' in entry and (entry.get('tier', 'gate') != 'gate' or not isinstance(entry['budget'], (int, float))
                                  or entry['budget'] <= 0):
            problems.append(f'{entry["run"]}: budget is a gate check\'s seconds')
        if 'takes' in entry and (not isinstance(entry['takes'], (int, float)) or entry['takes'] <= 0):
            problems.append(f'{entry["run"]}: takes is seconds')
        if 'parts' in entry and (not isinstance(entry['parts'], int) or entry['parts'] < 1):
            problems.append(f'{entry["run"]}: parts is a positive integer')
        if entry.get('whole') and entry.get('tier') != 'nightly':
            problems.append(f'{entry["run"]}: whole is for tier = "nightly"')
        if entry.get('deploy', True) not in (True, False, 'after'):
            problems.append(f'{entry["run"]}: deploy is false or "after"')
        if entry.get('tier', 'gate') not in TIERS:
            problems.append(f'{entry["run"]}: tier is one of {", ".join(TIERS)}')
        if entry.get('tier', 'gate') == 'gate' and (entry.get('dirs') or entry.get('exclusive')
                                                    or set(entry.get('before', [])) - LIGHT_BEFORE
                                                    or 'isim' in entry['run'] or 'bun run e2e' in entry['run']):
            problems.append(f'{entry["run"]}: the gate is light: no itest or release build, no worker, browser, container, VM, '
                            'isim, desktop, or fixed port (tier = "deploy" or "nightly")')
        for name in test_files(entry):
            if not (ROOT / name).exists():
                problems.append(f'{entry["run"]}: {name} does not exist')
    runs = {entry['run'] for entry in config['test']}
    hubs = {}
    for glob in config.get('hubs', {}):
        for path in matching(glob, listing):
            hubs.setdefault(path, []).append(glob)
    reached = {most_exact(globs, path) for path, globs in hubs.items()}
    for glob, named in config.get('hubs', {}).items():
        if len(named) > 5:
            problems.append(f'[hubs] {glob} names more than five checks')
        problems += [f'[hubs] {glob}: {name} names no entry' for name in named if name not in runs]
        if matches_none(glob, listing):
            problems.append(f'[hubs] {glob} matches no file')
        elif glob not in reached:
            problems.append(f'[hubs] {glob}: a more exact entry names each of its files')
    for name in config.get('quarantine', {}):
        if name not in runs and not (name.endswith('.spec.ts') and (ROOT / name).exists()):
            problems.append(f'[quarantine] {name} names no entry or web e2e spec')
    for helper in config['helpers']['files']:
        if not (ROOT / helper).exists():
            problems.append(f'helper {helper} does not exist')
    # A spec's tests are recorded for the impact map only through helpers.ts's `test`.
    for spec in sorted((ROOT / 'web/e2e').glob('*.spec.ts')):
        if re.search(r'import \{[^}]*\btest\b[^}]*\} from "@playwright/test"', spec.read_text()):
            problems.append(f'web/e2e/{spec.name}: take `test` from ./helpers, not @playwright/test, so the impact map records it')
    for problem in problems:
        print(problem)
    return 1 if problems else 0


def gate(before):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument('--changed', nargs='?', const='main', metavar='BASE')
    parser.add_argument('--run', action='store_true')
    parser.add_argument('--check', action='store_true')
    parser.add_argument('--tier', choices=TIERS, help='gate (the default with paths), deploy (gate and deploy), or nightly (every tier)')
    parser.add_argument('--all', action='store_true', help='every check the map selects by path: --tier nightly')
    parser.add_argument('--jobs', type=int, default=int(os.environ.get('VENDETTA_INTEGRATION_SLOTS') or 6),
                        help='checks run at once (1: one by one, output as it comes)')
    parser.add_argument('--record-impact', action='store_true',
                        help='the web e2e records what each spec ran into web/e2e/impact.jsonl')
    parser.add_argument('--trend', action='store_true', help='the last Deploy round against the rounds before it')
    parser.add_argument('--round', action='store_true', help="a Deploy round's run, kept as a round for the trend")
    parser.add_argument('--after', action='store_true', help='only the deploy checks with deploy = "after"')
    parser.add_argument('--group', choices=GROUPS, action='append',
                        help='only the checks of this group (the jobs of ci.yml and nightly.yml); again for more')
    parser.add_argument('--after-gate', action='store_true',
                        help='with --tier nightly and a change: only what the gate left of its checks')
    parser.add_argument('--plan', metavar='FILE',
                        help='list the checks and what a hosted gate leaves out, and write both to FILE (ci.yml, nightly.yml)')
    parser.add_argument('--shard', type=shard, metavar='K/N', help='only the Kth of N parts of the checks, by name')
    parser.add_argument('--hosted', action='store_true', help='leave out the checks with `hosted = false`')
    parser.add_argument('paths', nargs='*')
    args = parser.parse_args()
    config = load()
    if args.trend:
        return print_trend()
    if args.record_impact:
        # Recording rewrites a tracked file: only when asked.
        for entry in config['test']:
            if entry.get('impact') is True:
                entry['run'] = entry['run'].replace('bun run e2e', 'E2E_IMPACT=1 bun run e2e')
    if args.check:
        return check(config)
    paths = list(args.paths)
    if args.changed:
        paths += changed(args.changed)
        if args.plan and not paths:  # a change of nothing has nothing to run
            plan(Path(args.plan), paths, config, [], set(), 'gate')
            return 0
        if args.after_gate and not paths:
            return 0
    tier = 'nightly' if args.all else args.tier or 'gate'
    wanted = {'gate': {'gate'}, 'deploy': {'gate', 'deploy'}, 'nightly': set(TIERS)}[tier]
    quarantined = config.get('quarantine', {})
    if args.after_gate and (tier != 'nightly' or not (paths or args.changed)):
        parser.error('--after-gate is for --tier nightly and a change')
    # Read by tests/rust-tests and tests/agents_docs.py.
    os.environ['VENDETTA_LIMITS'] = 'fail' if tier == 'nightly' and not args.after_gate else 'say'
    in_tier = lambda entry: entry.get('tier', 'gate') in wanted
    if not paths:
        if tier == 'gate':
            parser.error('give --changed [BASE], paths, or --tier deploy|nightly')
        selected = [(entry, [f'--tier {tier}']) for entry in config['test'] if entry['paths'] and in_tier(entry)
                    and not (tier == 'deploy' and entry['run'] in quarantined)]
        chosen = {entry['run'] for entry, _ in selected}
        selected = [(entry, why) for entry, why in selected if entry.get('within') not in chosen]
        if not args.plan:  # its groups run elsewhere, where the programs are
            selected = without_missing(selected)
        expanded = []
        for entry, why in selected:
            if tier == 'nightly' and entry.get('impact') is True:
                entry = {**entry, 'parts': E2E_JOBS}
            if args.hosted and tier == 'nightly' and entry['run'].startswith('tests/rust-tests'):
                expanded += [(part, why) for part in split_rust(entry)]
            elif (parts := entry.get('parts')):
                expanded += [({**entry, 'run': f'{entry["run"]} --shard={k}/{parts}'}, why) for k in range(1, parts + 1)]
            else:
                expanded.append((entry, why))
        selected = expanded
    else:
        selected = [(entry, why) for entry, why in select(paths, config)
                    if (entry['paths'] or set(test_files(entry)) & set(paths)) and in_tier(entry)]
        if tier == 'deploy':
            # The deploy smoke runs every round; the host-only checks when their files change.
            chosen = {entry['run'] for entry, _ in selected}
            selected += [(entry, ['the deploy smoke']) for entry in config['test']
                         if entry.get('tier') == 'deploy' and entry['paths'] and entry.get('hosted') is not False
                         and entry['run'] not in chosen]
        skipped = [entry['run'] for entry, _ in selected if (tier != 'nightly' or args.after_gate) and entry['run'] in quarantined]
        selected = [(entry, why) for entry, why in selected if entry['run'] not in skipped]
        for run_ in skipped:
            print(f'Quarantined, left to nightly: {run_} ({quarantined[run_]})')
        if args.after_gate:
            for entry, _ in selected:
                if entry.get('whole'):
                    print(f'Left to the whole nightly: {entry["run"]}')
            selected = [(entry, why) for entry, why in selected if not entry.get('whole')]
        if not args.plan:  # its groups run elsewhere, where the programs are
            selected = without_missing(selected)
        chosen = {entry['run'] for entry, _ in selected}
        selected = [(entry, why) for entry, why in selected if entry.get('within') not in chosen]
        if args.after_gate:
            selected = [(entry, why) for entry, why in selected if entry.get('tier', 'gate') != 'gate'
                        or entry['run'] == 'tests/rust-tests']
        base = git('merge-base', args.changed, 'HEAD')[0] if args.changed else 'HEAD'
        core = [word.removeprefix('web/') for entry in config['test'] if entry.get('core')
                for word in shlex.split(entry['run']) if word.endswith('.spec.ts')]
        every, narrowed = selected, []
        if args.group:
            # Another job's checks are not narrowed here: it has the programs that takes (bun, cargo).
            selected = [(entry, why) for entry, why in selected if group(entry, tier) in args.group]
        for entry, why in selected:
            if entry.get('impact') == 'isim':
                entry = narrow_isim(entry, base, [] if args.changed else list(args.paths))
            elif entry.get('impact'):
                if not (args.group or args.plan or shutil.which('bun')):  # those fail: their jobs must have it
                    print(f'Skipped, needs bun, not installed here: {entry["run"]}')
                    continue
                entry = narrow(entry, base, [] if args.changed else list(args.paths),
                               [other for other, _ in every if other is not entry], core,
                               [name for name in quarantined if name.endswith('.spec.ts')] if tier != 'nightly' or args.after_gate else [],
                               whole=args.after_gate)
                if entry is None:
                    print('The web e2e: no spec runs what changed (web/e2e/impact.jsonl).')
                    continue
            elif args.after_gate and entry['run'] in ('tests/rust-tests', DOC_TESTS):
                entry = narrow_after_gate(entry, paths)
            elif tier != 'nightly' and entry['run'] in RUST_NARROWED:
                entry = narrow_rust(entry, paths)
            elif tier != 'nightly' and entry['run'] == WEB_RELATED:
                entry = narrow_web(entry, paths)
            elif entry['run'] == SLEEPS:
                entry = {**entry, 'run': f'{SLEEPS} --base {base}', 'impact': f'the lines added since {base[:10]}'}
            if entry is not None and args.hosted and entry['run'].startswith('tests/rust-tests'):
                narrowed += [(part, why) for part in split_rust(entry)]
            elif entry is not None and (parts := entry.get('parts')):
                # Next to each other by name, so --shard gives each job one.
                narrowed += [({**entry, 'run': f'{entry["run"]} --shard={k}/{parts}'}, why) for k in range(1, parts + 1)]
            elif entry is not None:
                narrowed.append((entry, why))
        selected = narrowed
    if tier == 'deploy':
        selected = [(entry, why) for entry, why in selected if entry.get('deploy') is not False]
        after = [(entry, why) for entry, why in selected if entry.get('deploy') == 'after']
        if not args.after:
            for entry, _ in after:
                print(f'After the push (deploy = "after"): {entry["run"]}')
        selected = after if args.after else [pair for pair in selected if pair not in after]
    elif args.after:
        parser.error('--after is for --tier deploy')
    if args.hosted:
        for entry, _ in selected:
            if entry.get('hosted') is False:
                print(f'Skipped, not on a hosted runner: {entry["run"]}')
        selected = [(entry, why) for entry, why in selected if entry.get('hosted') is not False]
    if args.plan:
        plan(Path(args.plan), paths, config, [entry for entry, _ in selected], chosen, tier)
    if args.group:
        selected = [(entry, why) for entry, why in selected if group(entry, tier) in args.group]
    if args.shard:
        selected = in_shard(selected, *args.shard)
    befores = []
    for entry, _ in selected:
        for name in entry.get('before', []):
            if name not in befores:
                befores.append(name)
    order = list(config['before'])
    befores.sort(key=order.index)
    if not args.run:
        if befores:
            print('First:')
            for name in befores:
                print(f'  {config["before"][name]}')
        print('Checks:' if selected else 'No checks in tests/map.toml match.')
        for entry, why in selected:
            print(f'  {entry["run"]}')
            if (line := first_line(entry)):
                print(f'      {line}')
            if entry.get('needs'):
                print(f'      needs: {entry["needs"]}')
            if isinstance(entry.get('exclusive'), str):
                print(f'      exclusive: one at a time with other {entry["exclusive"]} checks')
            elif entry.get('exclusive'):
                print('      exclusive: runs alone among its kind (web, iOS, the others)')
            if entry.get('dirs') == 'real':
                print('      dirs: the real XDG folders, for rootless Podman')
            if entry.get('note'):
                print(f'      note: {entry["note"]}')
            if isinstance(entry.get('impact'), str):
                print(f'      runs: {entry["impact"]}')
            print(f'      for: {", ".join(sorted(set(why))[:3])}{" …" if len(set(why)) > 3 else ""}')
        return 0
    failed = []
    skipped_now = []
    over_budget = []
    timings = []
    began = time.time()
    relay.listen()
    sweep()
    order_tests(selected, config)
    done = {}  # before name -> passed
    wake = threading.Condition()

    def builds():
        try:
            for name in befores:
                # Installs build nothing: no slot to wait for.
                ok = run(config['before'][name], integration=False, timings=timings, light='light' if name in LIGHT_BEFORE else None)['code'] == 0
                if not ok:
                    failed.append(config['before'][name])
                with wake:
                    done[name] = ok
                    wake.notify_all()
                if not ok:
                    break
        finally:
            with wake:
                for name in befores:
                    done.setdefault(name, False)
                wake.notify_all()

    def light(entry):
        """'light' for a gate check that builds nothing heavy and starts no worker (no slot to wait
        for), 'gate' for a gate cargo check (the gate's own slots), else None."""
        if tier != 'gate' or entry.get('tier', 'gate') != 'gate':
            return None
        return 'gate' if builds_rust_tests(entry) else 'light'

    def limited(entry):
        """Whether the limit on a light gate check's time is on this run of it: not on one nightly runs whole."""
        return (tier in ('gate', 'nightly') and entry.get('tier', 'gate') == 'gate' and not builds_rust_tests(entry)
                and not (tier == 'nightly' and entry['run'] == WEB_RELATED))

    def needs(entry):
        # The cargo checks wait for every build, so they never hold a build slot a test waits on.
        return befores if builds_rust_tests(entry) else entry.get('before', [])

    # A gate's cargo checks share its target folder, whose lock runs them one at a time anyway:
    # they take one gate slot between them, one after another.
    cargo = threading.Lock()

    usual = expected()

    def one(entry):
        integration = not builds_rust_tests(entry)
        exclusive = entry.get('exclusive') or False
        try:
            with cargo if light(entry) == 'gate' else contextlib.nullcontext():
                timing = run(entry['run'], integration, timings, exclusive=exclusive, capture=args.jobs > 1,
                             real_dirs=entry.get('dirs') == 'real', light=light(entry),
                             timeout=time_limit(entry, usual))
            if timing['code'] == SKIPPED:
                skipped_now.append(entry['run'])
            elif timing['code']:
                failed.append(entry['run'])
            elif limited(entry) and timing['seconds'] > budget(entry):
                over_budget.append(entry['run'])
        finally:
            with wake:
                running.pop(entry['run'], None)
                wake.notify_all()

    def ready():
        """A test whose builds are done, longest expected first; drops those whose builds failed.
        One whose resource (`exclusive = "NAME"`) another check of this run holds waits here, not in
        its slot, so it leaves its place to a check that can run now."""
        for entry in list(pending):
            state = [done.get(name) for name in needs(entry)]
            if held(entry, running) and False not in state:
                continue
            if False in state:
                pending.remove(entry)
                failed.append(entry['run'])
                broke = config['before'][next(name for name in needs(entry) if done.get(name) is False)]
                print(f'(skipped {entry["run"]}: {broke} {"failed" if broke in failed else "did not run"})', flush=True)
            elif all(state):
                return entry
        return None

    # Each test starts once its own [before] commands are built, not after all of them.
    threads = [threading.Thread(target=builds, daemon=True)]
    threads[0].start()
    pending = [entry for entry, _ in selected]
    running = {}  # command -> its `exclusive`
    with wake:
        while pending or running:
            if relay.heard:
                pending.clear()
            entry = ready() if len(running) < max(1, args.jobs) else None
            if entry is None:
                if pending or running:
                    wake.wait()
                continue
            pending.remove(entry)
            running[entry['run']] = entry.get('exclusive')
            threads.append(threading.Thread(target=one, args=(entry,), daemon=True))
            threads[-1].start()
    for thread in threads:
        thread.join()
    relay.stop_if_heard()
    # Each failed check once more, alone: one that then passes failed only under load. Not one that
    # failed on its tests' time: the budget has measured those again already.
    flakes = []
    entries = {entry['run']: entry for entry, _ in selected}
    codes = {timing['command']: timing['code'] for timing in timings}
    timed = {command for command, code in codes.items() if code == gate_budget.OVER and command.startswith('tests/rust-tests')}
    retry = [command for command in failed if command in entries and not skipped_build(entries[command], done)
             and command not in timed]
    if retry:
        print(f'\nRunning the {len(retry)} failed check{"s" * (len(retry) > 1)} again, alone:', flush=True)
    for command in retry:
        entry = entries[command]
        again = run(rerun(entry, codes.get(command)), not builds_rust_tests(entry),
                    timings, exclusive=entry.get('exclusive') or True,
                    real_dirs=entry.get('dirs') == 'real', light=light(entry), timeout=time_limit(entry, usual))
        again['rerun'] = True
        if again['code'] == 0:
            failed.remove(command)
            flakes.append((command, 'failed, then passed alone'))
    # The gate only names each check over its budget. Nightly runs it once more, alone, by its own time: load
    # stretches a check's wall time.
    over = []
    took = {timing['command']: timing['seconds'] for timing in timings}
    if tier != 'nightly':
        for command in over_budget:
            print(f'{gate_budget.SAID}: {command} took {took[command]:.0f} s of {budget(entries[command]):g} s')
        over_budget = []
    if over_budget:
        print(f'\nRunning the {len(over_budget)} check{"s" * (len(over_budget) > 1)} over budget again, alone:', flush=True)
    for command in over_budget:
        entry = entries[command]
        again = run(command, True, timings, exclusive=True, light=light(entry), timeout=time_limit(entry, usual), own=True)
        again['rerun'] = True
        if again['code']:
            # It passed in the gate: a flake, as one that failed and then passed; its time alone is unknown.
            flakes.append((command, 'passed, then failed alone in its budget rerun'))
        elif (seconds := again.get('own', again['seconds'])) > budget(entry):
            failed.append(command)
            over.append((command, seconds, budget(entry)))
        elif again['seconds'] > budget(entry):
            print(gate_budget.not_judged(command, again['seconds'], seconds))
    summary(timings)
    sweep()
    ran = [entry for entry, _ in selected if entry['run'] not in skipped_now]
    print(f'\n{sum(entry["run"] not in failed for entry in ran)} of {len(ran)} passed')
    for command in skipped_now:
        print(f'skipped (it says why above): {command}')
    for command, how in flakes:
        print(f'flaky ({how}; report it, and quarantine it in tests/map.toml with its issue): {command}')
    for command in failed:
        print(f'failed: {command}')
    if over:
        print(over_budget_message(over))
    for name in real_harness.changed(before):
        print(f'failed: a check changed {name}, which no test may touch (tests/fixtures/real_harness.py)')
        failed.append(f'changed {name}')
    keep_run(tier, not paths, timings, failed, began, deploy_round=args.round)
    return 1 if failed else 0


# A `needs` name whose commands are not its name in lower case.
PROGRAMS = {'Chrome': ('google-chrome-stable', 'google-chrome', 'chromium')}


def missing_program(entry):
    """The program an entry's `needs` names alone, as `Swift` or `bwrap`, when it is not
    installed here; None when it is, or when `needs` says more than a program's name."""
    needs = entry.get('needs', '')
    if not re.fullmatch(r'[\w.+-]+', needs):
        return None
    commands = PROGRAMS.get(needs, (needs.lower(), needs))
    return None if any(shutil.which(command) for command in commands) else needs


# The jobs of .github/workflows/{ci,nightly}.yml, a group or two each.
GROUPS = ('lint', 'rust', 'web', 'e2e', 'kit', 'vm', 'containers', 'desktop', 'other')
# Into how many jobs nightly.yml splits all of a group's checks: a change's few go into fewer.
# `vm` gets one job per selected check.
SHARDS = {'other': 4, 'containers': 3}


def jobs(selected, config):
    """nightly.yml's jobs for `selected`: each group but the Rust ones, in as many shards as its share of the
    group's checks needs (one job per VM check)."""
    count = lambda entries, name: sum(group(entry, 'nightly') == name for entry in entries)
    # `selected` leaves out those whose program is not installed here.
    every = [entry for entry in config['test'] if entry['paths'] and entry.get('hosted') is not False
             and not missing_program(entry)]
    found = []
    for name in GROUPS[2:]:
        if (some := count(selected, name)):
            if name == 'vm':
                shards = some
            else:
                shards = min(SHARDS.get(name, 1), -(-SHARDS.get(name, 1) * some // count(every, name)))
                # A job for each part of a sharded suite (web unit tests, web e2e).
                shards = max([shards, *(entry.get('parts', 1) for entry in selected if group(entry, 'nightly') == name)])
            found += [{'group': name, 'shard': f'{k}/{shards}'} for k in range(1, shards + 1)]
    return found


def left_out(paths, config, chosen, tier):
    """The checks changing `paths` selects that a hosted run of `tier` leaves out, by who runs them:
    `here` (of this tier, but only the owner's host can: whoever merges), `deploy`, or `nightly`."""
    left = {'here': [], 'deploy': [], 'nightly': []}
    for entry, _ in select(paths, config):
        run_, own = entry['run'], entry.get('tier', 'gate')
        if not entry['paths'] or entry.get('within') in chosen:
            continue
        if run_ in config.get('quarantine', {}):
            left['nightly'].append(run_)
        elif TIERS.index(own) > TIERS.index(tier):
            left[own].append(run_)
        elif entry.get('hosted') is False:
            left['here'].append(run_)
    return left


def plan(file, paths, config, selected, chosen, tier):
    """Writes what a workflow's jobs need to `file`: `groups` with a check to run, `rust_jobs` (gate) or
    `rust_shards` (nightly), nightly's `jobs` and the groups that need the `itest` build, and the checks
    left out (left_out), which it names too."""
    left = left_out(paths, config, chosen, tier)
    groups = [name for name in GROUPS if any(group(entry, tier) == name for entry in selected)]
    extra = {}
    if tier == 'nightly':
        rust_entries = [entry for entry in selected if group(entry, 'nightly') in ('lint', 'rust')]
        rust_n = min(3, len(rust_entries)) if rust_entries else 0
        extra = {
            'rust_shards': [f'{k}/{rust_n}' for k in range(1, rust_n + 1)],
            'jobs': jobs(selected, config),
            'itest': sorted({group(entry, tier) for entry in selected if 'itest' in entry.get('before', [])}),
        }
    elif tier == 'gate':
        rust_jobs = [{'group': 'lint', 'shard': '1/1'}] if 'lint' in groups else []
        rust_entries = [entry for entry in selected if group(entry, 'gate') == 'rust']
        if rust_entries:
            rust_n = min(3, sum(1 for entry in rust_entries if entry['run'].startswith('tests/rust-tests')) or 1)
            rust_jobs += [{'group': 'rust', 'shard': f'{k}/{rust_n}'} for k in range(1, rust_n + 1)]
        extra = {'rust_jobs': rust_jobs}
    file.write_text(json.dumps({'groups': groups, **extra, **left}) + '\n')
    for title, runs in (("To run on the owner's host before merging" if tier == 'gate' else "Only on the owner's host", left['here']), ('Left to Deploy', left['deploy']),
                        ('Left to nightly', left['nightly'])):
        if runs:
            print(f'{title}:')
            for run_ in runs:
                print(f'  {run_}')


def group(entry, tier='gate'):
    """The job a check runs in: rustfmt and clippy, the other Rust checks, the web's and website's but
    the web e2e, which take a job for each of their parts, and what needs the worker's build (and
    the kit's Swift bindings: the web job caches the kit's dependencies), the iPhone packages' tests (in
    nightly with the rest), the VMs (KVM), the containers
    (the sandbox image, rootless Podman), the desktop (Kitty), or the rest."""
    run = entry['run']
    if run.startswith(('cargo fmt', 'rustfmt', 'cargo clippy')):
        return 'lint'
    if run.startswith(('cargo ', 'tests/rust-tests', 'swift ')):
        return 'rust'
    if run.startswith(('cd web', 'cd website', 'bun ', 'node ', 'ios/scripts/kit.sh ')) and not run.startswith('node tests/') \
            and 'itest' not in entry.get('before', []):
        return 'e2e' if 'bun run e2e' in run else 'web'
    if run == 'ios/scripts/kit-test.sh' and tier != 'nightly':
        return 'kit'
    if entry.get('exclusive') == 'kvm' or '/dev/kvm' in entry.get('needs', ''):
        return 'vm'
    if 'sandbox' in entry.get('before', []) or entry.get('dirs') == 'real':
        return 'containers'
    if entry.get('exclusive') in ('kitty', 'desktop'):
        return 'desktop'
    return 'other'


def in_shard(selected, part, parts):
    """The checks of `selected` that job `part` of `parts` runs: in turn by name; where the map says what they
    take (`takes`), each, the longest first, in the job with the least so far, so the jobs end together."""
    selected = sorted(selected, key=lambda pair: pair[0]['run'])
    if not any('takes' in entry for entry, _ in selected):
        return selected[part - 1::parts]
    jobs = [[] for _ in range(parts)]
    time_of = lambda pair: pair[0].get('takes', 60)
    for pair in sorted(selected, key=time_of, reverse=True):
        min(jobs, key=lambda job: sum(map(time_of, job))).append(pair)
    return jobs[part - 1]


def shard(value):
    part, _, parts = value.partition('/')
    if not (part.isdigit() and parts.isdigit() and 1 <= int(part) <= int(parts)):
        raise argparse.ArgumentTypeError('K/N with 1 <= K <= N')
    return int(part), int(parts)


def without_missing(selected):
    """`selected` less each check whose `needs` names a program not installed here, each said."""
    kept = []
    for entry, why in selected:
        if (missing := missing_program(entry)):
            print(f'Skipped, needs {missing}, not installed here: {entry["run"]}')
        else:
            kept.append((entry, why))
    return kept


def keep_run(tier, whole, timings, failed, began, deploy_round=False):
    """Keeps this run for the trend (tests/fixtures/trend.py): each check's time in the run itself,
    not in a rerun alone, when it passed; after a Deploy round (trend.is_round), prints what grew 20%
    or more over the median of the rounds before."""
    checks = {}
    for timing in timings:
        if timing['code'] == 0 and timing['command'] not in failed and not timing.get('rerun'):
            checks[timing['command']] = round(timing['seconds'], 1)
    current = {'when': datetime.now(timezone.utc).strftime('%Y-%m-%dT%H:%M:%SZ'), 'checkout': ROOT.name,
               'branch': git('rev-parse', '--abbrev-ref', 'HEAD')[0], 'commit': git('rev-parse', 'HEAD')[0],
               'tier': tier, 'whole': whole, 'checks': checks,
               'load': round(statistics.mean([timing['load'] for timing in timings]), 1) if timings else 0.0}
    if deploy_round:
        current['round'] = True
    junit = gate_budget.junit('whole') if whole and 'tests/rust-tests' in checks else None
    if junit and junit.exists() and junit.stat().st_mtime >= began:
        slow = {f'{binary} {test}' for binary, test in trend.slow_list(ROOT / '.config/nextest.toml')}
        try:
            current['gate_tests'] = {name: round(seconds, 2) for name, seconds in trend.junit_times(junit).items()
                                     if name not in slow}
        except Exception as error:  # a damaged report leaves the round without test times
            print(f'(the round\'s test times were not read: {error})', file=sys.stderr)
    runs = trend.load()
    if trend.is_round(current):
        print('\nTrend:')
        for line in trend.report(current, runs):
            print(line)
    try:
        trend.record(current)
    except OSError as error:
        print(f'(run not kept for the trend: {error})', file=sys.stderr)


def print_trend():
    runs = trend.load()
    last = max((i for i, run in enumerate(runs) if trend.is_round(run)), default=None)
    if last is None:
        print(f'trend: no Deploy round recorded in {trend.runs_file()}')
        return 0
    print(f'Trend of the Deploy round of {runs[last]["when"]} ({runs[last]["commit"][:10]}):')
    for line in trend.report(runs[last], runs[:last]):
        print(line)
    return 0


def rerun(entry, code=None):
    """What runs a check that failed with `code` again: its entry's `rerun` with its flags (--gate,
    -p PACKAGE, the web e2e's or vitest's specs and shard), which runs a whole run's failures alone; all of it
    without one, or when the run was stopped at its time limit, with tests it had not reached."""
    whole = entry['run']
    if code == TIMED_OUT:
        return whole
    if whole.startswith('tests/rust-tests'):
        cleaned = re.sub(r' --partition(?:=|\s+)\S+', '', whole)
        if cleaned.startswith(RUST_GATE):
            return cleaned.replace(RUST_GATE, f'{RUST_GATE} --failed', 1)
        return cleaned.replace('tests/rust-tests', 'tests/rust-tests --failed', 1)
    if 'rerun' in entry and ('bun run e2e' in whole or 'bun run test' in whole):
        # web/scripts/{e2e,test}.ts know a run's failures by the arguments they were given.
        return f'{whole.replace("E2E_IMPACT=1 ", "")} --failed'
    return entry.get('rerun', whole)


def budget(entry):
    """A light gate check's budget in seconds: its map entry's `budget`, or LIGHT_BUDGET."""
    return float(entry.get('budget', LIGHT_BUDGET))


def over_budget_message(over):
    lines = ['Over the gate\'s budget, in the gate and again alone, by its own time (waits for a CPU or the disk left out):']
    lines += [f'  {seconds:.1f} s of {limit:g} s: {command}' for command, seconds, limit in over]
    lines += ['Every change\'s gate runs these. Make each faster: wait on events instead of fixed sleeps, shorten',
              'the timers it waits out (VENDETTA_TEST_<NAME>_MS), start less. Or move it to nightly: tier = "nightly"',
              'in its tests/map.toml entry (or a larger `budget = SECONDS` there, if the gate needs it).']
    return '\n'.join(lines)


def skipped_build(entry, done):
    """Whether the check never ran because a build it needs failed."""
    return any(done.get(name) is False for name in entry.get('before', []))


def main():
    """Runs the checks; whatever ends them, a change to the harnesses' own configs is named."""
    before = real_harness.snapshot()
    try:
        return gate(before)
    except BaseException:
        for name in real_harness.changed(before):
            print(f'failed: a check changed {name}, which no test may touch (tests/fixtures/real_harness.py)',
                  file=sys.stderr)
        if relay.heard:
            relay.end(relay.heard[0])
        raise


if __name__ == '__main__':
    sys.exit(main())
