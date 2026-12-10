#!/usr/bin/env python3
"""Writes the nextest `gate` profile (.config/nextest.toml): every test, less those that took
SECONDS or more (default 2) in the nextest output LOGs given. The gate runs that profile
(tests/rust-tests --profile gate); Deploy and `cargo nextest run` the default, every test.

    python3 scripts/build-speed/gate_slow_tests.py [--seconds 2] LOG...
"""
import argparse
import re
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
LINE = re.compile(r'^(?:PASS|FAIL) \[ *([0-9.]+)s\] (?:\( *\d+/\d+\) )?(\S+) (\S+)$')


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--seconds', type=float, default=2.0)
    parser.add_argument('logs', nargs='+')
    args = parser.parse_args()
    slow = {}
    for log in args.logs:
        for line in Path(log).read_text(errors='replace').splitlines():
            m = LINE.search(line.strip())
            if m and float(m.group(1)) >= args.seconds:
                key = (m.group(2), m.group(3))
                slow[key] = max(slow.get(key, 0.0), float(m.group(1)))
    terms = [f'(binary_id(={binary}) & test(={name}))' for binary, name in sorted(slow)]
    body = '\n  ' + ' |\n  '.join(terms) + '\n' if terms else 'none()'
    text = ('# Written by scripts/build-speed/gate_slow_tests.py: the gate (tests/rust-tests --gate)\n'
            f'# leaves the {len(terms)} tests that took {args.seconds:g} s or more to Deploy, which runs every test.\n'
            '[profile.gate]\n'
            f'default-filter = """not ({body})"""\n')
    (ROOT / '.config/nextest.toml').write_text(text)
    print(f'{len(terms)} tests left to Deploy')


if __name__ == '__main__':
    main()
