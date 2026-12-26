"""Fixture processes die with the test that started them.

`start()` marks the test's environment with a token of its own (`VENDETTA_TEST_OWNER`), which
every process it starts inherits: tmux servers, which daemonize and leave the test's process
tree, their panes, workers, plugins, and choosers. A reaper in a session of its own holds one
end of a pipe whose other end only the test holds; however the test ends, normally, by an
exception, Ctrl-C, or SIGKILL, the pipe closes, and the reaper stops every process that
carries the token. A process started with a scrubbed environment carries no token, so the
test still stops what it started in `finally`; the reaper is for what that misses.

`at_end(COMMAND)` has a second such process run COMMAND once the test is gone, for what outlives
its processes: containers, their volumes and network (tests/fixtures/cluster.py).

`kill_marked(name, token)` stops every process whose environment has `name=token`; the test
slots (tests/slot) mark each check with `VENDETTA_TEST_RUN`, which tests leave alone, and stop
what remains when it ends, but the `SHARED` ones.

`sweep()` stops the tmux servers whose `-S` socket, and the SSH master connections whose
control socket, lies under a /tmp/vendetta-* or /tmp/vt-* folder that no longer exists:
fixtures of tests killed before even their reaper could act. One whose folder exists, or whose
socket is anywhere else, is never touched. An SSH master rewrites its own command line and
environment as its title (`ssh: PATH [mux]`), so it carries no token: a test that has the
worker reach a host over SSH ends its masters itself (`end_ssh_masters`).

    python3 tests/fixtures/reaper.py sweep   lists and stops those servers and masters

Processes are read from /proc; without it (macOS) from `ps` (tests/fixtures/procs.py),
which shows no environment, so no mark, of macOS's own programs.
"""

import os
from pathlib import Path
import signal
import subprocess
import sys
import time
import uuid

try:
    from fixtures import procs
except ImportError:
    # Run as the reaper (`python3 -I`), this folder is not on sys.path.
    import importlib.util
    _spec = importlib.util.spec_from_file_location('procs', Path(__file__).with_name('procs.py'))
    procs = importlib.util.module_from_spec(_spec)
    _spec.loader.exec_module(procs)

OWNER = 'VENDETTA_TEST_OWNER'
RUN = 'VENDETTA_TEST_RUN'
# Daemons one command starts and other checkouts' use from then on (the compile cache's server,
# GnuPG's, libvirt's, rootless Podman's network and pause processes), and what serves one container
# (conmon, rootlessport): that ends with the container, which who started it removes.
SHARED = {'sccache', 'gpg-agent', 'keyboxd', 'scdaemon', 'dirmngr',
          'libvirtd', 'virtqemud', 'virtlogd', 'virtlockd', 'virtnetworkd', 'virtstoraged',
          'catatonit', 'conmon', 'rootlessport', 'aardvark-dns', 'slirp4netns', 'pasta'}

# Seconds from SIGTERM to SIGKILL.
GRACE = float(os.environ.get('VENDETTA_TEST_GRACE_MS', '3000')) / 1000

# The write end of the reaper's pipe, held open for this process's life.
_pipe = None


def start():
    """Marks this process's children with a new token and starts the reaper that stops them
    once this process and any fork of it are gone. Idempotent."""
    global _pipe
    if _pipe is not None:
        return
    token = uuid.uuid4().hex
    _pipe = _watch('reap', OWNER, token)
    os.environ[OWNER] = token


def _watch(*words):
    """Starts a detached `reaper.py WORDS` that acts once the pipe whose write end this returns
    closes: once this process and its forks are gone."""
    read, write = os.pipe()
    subprocess.Popen([sys.executable, '-I', __file__, *words], pass_fds=(read,),
                     env={**unmarked(), 'VENDETTA_REAPER_FD': str(read)}, start_new_session=True,
                     stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                     close_fds=True).wait()
    os.close(read)
    # Not inherited across exec, so only this process and its forks hold the pipe open.
    os.set_inheritable(write, False)
    return write


def unmarked():
    """The environment without the marks a test's processes are stopped by."""
    return {key: value for key, value in os.environ.items() if key not in (OWNER, RUN)}


def at_end(command):
    """Runs `command` once this process and its forks are gone, however they end."""
    _watch('then', *command)


def _marked(name, token):
    """The command name of each process marked so, by PID, less the shared ones, and whether another may be:
    one in the middle of an exec shows no mark."""
    if not procs.PROCFS:
        word = f'{name}={token}'
        return {pid: comm for pid, words in procs.listed(environ=True)
                if word in words[1:] and (comm := procs.comm(words)) not in SHARED}, False
    marker = f'{name}={token}'.encode()
    me = os.getpid()
    uid = os.getuid()
    found, unsure = {}, False
    for entry in os.scandir('/proc'):
        if not entry.name.isdigit() or int(entry.name) == me:
            continue
        try:
            if entry.stat().st_uid != uid:
                continue
            environ = procs.environ(entry.name)
            if environ is None:
                unsure = True
                continue
            if marker not in environ.split(b'\0'):
                continue
            comm = Path(f'/proc/{entry.name}/comm').read_text(errors='replace').strip()
            called = os.path.basename(Path(f'/proc/{entry.name}/cmdline').read_bytes().split(b'\0')[0]).decode(errors='replace')
        except OSError:
            continue
        # Podman's pasta runs as `passt.avx2`, called `pasta`; a passt called so is a test VM's own.
        if not {comm, called} & SHARED:
            found[int(entry.name)] = comm
    return found, unsure


def kill_marked(name, token, grace=GRACE):
    """Stops every process of this user whose environment has `name=token`: SIGTERM once,
    as a second one cuts some programs' cleaning up short, then SIGKILL `grace` seconds later.
    Returns the command name of each process it signalled, by PID, once they have ended and what they
    held is free. After `grace` twenty times over, a minute, it names those that do not end, or that
    something without the mark keeps starting, and leaves them."""
    signalled, asked, killed, began = {}, {}, {}, None
    while True:
        found, unsure = _marked(name, token)
        # Each has its own time: `ps` can take seconds on a loaded Mac, and miss one at first.
        now = time.monotonic()
        if began is None:
            # One of these may have had the mark. Others that are not to be read have not: a container's, the session's.
            began, ending = now, procs.ending()
        # One that is ending shows no mark, and still has its ports.
        left = {pid: comm for pid, comm in signalled.items() if pid not in found and procs.alive(pid)} | found
        if not left and not (now - began <= grace and (unsure or any(map(procs.alive, ending)))):
            break
        if now - began > 20 * grace:
            print(f'gave up on processes that do not end or keep coming: {", ".join(sorted(set(left.values())))}', file=sys.stderr)
            break
        for pid, comm in found.items():
            if pid not in asked:
                number, asked[pid] = signal.SIGTERM, now
            elif pid not in killed and now - asked[pid] >= grace:
                number, killed[pid] = signal.SIGKILL, now
            else:
                continue
            signalled[pid] = comm
            try:
                os.kill(pid, number)
            except OSError:
                pass
        time.sleep(0.1)
    return signalled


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


def _ssh_master_socket(words):
    """The control socket an SSH master's title (`ssh: PATH [mux]`) names, or, for one started
    on its own (`ssh -N -o ControlMaster=auto …`), its ControlPath, `%C` in it; else None."""
    title = ' '.join(words).rstrip()
    if title.startswith('ssh: ') and title.endswith(' [mux]'):
        return title[len('ssh: '):-len(' [mux]')]
    if '-N' in words and 'ControlMaster=auto' in words:
        return next((word.split('=', 1)[1] for word in words if word.startswith('ControlPath=')), None)
    return None


def _sockets():
    """(pid, socket, name) of this user's tmux servers, by their -S socket, and SSH masters, by their
    control socket; name `tmux: server` or `ssh`."""
    if not procs.PROCFS:
        yield from _ps_sockets()
        return
    uid = os.getuid()
    for entry in os.scandir('/proc'):
        if not entry.name.isdigit():
            continue
        try:
            if entry.stat().st_uid != uid:
                continue
            comm = Path(f'/proc/{entry.name}/comm').read_text(errors='replace').strip()
            if comm not in ('tmux: server', 'ssh'):
                continue
            argv = [os.fsdecode(word) for word in
                    Path(f'/proc/{entry.name}/cmdline').read_bytes().split(b'\0')]
        except OSError:
            continue
        if comm == 'ssh':
            # The title is one string, padded with NULs over what was the environment.
            socket = _ssh_master_socket([word for word in argv if word])
        else:
            socket = _tmux_socket(argv[:-1])
        if socket and socket.startswith('/'):
            yield int(entry.name), socket, comm


def _ps_sockets():
    """`_sockets` from ps: a tmux server is any tmux of ours naming a socket (its client
    there too, as orphaned as it); an SSH master's title is its arguments."""
    for pid, words in procs.listed():
        socket, comm = _ssh_master_socket(words), 'ssh'
        if socket is None and procs.comm(words) == 'tmux':
            socket, comm = _tmux_socket(words), 'tmux: server'
        if socket and socket.startswith('/'):
            yield pid, socket, comm


def ssh_masters(folder):
    """(pid, socket) of this user's SSH masters whose control socket is under `folder`."""
    folder = os.path.normpath(folder) + '/'
    return [(pid, socket) for pid, socket, comm in _sockets()
            if comm == 'ssh' and os.path.normpath(socket).startswith(folder)]


def _stop(pids, grace=3.0):
    """SIGTERM, then SIGKILL to those still running after `grace` seconds, which have as long to end."""
    for number in (signal.SIGTERM, signal.SIGKILL):
        for pid in pids:
            try:
                os.kill(pid, number)
            except OSError:
                pass
        deadline = time.monotonic() + grace
        while (pids := [pid for pid in pids if procs.alive(pid)]) and time.monotonic() < deadline:
            time.sleep(0.1)


def end_ssh_masters(folder, grace=5.0):
    """Ends the SSH masters whose control socket is under `folder`, as their owner would:
    `ssh -O exit` on each socket, then a signal to any still running after `grace` seconds.
    Returns (ended, stopped): the masters found, and those that needed the signal."""
    found = ssh_masters(folder)
    sockets = {path for _, socket in found
               for path in (Path(socket).parent.glob('*') if socket.endswith('/%C') else [Path(socket)])
               if path.is_socket()}
    for socket in sockets:
        subprocess.run(['ssh', '-F', '/dev/null', '-o', f'ControlPath={socket}', '-O', 'exit', 'fixture'],
                       stdin=subprocess.DEVNULL, capture_output=True, timeout=10, check=False)
    deadline = time.monotonic() + grace
    while time.monotonic() < deadline and (any(procs.alive(pid) for pid, _ in found) or ssh_masters(folder)):
        time.sleep(0.1)
    stopped = ssh_masters(folder)
    _stop([pid for pid, _ in stopped])
    return found, stopped


def orphaned_servers():
    """(pid, socket, name) of this user's tmux servers whose -S socket, and SSH masters whose control
    socket, is under a /tmp/vendetta-* or /tmp/vt-* folder that no longer exists."""
    found = []
    for pid, socket, comm in _sockets():
        parts = Path(os.path.normpath(socket)).parts
        if len(parts) < 4 or parts[1] != 'tmp' or not parts[2].startswith(('vendetta-', 'vt-')):
            continue
        if not os.path.lexists(os.path.join('/', parts[1], parts[2])):
            found.append((pid, socket, comm))
    return found


def sweep(verbose=False):
    """Stops the tmux servers and SSH masters `orphaned_servers` lists. Returns (pid, socket) of each."""
    found = orphaned_servers()
    if verbose:
        for pid, socket, comm in found:
            print(f'stopping {comm} {pid} ({socket})')
    _stop([pid for pid, _, _ in found])
    return [(pid, socket) for pid, socket, _ in found]


def _until_gone():
    """Returns once every holder of the pipe's other end is gone."""
    read = int(os.environ.pop('VENDETTA_REAPER_FD'))
    while True:
        try:
            if not os.read(read, 1):
                break
        except InterruptedError:
            continue


if __name__ == '__main__':
    if sys.argv[1:2] in (['reap'], ['then']):
        # Detached, so the test has no child of its own to account for.
        if os.fork():
            os._exit(0)
        signal.signal(signal.SIGINT, signal.SIG_IGN)
        signal.signal(signal.SIGHUP, signal.SIG_IGN)
        _until_gone()
        if sys.argv[1] == 'reap':
            kill_marked(*sys.argv[2:4])
        else:
            os.execvp(sys.argv[2], sys.argv[2:])
    elif sys.argv[1:] == ['sweep']:
        if not sweep(verbose=True):
            print('no orphaned fixture tmux servers or SSH masters')
    else:
        sys.exit(__doc__)
