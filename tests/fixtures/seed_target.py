#!/usr/bin/env python3
"""tests/fixtures/seed_target.py CHECKOUT [--from SEED]: gives CHECKOUT, whose target/debug is
missing, a reflink copy of a warm checkout's, so its first build compiles only what differs.

Builds through tests/slot run at one fixed path (tests/fixtures/fixed-root), so what one checkout
built is right in another: its incremental caches, and the paths test binaries read fixtures from.
Our crates' test units built elsewhere (before fixed-root, or bare) are left out of the copy and
rebuild. The seed is a warm checkout of this repository that fixed-root has built in
(target/debug/.fixed-root), whose files differ least from CHECKOUT's, and that built the most. Files equal in both take
the seed's modification times, so cargo finds the units built from them fresh, as in the seed;
every other file keeps its newer time and rebuilds. The copy holds the seed's cargo build lock, so
it never catches a build half done; a seed a build holds is passed over for the next. Prints what
it did; exits 0 when there is nothing to seed from."""
import fcntl
import os
import shutil
import subprocess
import sys
import time
from pathlib import Path


def git(cwd, *args):
    return subprocess.run(['git', '-C', str(cwd), *args], capture_output=True, check=True).stdout


def lines(out):
    return [line for line in out.decode(errors='surrogateescape').split('\0') if line]


def dirty(checkout):
    """Files that differ from HEAD in the checkout: changed, staged, untracked."""
    names = set()
    for entry in lines(git(checkout, 'status', '--porcelain=v1', '-z', '--untracked-files=all')):
        if len(entry) > 3 and entry[2] == ' ':
            names.add(entry[3:])
        else:
            names.add(entry)  # the source of a rename
    return names


def head(checkout):
    return git(checkout, 'rev-parse', 'HEAD').decode().strip()


def differing(seed, checkout):
    """Paths whose contents may differ between the two checkouts."""
    try:
        between = set(lines(git(checkout, 'diff', '--name-only', '-z', '--no-renames', head(seed), head(checkout))))
    except subprocess.CalledProcessError:
        return None  # the seed's commit is unknown here
    return between | dirty(seed) | dirty(checkout)


FIXED = Path(os.environ.get('VENDETTA_FIXED_ROOT') or
             Path(os.environ.get('XDG_CACHE_HOME') or Path.home() / '.cache') / 'vendetta/checkout')


def warm(path):
    return (path / 'target/debug/build').is_dir()


def elsewhere(target):
    """Test units of our crates in TARGET built at another path than the fixed one: their test code
    reads fixtures at the CARGO_MANIFEST_DIR built in. The output path opening each unit's dep-info
    names where it was built; only our crates' sources are relative there. Libraries and binaries
    built elsewhere stay: outside tests nothing reads a path built in."""
    for depinfo in target.glob('build/*/*/out/*.d'):
        unit = depinfo.parent.parent
        try:
            with open(depinfo, errors='surrogateescape') as file:
                built, _, sources = file.readline().partition(': ')
            test = any(entry.name.startswith('test-') for entry in (unit / 'fingerprint').iterdir())
        except OSError:
            continue
        ours = any(not source.startswith('/') for source in sources.split())
        if test and ours and not built.startswith(f'{FIXED}/'):
            yield unit


def candidates(checkout):
    out = git(checkout, 'worktree', 'list', '--porcelain').decode()
    for line in out.splitlines():
        if line.startswith('worktree '):
            path = Path(line[len('worktree '):])
            if path.resolve() != checkout.resolve() and warm(path):
                yield path


def ranked(checkout):
    """Warm checkouts: those fixed-root built in first, then those differing least from CHECKOUT,
    then those that built the most."""
    found = []
    for path in candidates(checkout):
        try:
            names = differing(path, checkout)
        except subprocess.CalledProcessError:
            continue
        if names is not None:
            marker = path / 'target/debug/.fixed-root'
            built = marker.stat().st_mtime if marker.exists() else 0
            units = sum(1 for _ in (path / 'target/debug/build').glob('*/*'))
            found.append(((not built, len(names), -units), path))
    return [path for _, path in sorted(found)]


def take(seeds):
    """The first seed whose target no build is writing, holding its cargo build lock; with every
    one busy, the first once its build ends (at most ten minutes)."""
    for wait in (False, True):
        for seed in seeds[:1] if wait else seeds:
            held = open(seed / 'target/debug/.cargo-build-lock', 'a')
            deadline = time.monotonic() + (600 if wait else 0)
            while True:
                try:
                    fcntl.flock(held, fcntl.LOCK_EX | fcntl.LOCK_NB)
                    return seed, held
                except BlockingIOError:
                    if time.monotonic() >= deadline:
                        break
                    time.sleep(1)
            held.close()
    return None, None


# Left behind by cargo before 1.100's build-dir layout; nothing reads them now.
STALE = {'.fingerprint', 'deps'}


def main():
    argv = sys.argv[1:]
    seed = None
    if '--from' in argv:
        at = argv.index('--from')
        seed = Path(argv[at + 1]).resolve()
        del argv[at:at + 2]
    if len(argv) != 1:
        sys.exit(__doc__)
    checkout = Path(argv[0]).resolve()
    target = checkout / 'target/debug'
    target.parent.mkdir(exist_ok=True)
    # One seeding at a time per checkout: two builds starting together both find no target.
    guard = open(target.parent / '.seeding-lock', 'a')
    fcntl.flock(guard, fcntl.LOCK_EX)
    if target.exists():
        print(f'{target} exists: not seeding')
        return 0
    if os.environ.get('VENDETTA_FIXED_ROOT') == '0' or not shutil.which('bwrap'):
        print('builds run bare (VENDETTA_FIXED_ROOT=0 or no bwrap): not seeding')
        return 0
    if seed:
        if not (seed / 'target/debug/build').is_dir():
            sys.exit(f'{seed}: no warm target/debug')
        seeds = [seed]
    else:
        seeds = ranked(checkout)
        if not seeds:
            print('no warm checkout to seed from: the first build starts cold')
            return 0
    started = time.monotonic()
    seed, held = take(seeds)
    if not seed:
        print(f'{seeds[0]}: a build held its target for ten minutes; the first build starts cold')
        return 0
    with held:
        # Under the lock: the copy and the files it was built from are the same state.
        names = differing(seed, checkout)
        if names is None:
            sys.exit(f'{seed}: its commit is unknown here')
        partial = target.with_name('debug.seeding')
        shutil.rmtree(partial, ignore_errors=True)
        partial.mkdir()
        entries = [str(entry) for entry in (seed / 'target/debug').iterdir() if entry.name not in STALE]
        subprocess.run(['cp', '-a', '--reflink=always', *entries, str(partial)], check=True)
    dropped = set(elsewhere(partial))
    for unit in dropped:
        shutil.rmtree(unit)
    partial.rename(target)
    copied = time.monotonic() - started
    # Read after the copy: a file the seed changes since has a newer time, and only rebuilds.
    same = 0
    for name in lines(git(checkout, 'ls-files', '-z')):
        if name in names:
            continue
        try:
            stat = os.stat(seed / name, follow_symlinks=False)
            os.utime(checkout / name, ns=(stat.st_atime_ns, stat.st_mtime_ns), follow_symlinks=False)
            same += 1
        except OSError:
            pass
    # git's index noted the old times: refresh it so `git status` stays quick.
    subprocess.run(['git', '-C', str(checkout), 'update-index', '-q', '--refresh'], capture_output=True)
    print(f'seeded {target} from {seed} in {copied:.1f} s; {same} files share its times, '
          f'{len(names)} differ, {len(dropped)} test units built elsewhere left out')
    return 0


if __name__ == '__main__':
    sys.exit(main())
