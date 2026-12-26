#!/usr/bin/env python3
"""tests/fixtures/seed_target.py CHECKOUT [--from SEED]: gives CHECKOUT, whose target/debug is
missing, a reflink copy of a warm checkout's, so its first build compiles only what differs.

The seed is the warm checkout of this repository whose crates compiled at the fixed path
(tests/fixtures/rustc-wrapper, under tests/slot, leaves target/debug/.fixed-root) and whose files
differ least from CHECKOUT's, then the one that built the most. Files equal in both take the seed's
modification times, so cargo finds the units built from them fresh, as in the seed; every other
file is as if saved now and rebuilds, as does a unit that built in, or a build script that printed,
a path of the seed's checkout, or that includes a file outside its crate (cargo watches that one
where the seed has it).
The copy holds the seed's cargo build lock, so it never catches a build half done; a seed a build
holds is passed over for the next. Prints what it did; exits 0 when there is nothing to seed from.

Where our crates compile at the fixed path (bwrap on PATH, VENDETTA_FIXED_ROOT not 0) their
incremental caches come along, and a changed crate rebuilds quickly. Elsewhere (macOS) rustc refuses
caches made in another folder, so they stay behind and a changed crate compiles whole once. The copy
is a clone (`cp --reflink=always`; macOS `cp -c`, on one volume only): on a filesystem without (ext4), the first build
starts cold, unless VENDETTA_SEED_COPY=1 asks for a plain copy, the target's whole size written."""
import contextlib
import fcntl
import os
import re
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


FIXED = os.environ.get('VENDETTA_FIXED_ROOT') or \
    str(Path(os.environ.get('XDG_CACHE_HOME') or Path.home() / '.cache') / 'vendetta/checkout')


def fixed_here():
    """Whether tests/fixtures/rustc-wrapper compiles our crates at the fixed path here."""
    return FIXED != '0' and shutil.which('bwrap') is not None


def copy(entries, into):
    """Clones ENTRIES into INTO; a plain copy with VENDETTA_SEED_COPY=1. False when it cannot."""
    if os.environ.get('VENDETTA_SEED_COPY') == '1':
        argv = ['cp', '-a']
    elif sys.platform == 'darwin':
        argv = ['cp', '-a', '-c']
    else:
        argv = ['cp', '-a', '--reflink=always']
    done = subprocess.run([*argv, *entries, str(into)], capture_output=True, text=True)
    if done.returncode != 0:
        print(f'{" ".join(argv)} failed: {done.stderr.strip().splitlines()[-1] if done.stderr.strip() else done.returncode}')
    return done.returncode == 0


def warm(path):
    return (path / 'target/debug/build').is_dir()


def pathed(target, *roots):
    """Units in TARGET that built in a path under one of ROOTS through the environment
    (`env!("CARGO_MANIFEST_DIR")` in a test): cargo does not track that variable, so a copy of
    such a unit would go on reading the seed's checkout. So would one that includes a file outside its
    crate, which cargo's own record names by its whole path."""
    inside = [os.fsencode(root) + b'/' for root in roots]
    for record in target.glob('build/*/*/fingerprint/dep-*'):
        try:
            watched = record.read_bytes()
        except OSError:
            continue
        if any(root in watched for root in inside):
            yield record.parent.parent
    for depinfo in target.glob('build/*/*/out/*.d'):
        try:
            with open(depinfo, errors='surrogateescape') as file:
                # CARGO_MANIFEST_DIR, CARGO_BIN_EXE_*, CARGO_TARGET_TMPDIR; a dependency's OUT_DIR
                # (its build script's output, read as it compiles) names the seed's target too.
                values = [line.partition('=')[2].strip() for line in file if line.startswith('# env-dep:CARGO_')]
        except OSError:
            continue
        if any(value == root or f'{root}/' in value for value in values for root in roots):
            yield depinfo.parent.parent
    # What a build script printed (rerun-if-changed, rustc-env, link-search) stays as it was; cargo
    # moves only the script's own output folder in it.
    for printed in target.glob('build/*/*/run/stdout'):
        try:
            own = printed.with_name('root-output').read_text(errors='surrogateescape').strip()
            text = printed.read_text(errors='surrogateescape')
        except OSError:
            continue
        if own:
            text = text.replace(own, '')
        if any(re.search(re.escape(root) + r'(?![\w.-])', text) for root in roots):
            yield printed.parent.parent


def worktrees(checkout):
    out = git(checkout, 'worktree', 'list', '--porcelain').decode()
    return [Path(line[len('worktree '):]) for line in out.splitlines() if line.startswith('worktree ')]


def volume(path):
    return path.stat().st_dev


def reachable(seed, checkout):
    """Whether a copy from SEED to CHECKOUT can be a clone. Between macOS's volumes `cp -c` would copy
    the target's whole size without a word; Linux's `cp` fails there by itself."""
    return sys.platform != 'darwin' or os.environ.get('VENDETTA_SEED_COPY') == '1' or \
        volume(seed) == volume(checkout)


def candidates(checkout):
    for path in worktrees(checkout):
        if path.resolve() != checkout.resolve() and warm(path) and reachable(path, checkout):
            yield path


def renew(checkout, names):
    """Files NAMES as if saved now: in a checkout older than the seed's build cargo would take them for
    the seed's. Their folders too, as a build script may watch one: the nearest left, where they are gone."""
    changed = set()
    for name in names:
        path = checkout / name
        changed |= {path, next(folder for folder in path.parents if folder.is_dir())}
    for path in changed:
        with contextlib.suppress(OSError):
            os.utime(path, follow_symlinks=False)


def ranked(checkout):
    """Warm checkouts: those the rustc wrapper built in first, then those differing least from CHECKOUT,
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
    if seed:
        if not (seed / 'target/debug/build').is_dir():
            sys.exit(f'{seed}: no warm target/debug')
        if not reachable(seed, checkout):
            print(f'{seed} is on another volume: the first build starts cold')
            return 0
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
        left = STALE if fixed_here() else STALE | {'incremental'}
        entries = [str(entry) for entry in (seed / 'target/debug').iterdir() if entry.name not in left]
        if not copy(entries, partial):
            shutil.rmtree(partial, ignore_errors=True)
            print(f'{seed}: no clone of its target here (VENDETTA_SEED_COPY=1 copies it); the first build starts cold')
            return 0
    # They rebuild; at the fixed path rustc's incremental cache keeps that quick.
    # A seed that was seeded itself may still name the one before it.
    dropped = set(pathed(partial, str(seed), FIXED, *map(str, worktrees(checkout))))
    for unit in dropped:
        shutil.rmtree(unit)
    # Before the target is there: a seeding killed in between leaves no older file beside it.
    renew(checkout, names)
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
          f'{len(names)} differ, {len(dropped)} units naming its checkout rebuild')
    return 0


if __name__ == '__main__':
    sys.exit(main())
