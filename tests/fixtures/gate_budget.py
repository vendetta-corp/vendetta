#!/usr/bin/env python3
"""The gate's time budget for Rust tests: each test the gate runs (nextest's `gate` profile) takes
under BUDGET seconds. tests/rust-tests --gate runs this after nextest: the tests its JUnit report
times at BUDGET or more run again alone, one at a time, twice at most; one at MARGIN x BUDGET or
more both times fails the gate. Load stretches a test in the gate's all-at-once run, and still
stretches one running alone, since other gates and Deploy share the machine: the margin keeps a
test near the budget from failing a change that never touched it.

    python3 tests/fixtures/gate_budget.py [--budget 2] [--since EPOCH] [--code NEXTEST_EXIT] [--report JUNIT]
"""

import argparse
import json
import os
import subprocess
import sys
import time
import xml.etree.ElementTree as ElementTree
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
BUDGET = float(os.environ.get('VENDETTA_GATE_TEST_BUDGET') or 2.0)
# A test the gate runs is confirmed over budget this many times alone before it fails the gate.
CONFIRMS = 2
# ... each time at this multiple of the budget or more.
MARGIN = 1.5
# nextest's exit codes when it ran the tests: all passed, some failed.
RAN = (0, 100)


class RerunFailed(Exception):
    """The budget rerun did not run the tests; its stderr's end."""


def target_dir():
    if os.environ.get('CARGO_TARGET_DIR'):
        return Path(os.environ['CARGO_TARGET_DIR'])
    done = subprocess.run(['cargo', 'metadata', '--format-version', '1', '--no-deps', '--offline'],
                          cwd=ROOT, capture_output=True, text=True)
    return Path(json.loads(done.stdout)['target_directory']) if done.returncode == 0 else ROOT / 'target'


def junit(profile):
    return target_dir() / 'nextest' / profile / 'junit.xml'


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


def term(binary, test):
    """The test's line in .config/nextest.toml's gate filter."""
    return f'(binary_id(={binary}) & test(={test}))'


def package(binary):
    """The package a nextest binary id belongs to: `vendetta::bin/vendetta` is vendetta's."""
    return binary.split('::', 1)[0]


def rerun_alone(tests):
    """Runs `tests` again, one at a time; their times, from the `budget` profile's JUnit report.
    Raises RerunFailed when nextest did not run them (a build error, a bad filter)."""
    packages = sorted({package(binary) for binary, _ in tests})
    expression = ' | '.join(term(binary, test) for binary, test in sorted(tests))
    argv = ['cargo', 'nextest', 'run', '--locked', '--no-fail-fast', '--profile', 'budget', '--test-threads', '1',
            *[flag for name in packages for flag in ('-p', name)], '-E', expression]
    report = junit('budget')
    report.unlink(missing_ok=True)  # an earlier gate's would read as this one's
    started = time.time()
    done = subprocess.run(argv, cwd=ROOT, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE, text=True, errors='replace')
    tail = '\n'.join(done.stderr.rstrip().split('\n')[-30:])
    if done.returncode not in RAN:
        raise RerunFailed(f'nextest exit {done.returncode}\n{tail}')
    try:
        if report.stat().st_mtime < started - 1:
            raise RerunFailed(f'{report} is older than the rerun\n{tail}')
        return times(report)
    except (OSError, ElementTree.ParseError) as error:
        raise RerunFailed(f'{error}\n{tail}') from None


def confirm(first, budget=BUDGET, rerun=rerun_alone, confirms=CONFIRMS, margin=MARGIN):
    """The tests at `budget` or more in `first` that take `margin` times it or more each time they
    run alone, with their shortest time; a test the rerun does not time (it failed there) keeps
    its first time."""
    over = {key: seconds for key, seconds in first.items() if seconds >= budget}
    for _ in range(confirms):
        if not over:
            break
        again = rerun(set(over))
        over = {key: min(seconds, again.get(key, seconds)) for key, seconds in over.items()
                if again.get(key, seconds) >= budget * margin}
    return over


def message(over, budget=BUDGET, margin=MARGIN):
    lines = [f'Gate budget: {len(over)} test{"s" * (len(over) != 1)} took {budget:g} s or more, in the gate and '
             f'{margin * budget:g} s or more {CONFIRMS} times more alone:']
    lines += [f'  {seconds:5.1f} s  {binary}  {test}' for (binary, test), seconds in sorted(over.items(), key=lambda kv: -kv[1])]
    lines += ['Every member\'s gate runs these. Make each faster: wait on the event instead of a fixed sleep,',
              'shorten the timer it waits out (VENDETTA_TEST_<NAME>_MS), or in the World let its scaled time',
              '(world::TIME_SCALE) pace it. Or mark it slow, and Deploy runs it instead: add its line to the gate',
              'filter in .config/nextest.toml (python3 scripts/build-speed/gate_slow_tests.py --add BINARY TEST):']
    lines += [f'  {term(binary, test)} |' for binary, test in sorted(over)]
    return '\n'.join(lines)


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument('--budget', type=float, default=BUDGET)
    parser.add_argument('--report', help='the gate run\'s JUnit report (default: the gate profile\'s)')
    parser.add_argument('--since', type=float, default=0, help='when the gate run started: an older report is not its')
    parser.add_argument('--code', type=int, default=0, help='the gate run\'s nextest exit code')
    parser.add_argument('--failed', metavar='PROFILE',
                        help='print the filter of the tests that failed in PROFILE\'s last report; exit 1 if none')
    args = parser.parse_args()
    if args.failed:
        try:
            tests = failed(junit(args.failed))
        except (OSError, ElementTree.ParseError):
            tests = set()
        if tests:
            print(' | '.join(term(binary, test) for binary, test in sorted(tests)))
        return 0 if tests else 1
    report = Path(args.report) if args.report else junit('gate')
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
    try:
        over = confirm(first, args.budget)
    except RerunFailed as error:
        print(f'Gate budget: the budget rerun did not run: {error}', file=sys.stderr)
        return 1
    if over:
        print(message(over, args.budget), file=sys.stderr)
        return 1
    return 0


if __name__ == '__main__':
    sys.exit(main())
