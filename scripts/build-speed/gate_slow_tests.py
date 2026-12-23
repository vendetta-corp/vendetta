#!/usr/bin/env python3
"""Writes .config/nextest.toml: the `gate` profile, every test less the slow list, which
nightly runs (tests/rust-tests --gate runs the profile; without --gate, every test).

    python3 scripts/build-speed/gate_slow_tests.py --add BINARY TEST   mark one test slow
    python3 scripts/build-speed/gate_slow_tests.py [--seconds 2] LOG...
                                       add those that took SECONDS or more in the nextest output LOGs
    python3 scripts/build-speed/gate_slow_tests.py --replace LOG...   the list from the LOGs alone

The list is kept as the diff shows it: a test marked slow is one line in the review.
"""
import argparse
import re
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
CONFIG = ROOT / '.config/nextest.toml'
LINE = re.compile(r'^(?:PASS|FAIL) \[ *([0-9.]+)s\] (?:\( *\d+/\d+\) )?(\S+) (\S+)$')
TERM = re.compile(r'\(binary_id\(=(\S+?)\) & test\(=(\S+?)\)\)')
# Profiles beside the gate's: the budget's reruns and the whole run each keep a JUnit report
# (target/nextest/PROFILE/junit.xml) that tests/fixtures/gate_budget.py and trend.py read.
PROFILES = '''
# Every profile: a test still running after 60 s is reported slow, and ended after 5 periods,
# so one hung test fails in 5 minutes instead of holding a run for hours (#498).
[profile.default]
slow-timeout = { period = "60s", terminate-after = 5 }

# tests/fixtures/gate_budget.py reads the gate's times, and reruns those over budget, and
# those that failed, under the `budget` profile.
[profile.gate.junit]
path = "junit.xml"

[profile.budget.junit]
path = "junit.xml"

# tests/rust-tests without --gate (Deploy): every test, timed for tests/fixtures/trend.py.
[profile.whole.junit]
path = "junit.xml"
'''


def listed():
    return set(TERM.findall(CONFIG.read_text())) if CONFIG.exists() else set()


def write(slow, seconds):
    terms = [f'(binary_id(={binary}) & test(={name}))' for binary, name in sorted(slow)]
    body = '\n  ' + ' |\n  '.join(terms) + '\n' if terms else 'none()'
    text = ('# Written by scripts/build-speed/gate_slow_tests.py: the gate (tests/rust-tests --gate)\n'
            f'# leaves these {len(terms)} slow tests to nightly, which runs every test.\n'
            '# A test is marked slow by its line here, in the change that makes it slow (docs/dev/gate.md).\n'
            '[profile.gate]\n'
            f'default-filter = """not ({body})"""\n' + PROFILES)
    CONFIG.write_text(text)
    return len(terms)


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument('--seconds', type=float, default=2.0)
    parser.add_argument('--add', nargs=2, metavar=('BINARY', 'TEST'), action='append', default=[])
    parser.add_argument('--replace', action='store_true', help='drop the tests listed now')
    parser.add_argument('logs', nargs='*')
    args = parser.parse_args()
    slow = set() if args.replace else listed()
    slow |= {tuple(pair) for pair in args.add}
    for log in args.logs:
        for line in Path(log).read_text(errors='replace').splitlines():
            m = LINE.search(line.strip())
            if m and float(m.group(1)) >= args.seconds:
                slow.add((m.group(2), m.group(3)))
    print(f'{write(slow, args.seconds)} tests left to nightly')


if __name__ == '__main__':
    main()
