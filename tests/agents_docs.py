#!/usr/bin/env python3
"""Agent instructions stay small: the root `AGENTS.md` under 6 KB, each area file (`AGENTS.md`,
`CLAUDE.md` below the root, every `docs/dev/*.md`) under 12 KB, and all area files together under a
total that only goes down, so splitting a file never makes room; and `tests/map.toml` names every
test, with globs that match files (`tests/run.py --check`). What is over a size
fails the nightly (VENDETTA_LIMITS=fail), and the gate when it grew since `--base REV`; else it is only
named. Builds nothing."""

import argparse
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


def area(path):
    """Whether `path` is an area file."""
    folder, _, name = path.rpartition('/')
    return folder == 'docs/dev' or bool(folder) and name in ('AGENTS.md', 'CLAUDE.md')


def git(*args):
    return subprocess.run(['git', *args], cwd=ROOT, check=True, capture_output=True, text=True).stdout.split('\0')[:-1]


def sizes_at(base):
    """{path: bytes} of the root file and the area files in commit `base`."""
    found = {}
    for line in git('ls-tree', '-r', '-l', '-z', base):
        about, path = line.split('\t', 1)
        if path == 'AGENTS.md' or area(path):
            found[path] = int(about.split()[3])
    return found


def over(sizes, before=None):
    """What of `sizes` is over a limit: `(problem, whether it is larger than in `before`)`."""
    found = []
    root = sizes.get('AGENTS.md', 0)
    areas = {path: size for path, size in sizes.items() if path != 'AGENTS.md'}
    total = sum(areas.values())
    was = before or {}
    if root >= ROOT_LIMIT:
        found.append((f'AGENTS.md is {root} bytes, over {ROOT_LIMIT}: cut rules the code and tests already enforce',
                      root > was.get('AGENTS.md', 0)))
    for path, size in sorted(areas.items()):
        if size >= AREA_LIMIT:
            found.append((f'{path} is {size} bytes, over {AREA_LIMIT}: cut rules the code and tests already '
                          'enforce, and history; do not split the file', size > was.get(path, 0)))
    if total >= TOTAL_LIMIT:
        found.append((f'area files total {total} bytes, over {TOTAL_LIMIT}: cut, do not move text around',
                      total > sum(size for path, size in was.items() if path != 'AGENTS.md')))
    return [(problem, before is not None and larger) for problem, larger in found]


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument('--base', help='the commit the change is from')
    base = parser.parse_args().base
    listed = git('ls-files', '-z', '--cached', '--others', '--exclude-standard')
    sizes = {path: (ROOT / path).stat().st_size for path in listed
             if (path == 'AGENTS.md' or area(path)) and (ROOT / path).is_file()}
    problems = []
    for problem, larger in over(sizes, sizes_at(base) if base else None):
        if larger or os.environ.get('VENDETTA_LIMITS') == 'fail':
            problems.append(problem)
        else:
            print(f'{SAID}: {problem}')
    check = subprocess.run([sys.executable, str(ROOT / 'tests/run.py'), '--check'], cwd=ROOT,
                           capture_output=True, text=True)
    if check.returncode:
        problems.append(f'tests/map.toml: {check.stdout}{check.stderr}')
    for problem in problems:
        print(problem)
    if not problems:
        root = sizes.pop('AGENTS.md')
        print(f'agents_docs: AGENTS.md {root} bytes, {len(sizes)} area files, {sum(sizes.values())} bytes; '
              'the map covers every test')
    return 1 if problems else 0


if __name__ == '__main__':
    sys.exit(main())
