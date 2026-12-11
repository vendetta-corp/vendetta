#!/usr/bin/env python3
"""tests/slot --integration gives each check folders of its own and fails one whose workers
leave sockets or locks in the real runtime folder's vendetta/.

A stand-in real runtime folder, with a stand-in desktop socket, takes the place of the
user's: a check under tests/slot sees its own state, config, data, and runtime folders, the
desktop socket linked into its runtime folder and Vendetta's own entries not; what it writes
under vendetta/ there goes with its folders. With --real-dirs it sees the real folders, and a
lock it leaves in vendetta/control, named after its state folder, fails it; one another worker
leaves meanwhile does not. A check whose process uses a state folder too long for native
bridges' sockets fails. A check that adds its own providers' gitconfig to the user's global git
config fails; one that leaves it alone passes. All of it again on the paths for hosts without
/proc and util-linux (macOS), forced (tests/portable_tools.py).

Run: python3 tests/slot_folders.py
"""

import json
import os
import socket
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / 'tests/fixtures'))
from own_folders import MAX_STATE, state_hash  # noqa: E402
sys.path.insert(0, str(ROOT / 'tests'))
from portable_tools import stub_path  # noqa: E402

# The environment of the run: the portable pass adds its own.
EXTRA = {}

CHECK = r'''
import json, os, sys, time
from pathlib import Path
sys.path.insert(0, sys.argv[2])
from own_folders import state_hash
seen = {name: os.environ.get(name) for name in
        ("XDG_STATE_HOME", "XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_RUNTIME_DIR")}
runtime = Path(seen["XDG_RUNTIME_DIR"])
seen["entries"] = sorted(os.listdir(runtime))
seen["desktop"] = (runtime / "wayland-9").exists()
control = runtime / "vendetta/control"
control.mkdir(parents=True, exist_ok=True)
(control / f"{state_hash(seen['XDG_STATE_HOME'])}.lock").write_text("")
(control / sys.argv[1]).write_text("")
# Running long enough for the wrapper to see it, as a worker would.
time.sleep(0.5)
print(json.dumps(seen))
'''


def slot(real, locks, state, *flags):
    env = {**os.environ, 'XDG_RUNTIME_DIR': str(real), 'XDG_STATE_HOME': str(state),
           'VENDETTA_SLOT_LOCKS': str(locks), 'VENDETTA_SLICE': '0', 'VENDETTA_MAX_CPU_PRESSURE': '101',
           'VENDETTA_TEST_OWN_FOLDERS_MS': '50', **EXTRA}
    env.pop('VENDETTA_SLOT', None)
    # The other worker's lock: no state folder of the check's is named so.
    return subprocess.run([str(ROOT / 'tests/slot'), '--integration', *flags, sys.executable, '-c', CHECK,
                           'ffffffffffffffff.lock', str(ROOT / 'tests/fixtures')],
                          env=env, capture_output=True, text=True, timeout=120)


# A `vendetta` of the check's (a copy of `sleep` so named) with a state folder of `sys.argv[1]` bytes.
LONG = r'''
import os, shutil, subprocess, sys, tempfile
state = "/tmp/" + "s" * (int(sys.argv[1]) - 5)
with tempfile.TemporaryDirectory() as directory:
    core = os.path.join(directory, "vendetta")
    shutil.copy(shutil.which("sleep"), core)
    subprocess.run([core, "0.5"], env={**os.environ, "XDG_STATE_HOME": state}, check=True)
'''


def state_of(real, locks, length):
    env = {**os.environ, 'XDG_RUNTIME_DIR': str(real), 'VENDETTA_SLOT_LOCKS': str(locks), 'VENDETTA_SLICE': '0',
           'VENDETTA_MAX_CPU_PRESSURE': '101', 'VENDETTA_TEST_OWN_FOLDERS_MS': '50', **EXTRA}
    env.pop('VENDETTA_SLOT', None)
    return subprocess.run([str(ROOT / 'tests/slot'), '--integration', sys.executable, '-c', LONG, str(length)],
                          env=env, capture_output=True, text=True, timeout=120)


# Adds `[include] path = <the check's state>/vendetta/providers/gitconfig` to the global git config,
# as a worker of the check's would, unless told `keep`.
GIT = r'''
import os, sys
if sys.argv[1] != "keep":
    with open(os.environ["GIT_CONFIG_GLOBAL"], "a") as config:
        config.write(f"[include]\n\tpath = {os.environ['XDG_STATE_HOME']}/vendetta/providers/gitconfig\n")
'''


def git_config(real, locks, state, config, mode):
    env = {**os.environ, 'XDG_RUNTIME_DIR': str(real), 'XDG_STATE_HOME': str(state), 'GIT_CONFIG_GLOBAL': str(config),
           'VENDETTA_SLOT_LOCKS': str(locks), 'VENDETTA_SLICE': '0', 'VENDETTA_MAX_CPU_PRESSURE': '101',
           'VENDETTA_TEST_OWN_FOLDERS_MS': '50', **EXTRA}
    env.pop('VENDETTA_SLOT', None)
    return subprocess.run([str(ROOT / 'tests/slot'), '--integration', sys.executable, '-c', GIT, mode],
                          env=env, capture_output=True, text=True, timeout=120)


def main():
    checks()
    if sys.platform == 'linux':
        with tempfile.TemporaryDirectory(prefix='vt-path-') as directory:
            EXTRA.update(PATH=stub_path(Path(directory) / 'bin'), VENDETTA_PORTABLE='1', VENDETTA_MAX_LOAD='100000')
            print('-- without /proc, flock or systemd')
            checks()


def checks():
    with tempfile.TemporaryDirectory(prefix='vt-real-') as directory:
        real = Path(directory) / 'runtime'
        locks = Path(directory) / 'locks'
        (real / 'vendetta/control').mkdir(parents=True)
        (real / 'vendetta/control/owner.sock').write_text('')
        desktop = socket.socket(socket.AF_UNIX)
        desktop.bind(str(real / 'wayland-9'))

        state = Path(directory) / 'state'
        done = slot(real, locks, state)
        assert done.returncode == 0, done.stderr
        seen = json.loads(done.stdout.splitlines()[-1])
        for name in ('XDG_STATE_HOME', 'XDG_CONFIG_HOME', 'XDG_DATA_HOME', 'XDG_RUNTIME_DIR'):
            assert seen[name] and seen[name] != os.environ.get(name) and Path(seen[name]) != real, (name, seen)
            assert not Path(seen[name]).exists(), f'{name} outlived its check: {seen[name]}'
        assert seen['desktop'] and 'wayland-9' in seen['entries'], seen
        assert not any(entry.startswith('vendetta-') for entry in seen['entries']), seen
        assert sorted(os.listdir(real / 'vendetta/control')) == ['owner.sock'], os.listdir(real / 'vendetta/control')
        print('PASS a check gets its own folders, the desktop linked, nothing left in the real runtime folder')

        done = slot(real, locks, state, '--real-dirs')
        seen = json.loads(done.stdout.splitlines()[-1])
        assert seen['XDG_RUNTIME_DIR'] == str(real) and seen['XDG_STATE_HOME'] == str(state), seen
        assert done.returncode != 0, done
        own = real / 'vendetta/control' / f'{state_hash(str(state))}.lock'
        listed = done.stderr.split('left 1 files in the real runtime folder:', 1)
        assert len(listed) == 2 and listed[1].split() == [str(own)], done.stderr
        print('PASS --real-dirs keeps the real folders; a lock named after its state fails it, another worker\'s not')

        done = state_of(real, locks, MAX_STATE)
        assert done.returncode == 0, done.stderr
        done = state_of(real, locks, MAX_STATE + 1)
        assert done.returncode != 0 and f'({MAX_STATE + 1} bytes)' in done.stderr, done
        print(f'PASS a check whose worker\'s state folder is past {MAX_STATE} bytes fails')

        config = Path(directory) / 'global.gitconfig'
        real_include = f'[include]\n\tpath = {state}/vendetta/providers/gitconfig\n'
        config.write_text(f'[user]\n\tname = Test\n{real_include}')
        done = git_config(real, locks, state, config, 'keep')
        assert done.returncode == 0, done.stderr
        done = git_config(real, locks, state, config, 'add')
        assert done.returncode != 0 and 'changed the user\'s global git config' in done.stderr, done
        assert '/vendetta/providers/gitconfig' in done.stderr.split('global git config:', 1)[1], done.stderr
        print('PASS a check that adds its own providers\' gitconfig to the global git config fails')

        # A build slot's command that runs tests/slot again (tests/config_docs.py --write's
        # cargo test) runs in place: with the one slot held, waiting for another never ends.
        env = {**os.environ, **EXTRA, 'XDG_RUNTIME_DIR': str(real), 'VENDETTA_SLOT_LOCKS': str(locks),
               'VENDETTA_SLICE': '0', 'VENDETTA_SLOTS': '1'}
        env.pop('VENDETTA_SLOT_HELD', None)
        done = subprocess.run([str(ROOT / 'tests/slot'), str(ROOT / 'tests/slot'), 'sh', '-c', 'echo nested'],
                              env=env, capture_output=True, text=True, timeout=60)
        assert done.returncode == 0 and done.stdout.strip() == 'nested', done
        print('PASS a command inside a build slot that asks for one again runs in place')
        desktop.close()


if __name__ == '__main__':
    main()
