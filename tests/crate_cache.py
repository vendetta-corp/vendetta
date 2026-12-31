#!/usr/bin/env python3
"""tests/fixtures/crate_cache.py shares our crates' compiles between checkouts.

Two checkouts of a two-crate project, compiled with the real rustc through
tests/fixtures/rustc-wrapper:
- a check or build the other checkout already made is copied, with its warning and its dep-info
  naming this checkout's files, rustc never run; a copied test binary runs;
- an edited file, a changed variable the crate read, or a changed crate it links compiles again,
  a third-party one built to other bytes too;
- a variable naming the checkout (CARGO_MANIFEST_DIR) is any checkout's in a check, and this
  checkout's own in a build;
- a compile whose source was edited while it ran is not kept;
- a compile another checkout holds the lock of waits for it and copies its result;
- past its size or short of free disk, entries go;
- with VENDETTA_CRATE_CACHE=0 nothing is kept;
- behind a rustup proxy, the compiler is the toolchain the proxy runs, not the proxy.
Without bwrap or rustc the checks are skipped.

Run: python3 tests/crate_cache.py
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
LIB = 'pub fn answer() -> u32 { let unused = 1; option_env!("CC_TEST").map_or(41, |_| 42) }\n'
APP = 'pub fn twice() -> u32 { dep::answer() * 2 }\n#[test]\nfn doubles() { assert_eq!(twice(), 82); }\n'
HOME = 'pub fn home() -> &\'static str { env!("CARGO_MANIFEST_DIR") }\n'
USES = 'pub fn uses() -> u32 { reg::seven() }\n'


def checkout(path):
    for script in ('tests/fixtures/rustc-wrapper', 'tests/fixtures/crate_cache.py'):
        (path / script).parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(ROOT / script, path / script)
    (path / 'Cargo.lock').write_text('')
    for name, text in (('dep', LIB), ('app', APP), ('home', HOME), ('uses', USES)):
        (path / name / 'src').mkdir(parents=True)
        (path / name / 'src/lib.rs').write_text(text)


def main():
    if not shutil.which('bwrap') or not shutil.which('rustc'):
        print('crate_cache: no bwrap or rustc, skipped')
        return 0
    with tempfile.TemporaryDirectory() as tmp:
        temp = Path(tmp)
        store = temp / 'store'
        a, b = temp / 'a', temp / 'b'
        for path in (a, b):
            checkout(path)
        cargo = temp / 'cargo'
        registry = cargo / 'registry/src/index/reg/src/lib.rs'
        registry.parent.mkdir(parents=True)
        registry.write_text('pub fn seven() -> u32 { 7 }\n')
        env = {**os.environ, 'VENDETTA_FIXED_ROOT': str(temp / 'fixed'), 'VENDETTA_CRATE_CACHE_DIR': str(store),
               'CARGO_HOME': str(cargo)}
        for name in ('VENDETTA_SCCACHE', 'VENDETTA_SCCACHE_PORT', 'CC_TEST', 'VENDETTA_CRATE_CACHE',
                     'VENDETTA_CRATE_CACHE_WAIT'):
            env.pop(name, None)
        # A nearly full disk drops no entry here before the part about that.
        env['VENDETTA_CRATE_CACHE_FREE'] = '0'

        def command(where, name, emit='dep-info,metadata', test=False):
            out = where / 'target' / (name + ('-test' if test else ''))
            out.mkdir(parents=True, exist_ok=True)
            args = ['rustc', '--crate-name', name, '--edition', '2021', *(['--test'] if test else ['--crate-type', 'lib']),
                    f'--emit={emit}', '-C', f'incremental={where}/target/incremental', '-C', 'extra-filename=-x',
                    '--out-dir', str(out), '--error-format=json', '--json=diagnostic-rendered-ansi,artifacts',
                    f'{name}/src/lib.rs']
            if name == 'app':
                args += ['--extern', f'dep={where}/target/dep/libdep-x.rlib', '-L', f'dependency={where}/target/dep']
            if name == 'uses':
                args += ['--extern', f'reg={where}/target/reg/libreg-r.rlib']
            return [str(where / 'tests/fixtures/rustc-wrapper'), *args]

        def compile(where, name, emit='dep-info,metadata', test=False, **more):
            done = subprocess.run(command(where, name, emit, test), cwd=where, env={**env, **more},
                                  capture_output=True, text=True, timeout=120)
            assert done.returncode == 0, done.stderr
            return done.stderr

        def log():
            return [json.loads(line) for line in (store / 'log.jsonl').read_text().splitlines()]

        def hit():
            assert 'error' not in log()[-1], log()[-1]
            return log()[-1]['hit']

        build = 'dep-info,metadata,link'
        first = compile(a, 'dep')
        assert not hit() and log()[-1]['kept'] and log()[-1]['check'], log()[-1]
        assert 'unused' in first and str(temp / 'fixed') in first, first
        assert str(a) in (a / 'target/dep/dep-x.d').read_text()
        checked = (a / 'target/dep/libdep-x.rmeta').read_bytes()
        compile(a, 'dep', build)
        compile(a, 'app', 'dep-info,link', test=True)
        assert not hit()

        # The other checkout: copied, its messages and dep-info as its own compile would leave them.
        again = compile(b, 'dep')
        assert hit() and log()[-1]['cwd'] == str(b), log()[-1]
        assert again == first, (again, first)
        assert (b / 'target/dep/libdep-x.rmeta').read_bytes() == checked
        depinfo = (b / 'target/dep/dep-x.d').read_text()
        assert str(b) in depinfo and str(a) not in depinfo and '\0' not in depinfo, depinfo
        compile(b, 'dep', build)
        assert hit()
        compile(b, 'app', 'dep-info,link', test=True)
        assert hit()
        ran = subprocess.run([str(b / 'target/app-test/app-x')], capture_output=True, text=True, timeout=60)
        assert ran.returncode == 0 and '1 passed' in ran.stdout, ran

        # What the compile read changed: it compiles again, and so does what links it.
        compile(b, 'dep', build, CC_TEST='1')
        assert not hit()
        compile(b, 'app', 'dep-info,link', test=True, CC_TEST='1')
        assert not hit(), 'app links a different dep'
        (b / 'dep/src/lib.rs').write_text(LIB.replace('41', '40'))
        compile(b, 'dep')
        assert not hit()
        # Back as it was: the first compile's check again.
        (b / 'dep/src/lib.rs').write_text(LIB)
        compile(b, 'dep')
        assert hit()

        # CARGO_MANIFEST_DIR: a check's is any checkout's, a build's is the checkout's own.
        for where in (a, b):
            compile(where, 'home', CARGO_MANIFEST_DIR=str(where))
        assert hit()
        for where in (a, b):
            compile(where, 'home', build, CARGO_MANIFEST_DIR=str(where))
        assert not hit()

        # A compile another checkout is making waits for it, then copies it.
        compile(b, 'dep', build)
        assert hit()
        (b / 'app/src/lib.rs').write_text(APP + '// waits\n')
        (a / 'app/src/lib.rs').write_text(APP + '// waits\n')
        locks = set((store / 'locks').iterdir())
        compile(a, 'app')
        lock = (set((store / 'locks').iterdir()) - locks).pop()
        os.utime(a / 'app/src/lib.rs')
        (store / 'm' / lock.name).unlink()
        with open(lock, 'w') as held:
            fcntl.flock(held, fcntl.LOCK_EX)
            waiting = subprocess.Popen(command(b, 'app'), cwd=b, env=env, stdout=subprocess.DEVNULL,
                                       stderr=subprocess.PIPE, text=True)
            deadline = time.monotonic() + 30

            def opened(fd):
                try:
                    return os.readlink(f'/proc/{waiting.pid}/fd/{fd}')
                except FileNotFoundError:  # It closed since it was listed.
                    return None
            while not any(opened(fd) == str(lock) for fd in os.listdir(f'/proc/{waiting.pid}/fd')):
                assert waiting.poll() is None and time.monotonic() < deadline, 'never waited'
                time.sleep(0.02)
            compile(a, 'app', VENDETTA_CRATE_CACHE_WAIT='0')
            assert not hit() and log()[-1]['cwd'] == str(a)
        assert waiting.wait(timeout=60) == 0, waiting.stderr.read()
        assert hit() and log()[-1]['cwd'] == str(b) and log()[-1]['waited'] > 0, log()[-1]

        # A third-party crate built to other bytes in each checkout (its crate hash differs, as a
        # build script's output folder built in does) is another crate: what links it compiles again,
        # as a copy made against the other's would not load (E0460).
        for where, metadata in ((a, 'one'), (b, 'two')):
            (where / 'target/reg').mkdir(parents=True)
            subprocess.run(['rustc', '--crate-name', 'reg', '--edition', '2021', '--crate-type', 'lib',
                            '--emit=dep-info,metadata,link', '-C', f'metadata={metadata}', '-C', 'extra-filename=-r',
                            '--out-dir', str(where / 'target/reg'), str(registry)], check=True, timeout=120)
        compile(a, 'uses')
        assert not hit()
        compile(b, 'uses')
        assert not hit()

        # A source edited while its compile ran: what came out may be of the old one, so nothing
        # is kept under the new one's contents.
        (temp / 'editing').mkdir()
        (temp / 'editing/rustc').write_text(f'#!/bin/sh\n"{shutil.which("rustc")}" "$@" || exit\n'
                                            'case "$*" in *--crate-name*) echo "// edited" >> dep/src/lib.rs;; esac\n')
        (temp / 'editing/rustc').chmod(0o755)
        compile(b, 'dep', build, PATH=f"{temp / 'editing'}:{os.environ['PATH']}")
        assert not hit() and not log()[-1]['kept'], log()[-1]
        assert '// edited' in (b / 'dep/src/lib.rs').read_text()
        (b / 'dep/src/lib.rs').write_text(LIB)

        # Past its size, or short of free disk, the least recently used entries go.
        (store / 'pruned').unlink()
        compile(b, 'dep', CC_TEST='2', VENDETTA_CRATE_CACHE_FREE='1000T')
        assert not any((store / 'e').iterdir()), list((store / 'e').iterdir())

        # With the cache off nothing is kept.
        lines = len(log())
        compile(b, 'dep', VENDETTA_CRATE_CACHE='0')
        assert len(log()) == lines
        # A rustup proxy: the compiler is the toolchain it runs, which changes under the same proxy file.
        sys.path.insert(0, str(ROOT / 'tests/fixtures'))
        import crate_cache
        proxy = temp / 'proxy'
        proxy.mkdir()
        (proxy / 'rustup').write_text('#!/bin/sh\n[ "$1 $2" = "--print sysroot" ] && exec echo "$FAKE_SYSROOT"\n'
                                      'exec "$FAKE_SYSROOT/bin/rustc" "$@"\n')
        (proxy / 'rustup').chmod(0o755)
        (proxy / 'rustc').symlink_to('rustup')
        for name in ('stable', 'nightly'):
            (temp / name / 'bin').mkdir(parents=True)
            (temp / name / 'bin/rustc').write_text(f'#!/bin/sh\necho "rustc {name}"\n')
            (temp / name / 'bin/rustc').chmod(0o755)
        seen = []
        for name in ('stable', 'nightly', 'stable'):
            os.environ['FAKE_SYSROOT'] = str(temp / name)
            seen.append(crate_cache.compiler(store, str(proxy / 'rustc')))
        assert 'rustc stable' in seen[0] and 'rustc nightly' in seen[1] and seen[2] == seen[0], seen
    print('crate_cache: ok')
    return 0


if __name__ == '__main__':
    sys.exit(main())
