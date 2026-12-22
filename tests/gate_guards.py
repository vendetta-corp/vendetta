#!/usr/bin/env python3
"""The gate's guards against slow tests: a Rust test the gate runs fails it at 2 s or more, and 3 s
alone (tests/fixtures/gate_budget.py); a light check fails it over its budget, alone too (run.py);
tests/sleeps.py refuses a fixed sleep added to test code; run.py stops a check past its time limit
and holds one back while another of its checks holds its resource; and Deploy's trend names the checks and
tests 20% slower than the median of recent rounds (tests/fixtures/trend.py), and leaves `deploy = "after"`
checks to after the round's push. Builds nothing: the
checks run in temporary repositories, with stand-in tests and timings.

Run: python3 tests/gate_guards.py
"""

import json
import os
import subprocess
import sys
import tempfile
from pathlib import Path
from unittest import mock

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / 'tests'))
sys.path.insert(0, str(ROOT / 'tests/fixtures'))

import gate_budget  # noqa: E402
import sleeps  # noqa: E402
import trend  # noqa: E402

FAILED = []


def check(name, ok, detail=''):
    print(f'{"ok" if ok else "FAIL"}: {name}{f" ({detail})" if detail and not ok else ""}')
    if not ok:
        FAILED.append(name)


def flagged(path, text):
    return [number for number, _ in sleeps.findings(path, text, set(range(1, text.count('\n') + 2)))]


def temporary_folder_cases():
    with tempfile.TemporaryDirectory() as folder:
        root = Path(folder).resolve()
        (root / 'tmp').mkdir()
        (root / 'bin').mkdir()
        cargo = root / 'bin/cargo'
        cargo.write_text('#!/bin/sh\necho stand-in cargo\n')
        cargo.chmod(0o755)
        env = {name: value for name, value in os.environ.items() if not name.startswith('GIT_')}
        env |= {'TMPDIR': str(root / 'tmp'), 'PATH': f'{root / "bin"}:{env["PATH"]}'}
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
    check('a test over the margin alone twice fails; one only loaded passes', over == {a: 3.4}, over)
    check('only the tests over budget run again, the second time only those still over', reruns == [{a, b}, {a}], reruns)
    near = gate_budget.confirm({a: 2.3}, 2.0, lambda tests: {a: 2.9})
    check('a test near the budget alone (under 1.5x) passes', near == {}, near)
    check('a test under budget runs once', gate_budget.confirm({c: 1.9}, 2.0, lambda tests: reruns.append(tests) or {}) == {}
          and len(reruns) == 2)
    check('the package of a bin target', gate_budget.package('vendetta::bin/vendetta') == 'vendetta')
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
        saved = gate_budget.junit, gate_budget.subprocess.run
        gate_budget.junit = lambda profile: Path(folder) / profile / 'junit.xml'

        def nextest(code, writes=None, stderr=''):
            def run(argv, **kwargs):
                if writes is not None:
                    budget_report.write_text(fresh.format(writes))
                return subprocess.CompletedProcess(argv, code, None, stderr)
            gate_budget.subprocess.run = run

        def rerun_error():
            try:
                return gate_budget.rerun_alone({a})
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
            report = Path(folder) / 'gate' / 'junit.xml'
            report.parent.mkdir()
            report.write_text(fresh.format(4.0))
            nextest(101, stderr='error: no matching package')
            import contextlib
            import io
            argv = sys.argv
            sys.argv = ['gate_budget.py', '--code', '0']
            with contextlib.redirect_stderr(io.StringIO()) as printed:
                code = gate_budget.main()
            sys.argv = argv
            check('the gate says the budget rerun did not run, and why',
                  code == 1 and 'the budget rerun did not run' in printed.getvalue()
                  and 'no matching package' in printed.getvalue(), printed.getvalue())
        finally:
            gate_budget.junit, gate_budget.subprocess.run = saved

    # A light check over its budget runs again alone; it fails only if over there too.
    import run
    check('a map entry\'s budget, else the default', run.budget({'budget': 120}) == 120.0 and run.budget({}) == run.LIGHT_BUDGET)
    config = run.load()
    entries = [e for e in config['test'] if e.get('tier', 'gate') == 'gate' and 'budget' in e]
    check('budgets are on gate checks only', all(isinstance(e['budget'], (int, float)) for e in entries) and run.check(config) == 0)
    text = run.over_budget_message([('python3 tests/x.py', 31.0, 20.0)])
    check('the check budget failure says how to move it to nightly', 'tier = "nightly"' in text and '31.0 s of 20 s' in text, text)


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
        import contextlib
        import io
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
        # A stand-in tests/slot: drops its own flags and runs the command.
        slot.write_text('#!/bin/sh\nwhile [ "${1#--}" != "$1" ]; do shift; done\nexec "$@"\n')
        slot.chmod(0o755)
        saved = os.environ.get('VENDETTA_SLOT'), os.environ.get('VENDETTA_TIMINGS')
        os.environ['VENDETTA_SLOT'], os.environ['VENDETTA_TIMINGS'] = str(slot), str(Path(folder) / 'timings.tsv')
        try:
            import contextlib
            import io
            import time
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
          'ios/scripts/isim-smoke.sh --build' not in checks(tier) and 'python3 tests/tmux_smoke.py' in checks(tier)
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
              == {'groups': [], 'here': [], 'deploy': [], 'nightly': []}, file.read_text())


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
        import shutil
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


def main():
    creds_cases()
    tools_cases()
    temporary_folder_cases()
    sleeps_cases()
    after_cases()
    plan_cases()
    budget_cases()
    trend_cases()
    run_cases()
    print(f'\n{len(FAILED)} failed' if FAILED else '\ngate_guards: all passed')
    return 1 if FAILED else 0


if __name__ == '__main__':
    sys.exit(main())
