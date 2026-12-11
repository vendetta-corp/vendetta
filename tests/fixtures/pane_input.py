"""Waiting until a program has read the keys typed into its terminal, and handled them.

After `send-keys`, a terminal holding no unread input means its program read every key: a key
sent after that comes in a read of its own, so a lone Escape is never taken with the next key
as Alt+key. The program's main thread then asleep means it has also handled them and drawn
what they changed; work they started in the background, such as a call to the worker, is still
the caller's to wait for."""

import fcntl
import os
from pathlib import Path
import struct
import subprocess
import termios
import time


def unread(tty):
    """The bytes typed into `tty` its program has not read yet."""
    descriptor = os.open(tty, os.O_RDONLY | os.O_NOCTTY | os.O_NONBLOCK)
    try:
        return struct.unpack('i', fcntl.ioctl(descriptor, termios.FIONREAD, b'\0' * 4))[0]
    finally:
        os.close(descriptor)


def reader(pid, tty):
    """The program reading `tty`: `pid`, or the descendant it started there, as a shell does."""
    while True:
        try:
            children = Path(f'/proc/{pid}/task/{pid}/children').read_text().split()
        except OSError:
            return pid
        below = [child for child in children if _stdin(child) == tty]
        if not below:
            return pid
        pid = int(below[0])


def _stdin(pid):
    try:
        return os.readlink(f'/proc/{pid}/fd/0')
    except OSError:
        return None


def asleep(pid):
    """Whether the main thread of `pid`, where a terminal program handles its keys and draws,
    sleeps; a process gone counts as asleep. Its other threads may poll on their own."""
    try:
        state = Path(f'/proc/{pid}/stat').read_text().rsplit(')', 1)[1].split()[0]
    except (OSError, IndexError):
        return True
    return state in ('S', 'I', 'Z', 'X')


def read(tty, pid=None, timeout=10, busy=.16):
    """Wait until the program on `tty` has read its input, and with `pid`, until that
    program has handled it: no input left and its main thread asleep, twice in a row. A
    main thread that stays awake `busy` seconds after the read, as one spinning does, is
    taken as done. A terminal gone has none left."""
    deadline = time.monotonic() + timeout
    settled = 0
    read_at = None
    while True:
        try:
            empty = not unread(tty)
        except OSError:
            return
        if empty and read_at is None:
            read_at = time.monotonic()
        if not empty:
            read_at = None
        settled = settled + 1 if empty and (pid is None or asleep(pid)) else 0
        if settled >= (1 if pid is None else 2):
            return
        if read_at is not None and time.monotonic() - read_at > busy:
            return
        if time.monotonic() > deadline:
            raise AssertionError(f'The program on {tty} did not read its input in {timeout} s')
        time.sleep(.003)


def _pane(tmux, *selector):
    """The terminal and program of a pane, or `None` once it is gone. The query is a round
    trip to the server, by which it has written to the pane what it was sent before."""
    try:
        found = tmux('display-message', '-p', *selector, '#{pane_tty} #{pane_pid}').split()
    except (subprocess.CalledProcessError, AssertionError):
        return None
    return (found[0], reader(int(found[1]), found[0])) if len(found) == 2 else None


def read_by(tmux, target, timeout=10):
    """Wait until the program in pane `target` has read and handled what `send-keys` gave
    it, and tmux shows what it drew; `tmux` runs a tmux command on the test's server and
    returns its output. A pane gone, as after a key that quits its program, has nothing
    left to read."""
    pane = _pane(tmux, '-t', target)
    if pane:
        read(*pane, timeout=timeout)
        drawn(tmux, target)


def drawn(tmux, target, timeout=2):
    """Wait until two captures of pane `target` in a row agree: tmux may still be reading
    a long redraw. A screen that keeps moving, as a spinner does, ends the wait at `timeout`."""
    deadline = time.monotonic() + timeout
    try:
        last = tmux('capture-pane', '-p', '-t', target)
        while time.monotonic() < deadline:
            now = tmux('capture-pane', '-p', '-t', target)
            if now == last:
                return
            last = now
    except (subprocess.CalledProcessError, AssertionError):
        return


def read_through(tmux, client):
    """Wait until keys typed into tmux client `client`'s terminal (its name) reach the program
    in the client's pane and it reads and handles them: tmux reads them first."""
    read(client)
    pane = _pane(tmux, '-c', client)
    if pane:
        read(*pane)


def quiet():
    """A short window after a key was handled, for checks that it did nothing: no change to wait for."""
    time.sleep(.2)  # sleep-ok: a window for a key to act, which it must not
