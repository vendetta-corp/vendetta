"""This user's processes where there is no /proc (macOS), from `ps`: the reaper and own_folders read
/proc on Linux and this elsewhere. VENDETTA_PORTABLE=1 takes this path on Linux too, to test it.

`ps` prints a process's arguments and then its environment as one line split at spaces, so a word
with a space in it is cut in two. What the callers look for has none: a `NAME=TOKEN` mark, the
`XDG_*` folders, a tmux `-S` socket under /tmp."""

import os
import subprocess
import sys
import time

PROCFS = os.environ.get('VENDETTA_PORTABLE') != '1' and os.path.isdir('/proc/self')


def listed(environ=False):
    """(pid, words) of each process of this user but this one: its arguments, then with `environ`
    its environment's `NAME=VALUE` words."""
    if environ:
        # BSD ps (macOS) appends the environment with -E, procps with the `e` modifier.
        flags, modifier = (['-E'], []) if sys.platform == 'darwin' else ([], ['e'])
    else:
        flags, modifier = [], []
    done = subprocess.run(['ps', '-A', '-ww', *flags, '-o', 'pid=,uid=,args=', *modifier],
                          capture_output=True, text=True, errors='surrogateescape', check=False)
    me, uid = os.getpid(), str(os.getuid())
    for line in done.stdout.splitlines():
        fields = line.split(None, 2)
        if len(fields) < 3 or not fields[0].isdigit() or fields[1] != uid or int(fields[0]) == me:
            continue
        yield int(fields[0]), fields[2].split(' ')


def environment(words):
    """The `NAME=VALUE` words as a dict; the environment, printed after the arguments, wins."""
    return dict(word.split('=', 1) for word in words[1:] if '=' in word and not word.startswith('='))


def comm(words):
    return os.path.basename(words[0]) if words else '?'


def stat(pid):
    """The state, flags and number of threads /proc has of a process; None once it is gone."""
    try:
        # A name is cut at 15 bytes, which may be in the middle of a letter.
        with open(f'/proc/{pid}/stat', errors='replace') as file:
            fields = file.read().rpartition(')')[2].split()
    except OSError:
        return None
    return (fields[0], int(fields[6]), int(fields[17])) if len(fields) > 17 else None


def environ(pid):
    """Its environment, as bytes; None in the middle of an exec, which shows none until the new program has its own."""
    none = None
    for _ in range(5):
        with open(f'/proc/{pid}/environ', 'rb') as file:
            found = file.read()
        if found:
            return found
        with open(f'/proc/{pid}/stat', errors='replace') as file:
            fields = file.read().rpartition(')')[2].split()
        # One that ends, or is the kernel's own (PF_EXITING, PF_KTHREAD), gets none.
        if fields[0] in 'ZX' or int(fields[6]) & 0x200004:
            return b''
        # Where its environment ends is not set yet.
        if fields[48] == '0':
            return None
        # It begins where it ends: of one that has none for good, of a new program until it has its own.
        if fields[47] == fields[48]:
            if none == fields[47]:
                return b''
            none = fields[47]
            time.sleep(0.001)
        # The exec came between opening and reading.
    return None


def alive(pid):
    """Whether it still has what it held, its open files and ports: not one that has ended and waits for
    its parent to take note."""
    if PROCFS:
        found = stat(pid)
        # The first of its threads can end before the others.
        return found is not None and (found[0] not in 'ZX' or found[2] > 1)
    state = subprocess.run(['ps', '-o', 'stat=', '-p', str(pid)], capture_output=True, text=True, check=False).stdout.strip()
    return bool(state) and state[0] not in 'ZX'


def ending():
    """The processes in the middle of ending, where /proc tells: their environment, and any mark in it, is
    not to be read any more, their open files and ports may still be theirs."""
    # 4 is the kernel's PF_EXITING.
    return [int(name) for name in (os.listdir('/proc') if PROCFS else ())
            if name.isdigit() and (found := stat(name)) and found[1] & 4 and alive(name)]
