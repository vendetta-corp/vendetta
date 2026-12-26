#!/usr/bin/env python3
"""Agent instructions stay small: the root `AGENTS.md` under 6 KB, each area file (`AGENTS.md`,
`CLAUDE.md` below the root, every `docs/dev/*.md`) under 12 KB, and all area files together under a
total that only goes down, so splitting a file never makes room; and `tests/map.toml` names every
test, with globs that match files (`tests/run.py --check`). The gate only names what is over a size; nightly
(VENDETTA_LIMITS=fail) fails on it. Builds nothing."""

import os
import subprocess
import sys
from pathlib import Path

from fixtures.gate_budget import SAID

ROOT = Path(__file__).resolve().parents[1]
ROOT_LIMIT = 6 * 1024
AREA_LIMIT = 12 * 1024
# Lower this whenever the docs shrink; never raise it.
TOTAL_LIMIT = 232 * 1024


def main():
    problems = []
    size = (ROOT / 'AGENTS.md').stat().st_size
    if size >= ROOT_LIMIT:
        problems.append(f"AGENTS.md is {size} bytes, over {ROOT_LIMIT}: cut rules the code and tests already enforce")
    listed = subprocess.run(['git', 'ls-files', '--cached', '--others', '--exclude-standard'], cwd=ROOT,
                            check=True, capture_output=True, text=True).stdout.split('\n')
    areas = {path for path in listed if '/' in path and path.rsplit('/', 1)[-1] in ('AGENTS.md', 'CLAUDE.md')}
    areas |= {f'docs/dev/{path.name}' for path in (ROOT / 'docs/dev').iterdir() if path.is_file()}
    total = 0
    for path in sorted(areas):
        if not (ROOT / path).is_file():
            continue
        total += (area := (ROOT / path).stat().st_size)
        if area >= AREA_LIMIT:
            problems.append(f'{path} is {area} bytes, over {AREA_LIMIT}: cut rules the code and tests already '
                            'enforce, and history; do not split the file')
    if total >= TOTAL_LIMIT:
        problems.append(f'area files total {total} bytes, over {TOTAL_LIMIT}: cut, do not move text around')
    if os.environ.get('VENDETTA_LIMITS') != 'fail':
        for problem in problems:
            print(f'{SAID}: {problem}')
        problems = []
    check = subprocess.run([sys.executable, str(ROOT / 'tests/run.py'), '--check'], cwd=ROOT,
                           capture_output=True, text=True)
    if check.returncode:
        problems.append(f'tests/map.toml: {check.stdout}{check.stderr}')
    for problem in problems:
        print(problem)
    if not problems:
        print(f'agents_docs: AGENTS.md {size} bytes, {len(areas)} area files ({total} bytes) under {AREA_LIMIT} each, '
              'the map covers every test')
    return 1 if problems else 0


if __name__ == '__main__':
    sys.exit(main())
