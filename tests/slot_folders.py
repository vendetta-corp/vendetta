#!/usr/bin/env python3
"""tests/slot --integration gives each check folders of its own and fails one whose workers
leave sockets or locks in the real runtime folder's vendetta/.

A stand-in real runtime folder, with a stand-in desktop socket, takes the place of the
user's: a check under tests/slot sees its own state, config, data, and runtime folders, the
desktop socket linked into its runtime folder and Vendetta's own entries not; what it writes
under vendetta/ there goes with its folders. With --real-dirs it sees the real folders, and a
lock it leaves in vendetta/control, named after its state folder, fails it; one another worker
leaves meanwhile does not. A check whose process uses a state folder too long for native
bridges' sockets fails. A Deploy round's build (VENDETTA_DEPLOY_ROUND=1) takes no shared build slot.
A check that adds its own providers' gitconfig to the user's global git
config fails; one that leaves it alone passes. All of it again on the paths for hosts without
/proc and util-linux (macOS), forced (tests/portable_tools.py).

Every kind of slot is held while its command runs and free after it. What a check or a build left is
ended first; what it started to stay, a daemon others share and what a script left stay, and keep
nothing. A killed build's fixtures that ignore SIGTERM are ended and its slot is free, in a systemd scope
and for a caller that reads no more too. A slot is held as long for a caller that closed any of stdin, stdout
and stderr. A command gets a signal once, however sent, and holds its slot while it cleans up.

Run: python3 tests/slot_folders.py
"""

import contextlib
import faulthandler
import fcntl
import json
import os
import re
import select
import shlex
import shutil
import signal
import socket
import subprocess
import sys
import tempfile
import time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / 'tests/fixtures'))
import procs  # noqa: E402
import reaper  # noqa: E402
from own_folders import MAX_STATE, state_hash  # noqa: E402
sys.path.insert(0, str(ROOT / 'tests'))
from portable_tools import stub_path  # noqa: E402

# The environment of the run: the portable pass adds its own.
EXTRA = {}

# A guard no case comes near but on a very busy machine, below STAY's life.
PATIENCE = 240

# A process to leave behind, which tests/slot or the test ends. Not `sleep`: macOS shows no mark of its
# own programs.
STAY = 'import time; time.sleep(300)'  # sleep-ok: as above

# On macOS the program a framework's `python3` starts, which keeps the name it is called by.
FRAMEWORK = Path(sys.base_prefix, 'Resources/Python.app/Contents/MacOS/Python')
PYTHON = str(FRAMEWORK) if FRAMEWORK.exists() else sys.executable

CHECK = r'''
import json, os, subprocess, sys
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
# Left running, as a worker: the wrapper finds it once the check has ended, and tests/slot ends it.
subprocess.Popen([sys.executable, "-c", os.environ["STAY"]], stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
print(json.dumps(seen))
'''


def slot_env(locks, **more):
    env = {**os.environ, 'VENDETTA_SLICE': '0', 'VENDETTA_MAX_CPU_PRESSURE': '101',
           'VENDETTA_MAX_LOAD': '100000', 'VENDETTA_TEST_OWN_FOLDERS_MS': '50',
           'VENDETTA_TEST_GRACE_MS': '60000', 'PYTHON': PYTHON, 'STAY': STAY,
           **EXTRA, 'VENDETTA_SLOT_LOCKS': str(locks), **more}
    # An outer run's mark would leave the ending to it.
    for name in ('VENDETTA_SLOT', 'VENDETTA_SLOT_HELD', 'VENDETTA_TEST_RUN'):
        env.pop(name, None)
    return env


def slot(real, locks, state, *flags):
    env = slot_env(locks, XDG_RUNTIME_DIR=str(real), XDG_STATE_HOME=str(state))
    # The other worker's lock: no state folder of the check's is named so.
    return subprocess.run([str(ROOT / 'tests/slot'), '--integration', *flags, sys.executable, '-c', CHECK,
                           'ffffffffffffffff.lock', str(ROOT / 'tests/fixtures')],
                          env=env, capture_output=True, text=True, timeout=PATIENCE)


# Leaves a `vendetta` of the check's running with a state folder of `sys.argv[1]` bytes: a copy of
# `sleep` so named, in folder `sys.argv[2]`; on macOS, where the name it is called by counts, Python.
LONG = r'''
import os, shutil, subprocess, sys
state = "/tmp/" + "s" * (int(sys.argv[1]) - 5)
core, argv = os.path.join(sys.argv[2], sys.argv[1], "vendetta"), ["vendetta", "60"]
if sys.platform == "darwin":
    core, argv = os.environ["PYTHON"], ["vendetta", "-c", os.environ["STAY"]]
else:
    os.mkdir(os.path.dirname(core))
    shutil.copy(shutil.which("sleep"), core)
subprocess.Popen(argv, executable=core, env={**os.environ, "XDG_STATE_HOME": state}, stdin=subprocess.DEVNULL,
                 stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
'''


def state_of(real, locks, folder, length):
    env = slot_env(locks, XDG_RUNTIME_DIR=str(real))
    return subprocess.run([str(ROOT / 'tests/slot'), '--integration', sys.executable, '-c', LONG, str(length), folder],
                          env=env, capture_output=True, text=True, timeout=PATIENCE)


# Adds `[include] path = <the check's state>/vendetta/providers/gitconfig` to the global git config,
# as a worker of the check's would, unless told `keep`.
GIT = r'''
import os, sys
if sys.argv[1] != "keep":
    with open(os.environ["GIT_CONFIG_GLOBAL"], "a") as config:
        config.write(f"[include]\n\tpath = {os.environ['XDG_STATE_HOME']}/vendetta/providers/gitconfig\n")
'''


def git_config(real, locks, state, config, mode):
    env = slot_env(locks, XDG_RUNTIME_DIR=str(real), XDG_STATE_HOME=str(state), GIT_CONFIG_GLOBAL=str(config))
    return subprocess.run([str(ROOT / 'tests/slot'), '--integration', sys.executable, '-c', GIT, mode],
                          env=env, capture_output=True, text=True, timeout=PATIENCE)


# Says what the test may look at and waits for its word; then leaves processes behind: one of its own,
# one it started to stay, and two called as daemons others share.
LEAVES = r'''
echo running
read -r _
exec 3>&1 >/dev/null 2>&1 </dev/null
"$PYTHON" -c "$STAY" 3>&- &
echo "left $!" >&3
env -u VENDETTA_TEST_RUN sh -c '"$PYTHON" -c "$STAY" 3>&- & echo "kept $!" >&3'
bash -c 'exec -a sccache "$PYTHON" -c "$STAY"' 3>&- &
shared=$!
echo "shared $shared" >&3
bash -c 'exec -a pasta "$PYTHON" -c "$STAY"' 3>&- &
echo "network $!" >&3
tries=0
until [ "$(ps -o args= -p "$shared,$!" | grep -cE "^(sccache|pasta) ")" = 2 ]; do
  tries=$((tries + 1)); [ $tries -lt 2000 ] || exit 1
done
exit 200
'''

# The command, tests/slot's flags, what marks the command as that kind of check, the locks it takes,
# and whether what it left is ended: one for each way tests/slot takes its locks.
SCRIPT, BUILD = ['sh', '-c', LEAVES], ['cargo', 'test']
KINDS = {
    'script': (SCRIPT, [], '', {'slot1'}, False),
    'build': (BUILD, [], '', {'slot1'}, True),
    'exclusive': (SCRIPT, ['--integration', '--exclusive'], '', {'integration', 'integration-slot1'}, True),
    'parallel': (SCRIPT, ['--integration', '--exclusive=desk'], '',
                 {'integration', 'integration-slot1', 'resource-desk'}, True),
    'web': (SCRIPT, ['--integration'], '# bun run e2e', {'web', 'web-checks'}, True),
    'ios': (SCRIPT, ['--integration'], '# isim', {'ios', 'ios-checkout', 'ios-slot1'}, True),
}


class Started(subprocess.Popen):
    """Is killed when the test fails, which would else wait for it."""
    def __exit__(self, kind, *rest):
        if kind:
            self.kill()
        super().__exit__(kind, *rest)


def held(locks):
    """The names of the locks there that somebody holds."""
    names = set()
    for lock in filter(Path.is_file, locks.iterdir()):
        with open(lock) as file:
            try:
                fcntl.flock(file, fcntl.LOCK_EX | fcntl.LOCK_NB)
            except BlockingIOError:
                names.add(re.sub('^(ios-checkout)-.*', r'\1', lock.name))
    return names


def freed(locks):
    """Waits until nobody holds any of them."""
    for lock in filter(Path.is_file, locks.iterdir()):
        with open(lock) as file:
            fcntl.flock(file, fcntl.LOCK_EX)


def leaves(directory, kind):
    argv, flags, mark, taken, ends = KINDS[kind]
    locks, programs = directory / f'locks-{kind}', directory / f'programs-{kind}'
    programs.mkdir()
    (programs / 'cargo').write_text(f'#!/bin/sh{LEAVES}')
    (programs / 'cargo').chmod(0o755)
    env, began = slot_env(locks, RUSTC_WRAPPER='true'), time.monotonic()
    env['PATH'] = f'{programs}:{env["PATH"]}'
    with Started([str(ROOT / 'tests/slot'), *flags, *argv[:-1], argv[-1] + mark], cwd=directory, env=env,
                 stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True) as process:
        assert process.stdout.readline() == 'running\n', (kind, process.communicate())
        during = held(locks)
        out, err = process.communicate('\n', timeout=PATIENCE)
    pids = {name: int(pid) for name, pid in map(str.split, out.splitlines())}
    try:
        assert process.returncode == 200 and len(pids) == 4, (kind, process.returncode, out, err)
        assert during == taken, (kind, during)
        freed(locks)
        alive = {name for name, pid in pids.items() if procs.alive(pid)}
        assert alive == {'kept', 'shared', 'network'} | (set() if ends else {'left'}), (kind, alive, err, time.monotonic() - began)
        assert (f'{pids["left"]} ' in err) == ends, (kind, err)
        assert kind != 'web' or "stopped what 'sh -c " in err, err
    finally:
        for pid in pids.values():
            if procs.alive(pid):
                os.kill(pid, signal.SIGKILL)


# A command, and a process it leaves in a group of its own: each says when it is told to end, waits
# for the test's word (a fifo) as if cleaning up, and says how many signals it got.
CUT = r'''
import itertools, os, signal, subprocess, sys
name, folder = sys.argv[2:]
got, turns = [], itertools.count()
# Not print(), which fails when a second signal comes in the middle of it.
def say(*words):
    os.write(1, (' '.join(map(str, (name, *words))) + '\n').encode())
def cut(number, _):
    first = next(turns) == 0
    got.append(number)
    if number != got[0]:
        say('again')
    if first:
        say('cleaning')
        open(f'{folder}/{name}').read()
        say('got', len(got))
        signal.signal(number, signal.SIG_DFL)
        os.kill(os.getpid(), number)
for number in (signal.SIGINT, signal.SIGTERM):
    signal.signal(number, cut)
if name == 'command':
    subprocess.Popen([sys.executable, '-c', sys.argv[1], sys.argv[1], 'left', folder], start_new_session=True)
say(os.getpid())
while True:
    signal.pause()
'''


# tests/run.py with a map of its own that has one check, stopped after `limit` seconds. With that it
# only runs the check: main() would run it again.
RUN = f'''
import json, sys
from pathlib import Path
sys.path.insert(0, {str(ROOT / 'tests')!r})
import run
folder, check, limit, jobs = sys.argv[1:]
run.slot = lambda: {str(ROOT / 'tests/slot')!r}
run.ROOT, run.MAP = Path(folder), Path(folder, "map.toml")
run.record, run.sweep = lambda timing: None, lambda: None
run.keep_run = lambda *_, **__: None
run.MAP.write_text(f"[before]\\n[helpers]\\nfiles = []\\n[[test]]\\nrun = {{json.dumps(check)}}\\npaths = ['x']\\ntier = 'nightly'\\n")
sys.argv[1:] = ["--tier", "nightly", "--run", "--jobs", jobs, "x"]
run.run(check, True, [], timeout=float(limit)) if float(limit) else run.main()
'''


def cut_off(directory, how, flags):
    """tests/slot is sent a signal: with its group (then `both`: a second, other one), alone, by
    `timeout`, or SIGKILL, after which the check goes on without it until the holder ends it. Or
    tests/run.py is, `run` with its group, `runpid` alone or `runkilled`; at its time `limit` it sends one."""
    case = f'{how}{flags[0]}'
    folder, locks = directory / f'cut-{case}', directory / f'locks-cut-{case}'
    folder.mkdir()
    for name in ('command', 'left'):
        os.mkfifo(folder / name)
    how, _, term = how.partition('-')
    number = {'killed': signal.SIGKILL, 'runkilled': signal.SIGKILL, 'limit': 0}.get(how, signal.SIGTERM if term else signal.SIGINT)
    command = [sys.executable, '-c', CUT, CUT, 'command', str(folder)]
    runs = how in ('run', 'runpid', 'runkilled', 'limit')
    if runs:
        if flags == ['cargo']:
            (folder / 'cargo').write_text(f'#!/bin/sh\nexec {shlex.join(command)}\n')
            (folder / 'cargo').chmod(0o755)
        check = 'cargo test' if flags == ['cargo'] else shlex.join(command)
        command = [sys.executable, '-c', RUN, str(folder), check, '5' if how == 'limit' else '0', '1']
    else:
        command = [*(['timeout', str(PATIENCE)] if how == 'timeout' else []), str(ROOT / 'tests/slot'), *flags, *command]
    env = slot_env(locks, RUSTC_WRAPPER='true')
    env['PATH'] = f'{folder}:{env["PATH"]}'
    with Started(command, cwd=directory, env=env, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                 text=True, start_new_session=True) as process:
        # Less what tests/run.py says.
        lines = (line.split() for line in process.stdout if line.startswith(('command ', 'left ')))
        pids = dict(next(lines) for _ in range(2))
        during = held(locks)
        # `timeout` does on SIGTERM what it does when the time is up: its command first, then the group.
        (os.killpg if how in ('group', 'both', 'run') else os.kill)(process.pid, number)
        said = []
        for name, *what in lines:
            said.append(name)
            if what == ['cleaning']:
                assert held(locks) == during != set(), (case, f'free while the {name} still ran')
                if how == 'both' and name == 'command':
                    os.killpg(process.pid, signal.SIGTERM)
                    assert next(lines) == ['command', 'again'], case
                time.sleep(0.5)  # sleep-ok: no second signal may arrive in this window
                (folder / name).write_text('')
            # tests/run.py's reaper ends what is left as well, and all of it when that was killed.
            elif how != 'runkilled' and (name == 'command' or not runs):
                assert what == ['got', '2' if how == 'both' and name == 'command' else '1'], (case, name, what)
        assert sorted(said) == ['command', 'command', 'left', 'left'], (case, said)
        assert number == signal.SIGKILL or said[0] == said[1] == 'command', (case, said)
        # A script that called tests/slot stops, as it would had the signal ended a plain command.
        assert process.wait(timeout=PATIENCE) == -number or how == 'timeout', (case, process.returncode)
        freed(locks)
        assert not any(procs.alive(int(pid)) for pid in pids.values()), case


# A build whose test runner is killed: three fixtures that ignore being told to end, each in a session of
# its own, are left. Says their PIDs and its control group.
FIXTURE = "import signal, time; signal.signal(signal.SIGTERM, signal.SIG_IGN); print(flush=True); time.sleep(300)"  # sleep-ok: tests/slot ends it
RUNNER = rf'''
import os, signal, subprocess, sys
left = [subprocess.Popen(["strict-agent", "-c", {FIXTURE!r}], executable=os.environ["PYTHON"], start_new_session=True,
                         stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL) for _ in range(3)]
for process in left:
    process.stdout.readline()
group = open("/proc/self/cgroup").read().strip().split("\n")[-1] if sys.platform == "linux" else ""
print(*(process.pid for process in left), group, flush=True)
while True:
    signal.pause()
'''


def scopes():
    """Whether tests/slot runs a command in a systemd scope here."""
    return not EXTRA and bool(shutil.which('systemd-run')) and subprocess.run(
        ['systemctl', '--user', 'show-environment'], capture_output=True, check=False).returncode == 0


def abandoned(directory, how):
    """A killed build's slot is free and its fixtures ended, another run's not: run bare, in a `scope`, or
    for a caller that is `deaf`, whose pipe is full and never read again."""
    folder, locks = directory / f'abandoned-{how}', directory / f'locks-abandoned-{how}'
    folder.mkdir()
    (folder / 'runner.py').write_text(RUNNER)
    (folder / 'cargo').write_text(f'#!/bin/sh\nexec {shlex.join([PYTHON, str(folder / "runner.py")])}\n')
    (folder / 'cargo').chmod(0o755)
    env = slot_env(locks, RUSTC_WRAPPER='true', VENDETTA_TEST_GRACE_MS='2000')
    env['PATH'] = f'{folder}:{env["PATH"]}'
    if how == 'scope':
        env['VENDETTA_SLICE'] = '1'
        env.pop('VENDETTA_IN_SLICE', None)
    heard, says = os.pipe()
    pids = []
    with (open(heard) as err,
          Started([PYTHON, '-c', FIXTURE], env={**env, 'VENDETTA_TEST_RUN': 'another-run'},
                  stdout=subprocess.PIPE) as other,
          Started([str(ROOT / 'tests/slot'), 'cargo', 'nextest', 'run'], cwd=directory, env=env,
                  stdout=subprocess.PIPE, stderr=says, text=True, start_new_session=True) as process):
        try:
            other.stdout.readline()
            *pids, group = process.stdout.readline().rstrip('\n').split(' ', 3)
            pids = [int(pid) for pid in pids]
            assert how != 'scope' or re.search(r'/vendetta_tests\.slice/[^/]+\.scope$', group), group
            assert held(locks) == {'slot1'}, how
            if how == 'deaf':
                os.set_blocking(says, False)
                with contextlib.suppress(BlockingIOError):
                    while True:
                        os.write(says, b'.')
                os.set_blocking(says, True)
            os.killpg(process.pid, signal.SIGKILL)
            assert process.wait(timeout=PATIENCE) == -signal.SIGKILL
            limit = time.monotonic() + PATIENCE / 2
            while held(locks):
                assert time.monotonic() < limit, f'{how}: a killed build still holds its slot'
                time.sleep(0.05)
            assert not any(map(procs.alive, pids)), (how, 'its fixtures still run')
            assert other.poll() is None, f'{how}: ended the fixture of another run'
            os.close(says)
            says = None
            said = err.read()
            assert all(f'{pid} ' in said for pid in pids), (how, said[-1000:])
        finally:
            if says is not None:
                os.close(says)
            for pid in filter(procs.alive, pids):
                os.kill(pid, signal.SIGKILL)
            other.kill()


def stuck(directory):
    """A check that does not end when tests/run.py is told to is killed, and tests/run.py ends. It says
    so, and what the check said, though it keeps that until a check ends when several run at once."""
    folder, locks = directory / 'stuck', directory / 'locks-stuck'
    folder.mkdir()
    os.mkfifo(folder / 'up')
    check = shlex.join([sys.executable, '-c', 'import signal, sys, time; signal.signal(15, signal.SIG_IGN); '
                        'print("said", flush=True); open(sys.argv[1], "w").close(); time.sleep(300)', str(folder / 'up')])
    with Started([sys.executable, '-c', RUN, str(folder), check, '0', '2'],
                 env=slot_env(locks, VENDETTA_TEST_GRACE_MS='500', VENDETTA_TEST_ENDING_MS='1000'), stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                 text=True, start_new_session=True) as process:
        (folder / 'up').read_text()
        process.terminate()
        out, _ = process.communicate(timeout=PATIENCE)
        assert process.returncode == -signal.SIGTERM, process.returncode
        assert 'said' in out.splitlines() and f'(killed {check!r}: ' in out, out
    freed(locks)


def waits(directory):
    """tests/run.py says at once what a check waits for, also when it runs several."""
    folder, locks = directory / 'waits', directory / 'locks-waits'
    folder.mkdir()
    locks.mkdir()
    with open(locks / 'integration', 'a') as running:
        fcntl.flock(running, fcntl.LOCK_EX)
        with Started([sys.executable, '-c', RUN, str(folder), 'echo ran', '0', '2'], env=slot_env(locks),
                     stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True, start_new_session=True) as process:
            said = next(line for line in process.stdout if 'waiting' in line)
            assert said == '(waiting for a test that runs alone to end: echo ran)\n', said
            fcntl.flock(running, fcntl.LOCK_UN)
            out = process.stdout.read()
            assert process.wait(timeout=PATIENCE) == 0 and 'ran' in out.splitlines(), (process.returncode, out)


# Has a port, and is slow to end (`large`, `killed`) or has a name cut in the middle of a letter.
HOLDS = r"""
import mmap, socket, sys, time
kind = sys.argv[1]
server = socket.create_server(('127.0.0.1', 0))
if kind in ('large', 'killed'):
    memory = mmap.mmap(-1, 1 << 29, flags=mmap.MAP_PRIVATE | mmap.MAP_ANONYMOUS)
    if hasattr(mmap, 'MADV_NOHUGEPAGE'):
        memory.madvise(mmap.MADV_NOHUGEPAGE)
    for page in range(0, len(memory), mmap.PAGESIZE):
        memory[page] = 1
if kind == 'named':
    with open('/proc/self/comm', 'wb') as file:
        file.write('fourteen-bytes\u00e9'.encode())
print(server.getsockname()[1], flush=True)
time.sleep(300)  # sleep-ok: tests/slot ends it
"""

# Leaves one of each kind; `killed` is ending by itself when this ends.
PORTS = r"""
import os, subprocess, sys
sys.path.insert(0, sys.argv[1])
import procs, reaper
left = {kind: subprocess.Popen([sys.executable, '-c', sys.argv[2], kind], stdin=subprocess.DEVNULL,
                               stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True) for kind in sys.argv[3:]}
for kind, process in left.items():
    print(kind, process.pid, process.stdout.readline().strip(), flush=True)
reaper.orphaned_servers()
assert all(procs.alive(process.pid) for process in left.values())
if 'killed' in left:
    left['killed'].kill()
os._exit(0)
"""


def seen(pid):
    """What there is to see of a process: its state, flags and threads, and whether its environment can be read."""
    try:
        return procs.stat(pid), len(Path(f'/proc/{pid}/environ').read_bytes())
    except OSError as error:
        return procs.stat(pid), repr(error)


def ports(directory):
    """A leftover's port is free when the slot is, however long its end takes."""
    locks, errors = directory / 'locks-ports', directory / 'ports'
    kinds = ['large'] if EXTRA or sys.platform != 'linux' else ['large', 'killed', 'named']
    with open(errors, 'w') as file:
        done = subprocess.run([str(ROOT / 'tests/slot'), '--gate', sys.executable, '-c', PORTS, str(ROOT / 'tests/fixtures'),
                               HOLDS, *kinds], cwd=directory, env=slot_env(locks), stdout=subprocess.PIPE, stderr=file,
                              text=True, timeout=PATIENCE)
    freed(locks)
    taken = []
    for kind, pid, port in map(str.split, done.stdout.splitlines()):
        try:
            socket.create_server(('127.0.0.1', int(port))).close()
        except OSError:
            taken.append((kind, *seen(pid)))
    # What it ended is named once the slot is free.
    named = [f'{pid} ' for kind, pid, _ in map(str.split, done.stdout.splitlines()) if kind != 'killed']
    limit, said = time.monotonic() + PATIENCE / 2, errors.read_text()
    while not all(pid in said for pid in named) and time.monotonic() < limit:
        time.sleep(0.05)
        said = errors.read_text()
    assert done.returncode == 0 and len(done.stdout.splitlines()) == len(kinds), (done, said)
    assert not taken, f'the slot is free, the port not yet: {taken}, {said}'
    for kind, pid, _ in map(str.split, done.stdout.splitlines()):
        assert not procs.alive(int(pid)) and (kind == 'killed' or f'{pid} ' in said), (kind, seen(pid), said)


# Says that it runs, waits for the test's word, and leaves a process, all through files.
SILENT = r'''
echo running > "$0/up"
read -r _ < "$0/go"
"$PYTHON" -c "$STAY" </dev/null >/dev/null 2>&1 &
echo "$!" > "$0/left"
exit 200
'''


def closed(directory, streams, *flags):
    """The slot is held while the command runs, and what it left ended, for a caller that closed these streams."""
    case = f'closed-{streams}{"".join(flags)}'
    folder, locks = directory / case, directory / f'locks-{case}'
    folder.mkdir()
    for name in ('up', 'go'):
        os.mkfifo(folder / name)
    command = [str(ROOT / 'tests/slot'), *(flags or ['--gate']), 'sh', '-c', SILENT, str(folder)]
    with Started(['sh', '-c', f'exec "$@" {" ".join(f"{stream}>&-" for stream in streams)}', 'sh', *command],
                 cwd=directory, env=slot_env(locks), stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                 stderr=subprocess.DEVNULL) as process:
        # Not to wait for ever for one that ended before.
        up = os.open(folder / 'up', os.O_RDONLY | os.O_NONBLOCK)
        while not select.select([up], [], [], 0.05)[0] or not os.read(up, 1):
            assert process.poll() is None, (case, process.returncode)
        os.close(up)
        during = held(locks)
        (folder / 'go').write_text('\n')
        assert process.wait(timeout=PATIENCE) == 200, (case, process.returncode)
        # On macOS's paths the gate's checks take the build slots.
        gate = 'gate1' if procs.PROCFS and not EXTRA else 'slot1'
        assert during == ({'integration', 'integration-slot1'} if flags else {gate}), (case, during)
        freed(locks)
        assert not procs.alive(int((folder / 'left').read_text())), case


def nested(directory):
    """A check run inside another ends nothing of the outer one's, which its own tests/slot does."""
    inner = (f'"$PYTHON" -c "$STAY" </dev/null >/dev/null 2>&1 & "{ROOT}/tests/slot" --light true; '
             'kill -0 $! && echo $!')
    done = subprocess.run([str(ROOT / 'tests/slot'), '--gate', 'sh', '-c', inner], cwd=directory,
                          env=slot_env(directory / 'nested'), capture_output=True, text=True, timeout=PATIENCE)
    assert done.returncode == 0 and not procs.alive(int(done.stdout)), done
    done = subprocess.run([str(ROOT / 'tests/slot'), '--gate'], cwd=directory, env=slot_env(directory / 'nested'),
                          capture_output=True, text=True, timeout=PATIENCE)
    assert done.returncode == 64, done


def main():
    # Started in the background of a shell, this would ignore it, and so would what it starts.
    signal.signal(signal.SIGINT, signal.default_int_handler)
    sys.stdout.reconfigure(line_buffering=True)
    # Whatever it waits for, it ends: with every thread's stack, and the reaper ends what it started.
    reaper.start()
    # The pass without /proc before its parent, which prints what it said.
    portable = sys.argv[1:] == ['--portable']
    faulthandler.dump_traceback_later(2 * PATIENCE - 30 * portable, exit=True)
    if portable:
        with tempfile.TemporaryDirectory(prefix='vt-path-') as directory:
            EXTRA.update(PATH=stub_path(Path(directory) / 'bin'), VENDETTA_PORTABLE='1')
            checks()
        return
    # Both passes at once: each has a runtime folder and locks of its own.
    portable = subprocess.Popen([sys.executable, __file__, '--portable'], stdout=subprocess.PIPE,
                                stderr=subprocess.STDOUT, text=True) if sys.platform == 'linux' else None
    try:
        checks()
    finally:
        if portable:
            said, _ = portable.communicate()
            print(f'-- without /proc, flock or systemd\n{said}', end='')
    assert not portable or portable.returncode == 0, 'the pass without /proc, flock or systemd failed'


def ended():
    child = subprocess.Popen([sys.executable, '-c', 'input()'], stdin=subprocess.PIPE)
    assert procs.alive(child.pid)
    child.stdin.write(b'\n')
    child.stdin.close()
    limit = time.monotonic() + PATIENCE / 2
    while procs.alive(child.pid):
        assert time.monotonic() < limit, 'one that has ended counts as running until it is waited for'
    assert child.returncode is None and child.wait() == 0 and not procs.alive(child.pid)


def becoming():
    """A process in the middle of an exec shows no mark: the reaper looks again."""
    if procs.PROCFS:
        # Runs itself again and again.
        script = 'N=$((${N:-0}+1)); export N; [ $N -gt 1000 ] || exec sh -c "$0" "$0"'
        with Started(['sh', '-c', script, script], env={**os.environ, reaper.RUN: 'becoming'}) as process:
            while procs.alive(process.pid):
                try:
                    seen = procs.environ(process.pid)
                except OSError:
                    break
                # One that ends has none either, a while before it is gone (4 is the kernel's PF_EXITING).
                assert (seen is None or f'{reaper.RUN}=becoming'.encode() in seen.split(b'\0')
                        or (now := procs.stat(process.pid)) is None or now[1] & 4), (seen, now)
    # The other pass runs beside this one.
    token = f'became-{os.getpid()}'
    child = subprocess.Popen([PYTHON, '-c', STAY], env={**os.environ, reaper.RUN: token})
    looks, look = [], reaper._marked
    reaper._marked = lambda *mark: (looks.append(mark), ({}, True) if len(looks) == 1 else look(*mark))[1]
    try:
        assert set(reaper.kill_marked(reaper.RUN, token)) == {child.pid} and not procs.alive(child.pid), looks
    finally:
        reaper._marked = look
        child.kill()
        child.wait()


def checks():
    ended()
    becoming()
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

        # A Python check named for an end-to-end run is still an integration test with its
        # own folders and harness home, never a web check's lock without them.
        env = slot_env(locks, XDG_RUNTIME_DIR=str(real), XDG_STATE_HOME=str(state))
        env.pop('VENDETTA_TEST_HARNESS_HOME', None)
        tmp = Path(directory) / 'work'
        tmp.mkdir()
        script = tmp / 'x_e2e.py'
        script.write_text(f'#!{sys.executable}\nimport os; print(os.environ["XDG_RUNTIME_DIR"]); print(os.environ.get("VENDETTA_TEST_HARNESS_HOME") or "")\n')
        script.chmod(0o755)
        pytest_bin = tmp / 'bin/pytest'
        pytest_bin.parent.mkdir(exist_ok=True)
        pytest_bin.write_text('#!/bin/sh\necho "$XDG_RUNTIME_DIR"\n')
        pytest_bin.chmod(0o755)
        stamp = 'python3 -c "import time; print(time.time())" > /dev/null'
        def named_e2e(argv):
            if argv[0] == 'python' and not shutil.which('python'):
                argv = ['/usr/bin/env', sys.executable, *argv[1:]]
            named = subprocess.run([str(ROOT / 'tests/slot'), '--integration', *argv],
                                   env=env, capture_output=True, text=True, timeout=PATIENCE)
            assert named.returncode == 0, (argv, named.stdout, named.stderr)
            assert named.stdout.strip() not in ('', str(real)), (argv, named.stdout, named.stderr)
            if argv[-1] == str(script) and argv[0] == sys.executable:
                assert len(named.stdout.split()) == 2, ('no harness home', argv, named.stdout, named.stderr)

        with ThreadPoolExecutor() as pool:
            list(pool.map(named_e2e, ([sys.executable, str(script)], [str(script)], ['python', str(script)],
                     [str(pytest_bin), 'tests/x_e2e_test.py'],
                     ['bash', '-c', f'date +%s.%N > /dev/null; {sys.executable} {script}'],
                     ['bash', '-c', f'{stamp}; {sys.executable} {script}'])))
        print('PASS a Python check named e2e gets its own folders, however it is run, behind run.py\'s stamp too')

        # A web check stays a web check behind macOS's stamp, which runs python3: its lock gives
        # it its own ports.
        web = {**env}
        for port in ('E2E_MOCK_PORT', 'E2E_WEB_PORT', 'E2E_WEBKIT_PORT'):
            web.pop(port, None)
        ported = subprocess.run([str(ROOT / 'tests/slot'), '--integration', 'bash', '-c',
                                 f'{stamp}; echo "$E2E_WEB_PORT" # bun run e2e'],
                                env=web, cwd=tmp, capture_output=True, text=True, timeout=PATIENCE)
        assert ported.returncode == 0 and ported.stdout.strip().isdigit(), (ported.stdout, ported.stderr)
        print("PASS a web e2e check behind run.py's macOS stamp takes the web lock and its ports")

        done = slot(real, locks, state, '--real-dirs')
        seen = json.loads(done.stdout.splitlines()[-1])
        assert seen['XDG_RUNTIME_DIR'] == str(real) and seen['XDG_STATE_HOME'] == str(state), seen
        assert done.returncode != 0, done
        own = real / 'vendetta/control' / f'{state_hash(str(state))}.lock'
        listed = done.stderr.split('left 1 files in the real runtime folder:', 1)
        assert len(listed) == 2 and re.findall(f'{real}/.*', listed[1]) == [str(own)], done.stderr
        print('PASS --real-dirs keeps the real folders; a lock named after its state fails it, another worker\'s not')

        with ThreadPoolExecutor() as pool:
            fits, done = pool.map(lambda length: state_of(real, locks, directory, length), (MAX_STATE, MAX_STATE + 1))
        assert fits.returncode == 0, fits.stderr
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
        env = slot_env(locks, XDG_RUNTIME_DIR=str(real), VENDETTA_SLOTS='1')
        done = subprocess.run([str(ROOT / 'tests/slot'), str(ROOT / 'tests/slot'), 'sh', '-c', 'echo nested'],
                              cwd=directory, env=env, capture_output=True, text=True, timeout=PATIENCE)
        assert done.returncode == 0 and done.stdout.strip() == 'nested', done
        print('PASS a command inside a build slot that asks for one again runs in place')

        # A Deploy round's build waits for no shared slot: here another checkout holds the only one.
        with open(locks / 'slot1', 'a') as holder:
            fcntl.flock(holder, fcntl.LOCK_EX)
            done = subprocess.run([str(ROOT / 'tests/slot'), 'sh', '-c', 'echo round ${VENDETTA_DEPLOY_ROUND:-unset}'],
                                  cwd=directory, env={**env, 'VENDETTA_DEPLOY_ROUND': '1'}, capture_output=True, text=True, timeout=20)
            # The mark stays with the round's own call: a check's own tests/slot calls take slots as ever.
            assert done.returncode == 0 and done.stdout.strip() == 'round unset', done
        print('PASS a Deploy round\'s build takes no shared slot: it runs while another holds the only one')

        # Side by side: each has lock files of its own.
        temp = Path(directory)
        with ThreadPoolExecutor() as pool:
            cases = [pool.submit(leaves, temp, 'build'), pool.submit(ports, temp)]
            cases += [pool.submit(abandoned, temp, how) for how in ('bare', 'deaf', *['scope'] * scopes())]
            cases += [pool.submit(closed, temp, '012'), pool.submit(closed, temp, '012', '--integration')]
            if not EXTRA:
                cases += [pool.submit(closed, temp, streams) for streams in ('0', '1', '2', '01', '02', '12')]
                cases += [pool.submit(leaves, temp, kind) for kind in KINDS if kind != 'build']
                cases += [pool.submit(cut_off, temp, how, ['--integration'])
                          for how in ('group', 'both', 'alone-term', 'killed', 'limit', 'run', 'run-term', 'runpid-term',
                                      'runkilled')]
                cases += [pool.submit(cut_off, temp, how, ['cargo']) for how in ('run', 'run-term')]
                # Not `--gate`: there `timeout` signals the command itself, twice.
                cases += [pool.submit(cut_off, temp, f'timeout-term{again}', ['--integration']) for again in range(4)
                          if shutil.which('timeout')]
                cases += [pool.submit(nested, temp), pool.submit(stuck, temp), pool.submit(waits, temp)]
        for case in cases:
            case.result()
        skipped = f'SKIP ({"this pass is without systemd" if EXTRA else "no systemd user manager"})'
        print(f'{"PASS" if scopes() else skipped} a killed build in its systemd scope keeps no slot')
        print('PASS a slot is held until its command and what a check left ended, also when cut off, and free after')
        desktop.close()


if __name__ == '__main__':
    main()
