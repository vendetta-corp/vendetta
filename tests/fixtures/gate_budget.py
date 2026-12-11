#!/usr/bin/env python3
"""The gate's time budget for Rust tests: each test the gate runs (nextest's `gate` profile) takes
under BUDGET seconds. tests/rust-tests --gate runs this after nextest: the tests its JUnit report
times at BUDGET or more run again alone, one at a time, twice at most; one over BUDGET both times
fails the gate. Load stretches a test in the gate's all-at-once run, rarely alone.

    python3 tests/fixtures/gate_budget.py [--budget 2] [--since EPOCH] [--report JUNIT]
"""

import argparse
import json
import os
import subprocess
import sys
import xml.etree.ElementTree as ElementTree
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
BUDGET = float(os.environ.get('VENDETTA_GATE_TEST_BUDGET') or 2.0)
# A test the gate runs is confirmed over budget this many times alone before it fails the gate.
CONFIRMS = 2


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


def term(binary, test):
    """The test's line in .config/nextest.toml's gate filter."""
    return f'(binary_id(={binary}) & test(={test}))'


def package(binary):
    """The package a nextest binary id belongs to: `vendetta::bin/vendetta` is vendetta's."""
    return binary.split('::', 1)[0]


def rerun_alone(tests):
    """Runs `tests` again, one at a time; their times, from the `budget` profile's JUnit report."""
    packages = sorted({package(binary) for binary, _ in tests})
    expression = ' | '.join(term(binary, test) for binary, test in sorted(tests))
    argv = ['cargo', 'nextest', 'run', '--locked', '--no-fail-fast', '--profile', 'budget', '--test-threads', '1',
            *[flag for name in packages for flag in ('-p', name)], '-E', expression]
    subprocess.run(argv, cwd=ROOT, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    try:
        return times(junit('budget'))
    except (OSError, ElementTree.ParseError):
        return {}


def confirm(first, budget=BUDGET, rerun=rerun_alone, confirms=CONFIRMS):
    """The tests over `budget` in `first` that stay over it each time they run alone, with their
    shortest time; a test the rerun does not time (it failed there) keeps its first time."""
    over = {key: seconds for key, seconds in first.items() if seconds >= budget}
    for _ in range(confirms):
        if not over:
            break
        again = rerun(set(over))
        over = {key: min(seconds, again.get(key, seconds)) for key, seconds in over.items()
                if again.get(key, seconds) >= budget}
    return over


def message(over, budget=BUDGET):
    lines = [f'Gate budget: {len(over)} test{"s" * (len(over) != 1)} took {budget:g} s or more, in the gate and '
             f'{CONFIRMS} times more alone:']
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
    parser.add_argument('--since', type=float, default=0, help='ignore a report older than this (a run that built nothing)')
    args = parser.parse_args()
    report = Path(args.report) if args.report else junit('gate')
    try:
        if report.stat().st_mtime < args.since:
            return 0
        first = times(report)
    except (OSError, ElementTree.ParseError) as error:
        print(f'Gate budget: no report to read ({error})', file=sys.stderr)
        return 0
    over = confirm(first, args.budget)
    if over:
        print(message(over, args.budget), file=sys.stderr)
        return 1
    return 0


if __name__ == '__main__':
    sys.exit(main())
