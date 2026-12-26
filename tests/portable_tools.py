#!/usr/bin/env python3
"""The test tooling's paths for hosts without /proc, systemd and util-linux (macOS), forced on Linux:
VENDETTA_PORTABLE=1 and a PATH without flock, nproc, md5sum, bwrap, systemd-run and systemctl.

tests/slot finds the cores without nproc, runs bare, at nice 10, with builds sharing three quarters of
the cores as far as the memory goes, and lets a new integration test in on the load average. The reaper (tests/fixtures/reaper.py) finds a check's leftovers and an orphaned fixture tmux
server through ps.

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
    for name in ('VENDETTA_CORES', 'VENDETTA_IN_SLICE', 'VENDETTA_SLOT', 'CARGO_BUILD_JOBS', 'NEXTEST_TEST_THREADS',
                 'VENDETTA_SLOTS', 'VENDETTA_GATE_SLOTS', 'VENDETTA_SLOT_HELD', 'VENDETTA_CHECK_HELD',
                 'VENDETTA_MEMORY_GB'):
        env.pop(name, None)
    return env


def check_share(temp, path):
    """The build slots, a build's jobs, and its priority, on Macs of several sizes."""
    env = portable_env(path, temp / 'share')
    show = 'echo "$CARGO_BUILD_JOBS $NEXTEST_TEST_THREADS $(ps -o ni= -p $$)"; exec sleep 60'
    for cores, memory, slots, jobs in ((16, 64, 3, 4), (8, 16, 1, 6), (8, 8, 1, 4), (10, 32, 1, 7), (2, 4, 1, 1)):
        locks = temp / f'share-{cores}-{memory}'
        size = {**env, 'VENDETTA_CORES': str(cores), 'VENDETTA_MEMORY_GB': str(memory),
                'VENDETTA_SLOT_LOCKS': str(locks)}
        # A gate check takes a build slot too: one more than there are slots waits.
        running = [subprocess.Popen([str(ROOT / 'tests/slot'), *(['--gate'] if at == 0 else []), 'sh', '-c', show],
                                    cwd=temp, env=size, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True)
                   for at in range(slots)]
        try:
            for one in running:
                said = [int(word) for word in one.stdout.readline().split()]
                assert said[:2] == [jobs, jobs] and said[2] >= 10, (cores, memory, said)
            assert {path.name for path in locks.iterdir() if path.name.startswith(('slot', 'gate'))} == {
                f'slot{n + 1}' for n in range(slots)}, list(locks.iterdir())
            late = subprocess.Popen([str(ROOT / 'tests/slot'), 'true'], cwd=temp, env=size, stderr=subprocess.PIPE,
                                    text=True)
            said = late.stderr.readline()
            late.terminate()
            late.communicate()
            assert 'waiting for a slot' in said, (cores, memory, said)
        finally:
            for one in running:
                one.terminate()
                one.communicate()
    # A figure that is no number is refused, not counted with; without /usr/sbin on PATH the host's is found.
    done = subprocess.run([str(ROOT / 'tests/slot'), 'true'], cwd=temp, env={**env, 'VENDETTA_MEMORY_GB': '16GB'},
                          capture_output=True, text=True, timeout=60)
    assert (done.returncode, done.stderr) == (64, 'tests/slot: VENDETTA_MEMORY_GB=16GB is no number of GB\n'), done
    bare = os.pathsep.join(entry for entry in env['PATH'].split(os.pathsep) if entry != '/usr/sbin')
    done = subprocess.run([str(ROOT / 'tests/slot'), 'sh', '-c', 'echo "$CARGO_BUILD_JOBS"'], cwd=temp,
                          env={**env, 'PATH': bare, 'VENDETTA_CORES': '1000'}, capture_output=True, text=True, timeout=60)
    assert done.returncode == 0 and not done.stderr and int(done.stdout) > 0, done
    print('PASS builds on a Mac share three quarters of the cores and its memory, at nice 10')


def check_slot(temp, path):
    env = portable_env(path, temp / 'locks')
    cores = subprocess.run(['getconf', '_NPROCESSORS_ONLN'], capture_output=True, text=True).stdout.strip()
    done = subprocess.run([str(ROOT / 'tests/slot'), 'sh', '-c', 'echo "$VENDETTA_CORES $CARGO_BUILD_JOBS"'],
                          cwd=temp, env=env, capture_output=True, text=True, timeout=60)
    assert done.returncode == 0, done.stderr
    counted, jobs = done.stdout.split()
    assert counted == cores and 1 <= int(jobs) <= max(int(cores) * 3 // 4, 1), done.stdout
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
    with tempfile.TemporaryDirectory(prefix='vt-port-') as temp:
        temp = Path(temp)
        path = stub_path(temp / 'bin')
        check_share(temp, path)
        if sys.platform != 'linux':
            print('portable_tools: the rest forces the portable paths on Linux; elsewhere they run for real')
            return 0
        check_slot(temp, path)
        check_reaper(temp, path)
    return 0


if __name__ == '__main__':
    sys.exit(main())
