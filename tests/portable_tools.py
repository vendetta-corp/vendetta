#!/usr/bin/env python3
"""The test tooling's paths for hosts without /proc, systemd and util-linux (macOS), forced on Linux:
VENDETTA_PORTABLE=1 and a PATH without flock, nproc, md5sum, bwrap, systemd-run and systemctl.

tests/fixtures/portable/flock stands in for flock(1): an exclusive or shared lock on an open file
descriptor, which its holder keeps. tests/slot finds the cores without nproc, runs bare with that flock,
and lets a new integration test in on the load average. The reaper (tests/fixtures/reaper.py)
finds a check's leftovers and an orphaned fixture tmux server through ps.

Run: python3 tests/portable_tools.py
"""

import os
import shutil
import subprocess
import sys
import tempfile
import uuid
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
FLOCK = ROOT / 'tests/fixtures/portable/flock'
MISSING = {'flock', 'nproc', 'md5sum', 'bwrap', 'systemd-run', 'systemctl'}


def stub_path(folder):
    """A PATH folder with every program on PATH but MISSING."""
    folder.mkdir()
    for directory in os.environ.get('PATH', '').split(os.pathsep):
        try:
            names = os.listdir(directory)
        except OSError:
            continue
        for name in names:
            target = Path(directory) / name
            if name in MISSING or (folder / name).exists() or not os.access(target, os.X_OK):
                continue
            (folder / name).symlink_to(target)
    return str(folder)


def portable_env(path, locks):
    env = {**os.environ, 'PATH': path, 'VENDETTA_PORTABLE': '1', 'VENDETTA_SLOT_LOCKS': str(locks),
           'RUSTC_WRAPPER': 'true', 'VENDETTA_MAX_LOAD': '100000'}
    for name in ('VENDETTA_CORES', 'VENDETTA_IN_SLICE', 'VENDETTA_SLOT', 'CARGO_BUILD_JOBS', 'NEXTEST_TEST_THREADS'):
        env.pop(name, None)
    return env


def flock(*args, on):
    """The stand-in's exit code for `args`, the open file `on` its last."""
    return subprocess.run([str(FLOCK), *args, str(on.fileno())], pass_fds=(on.fileno(),), timeout=30).returncode


def check_flock(temp):
    with open(temp / 'lock', 'a') as other:
        with open(temp / 'lock', 'a') as held:
            # The lock is the open file's: it stays once the flock that took it has exited.
            assert flock(on=held) == 0
            assert flock('-n', on=other) == 1 and flock('-n', '-s', on=other) == 1
            assert flock('-s', on=held) == 0
            assert flock('-n', '-s', on=other) == 0 and flock('-n', on=other) == 1
        assert flock('-n', on=other) == 0
    print('PASS the flock stand-in: exclusive and shared, -n, held until the file closes')


def check_slot(temp, path):
    env = portable_env(path, temp / 'locks')
    cores = subprocess.run(['getconf', '_NPROCESSORS_ONLN'], capture_output=True, text=True).stdout.strip()
    done = subprocess.run([str(ROOT / 'tests/slot'), 'sh', '-c', 'echo "$VENDETTA_CORES $CARGO_BUILD_JOBS"; command -v flock'],
                          cwd=temp, env=env, capture_output=True, text=True, timeout=60)
    assert done.returncode == 0, done.stderr
    counted, jobs, found = done.stdout.split()
    assert counted == cores and int(jobs) == max(int(cores) // 8, 1), done.stdout
    assert found == str(FLOCK), found
    # The build slots are the stand-in's locks: with both held, a third waits for one.
    assert {path.name for path in (temp / 'locks').iterdir()} >= {'slot1'}, list((temp / 'locks').iterdir())
    done = subprocess.run([str(ROOT / 'tests/slot'), '--integration', sys.executable, '-c',
                           'import os; print(os.environ["XDG_RUNTIME_DIR"])'],
                          cwd=temp, env={**env, 'XDG_RUNTIME_DIR': str(temp)}, capture_output=True, text=True,
                          timeout=60)
    assert done.returncode == 0, done.stderr
    assert done.stdout.strip() != str(temp) and not Path(done.stdout.strip()).exists(), done.stdout
    print('PASS tests/slot without nproc, flock or systemd: cores, a build slot, an integration test in its folders')


REAP = r'''
import os, subprocess, sys
sys.path.insert(0, sys.argv[1])
from fixtures import procs, reaper
assert not procs.PROCFS
# Not `sleep`: macOS shows no mark of its own programs.
child = subprocess.Popen([sys.executable, "-c", "import time; time.sleep(60)"], env={**os.environ, reaper.RUN: sys.argv[2]})
left = reaper.kill_marked(reaper.RUN, sys.argv[2])
assert set(left) == {child.pid}, left
assert not procs.alive(child.pid), 'ended, though not waited for yet'
assert child.wait(timeout=10) < 0
# One without the mark keeps starting marked ones: they are named and left after a while.
# Some are there whenever `ps` looks: they ignore SIGTERM, as the loop does, and start four at a time.
loop = """import os, signal, subprocess, sys, time
signal.signal(signal.SIGTERM, signal.SIG_IGN)
while True:
    for _ in range(4):
        subprocess.Popen([sys.executable, "-c", "import time; time.sleep(60)"], env={**os.environ, sys.argv[1]: sys.argv[2]},
                         stdout=subprocess.DEVNULL)
    print("started", flush=True)
    time.sleep(0.05)"""
spring = subprocess.Popen([sys.executable, "-c", loop, reaper.RUN, sys.argv[2]], stdout=subprocess.PIPE)
spring.stdout.readline()
reaper.kill_marked(reaper.RUN, sys.argv[2], grace=0.1)
assert spring.poll() is None
spring.kill()
spring.wait()
reaper.kill_marked(reaper.RUN, sys.argv[2], grace=0.1)
if sys.argv[3]:
    found = reaper.sweep()
    # Through ps every tmux naming the socket is swept: a server mid-fork shows twice.
    assert found and {socket for _, socket in found} == {sys.argv[3]}, (found, sys.argv[3])
print("ok")
'''


def check_reaper(temp, path):
    socket = ''
    tmux = shutil.which('tmux')
    if tmux:
        # A fixture tmux server whose test folder is gone.
        folder = Path(tempfile.mkdtemp(prefix='vt-portable-', dir='/tmp'))
        socket = str(folder / 's')
        subprocess.run([tmux, '-S', socket, '-f', '/dev/null', 'new-session', '-d', 'sleep 60'], check=True,
                       env={k: v for k, v in os.environ.items() if k != 'TMUX'}, timeout=30)
        shutil.rmtree(folder)
    try:
        env = {**portable_env(path, temp / 'locks'), 'PYTHONPATH': ''}
        done = subprocess.run([sys.executable, '-c', REAP, str(ROOT / 'tests'), uuid.uuid4().hex, socket], env=env,
                              capture_output=True, text=True, timeout=60)
        assert done.returncode == 0 and done.stdout.strip() == 'ok' and 'keep coming' in done.stderr, done
    finally:
        if socket:
            subprocess.run([tmux, '-S', socket, 'kill-server'], capture_output=True, timeout=30)
    print('PASS the reaper through ps: a check\'s leftover stopped' + (', an orphaned tmux server swept' if tmux else
                                                                       ' (no tmux: the sweep not checked)'))


def main():
    if sys.platform != 'linux':
        print('SKIP portable_tools forces the portable paths on Linux; elsewhere they run for real')
        return 77
    with tempfile.TemporaryDirectory(prefix='vt-port-') as temp:
        temp = Path(temp)
        path = stub_path(temp / 'bin')
        check_flock(temp)
        check_slot(temp, path)
        check_reaper(temp, path)
    return 0


if __name__ == '__main__':
    sys.exit(main())
