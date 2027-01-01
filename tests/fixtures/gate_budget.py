#!/usr/bin/env python3
"""The gate's time budget for Rust tests: each test the gate runs (nextest's `gate` profile) takes
under BUDGET seconds. tests/rust-tests runs this after nextest. After the gate it names the tests that took
MARGIN x BUDGET or more, and passes. With VENDETTA_LIMITS=fail (nightly, every test) those not marked slow
that its JUnit report times at BUDGET or more run again, twice at most, their own time measured (own_time.py): without the
waits for a CPU or the disk, which other work on the machine adds. One at FAILS x BUDGET or more both
times fails it; one at MARGIN x BUDGET or more both times is named on the run's page, and passes; one
that took so long only with those waits is named as not judged, and passes.
The margins are for a test near the budget, whose CPU time a shared cache and core stretch a little.

    python3 tests/fixtures/gate_budget.py [--since EPOCH] [--code NEXTEST_EXIT] [--profile gate]
        [--report JUNIT] [-p PACKAGE]... [the gate's other arguments, ignored]

Exits OVER when a test is over the budget: run.py does not run the tests again for it.
"""

import argparse
import json
import os
import subprocess
import sys
import tempfile
import time
import xml.etree.ElementTree as ElementTree
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import own_time  # noqa: E402
import trend  # noqa: E402

ROOT = Path(__file__).resolve().parents[2]
BUDGET = float(os.environ.get('VENDETTA_GATE_TEST_BUDGET') or 2.0)
# A test the gate runs is confirmed over budget this many times before it fails nightly.
CONFIRMS = 2
# ... each time at this multiple of the budget or more; from MARGIN times it, it is named.
FAILS = 2.0
# The gate names a test from here on; it fails on none.
MARGIN = 1.5
# nextest's exit codes when it ran the tests: all passed, some failed.
RAN = (0, 100)
# The exit code for a test over the budget.
OVER = 3
# How each line about something over a limit starts, where that fails nothing (.github/scripts/gate).
SAID = 'Over a limit, which fails the nightly'


class RerunFailed(Exception):
    """The budget rerun did not run the tests; its stderr's end."""


def junit(profile):
    """Where nextest writes PROFILE's JUnit report: its store, whatever CARGO_TARGET_DIR says."""
    return ROOT / 'target/nextest' / profile / 'junit.xml'


def times(path):
    """{(binary id, test): seconds} of the passing tests in a nextest JUnit report."""
    found = {}
    for case in ElementTree.parse(path).getroot().iter('testcase'):
        if case.find('failure') is not None or case.find('error') is not None or case.find('skipped') is not None:
            continue
        found[(case.get('classname'), case.get('name'))] = float(case.get('time') or 0)
    return found


def failed(path):
    """{(binary id, test)} of the tests that failed in a nextest JUnit report."""
    return {(case.get('classname'), case.get('name')) for case in ElementTree.parse(path).getroot().iter('testcase')
            if case.find('failure') is not None or case.find('error') is not None}


def outputs(path):
    """{(binary id, test): what it printed} of the tests that failed in a nextest JUnit report."""
    return {(case.get('classname'), case.get('name')):
            '\n'.join(part.text.strip() for tag in ('system-out', 'system-err') for part in case.iter(tag) if part.text)
            for case in ElementTree.parse(path).getroot().iter('testcase')
            if case.find('failure') is not None or case.find('error') is not None}


def term(binary, test):
    """The test's line in .config/nextest.toml's gate filter."""
    return f'(binary_id(={binary}) & test(={test}))'


def runner(folder):
    """The environment that has nextest run each test under own_time.py, leaving its times in `folder`."""
    done = subprocess.run(['rustc', '-vV'], cwd=ROOT, capture_output=True, text=True, check=True)
    host = next(line.split()[1] for line in done.stdout.splitlines() if line.startswith('host: '))
    script = Path(own_time.__file__).resolve()
    return {f'CARGO_TARGET_{host.upper().replace("-", "_")}_RUNNER': f'{sys.executable} {script} {folder}'}


def own_times(folder):
    """{(binary id, test): (own seconds, wall seconds)} from the files own_time.py left in `folder`."""
    found = [json.loads(path.read_text()) for path in Path(folder).glob('*.json')]
    return {(one['binary'], one['test']): (one['seconds'], one['wall']) for one in found}


def not_judged(name, wall, own):
    """What says that `name` took too long, but not of its own time."""
    return (f'Time budget: {name} took {wall:.1f} s on this busy machine, {own:.1f} s of them its own: not judged.')


def rerun(tests, packages=()):
    """Runs `tests` again: {(binary id, test): own seconds}, built with the gate's own `packages` (none:
    the workspace): another set unifies other features, and would compile them all again. Where own time
    cannot be measured they run one at a time, and their wall time from the `budget` profile's JUnit report stands.
    Raises RerunFailed when nextest did not run them (a build error, a bad filter)."""
    expression = ' | '.join(term(binary, test) for binary, test in sorted(tests))
    argv = ['cargo', 'nextest', 'run', '--locked', '--no-fail-fast', '--profile', 'budget',
            *([flag for name in packages for flag in ('-p', name)] or ['--workspace']), '-E', expression]
    report = junit('budget')
    report.unlink(missing_ok=True)  # an earlier gate's would read as this one's
    started = time.time()
    with tempfile.TemporaryDirectory(prefix='vendetta-own-time-') as folder:
        measured = own_time.available()
        done = subprocess.run(argv if measured else [*argv, '--test-threads', '1'], cwd=ROOT,
                              env={**os.environ, **(runner(folder) if measured else {})},
                              stdout=subprocess.DEVNULL, stderr=subprocess.PIPE, text=True, errors='replace')
        own = own_times(folder)
    tail = '\n'.join(done.stderr.rstrip().split('\n')[-30:])
    if done.returncode not in RAN:
        raise RerunFailed(f'nextest exit {done.returncode}\n{tail}')
    try:
        if report.stat().st_mtime < started - 1:
            raise RerunFailed(f'{report} is older than the rerun\n{tail}')
        again, printed = times(report), outputs(report)
    except (OSError, ElementTree.ParseError) as error:
        raise RerunFailed(f'{error}\n{tail}') from None
    for binary, test in sorted(set(tests) - set(again)):
        print(f'Gate budget: {binary} {test} passed in the gate and failed when its time was measured: a flake to report.',
              file=sys.stderr)
        print(printed.get((binary, test)) or 'It printed nothing.', file=sys.stderr)
    for key in sorted(set(again) & set(own)):
        seconds, wall = own[key]
        if seconds < BUDGET * MARGIN <= wall:
            print(not_judged(' '.join(key), wall, seconds), file=sys.stderr)
    # A test that failed there has no time of a whole run.
    return {key: own[key][0] if key in own else seconds for key, seconds in again.items()}


def confirm(first, budget=BUDGET, rerun=rerun, confirms=CONFIRMS, margin=MARGIN):
    """The tests at `budget` or more in `first` that take `margin` times it or more of their own
    time each time they run again, with the shortest; a test the rerun does not time (it failed
    there) keeps its first time."""
    over = {key: seconds for key, seconds in first.items() if seconds >= budget}
    for _ in range(confirms):
        if not over:
            break
        again = rerun(set(over))
        over = {key: min(seconds, again.get(key, seconds)) for key, seconds in over.items()
                if again.get(key, seconds) >= budget * margin}
    return over


def near_limit(near, budget=BUDGET):
    """What a nightly says of the tests that it names and does not fail."""
    lines = [f'Near the limit, which passes: {MARGIN * budget:g} s or more of own time, {CONFIRMS} times; '
             f'from {FAILS * budget:g} s it fails the nightly (docs/dev/gate.md, Budgets):']
    return '\n'.join(lines + [f'  {seconds:5.1f} s  {binary}  {test}'
                              for (binary, test), seconds in sorted(near.items(), key=lambda kv: -kv[1])])


def message(over, budget=BUDGET, margin=FAILS):
    lines = [f'Gate budget: {len(over)} test{"s" * (len(over) != 1)} took {budget:g} s or more in the gate, and '
             f'{margin * budget:g} s or more of own time (waits for a CPU or the disk left out) {CONFIRMS} times more:']
    lines += [f'  {seconds:5.1f} s  {binary}  {test}' for (binary, test), seconds in sorted(over.items(), key=lambda kv: -kv[1])]
    lines += ['Every change\'s gate runs these. Make each faster: wait on the event instead of a fixed sleep,',
              'shorten the timer it waits out (VENDETTA_TEST_<NAME>_MS), or in the World let its scaled time',
              '(world::TIME_SCALE) pace it. Or mark it slow, and nightly runs it instead: add its line to the gate',
              'filter in .config/nextest.toml (python3 scripts/build-speed/gate_slow_tests.py --add BINARY TEST):']
    lines += [f'  {term(binary, test)} |' for binary, test in sorted(over)]
    return '\n'.join(lines)


def main():
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument('--profile', default='gate', help='the nextest profile the gate ran')
    parser.add_argument('--report', help='the gate run\'s JUnit report (default: the profile\'s)')
    parser.add_argument('--since', type=float, default=0, help='when the gate run started: an older report is not its')
    parser.add_argument('--code', type=int, default=0, help='the gate run\'s nextest exit code')
    parser.add_argument('--forget', metavar='PROFILE', help='remove PROFILE\'s last report, before a new run')
    parser.add_argument('--failed', metavar='PROFILE',
                        help='print the filter of the tests that failed in PROFILE\'s last report; exit 1 if none')
    parser.add_argument('-p', '--package', action='append', default=[], help='a package the gate ran; none: the workspace')
    args, _ = parser.parse_known_args()  # the rest of the gate's own arguments
    if args.forget:
        junit(args.forget).unlink(missing_ok=True)
        return 0
    if args.failed:
        try:
            tests = failed(junit(args.failed))
        except (OSError, ElementTree.ParseError):
            tests = set()
        if tests:
            print(' | '.join(term(binary, test) for binary, test in sorted(tests)))
        return 0 if tests else 1
    report = Path(args.report) if args.report else junit(args.profile)
    fails = os.environ.get('VENDETTA_LIMITS') == 'fail'
    try:
        if report.stat().st_mtime < args.since:
            raise OSError(f'{report} is older than the run')
        first = times(report)
    except (OSError, ElementTree.ParseError) as error:
        if args.code:
            return 0  # nextest's own failure fails the gate
        print(f'Gate budget: nextest passed but left no report of this run to read ({error}). Its gate profile in '
              '.config/nextest.toml needs its [profile.gate.junit] section.', file=sys.stderr)
        return 1
    slow = trend.slow_list(ROOT / '.config/nextest.toml')
    first = {key: seconds for key, seconds in first.items() if key not in slow}
    if not fails:
        for key, seconds in sorted(first.items(), key=lambda kv: -kv[1]):
            if seconds >= BUDGET * MARGIN:
                print(f'{SAID}: {" ".join(key)} took {seconds:.1f} s of {BUDGET:g} s')
        return 0
    try:
        over = confirm(first, rerun=lambda tests: rerun(tests, args.package))
    except RerunFailed as error:
        print(f'Gate budget: the budget rerun did not run: {error}', file=sys.stderr)
        # So that run.py's rerun runs the whole gate, not its failed tests: these slow ones wait for it.
        report.unlink(missing_ok=True)
        return 1
    near = {key: seconds for key, seconds in over.items() if seconds < BUDGET * FAILS}
    over = {key: seconds for key, seconds in over.items() if key not in near}
    if near:
        print(near_limit(near))
        # The run's page, where somebody who reads a green run sees it.
        if page := os.environ.get('GITHUB_STEP_SUMMARY'):
            with open(page, 'a') as out:
                out.write(f'```\n{near_limit(near)}\n```\n')
    if over:
        print(message(over), file=sys.stderr)
        return OVER
    return 0


if __name__ == '__main__':
    sys.exit(main())
