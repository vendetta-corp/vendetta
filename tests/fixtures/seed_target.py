#!/usr/bin/env python3
"""tests/fixtures/seed_target.py CHECKOUT [--from SEED]: gives CHECKOUT, whose target/debug is
missing, a reflink copy of a warm checkout's, so its first build compiles only what differs.

The seed is the checkout of this repository whose target/debug was built at the fixed path
(tests/fixtures/fixed-root, which leaves target/debug/.fixed-root) and whose files differ least
from CHECKOUT's. Files equal in both take the seed's modification time, so cargo finds the units
built from them fresh, as it would in the seed; every other file keeps its newer one and rebuilds.
The copy holds the seed's cargo build lock, so it never catches a build half done. Prints what it
did; exits 0 when there is nothing to seed from."""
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


def warm(path):
    return (path / 'target/debug/.fixed-root').is_file() and (path / 'target/debug/build').is_dir()


def candidates(checkout):
    out = git(checkout, 'worktree', 'list', '--porcelain').decode()
    for line in out.splitlines():
        if line.startswith('worktree '):
            path = Path(line[len('worktree '):])
            if path.resolve() != checkout.resolve() and warm(path):
                yield path


def choose(checkout):
    best = None
    for path in candidates(checkout):
        try:
            names = differing(path, checkout)
        except subprocess.CalledProcessError:
            continue
        if names is None:
            continue
        built = (path / 'target/debug/.fixed-root').stat().st_mtime
        key = (len(names), -built)
        if best is None or key < best[0]:
            best = (key, path, names)
    return best and (best[1], best[2])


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
    if seed:
        names = differing(seed, checkout)
        if names is None or not (seed / 'target/debug/build').is_dir():
            sys.exit(f'{seed}: no warm target/debug at a commit this checkout knows')
    else:
        found = choose(checkout)
        if not found:
            print('no warm checkout to seed from: the first build starts cold')
            return 0
        seed, names = found
    started = time.monotonic()
    lock = seed / 'target/debug/.cargo-build-lock'
    with open(lock, 'a') as held:
        # A build holds this lock while it writes; wait for one to finish, at most ten minutes.
        deadline = time.monotonic() + 600
        while True:
            try:
                fcntl.flock(held, fcntl.LOCK_EX | fcntl.LOCK_NB)
                break
            except BlockingIOError:
                if time.monotonic() > deadline:
                    sys.exit(f'{seed}: a build held its target for ten minutes; not seeding')
                time.sleep(1)
        partial = target.with_name('debug.seeding')
        shutil.rmtree(partial, ignore_errors=True)
        subprocess.run(['cp', '-a', '--reflink=always', str(seed / 'target/debug'), str(partial)], check=True)
    partial.rename(target)
    copied = time.monotonic() - started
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
    print(f'seeded {target} from {seed} in {copied:.1f} s; {same} files share its times, {len(names)} differ')
    return 0


if __name__ == '__main__':
    sys.exit(main())
