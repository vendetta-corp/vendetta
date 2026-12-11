#!/usr/bin/env python3
"""A new worktree's target/debug is a reflink copy of a warm checkout's, valid at one fixed path.

tests/fixtures/seed_target.py copies the closest warm target into a checkout that has none,
leaving out our crates' test units built at another path and cargo's old-layout folders; files
equal in both take the seed's times, others keep theirs. A seed whose build lock is held is
passed over. tests/fixtures/fixed-root runs cargo's dev builds with the checkout at the fixed path
and installs, release-code profiles and `cargo run` bare; inside, tests/fixtures/rustc-wrapper
hands sccache the checkout's real paths and runs incremental compiles itself. Builds nothing.

Run: python3 tests/warm_worktrees.py
"""

import fcntl
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
SCRIPTS = ['tests/fixtures/fixed-root', 'tests/fixtures/rustc-wrapper', 'tests/fixtures/seed_target.py']
OLD = 1_000_000_000_000_000_000


def git(cwd, *args):
    return subprocess.run(['git', '-C', str(cwd), *args], capture_output=True, text=True, check=True).stdout


def unit(target, package, name, kind, built, sources):
    folder = target / 'build' / package / name
    (folder / 'fingerprint').mkdir(parents=True)
    (folder / 'fingerprint' / f'{kind}-{package}').write_text('')
    (folder / 'out').mkdir()
    (folder / 'out' / f'{package}-{name}.d').write_text(f'{built}/{package}-{name}.d: {sources}\n')


def warm(checkout, fixed, marked=True):
    target = checkout / 'target/debug'
    unit(target, 'ours', 'atfixed', 'test-lib', f'{fixed}/target/debug/build/ours/atfixed/out', 'src/a.rs')
    unit(target, 'ours', 'testelsewhere', 'test-lib', f'{checkout}/target/debug/build/ours/x/out', 'src/a.rs')
    unit(target, 'ours', 'libelsewhere', 'lib', f'{checkout}/target/debug/build/ours/y/out', 'src/a.rs')
    unit(target, 'dep', 'registry', 'test-lib', f'{checkout}/target/debug/build/dep/z/out', '/r/dep/src/lib.rs')
    (target / 'deps').mkdir()
    (target / '.cargo-build-lock').write_text('')
    if marked:
        (target / '.fixed-root').write_text('')
    for name in ('src/a.rs', 'src/b.rs'):
        os.utime(checkout / name, ns=(OLD, OLD))


def seed(checkout, env, *extra):
    done = subprocess.run([sys.executable, str(ROOT / 'tests/fixtures/seed_target.py'), str(checkout), *extra],
                          capture_output=True, text=True, env=env)
    assert done.returncode == 0, done.stderr
    return done.stdout


def inside(checkout, env, command):
    """`pwd` as tests/fixtures/fixed-root runs it for COMMAND (one word naming the command)."""
    return subprocess.run([str(checkout / 'tests/fixtures/fixed-root'), 'sh', '-c', 'pwd', command], cwd=checkout / 'src',
                          capture_output=True, text=True, env=env, check=True).stdout.strip()


def main():
    if not shutil.which('bwrap'):
        print('warm_worktrees: no bwrap, builds run bare; skipped')
        return 0
    with tempfile.TemporaryDirectory(prefix='warm-wt-') as temp:
        temp = Path(temp)
        fixed = temp / 'fixed'
        env = {**os.environ, 'VENDETTA_FIXED_ROOT': str(fixed)}
        env.pop('VENDETTA_FIXED_REAL', None)
        main = temp / 'main'
        (main / 'src').mkdir(parents=True)
        (main / 'src/a.rs').write_text('a\n')
        (main / 'src/b.rs').write_text('b\n')
        (main / '.gitignore').write_text('target/\n')
        for script in SCRIPTS:
            (main / script).parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(ROOT / script, main / script)
        git(temp, 'init', '-q', '-b', 'main', str(main))
        git(main, 'add', '.')
        git(main, '-c', 'user.name=t', '-c', 'user.email=t@t', 'commit', '-qm', 'one')
        near = temp / 'near'
        git(main, 'worktree', 'add', '-q', '--detach', str(near))
        far = temp / 'far'
        git(main, 'worktree', 'add', '-q', '-b', 'far', str(far))
        (far / 'src/b.rs').write_text('b2\n')
        git(far, '-c', 'user.name=t', '-c', 'user.email=t@t', 'commit', '-qam', 'two')
        warm(near, fixed)
        warm(far, fixed)

        # The closest warm checkout seeds a new one; its equal files take the seed's times.
        new = temp / 'new'
        git(main, 'worktree', 'add', '-q', '--detach', str(new))
        out = seed(new, env)
        assert f'from {near}' in out, out
        build = new / 'target/debug/build'
        assert sorted(path.name for path in build.glob('*/*')) == ['atfixed', 'libelsewhere', 'registry'], \
            sorted(path.name for path in build.glob('*/*'))
        assert not (new / 'target/debug/deps').exists()
        assert (new / 'src/a.rs').stat().st_mtime_ns == OLD
        assert 'exists: not seeding' in seed(new, env)

        # With the closest one's target busy, the next one seeds; the file it differs in keeps its time.
        other = temp / 'other'
        git(main, 'worktree', 'add', '-q', '--detach', str(other))
        # (`new`, seeded from it, is as close.)
        with open(near / 'target/debug/.cargo-build-lock', 'a') as one, \
                open(new / 'target/debug/.cargo-build-lock', 'a') as two:
            fcntl.flock(one, fcntl.LOCK_EX)
            fcntl.flock(two, fcntl.LOCK_EX)
            out = seed(other, env)
        assert f'from {far}' in out, out
        assert (other / 'src/a.rs').stat().st_mtime_ns == OLD
        assert (other / 'src/b.rs').stat().st_mtime_ns != OLD

        # Cargo's dev builds run at the fixed path; installs, release code and `cargo run` bare.
        real = str(new / 'src')
        for command, expected in [('cargo check -p ours', f'{fixed}/src'), ('tests/rust-tests --gate', f'{fixed}/src'),
                                  ('./install.sh', real), ('cargo build --profile itest', real),
                                  ('cargo build --release', real), ('cargo run -p ours', real)]:
            got = inside(new, env, command)
            assert got == expected, (command, got)
        assert inside(new, {**env, 'VENDETTA_FIXED_ROOT': '0'}, 'cargo check') == real

        # Inside, sccache gets the real paths; incremental compiles skip it.
        show = temp / 'show'
        show.write_text('#!/bin/sh\necho "$PWD|$*|$OUT_DIR"\n')
        show.chmod(0o755)
        wrapper = 'cd .. && OUT_DIR=$VENDETTA_FIXED_ROOT/target/o $RUSTC_WRAPPER rustc --out-dir $VENDETTA_FIXED_ROOT/target/d'
        got = subprocess.run([str(new / 'tests/fixtures/fixed-root'), 'sh', '-c', wrapper, 'cargo'], cwd=new / 'src',
                             capture_output=True, text=True, env={**env, 'RUSTC_WRAPPER': str(show)}, check=True).stdout
        assert got.strip() == f'{new}|rustc --out-dir {new}/target/d|{new}/target/o', got
        got = subprocess.run([str(new / 'tests/fixtures/fixed-root'), 'sh', '-c', '$RUSTC_WRAPPER echo -C incremental=$PWD/i',
                              'cargo'], cwd=new, capture_output=True, text=True,
                             env={**env, 'RUSTC_WRAPPER': str(show)}, check=True).stdout
        assert got.strip() == f'-C incremental={fixed}/i', got
    print('warm_worktrees: ok')
    return 0


if __name__ == '__main__':
    sys.exit(main())
