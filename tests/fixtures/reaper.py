"""Fixture processes die with the test that started them.

`start()` marks the test's environment with a token of its own (`VENDETTA_TEST_OWNER`), which
every process it starts inherits: tmux servers, which daemonize and leave the test's process
tree, their panes, workers, plugins, and choosers. A reaper in a session of its own holds one
end of a pipe whose other end only the test holds; however the test ends, normally, by an
exception, Ctrl-C, or SIGKILL, the pipe closes, and the reaper stops every process that
carries the token. A process started with a scrubbed environment carries no token, so the
test still stops what it started in `finally`; the reaper is for what that misses.

`kill_marked(name, token)` stops every process whose environment has `name=token`; the test
runner marks each check with `VENDETTA_TEST_RUN`, which tests leave alone, and stops what
remains when it ends.

`sweep()` stops the tmux servers whose `-S` socket lies under a /tmp/vendetta-* or /tmp/vt-* folder that no
longer exists: fixtures of tests killed before even their reaper could act. A server whose
folder exists, or whose socket is anywhere else, is never touched.

    python3 tests/fixtures/reaper.py sweep   lists and stops those servers
"""

import os
from pathlib import Path
import signal
import subprocess
import sys
import time
import uuid

OWNER = 'VENDETTA_TEST_OWNER'
RUN = 'VENDETTA_TEST_RUN'

# The write end of the reaper's pipe, held open for this process's life.
_pipe = None


def start():
    """Marks this process's children with a new token and starts the reaper that stops them
    once this process and any fork of it are gone. Idempotent."""
    global _pipe
    if _pipe is not None:
        return
    token = uuid.uuid4().hex
    read, write = os.pipe()
    env = {key: value for key, value in os.environ.items() if key not in (OWNER, RUN)}
    subprocess.Popen([sys.executable, '-I', __file__, 'reap', OWNER, token], pass_fds=(read,),
                     env={**env, 'VENDETTA_REAPER_FD': str(read)}, start_new_session=True,
                     stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                     close_fds=True).wait()
    os.close(read)
    # Not inherited across exec, so only this process and its forks hold the pipe open.
    os.set_inheritable(write, False)
    _pipe = write
    os.environ[OWNER] = token


def _marked(name, token):
    marker = f'{name}={token}'.encode()
    me = os.getpid()
    uid = os.getuid()
    found = []
    for entry in os.scandir('/proc'):
        if not entry.name.isdigit() or int(entry.name) == me:
            continue
        try:
            if entry.stat().st_uid != uid:
                continue
            with open(f'/proc/{entry.name}/environ', 'rb') as file:
                environ = file.read()
        except OSError:
            continue
        if marker in environ.split(b'\0'):
            found.append(int(entry.name))
    return found


def kill_marked(name, token, grace=3.0):
    """Stops every process of this user whose environment has `name=token`: SIGTERM, then
    SIGKILL after `grace` seconds. Returns the command name of each process it signalled, by PID."""
    signalled = {}
    deadline = time.monotonic() + grace
    while True:
        pids = _marked(name, token)
        if not pids:
            return signalled
        number = signal.SIGTERM if time.monotonic() < deadline else signal.SIGKILL
        for pid in pids:
            if pid not in signalled:
                try:
                    signalled[pid] = Path(f'/proc/{pid}/comm').read_text().strip()
                except OSError:
                    signalled[pid] = '?'
            try:
                os.kill(pid, number)
            except OSError:
                pass
        if number == signal.SIGKILL and time.monotonic() > deadline + 2:
            return signalled
        time.sleep(0.1)


def _tmux_socket(argv):
    """The `-S` path in a tmux command line's options, or None."""
    words = iter(argv[1:])
    for word in words:
        if not word.startswith('-') or word == '--':
            return None
        if word == '-S':
            return next(words, None)
        if word.startswith('-S'):
            return word[2:]
        if word in ('-c', '-f', '-L', '-T'):
            next(words, None)
    return None


def orphaned_servers():
    """(pid, socket) of this user's tmux servers whose -S socket is under a /tmp/vendetta-* or /tmp/vt-*
    folder that no longer exists."""
    uid = os.getuid()
    found = []
    for entry in os.scandir('/proc'):
        if not entry.name.isdigit():
            continue
        try:
            if entry.stat().st_uid != uid:
                continue
            comm = Path(f'/proc/{entry.name}/comm').read_text().strip()
            if comm != 'tmux: server':
                continue
            argv = [os.fsdecode(word) for word in
                    Path(f'/proc/{entry.name}/cmdline').read_bytes().split(b'\0')[:-1]]
        except OSError:
            continue
        socket = _tmux_socket(argv)
        if not socket or not socket.startswith('/'):
            continue
        parts = Path(os.path.normpath(socket)).parts
        if len(parts) < 4 or parts[1] != 'tmp' or not parts[2].startswith(('vendetta-', 'vt-')):
            continue
        if not os.path.lexists(os.path.join('/', parts[1], parts[2])):
            found.append((int(entry.name), socket))
    return found


def sweep(verbose=False):
    """Stops the tmux servers `orphaned_servers` lists. Returns them."""
    found = orphaned_servers()
    for pid, socket in found:
        if verbose:
            print(f'stopping tmux server {pid} ({socket})')
        try:
            os.kill(pid, signal.SIGTERM)
        except OSError:
            pass
    deadline = time.monotonic() + 3
    while time.monotonic() < deadline and any(Path(f'/proc/{pid}').exists() for pid, _ in found):
        time.sleep(0.1)
    for pid, _ in found:
        try:
            os.kill(pid, signal.SIGKILL)
        except OSError:
            pass
    return found


def _reap(name, token):
    read = int(os.environ['VENDETTA_REAPER_FD'])
    while True:
        try:
            if not os.read(read, 1):
                break
        except InterruptedError:
            continue
    kill_marked(name, token)


if __name__ == '__main__':
    if sys.argv[1:2] == ['reap']:
        # Detached, so the test has no child of its own to account for.
        if os.fork():
            os._exit(0)
        signal.signal(signal.SIGINT, signal.SIG_IGN)
        signal.signal(signal.SIGHUP, signal.SIG_IGN)
        _reap(*sys.argv[2:4])
    elif sys.argv[1:] == ['sweep']:
        if not sweep(verbose=True):
            print('no orphaned fixture tmux servers')
    else:
        sys.exit(__doc__)
