#!/usr/bin/env python3
"""The gate's guards against slow tests: a Rust test the gate runs is over the limit at 2 s or more, and 4 s
of its own time (tests/fixtures/gate_budget.py; from 3 s it is named), which a busy machine does not stretch (own_time.py), a light
check over its budget, alone too (run.py): the gate names it, nightly fails. What run.py leaves to nightly
after the gate;
tests/sleeps.py refuses a fixed sleep added to test code; run.py stops a check past its time limit
and holds one back while another of its checks holds its resource; and Deploy's trend names the checks and
tests 20% slower than the median of recent rounds (tests/fixtures/trend.py), and leaves `deploy = "after"`
checks to after the round's push. Builds nothing: the
checks run in temporary repositories, with stand-in tests and timings.

Run: python3 tests/gate_guards.py
"""

import contextlib
import hashlib
import importlib.machinery
import importlib.util
import io
import json
import os
import shlex
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path
from unittest import mock

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / 'tests'))
sys.path.insert(0, str(ROOT / 'tests/fixtures'))

import gate_budget  # noqa: E402
import own_time  # noqa: E402
import sleeps  # noqa: E402
import trend  # noqa: E402

FAILED = []


def check(name, ok, detail=''):
    print(f'{"ok" if ok else "FAIL"}: {name}{f" ({detail})" if detail and not ok else ""}')
    if not ok:
        FAILED.append(name)


def flagged(path, text):
    return [number for number, _ in sleeps.findings(path, text, set(range(1, text.count('\n') + 2)))]


def generated_cases():
    """The apps' wire types, changed by hand, need the test of the package that generates them."""
    import run
    if not shutil.which('cargo'):
        return
    entry = next(entry for entry in run.load()['test'] if entry['run'] == 'tests/rust-tests')
    for path in ('web/src/kit/wire.ts', 'ios/Packages/VendettaKit/Sources/VendettaKit/Wire.swift'):
        chosen = run.narrow_rust(entry, [path, 'web/src/main.tsx'])
        check(f'{path} selects the tests of the package that generates it',
              chosen and '-p vendetta-app-wire' in chosen['run'], chosen)


def temporary_folder_cases():
    with tempfile.TemporaryDirectory() as folder:
        root = Path(folder).resolve()
        (root / 'tmp').mkdir()
        (root / 'bin').mkdir()
        cargo = root / 'bin/cargo'
        cargo.write_text('#!/bin/sh\necho stand-in cargo\n')
        cargo.chmod(0o755)
        env = {name: value for name, value in os.environ.items() if not name.startswith(('GIT_', 'VENDETTA_LIMITS'))}
        env |= {'TMPDIR': str(root / 'tmp'), 'PATH': f'{root / "bin"}:{env["PATH"]}', 'CARGO_TARGET_DIR': str(root / 'target')}
        run = lambda: subprocess.run([ROOT / 'tests/rust-tests', '-p', 'x'], env=env, capture_output=True,
                                     text=True, timeout=30)
        clean = run()
        check('the Rust tests run in a temporary folder outside git',
              clean.returncode == 0 and 'stand-in cargo' in clean.stdout, clean.stderr)
        (root / '.git').mkdir()
        refused = run()
        check('a .git above the temporary folder is named, and nothing runs',
              refused.returncode == 2 and str(root / '.git') in refused.stderr and not refused.stdout, refused.stderr)


def sleeps_cases():
    check('a Python sleep in a test is refused', flagged('tests/x.py', 'import time\ntime.sleep(1)\n') == [2])
    check('a sleep outside test code is not linted', flagged('src/x.py', 'time.sleep(1)\n') == [])
    check('a polling loop is fine', flagged('tests/x.py', 'while not ready():\n    time.sleep(.1)\n') == [])
    check('a for loop that checks each step is fine',
          flagged('tests/x.py', 'for _ in range(50):\n    if ready():\n        break\n    time.sleep(.1)\n') == [])
    check('a for loop that only waits is not', flagged('tests/x.py', 'for _ in range(5):\n    poke()\n    time.sleep(1)\n') == [3])
    check('a loop whose if does not leave it is not polling',
          flagged('tests/x.py', 'for x in items:\n    if x:\n        poke(x)\n    time.sleep(1)\n') == [4])
    check('a bounded C-style for that checks a condition is polling',
          flagged('web/e2e/a.spec.ts', 'for (let i = 0; i < 50 && !ready(); i++) await delay(5);\nfor (let i = 0; i < 5; i++) await delay(5);\n') == [2])
    check('Rust: a while whose condition spans lines is polling',
          flagged('crates/x/src/a/tests.rs', 'fn t() {\n    while a\n        && !b()\n    {\n        thread::sleep(D);\n    }\n}\n') == [])
    check('a diff names quoted and spaced paths',
          sleeps.diff_path('"b/caf\\303\\251.py"') == 'café.py' and sleeps.diff_path('b/a b.py\t') == 'a b.py'
          and sleeps.diff_path('/dev/null') is None)
    check('sleep-ok on the line above allows it',
          flagged('tests/x.py', '# sleep-ok: nothing may arrive in this window\ntime.sleep(1)\n') == [])
    check('sleep-ok on the line allows it', flagged('tests/x.py', 'time.sleep(1)  # sleep-ok: the window\n') == [])
    check('sleep-ok needs a reason', flagged('tests/x.py', 'time.sleep(1)  # sleep-ok:\n') == [1])
    check("a stand-in program's source is not the test's",
          flagged('tests/x.py', 'SCRIPT = """\nimport time\ntime.sleep(5)\n"""\nprint(1)  # time.sleep(2)\n') == [])
    rust = ('pub fn run() {\n    std::thread::sleep(D);\n}\n\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn t() {\n'
            '        std::thread::sleep(D);\n        let x = loop {\n            if done() {\n                break 1;\n'
            '            }\n            std::thread::sleep(D);\n        };\n        tokio::time::sleep(D).await;\n'
            '        let s = r#"sleep(1)"#;\n    }\n}\n')
    check('Rust: only the test module, polling allowed', flagged('crates/x/src/lib.rs', rust) == [9, 16], flagged('crates/x/src/lib.rs', rust))
    check('Rust: a tests.rs file is all test code', flagged('crates/x/src/a/tests.rs', 'fn t() {\n    thread::sleep(D);\n}\n') == [2])
    ts = ('test("x", async () => {\n  await page.waitForTimeout(500);\n  await new Promise((r) => setTimeout(r, 5));\n'
          '  while (!done()) await sleep(5);\n  setTimeout(() => close(), 5);\n});\n')
    check('TS: waits refused, polling and timers fine', flagged('web/e2e/a.spec.ts', ts) == [2, 3], flagged('web/e2e/a.spec.ts', ts))
    check('TS: an app source file is not linted', flagged('web/src/a.ts', 'await page.waitForTimeout(5);\n') == [])

    # Only the lines a change adds, in a repository of its own.
    with tempfile.TemporaryDirectory() as folder:
        repo = Path(folder)
        env = {**os.environ, 'GIT_AUTHOR_NAME': 't', 'GIT_AUTHOR_EMAIL': 't@t', 'GIT_COMMITTER_NAME': 't',
               'GIT_COMMITTER_EMAIL': 't@t'}
        for name in ('GIT_DIR', 'GIT_WORK_TREE', 'GIT_INDEX_FILE'):
            env.pop(name, None)
        git = lambda *args: subprocess.run(['git', '-C', str(repo), *args], check=True, capture_output=True, env=env)
        git('init', '-q', '-b', 'main')
        (repo / 'tests').mkdir()
        (repo / 'tests/old.py').write_text('import time\ntime.sleep(1)\n')
        git('add', '-A')
        git('commit', '-qm', 'base')
        (repo / 'tests/café x.py').write_text('x = 1\n')
        git('add', '-A')
        git('commit', '-qm', 'quoted')
        (repo / 'tests/café x.py').write_text('x = 1\ntime.sleep(4)\n')
        (repo / 'tests/old.py').write_text('import time\ntime.sleep(1)\nx = 1\ntime.sleep(2)\n')
        (repo / 'tests/new.py').write_text('time.sleep(3)\n')
        (repo / 'tests/sleeps.py').write_text((ROOT / 'tests/sleeps.py').read_text())
        done = subprocess.run([sys.executable, str(repo / 'tests/sleeps.py'), '--base', 'main'], cwd=repo,
                              capture_output=True, text=True, env=env)
        out = done.stdout
        check('the lint reads only added lines, untracked files whole',
              done.returncode == 1 and 'tests/old.py:4:' in out and 'tests/new.py:1:' in out and 'tests/old.py:2:' not in out
              and 'tests/café x.py:2:' in out, out)
        check('its failure says how to wait instead', 'sleep-ok: WHY' in out and 'VENDETTA_TEST_<NAME>_MS' in out, out)


def budget_cases():
    a, b, c = ('bin-a', 'slow'), ('bin-a', 'loaded'), ('vendetta::bin/vendetta', 'quick')
    first = {a: 4.0, b: 2.5, c: 0.4}
    reruns = []

    def rerun(tests):
        reruns.append(set(tests))
        return {a: 3.6, b: 0.9} if len(reruns) == 1 else {a: 3.4}

    over = gate_budget.confirm(first, 2.0, rerun)
    check('a test over the margin of its own time twice is kept; one only loaded is not', over == {a: 3.4}, over)
    check('only the tests over budget run again, the second time only those still over', reruns == [{a, b}, {a}], reruns)
    near = gate_budget.confirm({a: 2.3}, 2.0, lambda tests: {a: 2.9})
    check('a test near the budget (under 1.5x) passes', near == {}, near)
    check('a test under budget runs once', gate_budget.confirm({c: 1.9}, 2.0, lambda tests: reruns.append(tests) or {}) == {}
          and len(reruns) == 2)
    message = gate_budget.message({a: 2.4})
    check('the failure names the line that marks it slow',
          '(binary_id(=bin-a) & test(=slow)) |' in message and 'gate_slow_tests.py --add' in message and 'TIME_SCALE' in message, message)
    with tempfile.TemporaryDirectory() as folder:
        report = Path(folder) / 'junit.xml'
        report.write_text('<testsuites><testsuite name="bin-a">'
                          '<testcase name="slow" classname="bin-a" time="3.1"/>'
                          '<testcase name="broke" classname="bin-a" time="9"><failure/></testcase>'
                          '</testsuite></testsuites>')
        check('the JUnit report gives passing tests their times', gate_budget.times(report) == {a: 3.1})
        check('and the failed ones, for a rerun of those alone', gate_budget.failed(report) == {('bin-a', 'broke')})
        script = [sys.executable, str(ROOT / 'tests/fixtures/gate_budget.py'), '--report']
        later = ['--since', str(report.stat().st_mtime + 5)]
        done = subprocess.run([*script, str(report), *later, '--code', '100'], capture_output=True, text=True)
        check('a failed nextest run without its report leaves the failure to nextest', done.returncode == 0, done.stderr)
        done = subprocess.run([*script, str(report), *later, '--code', '0'], capture_output=True, text=True)
        check('a passed run whose report is older fails', done.returncode == 1 and 'no report of this run' in done.stderr,
              done.stderr)
        done = subprocess.run([*script, str(Path(folder) / 'none.xml'), '--code', '0'], capture_output=True, text=True)
        check('a passed run with no report fails', done.returncode == 1 and 'no report of this run' in done.stderr, done.stderr)

    # The rerun reads only the report it wrote, and fails when it did not run.
    with tempfile.TemporaryDirectory() as folder:
        budget_report = Path(folder) / 'budget' / 'junit.xml'
        budget_report.parent.mkdir()
        fresh = ('<testsuites><testsuite name="bin-a"><testcase name="slow" classname="bin-a" time="{}"/>'
                 '</testsuite></testsuites>')
        saved = gate_budget.junit, gate_budget.subprocess.run, gate_budget.runner, gate_budget.own_time.available
        gate_budget.runner, gate_budget.own_time.available = lambda folder: {'STAND_IN_RUNNER': folder}, lambda: True
        gate_budget.junit = lambda profile: Path(folder) / profile / 'junit.xml'

        asked = []

        def nextest(code, writes=None, stderr='', own=None):
            def run(argv, **kwargs):
                asked.append(argv)
                if own is not None:
                    (Path(kwargs['env']['STAND_IN_RUNNER']) / 'x.json').write_text(json.dumps(
                        {'binary': a[0], 'test': a[1], 'seconds': own, 'wall': writes or 5}))
                if writes is not None:
                    budget_report.write_text(fresh.format(writes))
                return subprocess.CompletedProcess(argv, code, None, stderr)
            gate_budget.subprocess.run = run

        def rerun_error():
            try:
                return gate_budget.rerun({a})
            except gate_budget.RerunFailed as error:
                return error
        try:
            budget_report.write_text(fresh.format(0.5))  # an earlier gate's
            nextest(101, stderr='error[E0425]: cannot find value')
            error = rerun_error()
            check('a rerun that failed to build fails with its stderr, not the old report',
                  isinstance(error, gate_budget.RerunFailed) and 'E0425' in str(error) and 'exit 101' in str(error), error)
            budget_report.write_text(fresh.format(0.5))
            nextest(0)
            error = rerun_error()
            check('a rerun that wrote no report fails, not reading the old one',
                  isinstance(error, gate_budget.RerunFailed), error)
            nextest(100, writes=3.5)
            check('a rerun whose tests failed still gives its times', rerun_error() == {a: 3.5})
            nextest(0, writes=9, own=1.2)
            with contextlib.redirect_stderr(io.StringIO()) as printed:
                times = rerun_error()
            check('its own time counts, not the wall time of a loaded machine, and the difference is said',
                  times == {a: 1.2} and 'bin-a slow took 9.0 s' in printed.getvalue() and '1.2 s' in printed.getvalue()
                  and 'not judged' in printed.getvalue(), (times, printed.getvalue()))
            nextest(100, own=0.1)
            broke = fresh.format(0.1).replace(
                '"0.1"/>', '"0.1"><failure/><system-err>it panicked: why</system-err></testcase>')
            stand_in = gate_budget.subprocess.run

            def fails(argv, **kwargs):
                done = stand_in(argv, **kwargs)
                budget_report.write_text(broke)
                return done
            gate_budget.subprocess.run = fails
            with contextlib.redirect_stderr(io.StringIO()) as printed:
                over = gate_budget.confirm({a: 5.0}, 2.0)
            check('a slow test that fails at once when it is measured is still the slow one', over == {a: 5.0}, over)
            check('and what it printed is said', 'bin-a slow passed in the gate and failed' in printed.getvalue()
                  and 'it panicked: why' in printed.getvalue(), printed.getvalue())
            gate_budget.rerun({a}, ['x', 'y'])
            check('the rerun builds the packages the gate built', '-p x -p y -E' in ' '.join(asked[-1]), asked[-1])
            report = Path(folder) / 'gate' / 'junit.xml'
            report.parent.mkdir()
            report.write_text(fresh.format(4.0))
            argv = sys.argv
            sys.argv = ['gate_budget.py', '--code', '0', '-p', 'x', '--package=y', '-E', 'test(z)']
            page = Path(folder) / 'page.md'

            def nightly(own):
                page.write_text('')
                nextest(0, writes=9, own=own)
                with (mock.patch.dict(os.environ, {'VENDETTA_LIMITS': 'fail', 'GITHUB_STEP_SUMMARY': str(page)}),
                      contextlib.redirect_stdout(io.StringIO()) as said, contextlib.redirect_stderr(io.StringIO()) as failed):
                    return gate_budget.main(), said.getvalue(), failed.getvalue(), page.read_text()
            code, said, failed, shown = nightly(3.9)
            check('nightly names a test from 3 to 4 s of its own time, on the run\'s page too, and passes',
                  code == 0 and all('3.9 s  bin-a  slow' in text for text in (said, shown))
                  and 'Gate budget' not in failed, (code, said, failed, shown))
            code, said, failed, shown = nightly(4.0)
            check('from 4 s it fails', code == gate_budget.OVER and '4.0 s  bin-a  slow' in failed and not shown,
                  (code, said, failed, shown))
            code, said, failed, shown = nightly(2.9)
            check('under 3 s it says nothing there', code == 0 and not said and not shown, (code, said, failed, shown))
            nextest(101, stderr='error: no matching package')
            before = len(asked)
            with mock.patch.dict(os.environ, {'VENDETTA_LIMITS': 'say'}), contextlib.redirect_stdout(io.StringIO()) as printed:
                code = gate_budget.main()
            check('the gate names a slow test and passes, running nothing again', code == 0 and len(asked) == before
                  and printed.getvalue() == f'{gate_budget.SAID}: bin-a slow took 4.0 s of 2 s\n', printed.getvalue())
            with mock.patch.dict(os.environ, {'VENDETTA_LIMITS': 'fail'}), contextlib.redirect_stderr(io.StringIO()) as printed:
                with mock.patch.object(gate_budget.trend, 'slow_list', lambda config: {a}):
                    marked = gate_budget.main()
                code = gate_budget.main()
            sys.argv = argv
            check('nightly passes one marked slow', marked == 0)
            check('nightly says the budget rerun did not run, and why',
                  code == 1 and 'the budget rerun did not run' in printed.getvalue()
                  and 'no matching package' in printed.getvalue(), printed.getvalue())
            check('and leaves no report, so that its rerun is the whole gate', not report.exists())
            check('and takes the packages from the gate\'s arguments', '-p x -p y -E' in ' '.join(asked[-1])
                  and 'test(z)' not in asked[-1], asked[-1])
        finally:
            (gate_budget.junit, gate_budget.subprocess.run, gate_budget.runner, gate_budget.own_time.available) = saved

    # A light check over its budget runs again alone; it fails only if over there too.
    import run
    check('a map entry\'s budget, else the default', run.budget({'budget': 120}) == 120.0 and run.budget({}) == run.LIGHT_BUDGET)
    config = run.load()
    entries = [e for e in config['test'] if e.get('tier', 'gate') == 'gate' and 'budget' in e]
    check('budgets are on gate checks only', all(isinstance(e['budget'], (int, float)) for e in entries) and run.check(config) == 0)
    text = run.over_budget_message([('python3 tests/x.py', 31.0, 20.0)])
    check('the check budget failure says how to move it to nightly', 'tier = "nightly"' in text and '31.0 s of 20 s' in text, text)


def own_time_cases():
    """A command's own time stays as other work takes the CPU from it, and a slow one's stays slow."""
    if not own_time.available():
        print('skipped: no cgroup can be made here, so no own time')
        return
    burn = lambda seconds: [sys.executable, '-c', f'import time\nwhile time.process_time() < {seconds}: pass']
    core = min(os.sched_getaffinity(0))
    everywhere = os.sched_getaffinity(0)
    # Three busy processes on the one CPU the measured command may use.
    others = [subprocess.Popen([sys.executable, '-c', f'import os\nos.sched_setaffinity(0, {{{core}}})\nwhile True: pass'])
              for _ in range(3)]
    try:
        pinned = lambda command: ['taskset', '-c', str(core), *command]
        code, own, wall = own_time.measure(pinned(['sh', '-c', shlex.join(burn(0.3)) + '; sleep 0.5']), own_time.new_cgroup())
        check('0.3 s of work that others starve and a 0.5 s sleep take long and still count as about 0.8 s',
              code == 0 and 0.75 < own < 1.15 and wall > own + 0.3, (code, own, wall))
    finally:
        for other in others:
            other.kill()
            other.wait()
    # A phase that others starve does not make an unstarved one count less.
    both = f'{shlex.join(burn(0.6))}; for i in 1 2 3 4; do taskset -c {core} {shlex.join(burn(0.2))} & done; wait'
    code, own, wall = own_time.measure(['bash', '-c', both], own_time.new_cgroup())
    check('work before a crowded phase counts whole', code == 0 and own > 0.65, (code, own, wall))
    # On a disk, which /tmp may not be.
    target = ROOT / 'target'
    made = not target.exists()
    target.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(dir=target) as folder:
        write = f'import os, time\nfile = open({folder + "/x"!r}, "w")\nend = time.time() + 0.8\n' \
                'while time.time() < end:\n    file.write("x" * 4096); file.flush(); os.fsync(file.fileno())\n'
        code, own, wall = own_time.measure([sys.executable, '-c', write], own_time.new_cgroup())
        check('waits for the disk, which others may hold up, do not count', code == 0 and own < wall - 0.2, (code, own, wall))
    if made:
        # A build may have come to use it meanwhile.
        with contextlib.suppress(OSError):
            target.rmdir()
    check('the measuring leaves this process its CPUs', os.sched_getaffinity(0) == everywhere)
    with tempfile.TemporaryDirectory() as folder:
        script = [sys.executable, own_time.__file__, folder]
        env = {**os.environ, 'NEXTEST_BINARY_ID': 'bin-a'}
        done = subprocess.run([*script, 'sh', '-c', 'exit 3', 'x', '--exact', 'mod::t', '--nocapture'], env=env)
        check('the runner exits as the test does and names it', done.returncode == 3
              and list(gate_budget.own_times(folder)) == [('bin-a', 'mod::t')], gate_budget.own_times(folder))
        done = subprocess.run([*script, 'sh', '-c', 'kill -ABRT $$'], env=env)
        check('a test ended by a signal ends the runner by it', done.returncode == -6, done.returncode)
        left = len(list(Path(folder).iterdir()))
        done = subprocess.run([*script, 'echo', '--list'], env=env, capture_output=True, text=True)
        check('listing tests is not measured', done.stdout == '--list\n' and len(list(Path(folder).iterdir())) == left)


def rust_rerun_cases():
    """A failed gate runs only its failed tests again; one over its time budget, none; and a build that
    fails leaves no earlier run's report to take them from."""
    import run
    gate = {'run': 'tests/rust-tests --gate -p a -p b', 'rerun': 'tests/rust-tests --failed'}
    check('a failed gate runs its failed tests again, of the same packages',
          run.rerun(gate) == 'tests/rust-tests --gate --failed -p a -p b', run.rerun(gate))
    check('a failed whole run its failed tests, another check all of it',
          run.rerun({**gate, 'run': 'tests/rust-tests'}) == 'tests/rust-tests --failed' and run.rerun({'run': 'x'}) == 'x')
    e2e = {'run': 'cd web && bun run e2e e2e/a.spec.ts --project=chrome --shard=3/4', 'rerun': 'cd web && bun run e2e --failed'}
    check('a failed part of the web e2e its failed tests, by the arguments it ran with',
          run.rerun(e2e) == f'{e2e["run"]} --failed' and run.rerun({**e2e, 'run': 'cd web && E2E_IMPACT=1 bun run e2e'}) == e2e['rerun'],
          run.rerun(e2e))
    check('a run stopped at its time limit is run again whole: its report names only the tests it reached',
          run.rerun(gate, run.TIMED_OUT) == gate['run'] and run.rerun(gate, 100) != gate['run'])
    with tempfile.TemporaryDirectory() as folder:
        # A root of its own: the reports are in the root's target/nextest, whatever CARGO_TARGET_DIR says.
        root = Path(folder).resolve()
        (root / 'bin').mkdir()
        (root / 'tests/fixtures').mkdir(parents=True)
        for name in ('rust-tests', 'fixtures/gate_budget.py', 'fixtures/own_time.py', 'fixtures/trend.py'):
            shutil.copy(ROOT / 'tests' / name, root / 'tests' / name)
        report = lambda profile: root / 'target/nextest' / profile / 'junit.xml'
        for profile in ('gate', 'budget', 'whole'):
            report(profile).parent.mkdir(parents=True)
        cargo = root / 'bin/cargo'
        cargo.write_text('#!/bin/sh\n[ "$2" = --version ] && exit\necho "cargo $NEXTEST_PROFILE $*"\n'
                         f'cd {root}\n'
                         'case "$*" in *"--profile budget"*) exit "${RERUN:-0}" ;; esac\n'
                         '[ -z "$WRITES" ] || printf %s "$WRITES" > "target/nextest/$NEXTEST_PROFILE/junit.xml"\n'
                         '[ -z "$STOP" ] || kill -TERM $PPID\nexit "$CODE"\n')
        cargo.chmod(0o755)
        env = {name: value for name, value in os.environ.items() if not name.startswith(('GIT_', 'NEXTEST', 'VENDETTA_LIMITS'))}
        env |= {'PATH': f'{root / "bin"}:{env["PATH"]}', 'CARGO_TARGET_DIR': str(root / 'elsewhere'), 'TMPDIR': folder}
        case = '<testsuites><testsuite name="a"><testcase name="t" classname="a" time="{}">{}</testcase></testsuite></testsuites>'
        broke, slow = case.format(1, '<failure/>'), case.format(5, '')

        def tests(*args, code, writes='', **more):
            return subprocess.run([root / 'tests/rust-tests', *args], env={**env, 'CODE': str(code), 'WRITES': writes, **more},
                                  capture_output=True, text=True, timeout=30)
        first = tests('--gate', '-p', 'a', code=100, writes=broke)
        again = tests('--gate', '--failed', '-p', 'a', code=0, writes=case.format(1, ''))
        check('the rerun names the failed test and the packages', first.returncode == 100 and again.returncode == 0
              and '(binary_id(=a) & test(=t))' in again.stdout and '-p a' in again.stdout and '--workspace' not in again.stdout,
              (first, again))
        # Its measuring does not run here (exit 101), which only a test over the budget asks for.
        tests('-p', 'a', code=100, writes=broke)
        again = tests('--failed', '-p', 'a', code=0, writes=slow, RERUN='101', VENDETTA_LIMITS='fail')
        check('a failed test that passes when run again is held to nightly\'s limit', again.returncode == 1
              and 'the budget rerun did not run' in again.stderr, again)
        whole = tests(code=0, writes=slow, RERUN='101', VENDETTA_LIMITS='fail')
        plain = tests(code=0, writes=slow, RERUN='101')
        after = tests('-p', 'a', code=0, writes=slow, RERUN='101', VENDETTA_LIMITS='say')
        check('and after the gate the slow tests that run then too', after.returncode == 0
              and gate_budget.SAID in after.stdout, after)
        said = tests('--gate', '-p', 'a', code=0, writes=slow, RERUN='101')
        check('the limit is nightly\'s: the gate only names a slow test, a whole run by hand does not judge it',
              (whole.returncode, plain.returncode, said.returncode) == (1, 0, 0)
              and gate_budget.SAID in said.stdout and gate_budget.SAID not in plain.stdout, (whole, plain, said))
        tests('--gate', '-p', 'a', code=100, writes=broke)
        built = tests('--gate', '-p', 'a', code=101)
        check('a build that fails leaves no report', built.returncode == 101 and not report('gate').exists(), built)
        again = tests('--gate', '--failed', '-p', 'a', code=101)
        check('so its rerun is the whole of it', '-E' not in again.stdout and 'cargo gate nextest run' in again.stdout, again)
        stopped = tests('--gate', '-p', 'a', code=100, writes=broke, STOP='1')
        check('a run that is stopped leaves no report of the part it ran', stopped.returncode == 143
              and not report('gate').exists(), stopped)


def trend_cases():
    def round_(when, checks, tests, load=20.0):
        return {'when': when, 'tier': 'deploy', 'whole': True, 'checks': checks, 'gate_tests': tests, 'load': load,
                'commit': 'c' * 40}

    def gate(when, seconds):
        return {'when': when, 'tier': 'gate', 'whole': False, 'checks': {
            f'tests/rust-tests --gate -p p{when}': seconds, 'python3 tests/agents_docs.py': 0.6}}

    runs = []
    for day in range(1, 6):
        runs.append(gate(f'2026-12-0{day}T01:00:00Z', 20.0))
        runs.append(round_(f'2026-12-0{day}T02:00:00Z', {'python3 tests/a.py': 100.0, 'python3 tests/b.py': 10.0},
                           {'vendetta-x t::fast': 0.2, 'vendetta-x t::grows': 1.0}))
    runs.append(gate('2026-12-06T01:00:00Z', 30.0))
    current = round_('2026-12-06T02:00:00Z', {'python3 tests/a.py': 130.0, 'python3 tests/b.py': 10.5},
                     {'vendetta-x t::fast': 0.25, 'vendetta-x t::grows': 1.6, 'vendetta-x t::new': 3.0})
    lines = trend.report(current, runs)
    text = '\n'.join(lines)
    check('the round names the deploy check that grew, not one within noise',
          'slower: deploy check python3 tests/a.py 130 s vs 100 s (+30%)' in text and 'tests/b.py' not in text, text)
    check('the deploy tier over the checks both ran', 'slower: the deploy tier, 2.3 min vs a median 1.8 min' in text, text)
    check('the gate test that grew, not one within the floor',
          'slower: gate test vendetta-x t::grows 1.6 s vs 1.0 s (+60%)' in text and 't::fast' not in text, text)
    check("members' gates since the last round by kind of check",
          'slower: gate check tests/rust-tests --gate 30.0 s vs 20.0 s' in text and 'agents_docs' not in text, text)
    steady = round_('2026-12-06T02:00:00Z', {'python3 tests/a.py': 104.0}, {'vendetta-x t::grows': 1.1})
    check('a steady round says so', trend.report(steady, runs[:-1])[0].startswith('trend: no check 20% slower'))
    check('too few rounds say so', trend.report(current, runs[:4])[0].startswith('trend: 2 earlier Deploy rounds'))

    with tempfile.TemporaryDirectory() as folder:
        path = Path(folder) / 'runs.jsonl'
        keep = trend.KEEP
        trend.KEEP = 3
        try:
            for i in range(60):
                trend.record({'when': str(i)}, path)
        finally:
            trend.KEEP = keep
        kept = trend.load(path)
        check('the runs file keeps the last runs', len(kept) <= 53 and kept[-1]['when'] == '59', len(kept))

        # Runs written at once lose none: 4 writers of 50 runs, one trim from 151 to 100, 49 more.
        racing = Path(folder) / 'racing.jsonl'
        writer = ('import sys; sys.path.insert(0, sys.argv[1]); import trend; from pathlib import Path; trend.KEEP = 100\n'
                  'for i in range(50): trend.record({"when": sys.argv[3] + str(i)}, Path(sys.argv[2]))')
        writers = [subprocess.Popen([sys.executable, '-c', writer, str(ROOT / 'tests/fixtures'), str(racing), name])
                   for name in 'abcd']
        codes = [w.wait() for w in writers]
        raced = trend.load(racing)
        left = sorted(p.name for p in Path(folder).iterdir() if p.name.startswith('racing') and p.suffix == '.tmp')
        check('runs written at once are all kept, through no shared temporary file',
              codes == [0] * 4 and len(raced) == 149 and len({r['when'] for r in raced}) == 149 and not left,
              (codes, len(raced), left))

        # run.py keeps each run, and after a whole Deploy round prints the trend.
        import run
        os.environ['VENDETTA_RUNS'] = str(path)
        path.write_text(''.join(json.dumps(r) + '\n' for r in runs))
        out = io.StringIO()
        timings = [{'command': 'python3 tests/a.py', 'seconds': 130.0, 'code': 0, 'load': 20.0},
                   {'command': 'python3 tests/b.py', 'seconds': 99.0, 'code': 1, 'load': 20.0}]
        with contextlib.redirect_stdout(out):
            run.keep_run('deploy', True, timings, ['python3 tests/b.py'], 0)
        last = trend.load(path)[-1]
        check('run.py prints the trend after a Deploy round', out.getvalue().startswith('\nTrend:\n') and 'slower: deploy check python3 tests/a.py' in out.getvalue(),
              out.getvalue())
        check('it keeps the round with its passing checks only',
              last['tier'] == 'deploy' and last['whole'] and last['checks'] == {'python3 tests/a.py': 130.0}, last)
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            run.keep_run('gate', False, timings[:1], [], 0)
        check('a gate run is kept quietly', out.getvalue() == '' and trend.load(path)[-1]['tier'] == 'gate', out.getvalue())
        with contextlib.redirect_stdout(io.StringIO()) as printed:
            run.print_trend()
        check('--trend prints the last round again', 'slower: deploy check python3 tests/a.py' in printed.getvalue(),
              printed.getvalue())
        # round.sh's run, on the diff since the last install, is a round; another changed deploy run is not.
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            run.keep_run('deploy', False, timings, ['python3 tests/b.py'], 0, deploy_round=True)
        check('a --round run on a diff is kept as a round and prints the trend',
              out.getvalue().startswith('\nTrend:\n') and trend.is_round(trend.load(path)[-1]), out.getvalue())
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            run.keep_run('deploy', False, timings[:1], [], 0)
        rounds = [r for r in trend.load(path) if trend.is_round(r)]
        check('a changed deploy run without --round is kept quietly, not as a round',
              out.getvalue() == '' and not trend.is_round(trend.load(path)[-1]) and len(rounds) == 7, (out.getvalue(), len(rounds)))
        del os.environ['VENDETTA_RUNS']


def run_cases():
    """run.py's time limit on a check, and its waiting for a resource out of its slot."""
    import run
    usual = {'python3 tests/a.py': 1000.0, 'python3 tests/b.py': 10.0}
    check('a check\'s time limit: its entry\'s timeout, else three times its usual time, at least the floor',
          run.time_limit({'run': 'python3 tests/a.py', 'timeout': 50}, usual) == 50
          and run.time_limit({'run': 'python3 tests/a.py'}, usual) == 3000
          and run.time_limit({'run': 'python3 tests/b.py'}, usual) == run.TIMEOUT_FLOOR
          and run.time_limit({'run': 'python3 tests/new.py'}, usual) == run.TIMEOUT_FLOOR)
    running = {'python3 tests/vm.py': 'kvm', 'python3 tests/alone.py': True}
    check('a check waits for a resource another running check holds, and only then',
          run.held({'exclusive': 'kvm'}, running) and not run.held({'exclusive': 'desktop'}, running)
          and not run.held({'exclusive': True}, running) and not run.held({}, running))
    with tempfile.TemporaryDirectory() as folder:
        slot = Path(folder) / 'slot'
        # A stand-in tests/slot: drops its own flags and runs the command, marked.
        slot.write_text('#!/bin/sh\nwhile [ "${1#--}" != "$1" ]; do shift; done\n'
                        'VENDETTA_TEST_RUN=$VENDETTA_SLOT_TOKEN exec "$@"\n')
        slot.chmod(0o755)
        saved = os.environ.get('VENDETTA_SLOT'), os.environ.get('VENDETTA_TIMINGS')
        os.environ['VENDETTA_SLOT'], os.environ['VENDETTA_TIMINGS'] = str(slot), str(Path(folder) / 'timings.tsv')
        try:
            began = time.monotonic()
            printed = io.TextIOWrapper(io.BytesIO())
            with contextlib.redirect_stdout(printed):
                timing = run.run('sleep 30', True, [], capture=True, timeout=1)
            took = time.monotonic() - began
            printed.flush()
            said = printed.buffer.getvalue().decode()
        finally:
            for name, value in zip(('VENDETTA_SLOT', 'VENDETTA_TIMINGS'), saved):
                if value is None:
                    os.environ.pop(name, None)
                else:
                    os.environ[name] = value
        check('a check past its time limit is stopped and fails',
              timing['code'] == run.TIMED_OUT and took < 15
              and 'its time limit' in said, (timing, took, said))


def after_cases():
    """Deploy leaves the checks with deploy = "after" (the iOS app's) to after its push; --after runs them alone."""
    changed = 'ios/App/Sources/Model/AppModel.swift'
    listed = lambda *flags: subprocess.run([sys.executable, str(ROOT / 'tests/run.py'), '--tier', 'deploy', *flags, changed],
                                           cwd=ROOT, capture_output=True, text=True, timeout=60).stdout
    tier, after = listed(), listed('--after')
    checks = lambda text: [line.strip() for line in text.splitlines() if line.startswith('  ') and not line.startswith('    ')]
    check('the round leaves the iOS checks to after its push, and says so',
          'ios/scripts/isim-smoke.sh --build' not in checks(tier) and 'python3 tests/no_tmux.py' in checks(tier)
          and 'After the push (deploy = "after"): ios/scripts/isim-smoke.sh --build' in tier, tier)
    check('--after runs only them', checks(after) and all(c.startswith('ios/') for c in checks(after))
          and 'ios/scripts/isim-smoke.sh --build' in checks(after), after)


def plan_cases():
    """ci.yml's plan: the groups with a check to run, and by name what the change selects that no hosted
    gate runs."""
    with tempfile.TemporaryDirectory() as folder:
        file = Path(folder) / 'plan.json'
        done = subprocess.run([sys.executable, str(ROOT / 'tests/run.py'), '--hosted', '--plan', str(file),
                               'ios/App/Sources/Model/AppModel.swift', 'crates/tmux/src/lib.rs'],
                              cwd=ROOT, capture_output=True, text=True, timeout=60)
        plan = json.loads(file.read_text())
        named = done.stdout.partition('Left to Deploy:')[2].partition('Left to nightly:')
        check('the plan has the groups the change needs', plan['groups'] == ['lint', 'rust', 'other'], plan)
        check('it names Deploy\'s checks, which nobody runs before merging', 'ios/scripts/linux-check.sh' in plan['deploy']
              and '  ios/scripts/linux-check.sh\n' in named[0] and plan['here'] == [], done.stdout)
        check('and those left to nightly', 'python3 tests/tmux_history.py' in plan['nightly']
              and 'python3 tests/tmux_history.py' in named[2], done.stdout)
        import run
        entry = {'run': 'x', 'paths': ['a'], 'hosted': False}
        with mock.patch.object(run, 'select', lambda paths, config: [(entry, ['a'])]):
            left = run.left_out(['a'], {}, set(), 'gate')
        check('a gate check only the owner\'s host can run is left to whoever merges',
              left == {'here': ['x'], 'deploy': [], 'nightly': []}, left)
        with mock.patch.object(run, 'changed', lambda base: []), mock.patch.object(sys, 'argv', [
                'run.py', '--changed', 'HEAD', '--hosted', '--plan', str(file)]):
            code = run.main()
        check('a change of nothing has an empty plan', code == 0 and json.loads(file.read_text())
              == {'groups': [], 'rust_jobs': [], 'here': [], 'deploy': [], 'nightly': []}, file.read_text())


def after_gate_cases():
    """What nightly.yml runs for a change the gate passed: its nightly checks, no gate check, and of the Rust
    tests those of the packages it reaches that have slow ones; its jobs, few for a few checks."""
    import run
    def listed(*paths, flags=('--after-gate',)):
        with tempfile.TemporaryDirectory() as folder:
            file = Path(folder) / 'plan.json'
            done = subprocess.run([sys.executable, str(ROOT / 'tests/run.py'), '--tier', 'nightly', *flags, '--hosted',
                                   '--plan', str(file), *paths], cwd=ROOT, capture_output=True, text=True, timeout=60)
            lines = done.stdout.partition('Checks:\n')[2].splitlines()
            return [line.strip() for line in lines if line.startswith('  ') and line[2] != ' '], json.loads(file.read_text())
    runs, plan = listed('crates/tmux/src/lib.rs')
    check('after the gate: the nightly checks, and no gate check', 'python3 tests/tmux_history.py' in runs
          and not any(run.startswith(('cargo fmt', 'cargo clippy', 'python3 tests/sleeps.py')) for run in runs), runs)
    rust = [run for run in runs if run.startswith('tests/rust-tests')]
    check('the Rust tests of the packages it reaches with slow ones', len(rust) == 1 and ' -p vendetta-agents' in rust[0]
          and ' -p vendetta-tmux' not in rust[0], runs)
    check('a web check that needs the worker runs where it is built', run.group(
        {'run': 'cd website/docs && x', 'before': ['itest']}, 'nightly') == 'other')
    check('the jobs it needs', {'group': 'other', 'shard': '1/1'} in plan['jobs'] or {'group': 'other', 'shard': '1/2'} in plan['jobs'], plan)
    check('Cargo.lock, whose tests the gate does not run: every Rust test',
          any(r.startswith('tests/rust-tests -p vendetta --partition hash:1/2') for r in listed('Cargo.lock')[0]))
    runs, plan = listed('docs/dev/gate.md')
    check('a change the gate checked whole leaves nothing', runs == [] and plan['jobs'] == [], (runs, plan))
    _, plan = listed(flags=())
    check('a whole nightly: every group, the large ones in their shards', [job['shard'] for job in plan['jobs']
          if job['group'] == 'other'] == ['1/4', '2/4', '3/4', '4/4'] and 'kit' not in plan['groups'], plan)


def own_group_cases():
    """Each job narrows its own checks alone: the Rust job has no bun, others need no cargo."""
    changed = ['web/src/main.tsx', 'crates/tmux/src/lib.rs']
    with tempfile.TemporaryDirectory() as folder:
        def tools(name, *more):
            """A PATH of git, Chrome and MORE."""
            path = Path(folder) / name
            path.mkdir()
            (path / 'git').symlink_to(shutil.which('git'))
            stubs = {'google-chrome': '', 'cargo': 'exit 1', 'bun': """echo '{"full": null, "specs": ["e2e/chat.spec.ts"], "seconds": 5, "why": {"e2e/chat.spec.ts": ["x"]}}'"""}
            for stub in ('google-chrome', *more):
                (path / stub).write_text(f'#!/bin/sh\n{stubs[stub]}\n')
                (path / stub).chmod(0o755)
            return str(path)

        def ran(path, *flags):
            done = subprocess.run([sys.executable, str(ROOT / 'tests/run.py'), '--tier', 'nightly', '--after-gate', '--hosted',
                                   *flags, *changed], cwd=ROOT, capture_output=True, text=True, timeout=60, env={**os.environ, 'PATH': path})
            return done.returncode, done.stdout + done.stderr

        bare, bun = tools('bare'), tools('bun', 'bun')
        code, out = ran(tools('cargo', 'cargo'), '--group', 'lint', '--group', 'rust')
        check('the Rust job without bun leaves the web e2e to its own', code == 0 and 'tests/rust-tests' in out and 'bun run e2e' not in out, out)
        code, out = ran(bun, '--group', 'e2e')
        check('the e2e job without cargo runs the web e2e, cut to its specs', code == 0 and 'bun run e2e e2e/chat.spec.ts' in out, out)
        code, out = ran(bare, '--group', 'e2e')
        check('the e2e job without bun fails, and does not leave the web e2e out', code != 0, out)
        code, out = ran(bare)
        check('by hand without bun the web e2e is skipped, and named', code == 0 and 'Skipped, needs bun, not installed here: cd web' in out, out)


def quarantine_cases():
    """After the gate a quarantined check is named and left to nightly, and what is over a limit only named."""
    import run
    config = {**run.load(), 'quarantine': {'python3 tests/tmux_smoke.py': '#1'}}
    with tempfile.TemporaryDirectory() as folder, mock.patch.object(run, 'load', lambda: config):
        def ran(*flags):
            seen = []
            with (mock.patch.object(sys, 'argv', ['run.py', '--tier', 'nightly', *flags, 'tests/tmux_smoke.py']),
                  mock.patch.object(run, 'plan', lambda *args: seen.append((args[4], os.environ['VENDETTA_LIMITS']))),
                  mock.patch.dict(os.environ), contextlib.redirect_stdout(io.StringIO()) as printed):
                run.gate({})
            return *seen[0], printed.getvalue()
        file = str(Path(folder) / 'plan.json')
        runs, limits, said = ran('--after-gate', '--plan', file)
        check('after the gate a quarantined check is left to nightly, and named', 'python3 tests/tmux_smoke.py' not in runs
              and 'Quarantined, left to nightly: python3 tests/tmux_smoke.py (#1)' in said, (runs, said))
        check('and a limit fails nothing', limits == 'say', limits)
        runs, limits, _ = ran('--plan', file)
        check('nightly runs it, and fails on a limit', 'python3 tests/tmux_smoke.py' in runs and limits == 'fail', (runs, limits))


def spec_cases():
    """The web e2e after the gate: every spec the change needs, and all when the map cannot tell."""
    import run
    entry = {'run': 'cd web && bun run e2e'}
    names = [*(f'e2e/s{i}.spec.ts' for i in range(14)), 'e2e/chat-perf.spec.ts']
    chosen = {'full': '', 'specs': names, 'why': {name: ['a'] for name in names}, 'seconds': 1400}

    def narrowed(answer, quarantined=(), **more):
        done = subprocess.CompletedProcess([], 0, json.dumps(answer), '')
        with mock.patch.object(run.subprocess, 'run', lambda *args, **kwargs: done):
            return run.narrow(entry, 'HEAD', [], [], ['e2e/chat.spec.ts'], list(quarantined), **more)['run']

    def shared(seconds):
        """The web e2e of each nightly job, from a whole `run.py --after-gate --shard K/N`."""
        answer = json.dumps({**chosen, 'seconds': seconds})
        found = []
        real, config = subprocess.run, {**run.load(), 'test': [{**entry, 'impact': True, 'tier': 'nightly', 'paths': ['web/x']},
                                                              {'run': 'cd web && a', 'tier': 'nightly', 'paths': ['web/x']}]}
        stand_in = lambda argv, **kwargs: (subprocess.CompletedProcess(argv, 0, answer, '') if argv[:1] == ['bun']
                                           else real(argv, **kwargs))
        with tempfile.TemporaryDirectory() as folder, mock.patch.object(run, 'load', lambda: config), \
                mock.patch.object(run.subprocess, 'run', stand_in), mock.patch.dict(os.environ):
            def ran(*flags):
                argv = ['run.py', '--tier', 'nightly', '--after-gate', *flags, 'web/x']
                with mock.patch.object(sys, 'argv', argv), contextlib.redirect_stdout(io.StringIO()) as printed:
                    run.gate({})
                return [line for line in printed.getvalue().splitlines() if line.startswith('  cd web')]
            file = Path(folder) / 'plan.json'
            ran('--plan', str(file))
            for job in json.loads(file.read_text())['jobs']:
                found.append([line for line in ran('--group', job['group'], '--shard', job['shard']) if 'e2e' in line])
        return found
    long, short = shared(2400), shared(300)
    check('a long web e2e after the gate goes into four jobs, a shard of it in each, and the other web checks beside them',
          sorted(len(job) for job in long) == [0, 1, 1, 1, 1] and sorted(job[0][-11:] for job in long if job) == [f'--shard={k}/4' for k in range(1, 5)], long)
    check('a short one into one', sum(len(job) for job in short) == 1 and '--shard' not in str(short), short)
    count = lambda text: text.count('.spec.ts')
    check('by hand at most ten specs, after the gate all of them', count(narrowed(chosen)) == run.IMPACT_SPECS
          and count(narrowed(chosen, whole=True)) == 14
          and '-perf' not in narrowed(chosen) + narrowed(chosen, whole=True), narrowed(chosen, whole=True))
    full = {**chosen, 'full': 'a helper changed'}
    check('when the map cannot tell, the core ones by hand and every one after the gate',
          count(narrowed(full)) == 1 and narrowed(full, whole=True) == entry['run'], narrowed(full, whole=True))
    left = narrowed(full, ['web/e2e/chat.spec.ts'], whole=True)
    check('but not a quarantined one', ' e2e/chat.spec.ts' not in left and count(left) > 10 and '-perf.spec.ts' not in left, left)


def last_green_cases():
    """Where a run on main starts (.github/scripts/last-green), on made-up runs."""
    with tempfile.TemporaryDirectory() as folder:
        root = Path(folder)
        env = {name: value for name, value in os.environ.items() if not name.startswith('GIT_')}
        env |= {'GIT_AUTHOR_NAME': 't', 'GIT_AUTHOR_EMAIL': 't@t', 'GIT_COMMITTER_NAME': 't', 'GIT_COMMITTER_EMAIL': 't@t',
                'GITHUB_REPOSITORY': 'x/y', 'PATH': f'{root / "bin"}:{env["PATH"]}'}
        git = lambda *args: subprocess.run(['git', '-C', folder, *args], check=True, capture_output=True, text=True, env=env).stdout.strip()
        git('init', '-q', '-b', 'main')
        shas = []
        for name in 'abcde':
            git('commit', '-q', '--allow-empty', '-m', name)
            shas.append(git('rev-parse', 'HEAD'))
        # GitHub's answers: green runs alone for status=success, else a page, or with --paginate every one.
        (root / 'bin').mkdir()
        (root / 'bin/gh').write_text(f"""#!/bin/sh
case "$*" in *status=success*) files={root}/green ;; *--paginate*) files="{root}/page1 {root}/page2" ;; *) files={root}/page1 ;; esac
while [ "$1" != --jq ]; do shift; done
jq -r "$2" $files
""")
        (root / 'bin/gh').chmod(0o755)

        def base(green, page1=(), page2=()):
            for name, runs in (('green', green), ('page1', page1), ('page2', page2)):
                (root / name).write_text(json.dumps({'workflow_runs': [
                    {'head_sha': sha, 'event': event} for sha, event in runs]}))
            done = subprocess.run([ROOT / '.github/scripts/last-green', 'after-merge.yml'], cwd=folder, env=env, capture_output=True, text=True)
            return done.stdout.strip() or done.stderr
        a, b, c, d, e = shas
        check('a red merge between is in the next run: it starts at the newest green one',
              base([(b, 'push'), (a, 'push')], [(e, 'push'), (d, 'push'), (c, 'push')]) == b)
        check("not at a fork's run, or at a commit main does not hold",
              base([(d, 'pull_request'), ('1' * 40, 'push'), (b, 'push')]) == b)
        check('with none green, before the oldest of all runs, past the first page',
              base([], [(e, 'push'), (d, 'push')], [(c, 'push'), (b, 'push')]) == a)
        check('with no run at all, the last commit', base([]) == d)
        git('checkout', '-q', c)
        check('a run of an older commit does not start at a newer one', base([(e, 'push'), (b, 'push')]) == b)


def ask_again_cases():
    """Which red runs ask for their runners again (.github/scripts/ask-again), on made-up runs."""
    short = 'The job was not acquired by Runner of type hosted even after multiple attempts'
    with tempfile.TemporaryDirectory() as folder:
        root = Path(folder)
        (root / 'gh').write_text(f"""#!/bin/sh
case "$2 $*" in *rerun*) echo "$2" >> {root}/asked; exit ;; */jobs*) file=jobs ;; */annotations*) file=$(echo "$2" | cut -d/ -f5) ;; */workflows/*) echo "$2" > {root}/listed; file=newest ;; *) file=run ;; esac
while [ "$1" != --jq ]; do shift; done
jq -r "$2" {root}/$file
""")
        (root / 'gh').chmod(0o755)

        def asked(*jobs, newest=7, workflow='after-merge', event='push', status='completed', ended='failure'):
            (root / 'asked').unlink(missing_ok=True)
            (root / 'jobs').write_text(json.dumps({'jobs': [{'id': 100 + at, 'name': name, 'conclusion': conclusion}
                                                            for at, (name, conclusion, _) in enumerate(jobs)]}))
            for at, (*_, message) in enumerate(jobs):
                (root / str(100 + at)).write_text(json.dumps([{'message': message}] if message else []))
            (root / 'run').write_text(json.dumps({'workflow_id': 5, 'head_branch': 'a&b', 'path': f'.github/workflows/{workflow}.yml'}))
            (root / 'newest').write_text(json.dumps({'workflow_runs': [
                {'id': newest, 'event': event, 'status': status, 'conclusion': ended}, {'id': 7, 'event': 'push', 'status': 'completed'}]}))
            done = subprocess.run([ROOT / '.github/scripts/ask-again', '7'], capture_output=True, text=True,
                                  env={**os.environ, 'GITHUB_REPOSITORY': 'x/y', 'PATH': f'{root}:{os.environ["PATH"]}'})
            check('ask-again ends well', done.returncode == 0, done)
            return (root / 'asked').read_text() if (root / 'asked').exists() else ''
        mac, other, result = ('build / mac 1/2', 'cancelled', short), ('nightly / web', 'success', ''), ('result', 'failure', '')
        check('a run red only for want of a runner asks again', asked(mac, other, ('gate / rust', 'cancelled', short), ('gate / gate', 'failure', ''), result) == 'repos/x/y/actions/runs/7/rerun-failed-jobs\n')
        check('not one with a check that failed', asked(mac, ('nightly / rust', 'failure', ''), result) == '')
        check("nor one whose gate failed", asked(mac, ('gate / rust', 'failure', ''), ('gate / gate', 'failure', ''), result) == '')
        for name in ('gate / gate', 'result'):
            check(f'one whose {name} had no runner asks', asked(other, (name, 'cancelled', short)) != '')
        check('not one whose job ran out of time', asked(mac, ('macos', 'cancelled', 'exceeded the maximum execution time'), result) == '')
        check('not one a newer run that ended follows', asked(mac, result, newest=8) == '')
        for status in ('pending', 'in_progress'):
            check(f'one whose newer run is {status} asks', asked(mac, result, newest=8, status=status, ended=None) != '')
        check('and one whose newer run never ran', asked(mac, result, newest=8, ended='cancelled') != '')
        check('its branch is named whole', 'branch=a%26b' in (root / 'listed').read_text())
        check("a fork's pull request is no newer run", asked(mac, result, newest=8, event='pull_request') != '')
        check('nor is another release', asked(mac, result, newest=8, workflow='release') != '')
        check('not one cancelled before a job began', asked(other) == '')


def cache_cases():
    """Which caches go (.github/scripts/drop-old-caches), on made-up ones."""
    loader = importlib.machinery.SourceFileLoader('drop_old_caches', str(ROOT / '.github/scripts/drop-old-caches'))
    drop = importlib.util.module_from_spec(importlib.util.spec_from_loader(loader.name, loader))
    with mock.patch.object(sys, 'dont_write_bytecode', True):
        loader.exec_module(drop)
    at = lambda clock: f'2026-01-02T{clock}:00Z'

    def cache(key, made, ref='refs/heads/main', read='01:00', version='v'):
        return {'id': 1, 'key': key, 'ref': ref, 'version': version, 'created_at': at(made)[:-1] + '.5Z',
                'last_accessed_at': at(read), 'size_in_bytes': 1}

    def run(made, event='push', branch='main', base='main'):
        return {'id': 5, 'created_at': at(made), 'event': event, 'head_branch': branch,
                'pull_requests': [{'base': {'ref': base}}] if event == 'pull_request' else []}

    def goes(caches, *runs, closed=True, stays=False):
        pull = lambda number: {'state': 'closed' if closed else 'open', 'head': {'ref': 'mine'}}
        return [each['key'] for each, _, kept in drop.choose(caches, runs, pull, drop.when(at('12:00'))) if bool(kept) == stays]
    name = 'v0-rust-gate-Linux-x64-e55c3c94-'
    old, new = cache(name + 'aaaaaaaa', '02:00'), cache(name + 'bbbbbbbb', '10:00', read='11:00')
    check('of two copies the older goes', goes([old, new]) == goes([new, old]) == [old['key']])
    check('a run begun before the newer was saved keeps it', goes([old, new], run('09:59')) == []
          and goes([old, new], run('09:59', 'pull_request', 'mine')) == [])
    check('one begun later does not', goes([old, new], run('10:01'), run('10:01', 'pull_request', 'mine')) == [old['key']])
    check('unless it may have an older lock', goes([old, new], run('11:00', 'workflow_dispatch', 'mine')) == []
          and goes([old, new], run('11:00', 'pull_request', 'mine', 'stack')) == [])
    check('the one read last stays', goes([{**old, 'last_accessed_at': at('11:10')}, new]) == [])
    check('one just read stays', goes([{**old, 'last_accessed_at': at('11:50')}, {**new, 'last_accessed_at': at('11:55')}]) == [])
    tried = []

    def api(path, *flags):
        tried.append(path)
        if path.endswith('/1'):
            raise subprocess.CalledProcessError(1, 'gh')
    listed = {'actions_caches': [{**old, 'id': 1}, {**old, 'id': 2}, new], 'workflow_runs': []}
    with mock.patch.multiple(drop, api=api, pages=lambda path, key: listed[key]), \
            mock.patch.object(sys, 'argv', ['drop', '--delete']), contextlib.redirect_stdout(io.StringIO()) as said:
        code = drop.main()
    check('one that cannot be dropped does not stop the rest', code == 1 and len(tried) == 2 and 'Dropped: 1 caches' in said.getvalue(),
          said.getvalue())
    check('what stays for now is told', goes([old, new], run('09:00'), stays=True) == [old['key']])
    debs = [cache('apt-vm ' + digit * 64 + run, made) for digit, run, made in (('a', '-7-1', '01:00'), ('a', '-8-1', '02:00'))]
    check('an older copy of the packages goes too', goes([*debs[:1], {**debs[1], 'last_accessed_at': at('11:00')}]) == [debs[0]['key']])
    others = [cache('v0-rust-gate-Linux-x64-11111111-aaaaaaaa', '01:00'), cache(name + 'cccccccc', '01:00', version='w'),
              cache('v0-rust-web-Linux-x64-e55c3c94-aaaaaaaa', '01:00'), cache('bun-1', '01:00'), cache('bun-2', '02:00')]
    check('another cache, environment or version is not a copy', goes([new, *others]) == [])
    pull = cache(name + 'dddddddd', '11:00', 'refs/pull/3/merge')
    check("a pull request's is no newer copy, and goes once that is closed", goes([new, pull]) == [pull['key']]
          and goes([new, pull], closed=False) == [])
    check('not while its last run goes on', goes([pull], run('11:00', 'pull_request', 'mine')) == [])
    branch = cache(name + 'eeeeeeee', '11:00', 'refs/heads/a/b')
    check("a branch's goes, not while a run of it goes on", goes([branch]) == [branch['key']]
          and goes([branch], run('11:00', 'workflow_dispatch', 'a/b')) == [])


def retry_cases():
    """A runner's download that fails is tried again, and one that hangs once more (.github/scripts/retry)."""
    with tempfile.TemporaryDirectory() as folder:
        root = Path(folder)
        (root / 'sudo').write_text(f'#!/bin/sh\necho "$1" >> {root}/root\nexec "$@"\n')
        (root / 'sudo').chmod(0o755)

        def tried(script, *before):
            (root / 'tries').write_text('')
            done = subprocess.run([ROOT / '.github/scripts/retry', *before, 'sh', '-c', f'echo x >> {root}/tries; {script}'],
                                  capture_output=True, text=True, timeout=60,
                                  env={**os.environ, 'PATH': f'{root}:{os.environ["PATH"]}', 'RETRY_LIMIT': '1', 'RETRY_PAUSE': '0'})
            return done.returncode, len((root / 'tries').read_text().split())
        check('what fails twice and then works is tried three times', tried(f'[ $(wc -l < {root}/tries) -ge 3 ]') == (0, 3))
        check('what always fails, five times', tried('exit 7') == (1, 5))
        for name, text in (('apt-get', f'[ -e {root}/mended ]'), ('dpkg', f'echo "$*" >> {root}/mended')):
            (root / name).write_text(f'#!/bin/sh\n{text}\n')
            (root / name).chmod(0o755)
        done = subprocess.run([ROOT / '.github/scripts/retry', 'sudo', 'apt-get', 'install', 'x'], capture_output=True, text=True,
                              env={**os.environ, 'PATH': f'{root}:{os.environ["PATH"]}', 'RETRY_PAUSE': '0'})
        check('an apt install that failed is tried again on a mended dpkg', done.returncode == 0
              and (root / 'mended').read_text() == '--configure -a\n', done.stderr)
        (root / 'root').unlink()
        if not shutil.which('timeout'):
            print('skipped: no `timeout` here, so nothing stops what hangs')
            return
        # As a slow mirror: each try brings one more file, and hangs until it has four.
        (root / 'debs').mkdir()
        (root / 'apt-get').write_text(f'#!/bin/sh\nn=$(ls {root}/debs | wc -l)\n[ $n -lt "$2" ] || exec sleep 50\n'  # sleep-ok: stopped after a second
                                      f'head -c 9000 /dev/urandom > {root}/debs/$n\n[ $n -ge 3 ] || exec sleep 50\n')  # sleep-ok: the same
        slow = lambda most, command=('sudo', 'apt-get', 'install'), **more: subprocess.run([ROOT / '.github/scripts/retry', *command, most], capture_output=True,
                                           text=True, timeout=60, env={**os.environ, 'PATH': f'{root}:{os.environ["PATH"]}', 'RETRY_LIMIT': '1',
                                                                       'RETRY_PAUSE': '0', 'RETRY_APT': f'{root}/debs', **more}).returncode
        check('an apt that gets further each time goes on', slow('9') == 0 and len(list((root / 'debs').iterdir())) == 4)
        for file in (root / 'debs').iterdir():
            file.unlink()
        check('one that stops getting further is given up', slow('2') == 1 and len(list((root / 'debs').iterdir())) == 2)
        many = slow('9', RETRY_TOTAL='0')
        check('nor does one that gets further go on past the time for all', many == 1 and len(list((root / 'debs').iterdir())) == 3)
        for file in (root / 'debs').iterdir():
            file.unlink()
        (root / 'mended').unlink()
        (root / 'dnf').write_text((root / 'apt-get').read_text())
        (root / 'dnf').chmod(0o755)
        check('a dnf that gets further each time goes on, with no dpkg', slow('9', ('dnf', '-y'), RETRY_DNF=f'{root}/debs') == 0
              and len(list((root / 'debs').iterdir())) == 4 and not (root / 'mended').exists())
        (root / 'root').unlink()
        check('what hangs, twice', tried('exec sleep 50') == (1, 2))  # sleep-ok: stopped after a second
        check('what hangs under sudo is stopped by root', tried('exec sleep 50', 'sudo') == (1, 2)  # sleep-ok: the same
              and (root / 'root').read_text() == 'timeout\ntimeout\n')


def programs_cases():
    """The tests' programs, which two jobs build and the others take (tests/fixtures/itest_build.py, fetch-programs)."""
    from fixtures import itest_build
    if shutil.which('cargo'):
        built = itest_build.packages()
        check('the fake provisioner is built with the default packages', 'vendetta-provision-fake' in built and 'vendetta' in built
              and 'vendetta-hud' not in built)
        # tests/fleet_vm.py packs a release of this build. `-` is a script; `when=` needs GTK, which a runner lacks.
        named = [line.split() for line in (ROOT / 'integrations/plugins.txt').read_text().splitlines() if line.startswith('bin ')]
        made = {program for programs in built.values() for program in programs}
        gone = [words[1] for words in named if '-' not in words[2:] and not any(word.startswith('when=') for word in words) and words[1] not in made]
        check('the tests build every program integrations/plugins.txt names (default-members in Cargo.toml)', len(named) > 30 and not gone, str(gone))
    with tempfile.TemporaryDirectory() as folder:
        root = Path(folder)
        parts, there = root / 'parts', root / 'itest'
        parts.mkdir()
        out, itest_build.OUT = itest_build.OUT, there
        try:
            (parts / 'failed').touch()
            check('with no programs to come a job builds them', itest_build.fetched(parts) is False and not there.exists())
            (parts / 'failed').unlink()
            if shutil.which('zstd'):
                for name in ('one', 'two'):
                    (root / name).write_text(name)
                    subprocess.run(['tar', '--zstd', '-cf', str(parts / f'{name}.tar.zst'), '-C', str(root), name], check=True)
                (parts / 'done').touch()
                check('both parts are taken', itest_build.fetched(parts) is True and {p.name for p in there.iterdir()} == {'one', 'two'})
                (parts / 'done').unlink()
        finally:
            itest_build.OUT = out
        # `gh` as GitHub answers: both parts there, then none and a job that failed.
        gh = root / 'gh'

        def fetch(text, **more):
            gh.write_text(f'#!/bin/bash\n{text}\n')
            gh.chmod(0o755)
            into = root / f'into{len(list(root.iterdir()))}'
            subprocess.run([ROOT / '.github/scripts/fetch-programs', into], capture_output=True, timeout=60, env={
                **os.environ, 'PATH': f'{root}:{os.environ["PATH"]}', 'FETCH_FIRST': '0', 'FETCH_EVERY': '0', 'GITHUB_REPOSITORY': 'o/r', 'GITHUB_RUN_ID': '1', **more})
            return {path.name for path in into.iterdir()} - {'new'}
        if shutil.which('timeout'):
            gives = '*download*) for d; do :; done; for n in 1 2; do mkdir -p "$d/programs-$n"; touch "$d/programs-$n/programs-$n.tar.zst"; done;;'
            lists = lambda *names: ('*artifacts*) jq -r "$4" <<< \'' + json.dumps({'artifacts': [
                {'name': name, 'expired': expired} for name, expired in names]}) + "';;")
            jobs = lambda *ends: ('*jobs*) jq -r "$4" <<< \'' + json.dumps({'jobs': [
                {'name': f'nightly / programs {n}/2', 'status': 'completed' if end else 'in_progress', 'conclusion': end}
                for n, end in enumerate(ends, 1)]}) + "';;")
            one, two = ('programs-1', False), ('programs-2', False)
            got = fetch(f'case "$*" in {lists(one, two)} {gives} esac')
            began = time.monotonic()
            now = fetch(f'case "$*" in {lists(one, two)} {gives} esac', FETCH_FIRST='30')
            check('and at once when they are there already', now == got and time.monotonic() - began < 15, str(now))
            check('the programs are fetched once both parts are there', got == {'done', 'programs-1.tar.zst', 'programs-2.tar.zst'}, str(got))
            for name, there in {'one part': (one,), 'a part whose time is over': (one, ('programs-2', True)),
                                'one part twice': (one, one), 'none': ()}.items():
                got = fetch(f'case "$*" in {lists(*there)} {jobs("success", "success")} {gives} esac')
                check(f'{name} is not taken for the set', got == {'failed'}, str(got))
            got = fetch(f'case "$*" in {lists(one)} {jobs("success", "failure")} {gives} esac')
            check('a job that failed to build them ends the wait', got == {'failed'}, str(got))
            began = time.monotonic()
            got = fetch(f'case "$*" in {lists(one)} {jobs("success", None)} {gives} esac', FETCH_MOST='2', FETCH_EVERY='0.2')
            check('and so does the time for all', got == {'failed'} and time.monotonic() - began < 15, str(got))


def packages_cases():
    """Ubuntu's packages from the cache (.github/scripts/packages, packages-check), with an apt that writes down
    what it is asked and a gpgv that takes only what says it is signed."""
    with tempfile.TemporaryDirectory() as folder:
        root = Path(folder)
        debs, lists, kept, mirror = root / 'var/cache/apt/archives', root / 'var/lib/apt/lists', root / 'kept', root / 'mirror'
        for path in (debs, lists, root / 'bin', mirror):
            path.mkdir(parents=True)
        digest = lambda text: hashlib.sha256(text.encode()).hexdigest()
        start, deb = 'mirror_dists_noble_', 'tool_1%3a2-3_amd64.deb'
        index = f'Package: other\nVersion: 1\nArchitecture: all\nSHA256: {digest("other")}\n\nPackage: tool\nArchitecture: amd64\nVersion: 1:2-3\nSHA256: {digest("tool")}\n'
        release = lambda suite, key: (f'-----BEGIN PGP SIGNED MESSAGE-----\nHash: SHA512\n\nSuite: {suite}\nSHA256:\n {digest(index)} {len(index)} main/binary-amd64/Packages\n'
                                      f'-----BEGIN PGP SIGNATURE-----\n{key}\n-----END PGP SIGNATURE-----\n')
        for name, text in {f'{start}InRelease': release('noble', 'ubuntu'), f'{start}main_binary-amd64_Packages': index, deb: 'tool',
                           f'{start}main_i18n_Translation-en': 'words', 'other_dists_noble_InRelease': release('noble', 'another'),
                           'other_dists_noble_main_binary-amd64_Packages': index}.items():
            (mirror / name).write_text(text)
        stub = {'sudo': 'exec "$@"', 'timeout': 'while case $1 in -k) shift;; [0-9]*) ;; *) false;; esac; do shift; done; exec "$@"', 'dpkg': 'exit 0',
                'gpgv': 'for file; do :; done; grep -qx ubuntu "$file" || exit 1; case "$*" in *--output*) cat "$file";; esac',
                'apt-get': f'echo "$*" >> {root}/asked; case "$*" in update*) cp {mirror}/*_dists_* {lists}; touch {lists}/lock;; '
                           f'*--no-download*) [ -e "{debs}/{deb}" ];; install*) cp "{mirror}/{deb}" {debs};; autoclean*) rm -f {debs}/old*;; esac'}
        for name, text in stub.items():
            (root / 'bin' / name).write_text(f'#!/bin/bash\n{text}\n')
            (root / 'bin' / name).chmod(0o755)

        def install(whole):
            """What apt was asked, and what the cache's text had become when it was."""
            (root / 'asked').write_text('')
            (root / 'output').write_text('')
            for path in [*debs.iterdir(), *lists.iterdir()]:
                path.unlink()
            done = subprocess.run([ROOT / '.github/scripts/packages', kept, 'tool'], capture_output=True, text=True, timeout=60, env={
                **os.environ, 'PATH': f'{root}/bin:{os.environ["PATH"]}', 'PACKAGES_VAR': f'{root}/var', 'WHOLE': whole, 'RETRY_PAUSE': '0',
                'GITHUB_OUTPUT': f'{root}/output'})
            return done.returncode, [line.split()[0] + ' --no-download' * ('--no-download' in line) for line in (root / 'asked').read_text().splitlines()]
        fresh = ['update', 'install', 'autoclean']
        holds = lambda: {str(path.relative_to(kept)): path.read_text() for path in kept.rglob('*') if path.is_file()}
        saves = lambda: (root / 'output').read_text() == 'kept=true\n'
        whole = {f'debs/{deb}': 'tool', f'lists/{start}InRelease': release('noble', 'ubuntu'), f'lists/{start}main_binary-amd64_Packages': index}
        check("with no cache packages come from the mirror, and are kept with Ubuntu's lists", install('') == (0, fresh) and holds() == whole and saves(), str(sorted(holds())))
        check("with this list's cache no mirror is asked, and it is not saved again", install('true') == (0, ['install --no-download']) and not saves())
        check('an older cache is brought up to date', install('false') == (0, fresh) and holds() == whole)

        def spoilt(what, name, text):
            path = kept / name
            path.unlink(missing_ok=True)
            path.symlink_to(text) if isinstance(text, Path) else path.write_text(text)
            for exact in ('true', 'false'):
                there = holds()
                got = install(exact)
                check(f'a cache with {what} is replaced' + (', whole or not' if exact == 'false' else ''),
                      got == (0, fresh) and holds() == whole and saves(), f'{got} {sorted(there)}')
                path.unlink(missing_ok=True)
                path.symlink_to(text) if isinstance(text, Path) else path.write_text(text)
            path.unlink()
            install('')
        (root / 'bin/apt-get').write_text((root / 'bin/apt-get').read_text().replace('*--no-download*)', '*--no-download*) false && '))
        got = install('true')
        check('a cache that apt does not take is replaced too', got == (0, ['install --no-download', *fresh]) and holds() == whole and saves(), str(got))
        packages = f'lists/{start}main_binary-amd64_Packages'
        spoilt('another package of the same size', f'debs/{deb}', 'took')
        spoilt("another of Ubuntu's under this name", f'debs/{deb}', 'other')
        spoilt('a package no list names', 'debs/more_1_amd64.deb', 'tool')
        spoilt('a list its InRelease does not name', packages, index.replace('1:2-3', '1:2-4'))
        spoilt('a list with no InRelease', 'lists/mirror_dists_noble-updates_main_binary-amd64_Packages', index)
        spoilt('an InRelease of another key', f'lists/{start}InRelease', release('noble', 'another'))
        spoilt('one of another suite', f'lists/{start}InRelease', release('noble-updates', 'ubuntu'))
        spoilt('one with more after its signature', f'lists/{start}InRelease', release('noble', 'ubuntu') + 'more\n')
        spoilt('any other file', 'lists/extended_states', 'x')
        spoilt('a link', f'debs/{deb}', mirror / deb)


def tools_cases():
    """A change to the tools plugin or the worker's tools module selects the tools checks: no hub of
    run.py's map leaves it with none."""
    import run
    config = run.load()
    for path in ['plugins/tools/src/main.rs', 'plugins/tools/src/gateway/session.rs', 'plugins/tools/src/share/mod.rs',
                 'plugins/tools/src/gateway/relay.rs', 'plugins/tools/src/library/consume.rs', 'src/tools/mod.rs']:
        chosen = {entry['run'] for entry, _ in run.select([path], config)}
        check(f'{path} selects the tools checks',
              {'python3 tests/central_mcp.py', 'python3 tests/skills_library.py'} <= chosen, sorted(chosen))


def hub_cases():
    """A file takes the most exact of the [hubs] entries that match it, wherever the map has them."""
    import run
    hubs = {'src/m.rs': ['m'], 'src/m/*.rs': ['any'], 'src/m/a.rs': ['a'], 'src/m/{b,longest}.rs': ['either'], 'src/**': ['src']}
    for config in ({'hubs': hubs}, {'hubs': dict(reversed(hubs.items()))}):
        for path, named in {'src/m.rs': 'm', 'src/m/a.rs': 'a', 'src/m/b.rs': 'either', 'src/m/c.rs': 'any',
                            'src/m/c/d.rs': 'm', 'src/e.rs': 'src'}.items():
            check(f'{path} takes the entry that names it', run.hub_checks(path, config) == [named], run.hub_checks(path, config))
    check('a file no entry matches has none', run.hub_checks('web/a.ts', {'hubs': hubs}) is None)


def creds_cases():
    """No test reaches the real systemd-creds: own_folders.py puts a guard first on the PATH of everything
    a check starts, and no test names the real program by path."""
    import own_folders
    env = {'PATH': os.environ.get('PATH', '')}
    folder = own_folders.guard(env)
    try:
        found = subprocess.run(['sh', '-c', 'command -v systemd-creds; systemd-creds --user has-tpm2'],
                               env=env, capture_output=True, text=True)
        lines = found.stdout.split()
        check('a check starts with the guard systemd-creds first on PATH',
              lines[:1] == [str(folder / 'systemd-creds')] and found.returncode != 0, found.stdout)
        check('the guard records what asked it', (folder / 'calls').read_text() == '--user has-tpm2\n')
    finally:
        shutil.rmtree(folder, ignore_errors=True)
    named = [str(path.relative_to(ROOT)) for path in (ROOT / 'tests').rglob('*.py')
             if path.name != 'gate_guards.py' and 'bin/systemd-creds' in path.read_text()]
    check('no test names the real systemd-creds by path', not named, named)
    # Every test that starts `coordinator run` itself gives it the guard (owned_worker.guarded).
    import re
    bare = []
    for path in sorted((ROOT / 'tests').glob('*.py')):
        if path.name in ('gate_guards.py', 'config_docs.py'):
            continue
        text = path.read_text()
        for start in re.finditer(r"'coordinator', 'run'\]", text):
            env = re.compile(r'env=([\w.]+\(?)').search(text, start.end())
            if not env or not env.group(1).startswith('owned_worker.guarded('):
                bare.append(f'{path.name}:{text.count(chr(10), 0, start.start()) + 1}')
    check('every test that starts a coordinator gives it the systemd-creds guard', not bare, bare)


def ci_split_cases():
    """The workflow splits and build.yml decoupling: Rust splits when vendetta is selected, vitest shards into
    four jobs with --failed reruns, VM gets one job per check, and after-merge no longer calls build.yml."""
    import run
    # split_rust: 3 parts for vendetta + others, 2 parts for vendetta alone, 1 part without vendetta.
    three = run.split_rust({'run': 'tests/rust-tests --gate -p vendetta -p vendetta-base -p vendetta-kit'})
    check('split_rust splits vendetta into two partitions plus a third job for other packages',
          len(three) == 3 and '--partition hash:1/2' in three[0]['run'] and '--partition hash:2/2' in three[1]['run']
          and '-p vendetta-base -p vendetta-kit' in three[2]['run'] and '-p vendetta ' not in three[2]['run'], three)
    two = run.split_rust({'run': 'tests/rust-tests --gate -p vendetta'})
    check('split_rust splits vendetta alone into two partitions',
          len(two) == 2 and '--partition hash:1/2' in two[0]['run'] and '--partition hash:2/2' in two[1]['run'], two)
    one = run.split_rust({'run': 'tests/rust-tests --gate -p vendetta-kit'})
    check('split_rust leaves non-vendetta sets in one job', len(one) == 1 and one[0]['run'] == 'tests/rust-tests --gate -p vendetta-kit', one)
    check('rerun strips --partition when rerunning failed Rust tests',
          run.rerun({'run': 'tests/rust-tests --gate -p vendetta --partition hash:1/2'}) == 'tests/rust-tests --gate --failed -p vendetta')
    check('rerun passes --failed for sharded vitest',
          run.rerun({'run': 'cd web && bun run test --shard=2/4', 'rerun': 'cd web && bun run test --failed'})
          == 'cd web && bun run test --shard=2/4 --failed')

    # Whole nightly plan: rust in 3 shards, web in 4, e2e in 4, vm one job per check, containers in 3.
    with tempfile.TemporaryDirectory() as folder:
        file = Path(folder) / 'plan.json'
        done = subprocess.run([sys.executable, str(ROOT / 'tests/run.py'), '--tier', 'nightly', '--hosted', '--plan', str(file)],
                              cwd=ROOT, capture_output=True, text=True, timeout=60)
        plan = json.loads(done.returncode == 0 and file.read_text() or '{}')
        by_group = lambda name: [job['shard'] for job in plan.get('jobs', []) if job['group'] == name]
        check('whole nightly splits rust into 3, web into 4, e2e into 4, containers into 3, vm 1 per check',
              plan.get('rust_shards') == ['1/3', '2/3', '3/3']
              and by_group('web') == ['1/4', '2/4', '3/4', '4/4']
              and by_group('e2e') == ['1/4', '2/4', '3/4', '4/4']
              and by_group('containers') == ['1/3', '2/3', '3/3']
              and len(by_group('vm')) >= 5, plan)

    # after-merge.yml no longer calls build.yml, and deploy.py looks in build.yml.
    after_merge = (ROOT / '.github/workflows/after-merge.yml').read_text()
    deploy_py = (ROOT / 'scripts/deploy/deploy.py').read_text()
    check('after-merge.yml does not invoke build.yml', 'workflows/build.yml' not in after_merge)
    check('deploy.py looks for builds in build.yml and prints the dispatch command when missing',
          'workflows/build.yml/runs' in deploy_py and 'gh workflow run build.yml --ref main -f commit=' in deploy_py)

    # Non-Rust doc/schema/workflow paths paired with an unrelated Rust package still select their Rust checks.
    def gate_runs(*paths):
        done = subprocess.run([sys.executable, str(ROOT / 'tests/run.py'), '--hosted', *paths],
                              cwd=ROOT, capture_output=True, text=True, timeout=60)
        return done.stdout
    check('docs/configuration.md + plugins/app/src/main.rs selects config_keys',
          'config_keys::' in gate_runs('docs/configuration.md', 'plugins/app/src/main.rs'))
    check('docs/schema/control.schema.json + plugins/telegram/src/main.rs selects schema tests',
          'schema_tests' in gate_runs('docs/schema/control.schema.json', 'plugins/telegram/src/main.rs'))
    check('workflows/ + plugins/telegram/src/main.rs selects shipped_ tests',
          'shipped_' in gate_runs('workflows/vendetta/vendetta-workflow.toml', 'plugins/telegram/src/main.rs'))
    check('docs/plugin-authoring.md + plugins/telegram/src/main.rs selects plugin_install tests',
          '--test plugin_install' in gate_runs('docs/plugin-authoring.md', 'plugins/telegram/src/main.rs'))


# Their time is timers waited out and programs started: each runs beside the rest, in a process of its own.
BESIDE = (retry_cases, packages_cases, programs_cases)


def main():
    for cases in BESIDE:
        if sys.argv[1:] == [cases.__name__]:
            cases()
            return 1 if FAILED else 0
    beside = [subprocess.Popen([sys.executable, __file__, cases.__name__], stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
              for cases in BESIDE]
    creds_cases()
    hub_cases()
    tools_cases()
    generated_cases()
    temporary_folder_cases()
    sleeps_cases()
    after_cases()
    plan_cases()
    after_gate_cases()
    own_group_cases()
    quarantine_cases()
    spec_cases()
    last_green_cases()
    ask_again_cases()
    cache_cases()
    budget_cases()
    own_time_cases()
    rust_rerun_cases()
    trend_cases()
    run_cases()
    ci_split_cases()
    for cases, process in zip(BESIDE, beside):
        print(process.communicate()[0], end='')
        check(f'{cases.__name__} passed', process.returncode == 0)
    print(f'\n{len(FAILED)} failed' if FAILED else '\ngate_guards: all passed')
    return 1 if FAILED else 0


if __name__ == '__main__':
    sys.exit(main())
