#!/usr/bin/env python3
"""A new worktree's target/debug is a reflink copy of a warm checkout's, valid at one fixed path.

tests/fixtures/seed_target.py copies the closest warm target into a checkout that has none,
leaving out cargo's old-layout folders and the units that built the seed's path in (cargo does not
track CARGO_MANIFEST_DIR), whose build script printed it or that include a file outside their crate; files equal in both take the seed's times,
others are as if saved now. A seed whose build lock is held is passed over. tests/fixtures/rustc-wrapper compiles our
crates (incremental) with the checkout at the fixed path, the environment's real paths kept and the
dep-info turned back to them, and hands everything else to sccache, a dependency whose build-script
output is in a checkout with that checkout's path read as the fixed one.

A small cargo project, really built: a seeded checkout compiles nothing its files share with the
seed, and what runs in it always has its own files' contents, even in one older than the seed's build.

Without bwrap (macOS) the copy leaves the incremental caches out, and tests/slot leaves no
`.fixed-root` mark, as the wrapper compiles in place there; where the clone fails (no reflinks) the first build starts cold, nothing
half copied left behind, unless VENDETTA_SEED_COPY=1 asks for a plain copy.

Run: python3 tests/warm_worktrees.py
"""

import fcntl
import json
import os
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
SCRIPTS = ['tests/fixtures/rustc-wrapper', 'tests/fixtures/crate_cache.py', 'tests/fixtures/seed_target.py']
OLD = 1_000_000_000_000_000_000
# A stand-in compiler: where it ran, with what, and a dep-info naming its working folder.
RUSTC = r'''#!/bin/sh
out=
prev=
for a in "$@"; do [ "$prev" = --out-dir ] && out=$a; prev=$a; done
printf '%s|%s|%s\n' "$PWD" "$*" "$CARGO_MANIFEST_DIR" > "$LOG"
[ -n "$out" ] && printf '%s/x.d: %s/src/a.rs src/a.rs\n' "$out" "$PWD" > "$out/x.d"
exit 3
'''


def git(cwd, *args):
    return subprocess.run(['git', '-C', str(cwd), *args], capture_output=True, text=True, check=True).stdout


def warm(checkout, marked=True):
    target = checkout / 'target/debug'
    # A unit that built its checkout's path in rebuilds in the copy; a dependency's own does not.
    for unit, value in (('one', f'{checkout}/crates/ours'), ('two', '/registry/dep'), ('three', None),
                        ('four', f'{checkout}/target/debug/build/dep/out')):
        (target / 'build/ours' / unit / 'fingerprint').mkdir(parents=True)
        (target / 'build/ours' / unit / 'out').mkdir()
        if value:
            name = 'OUT_DIR' if unit == 'four' else 'CARGO_MANIFEST_DIR'
            (target / 'build/ours' / unit / 'out/x.d').write_text(f'x: src/a.rs\n\n# env-dep:{name}={value}\n')
    # A build script that printed the checkout's path runs anew; its own output folder is moved by cargo.
    for unit, printed in (('five', '/target/debug/build/ours/five/out'), ('six', '/input.txt')):
        run = target / 'build/ours' / unit / 'run'
        run.mkdir(parents=True)
        (run / 'root-output').write_text(f'{checkout}/target/debug/build/ours/{unit}/out')
        (run / 'stdout').write_text(f'cargo::rerun-if-changed={checkout}{printed}\n')
    # Cargo names a file outside the crate by its whole path: the seed's, or that of the seed's own seed.
    for unit, watched in (('seven', checkout), ('eight', checkout.parent / 'main'), ('nine', Path('/registry'))):
        record = target / 'build/ours' / unit / 'fingerprint/dep-lib-ours'
        record.parent.mkdir(parents=True)
        record.write_bytes(b'\1\0' + bytes(watched / 'texts/a.txt') + b'\0')
    (target / 'incremental').mkdir()
    (target / 'deps').mkdir()
    (target / '.cargo-build-lock').write_text('')
    if marked:
        (target / '.fixed-root').write_text('')
    for name in ('src/a.rs', 'src/b.rs'):
        os.utime(checkout / name, ns=(OLD, OLD))


# With bwrap (a stand-in one on PATH) seed_target.py takes the incremental caches along; without, not.
PATHS = {}


CLONES = [True]


def clones(folder):
    """Whether FOLDER's filesystem makes reflink copies (btrfs, XFS; not ext4 or tmpfs)."""
    source = folder / '.clone-probe'
    source.write_text('x')
    flag = '-c' if sys.platform == 'darwin' else '--reflink=always'
    done = subprocess.run(['cp', flag, str(source), str(source) + '.copy'], capture_output=True)
    return done.returncode == 0


def seed(checkout, *extra, path='bwrap', **more):
    # Where the temp folder cannot clone, a plain copy stands in for the clone the test means.
    if path != 'noclone' and not CLONES[0]:
        more.setdefault('VENDETTA_SEED_COPY', '1')
    done = subprocess.run([sys.executable, str(ROOT / 'tests/fixtures/seed_target.py'), str(checkout), *extra],
                          capture_output=True, text=True, env={**os.environ, 'PATH': PATHS.get(path, os.environ['PATH']), **more})
    assert done.returncode == 0, done.stderr
    return done.stdout


def paths(temp):
    """PATHs for seed(): `bwrap` with a stand-in bwrap; `none` with none; `noclone` with none and a
    cp that cannot clone, as on ext4."""
    sys.path.insert(0, str(ROOT / 'tests'))
    from portable_tools import stub_path
    bare = stub_path(temp / 'bare')
    stand_in = temp / 'stand-in'
    stand_in.mkdir()
    (stand_in / 'bwrap').write_text('#!/bin/sh\nexit 1\n')
    (stand_in / 'bwrap').chmod(0o755)
    noclone = temp / 'noclone'
    noclone.mkdir()
    (noclone / 'cp').write_text('#!/bin/sh\nfor a in "$@"; do case $a in --reflink*|-c) '
                                'echo "cp: cannot clone" >&2; exit 1 ;; esac; done\n'
                                f'exec {shutil.which("cp")} "$@"\n')
    (noclone / 'cp').chmod(0o755)
    PATHS.update(bwrap=f'{stand_in}:{bare}', none=bare, noclone=f'{noclone}:{stand_in}:{bare}')


# A project whose two programs print what each kind of input held when they were built.
CRATE = '[package]\nname = "{}"\nversion = "0.1.0"\nedition = "2021"\n'
WATCH = ('fn main() {\n    let input = %s;\n    println!("cargo::rerun-if-changed={input}");\n'
         '    println!("cargo::rustc-env=WATCHED={}", std::fs::read_to_string(input).unwrap());\n}\n')
PROJECT = {
    'Cargo.toml': '[workspace]\nmembers = ["app", "beside", "dep", "other"]\nresolver = "2"\n',
    'dep/Cargo.toml': CRATE.format('dep'),
    'dep/src/lib.rs': 'pub fn source() -> &\'static str { "one" }\n',
    # `app` names the checkout: its build script's input and a text, both outside its folder.
    'app/Cargo.toml': CRATE.format('app') + '[dependencies]\ndep = { path = "../dep" }\n',
    'app/build.rs': WATCH % 'std::fs::canonicalize("../texts/watched.txt").unwrap().display().to_string()',
    'app/src/main.rs': 'fn main() {\n    println!("{} {} {} {}", dep::source(), env!("WATCHED"), include_str!("near.txt"),\n'
                       '        include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../texts/far.txt")));\n}\n',
    'app/src/near.txt': 'one',
    'texts/watched.txt': 'one',
    'texts/far.txt': 'one',
    # `beside` includes a text outside its folder as most code does; rustc names no whole path for it.
    'beside/Cargo.toml': CRATE.format('beside'),
    'beside/src/main.rs': 'fn main() { println!("{}", include_str!("../../texts/beside.txt")); }\n',
    'texts/beside.txt': 'one',
    'other/Cargo.toml': CRATE.format('other'),
    'other/build.rs': WATCH % '"watched.txt"',
    'other/src/main.rs': 'fn main() { println!("{} {}", env!("WATCHED"), include_str!("near.txt")); }\n',
    'other/watched.txt': 'one',
    'other/src/near.txt': 'one',
}
# The inputs, in the order the programs print them.
INPUTS = ['dep/src/lib.rs', 'texts/watched.txt', 'app/src/near.txt', 'texts/far.txt', 'other/watched.txt',
          'other/src/near.txt', 'texts/beside.txt']


def check_builds(temp):
    """What runs in a seeded checkout is built from its own files, and what is equal is not built again."""
    if not shutil.which('cargo'):
        print('warm_worktrees: no cargo, its builds skipped')
        return
    main = temp / 'project'
    for name, text in PROJECT.items():
        (main / name).parent.mkdir(parents=True, exist_ok=True)
        (main / name).write_text(text)
    for script in SCRIPTS:
        (main / script).parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(ROOT / script, main / script)
    (main / '.gitignore').write_text('target/\n')
    fixed = str(temp / 'project-fixed')
    env = {**os.environ, 'RUSTC_WRAPPER': str(main / 'tests/fixtures/rustc-wrapper'), 'VENDETTA_SCCACHE': '',
           'VENDETTA_SCCACHE_PORT': '', 'VENDETTA_FIXED_ROOT': fixed, 'CARGO_INCREMENTAL': '1',
           'VENDETTA_CRATE_CACHE_DIR': str(temp / 'project-cache'), 'VENDETTA_CRATE_CACHE_FREE': '0'}
    for name in ('CARGO_TARGET_DIR', 'CARGO_BUILD_TARGET_DIR', 'CARGO_BUILD_BUILD_DIR', 'WATCHED', 'OUT_DIR'):
        env.pop(name, None)

    def cargo(checkout, *args):
        done = subprocess.run(['cargo', *args, '--offline'], cwd=checkout, env=env, capture_output=True, text=True,
                              timeout=300)
        assert done.returncode == 0, done.stderr
        return done.stdout

    def built(checkout):
        """The crates cargo compiled anew, and what the programs print."""
        units = [json.loads(line) for line in cargo(checkout, 'build', '--message-format=json').splitlines()]
        said = []
        for name in ('app', 'other', 'beside'):
            said += subprocess.run([str(checkout / 'target/debug' / name)], capture_output=True, text=True,
                                   check=True).stdout.split()
        return {unit['target']['name'] for unit in units if unit.get('fresh') is False}, said

    def aged(checkout):
        """Its files and folders as made an hour ago, before the seed was built."""
        then = time.time() - 3600
        for name in git(checkout, 'ls-files', '-z').split('\0')[:-1]:
            for path in (checkout / name, (checkout / name).parent):
                os.utime(path, (then, then))

    def change(checkout, name):
        path = checkout / name
        path.write_text(path.read_text().replace('one', 'two'))

    cargo(main, 'generate-lockfile')
    git(temp, 'init', '-q', '-b', 'main', str(main))
    git(main, 'add', '.')
    git(main, '-c', 'user.name=t', '-c', 'user.email=t@t', 'commit', '-qm', 'one')
    aged(main)
    _, said = built(main)
    assert said == ['one'] * len(INPUTS), said

    # Equal files: only the crates that name the checkout are built again.
    same = temp / 'same'
    git(main, 'worktree', 'add', '-q', '--detach', str(same))
    seed(same, '--from', str(main), path=None, VENDETTA_FIXED_ROOT=fixed)
    again, said = built(same)
    assert said == ['one'] * len(INPUTS), said
    assert again == {'app', 'beside'}, again
    # Each input edited there is in what runs next.
    for at, name in enumerate(INPUTS):
        change(same, name)
        _, said = built(same)
        assert said == ['two'] * (at + 1) + ['one'] * (len(INPUTS) - at - 1), (name, said)

    # Each input different in a checkout older than the seed's build, committed or not.
    for at, name in enumerate(INPUTS):
        old = temp / f'old-{at}'
        git(main, 'worktree', 'add', '-q', '--detach', str(old))
        change(old, name)
        if at % 2:
            git(old, '-c', 'user.name=t', '-c', 'user.email=t@t', 'commit', '-qam', 'two')
        aged(old)
        seed(old, '--from', str(main), path=None, VENDETTA_FIXED_ROOT=fixed)
        _, said = built(old)
        assert said == ['two' if other == at else 'one' for other in range(len(INPUTS))], (name, said)
    print('warm_worktrees: what runs in a seeded checkout is built from its own files')


def check_folders(temp):
    """A file whose folder is gone makes the nearest one left new; a seed on another volume is passed over."""
    sys.path.insert(0, str(ROOT / 'tests/fixtures'))
    import seed_target
    checkout = temp / 'folders'
    (checkout / 'a').mkdir(parents=True)
    for path in (checkout / 'a', checkout):
        os.utime(path, ns=(OLD, OLD))
    seed_target.renew(checkout, {'a/gone/deep/file.txt'})
    assert (checkout / 'a').stat().st_mtime_ns != OLD and checkout.stat().st_mtime_ns == OLD
    seed_target.volume = lambda path: path.name
    other = temp / 'elsewhere'
    assert seed_target.reachable(other, other)
    assert seed_target.reachable(other, checkout) == (sys.platform != 'darwin')


def main():
    with tempfile.TemporaryDirectory(prefix='warm-wt-') as temp:
        temp = Path(temp).resolve()  # macOS: git and cargo name the real path
        CLONES[0] = clones(temp)
        paths(temp)
        check_builds(temp)
        check_folders(temp)
        main = temp / 'main'
        (main / 'src').mkdir(parents=True)
        (main / 'src/a.rs').write_text('a\n')
        (main / 'src/b.rs').write_text('b\n')
        (main / 'Cargo.lock').write_text('')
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
        warm(near)
        warm(far)

        # The closest warm checkout seeds a new one; its equal files take the seed's times.
        new = temp / 'new'
        git(main, 'worktree', 'add', '-q', '--detach', str(new))
        out = seed(new)
        assert f'from {near}' in out, out
        assert sorted(path.name for path in (new / 'target/debug/build').glob('*/*')) == \
            ['five', 'four', 'nine', 'three', 'two']
        assert not (new / 'target/debug/deps').exists()
        assert (new / 'target/debug/incremental').exists()
        assert (new / 'src/a.rs').stat().st_mtime_ns == OLD
        assert 'exists: not seeding' in seed(new)

        # With the closest ones' targets busy (`new` is as close), the next one seeds; the file it
        # differs in keeps its time.
        other = temp / 'other'
        git(main, 'worktree', 'add', '-q', '--detach', str(other))
        with open(near / 'target/debug/.cargo-build-lock', 'a') as one, \
                open(new / 'target/debug/.cargo-build-lock', 'a') as two:
            fcntl.flock(one, fcntl.LOCK_EX)
            fcntl.flock(two, fcntl.LOCK_EX)
            out = seed(other)
        assert f'from {far}' in out, out
        assert (other / 'src/a.rs').stat().st_mtime_ns == OLD
        assert (other / 'src/b.rs').stat().st_mtime_ns != OLD

        # Without bwrap the incremental caches stay behind; a clone that fails leaves the checkout cold and clean;
        # VENDETTA_SEED_COPY=1 copies.
        cold = temp / 'cold'
        git(main, 'worktree', 'add', '-q', '--detach', str(cold))
        plain = temp / 'plain'
        git(main, 'worktree', 'add', '-q', '--detach', str(plain))
        assert 'seeded' in seed(plain, path='none')
        assert (plain / 'target/debug/build').is_dir() and not (plain / 'target/debug/incremental').exists()
        assert 'starts cold' in seed(cold, path='noclone')
        assert sorted(path.name for path in (cold / 'target').iterdir()) == ['.seeding-lock'], \
            list((cold / 'target').iterdir())
        assert 'seeded' in seed(cold, path='noclone', VENDETTA_SEED_COPY='1')
        assert (cold / 'target/debug/build').is_dir()

        # tests/slot marks a target built at the fixed path only where bwrap is.
        for path, marked in (('none', False), ('bwrap', True)):
            done = subprocess.run([str(ROOT / 'tests/slot'), 'true'], cwd=cold, capture_output=True, text=True,
                                  env={**os.environ, 'PATH': PATHS[path], 'VENDETTA_SLICE': '0', 'RUSTC_WRAPPER': 'true',
                                       'VENDETTA_SLOT_LOCKS': str(temp / 'locks')}, timeout=60)
            assert done.returncode == 0, done.stderr
            assert (cold / 'target/debug/.fixed-root').exists() == marked, (path, marked)

        # The wrapper: our crates compile at the fixed path, everything else goes to sccache.
        if not shutil.which('bwrap'):
            print('warm_worktrees: no bwrap, the wrapper compiles in place; its checks skipped')
            return 0
        fixed = temp / 'fixed'
        log = temp / 'log'
        rustc = temp / 'rustc'
        rustc.write_text(RUSTC)
        rustc.chmod(0o755)
        sccache = temp / 'sccache'
        sccache.write_text('#!/bin/sh\necho "sccache $*" > "$LOG"\n')
        sccache.chmod(0o755)
        out_dir = new / 'target/debug/build/ours/one/out'
        out_dir.mkdir(parents=True, exist_ok=True)
        env = {**os.environ, 'VENDETTA_FIXED_ROOT': str(fixed), 'VENDETTA_SCCACHE': str(sccache),
               'VENDETTA_SCCACHE_PORT': '', 'LOG': str(log), 'CARGO_MANIFEST_DIR': str(new)}
        wrapper = str(new / 'tests/fixtures/rustc-wrapper')
        sibling = f'{new}-wt/lib.rlib'

        def wrap(*args, cwd=new, **more):
            return subprocess.run([wrapper, str(rustc), *args], cwd=cwd, env={**env, **more}, capture_output=True,
                                  text=True)

        done = wrap('src/a.rs', '-C', f'incremental={new}/target/debug/incremental', '--out-dir', str(out_dir),
                    '--extern', f'dep={new}/target/debug/build/dep/x/out/libdep.rlib', '--extern', f'other={sibling}')
        assert done.returncode == 3, done
        pwd, args, manifest = log.read_text().strip().split('|')
        assert pwd == str(fixed), pwd
        assert args == (f'src/a.rs -C incremental={fixed}/target/debug/incremental --out-dir {fixed}/target/debug/build/'
                        f'ours/one/out --extern dep={fixed}/target/debug/build/dep/x/out/libdep.rlib --extern '
                        f'other={sibling}'), args
        assert manifest == str(new), manifest
        assert (out_dir / 'x.d').read_text() == f'{out_dir}/x.d: {new}/src/a.rs src/a.rs\n', (out_dir / 'x.d').read_text()

        done = wrap('--crate-name', 'dep', '--out-dir', str(out_dir))
        assert done.returncode == 0 and log.read_text() == f'sccache {rustc} --crate-name dep --out-dir {out_dir}\n'
        # A dependency's build-script output in a checkout reads as the fixed path; one elsewhere does not.
        built = f'{new}/target/debug/build/dep/x/out'
        done = wrap('--crate-name', 'dep', '--out-dir', str(out_dir), OUT_DIR=built)
        assert log.read_text() == (f'sccache {rustc} --crate-name dep --out-dir {out_dir} '
                                   f'--remap-path-prefix={new}={fixed}\n'), log.read_text()
        done = wrap('--crate-name', 'dep', '--out-dir', str(out_dir), OUT_DIR=f'{temp}/target/debug/out')
        assert log.read_text() == f'sccache {rustc} --crate-name dep --out-dir {out_dir}\n', log.read_text()
        # Outside a checkout, and with the fixed path off, our crates compile in place.
        for cwd, more in [(temp, {}), (new, {'VENDETTA_FIXED_ROOT': '0'})]:
            wrap('-C', 'incremental=i', cwd=cwd, **more)
            assert log.read_text().split('|')[0] == str(cwd), (cwd, log.read_text())
    print('warm_worktrees: ok')
    return 0


if __name__ == '__main__':
    sys.exit(main())
