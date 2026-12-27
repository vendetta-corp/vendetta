#!/usr/bin/env python3
"""Builds the integration tests' programs into target/itest (`[before] itest`; tests/fixtures/build.py): every
default package's, with the `test-hooks` features, and the fake provisioner, in one build: built apart, that one
compiles our crates again.

On GitHub two jobs of nightly.yml build them, a part each, and the jobs that test take both:
  --part 1|2   only that part's programs: 1 those that between them have every dependency, so its cache
               serves both; 2 the rest
  --pack FILE  packs what was built
VENDETTA_ITEST_PARTS=DIR  takes the parts .github/scripts/fetch-programs puts there; without them, it builds."""

import argparse
import json
import os
import subprocess
import sys
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / 'target/itest'
FEATURES = [f'{package}/test-hooks' for package in
            ('vendetta', 'vendetta-provision-ssh', 'vendetta-dictation', 'vendetta-dictation-plugin')]
FIRST = ['vendetta', 'vendetta-tui', 'vendetta-tools', 'vendetta-dictation', 'vendetta-harness-omp']
# Longer than fetch-programs waits: it always says how it ended.
WAIT = 13 * 60


def packages():
    """The packages built, with their programs."""
    said = subprocess.run(['cargo', 'metadata', '--format-version', '1', '--no-deps', '--locked'], cwd=ROOT,
                          stdout=subprocess.PIPE, text=True, check=True)
    meta = json.loads(said.stdout)
    return {package['name']: [target['name'] for target in package['targets'] if 'bin' in target['kind']]
            for package in meta['packages']
            if package['id'] in meta['workspace_default_members'] or package['name'] == 'vendetta-provision-fake'}


def fetched(folder):
    """Whether another job's build is in target/itest now, once fetch-programs has said."""
    until = time.monotonic() + WAIT
    while not (folder / 'done').exists():
        if (folder / 'failed').exists() or time.monotonic() > until:
            print('itest_build: no programs from another job: building them here', flush=True)
            return False
        time.sleep(1)
    OUT.mkdir(parents=True, exist_ok=True)
    for part in sorted(folder.glob('*.tar.zst')):
        # -m: written now, so no source is newer.
        subprocess.run(['tar', '--zstd', '-xmf', str(part), '-C', str(OUT)], check=True)
        print(f'itest_build: took {part.name}, {part.stat().st_size / 1e6:.0f} MB')
    return True


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--part', type=int, choices=(1, 2))
    parser.add_argument('--pack', type=Path)
    options = parser.parse_args()
    parts = os.environ.get('VENDETTA_ITEST_PARTS')
    if parts and not options.part and fetched(Path(parts)):
        return
    built = packages()
    programs = [program for names in built.values() for program in names]
    assert set(FIRST) <= set(programs), f'gone from the workspace: {set(FIRST) - set(programs)}'
    if options.part:
        programs = [program for program in programs if (program in FIRST) == (options.part == 1)]
    # Every package is named in each part: which are decides the features of the crates they share.
    subprocess.run(['cargo', 'build', '--profile', 'itest', '--locked',
                    *[word for package in built for word in ('-p', package)],
                    *[word for program in programs for word in ('--bin', program)],
                    '--features', ','.join(FEATURES),
                    *(['--timings'] if options.part else [])], cwd=ROOT, check=True)
    if options.pack:
        subprocess.run(['tar', '--zstd', '-cf', str(options.pack.resolve()), '-C', str(OUT), *programs], check=True)
        print(f'itest_build: {len(programs)} programs, {options.pack.stat().st_size / 1e6:.0f} MB')


if __name__ == '__main__':
    try:
        main()
    except subprocess.CalledProcessError as error:
        sys.exit(error.returncode)
