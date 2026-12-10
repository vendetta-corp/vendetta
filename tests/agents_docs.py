#!/usr/bin/env python3
"""Agent instructions stay small: the root `AGENTS.md` under 10 KB (Codex reads at most 32 KiB of
instructions, the owner's global file included), each area file (`AGENTS.md`, `CLAUDE.md` below
the root, every `docs/dev/*.md`) under 12 KB; and `tests/map.toml` names every test, with globs
that match files (`tests/run.py --check`). Builds nothing."""

import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
ROOT_LIMIT = 10 * 1024
AREA_LIMIT = 12 * 1024


def main():
    problems = []
    size = (ROOT / 'AGENTS.md').stat().st_size
    if size >= ROOT_LIMIT:
        problems.append(f"AGENTS.md is {size} bytes, over {ROOT_LIMIT}: move area rules into the area's file")
    listed = subprocess.run(['git', 'ls-files', '--cached', '--others', '--exclude-standard'], cwd=ROOT,
                            check=True, capture_output=True, text=True).stdout.split('\n')
    areas = {path for path in listed if '/' in path and path.rsplit('/', 1)[-1] in ('AGENTS.md', 'CLAUDE.md')}
    areas |= {f'docs/dev/{path.name}' for path in (ROOT / 'docs/dev').iterdir() if path.is_file()}
    for path in sorted(areas):
        if (ROOT / path).is_file() and (area := (ROOT / path).stat().st_size) >= AREA_LIMIT:
            problems.append(f'{path} is {area} bytes, over {AREA_LIMIT}: split the area')
    check = subprocess.run([sys.executable, str(ROOT / 'tests/run.py'), '--check'], cwd=ROOT,
                           capture_output=True, text=True)
    if check.returncode:
        problems.append(f'tests/map.toml: {check.stdout}{check.stderr}')
    for problem in problems:
        print(problem)
    if not problems:
        print(f'agents_docs: AGENTS.md {size} bytes, {len(areas)} area files under {AREA_LIMIT} bytes, '
              'the map covers every test')
    return 1 if problems else 0


if __name__ == '__main__':
    sys.exit(main())
