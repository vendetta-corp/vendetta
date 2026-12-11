"""This user's processes where there is no /proc (macOS), from `ps`: the reaper and own_folders read
/proc on Linux and this elsewhere. VENDETTA_PORTABLE=1 takes this path on Linux too, to test it.

`ps` prints a process's arguments and then its environment as one line split at spaces, so a word
with a space in it is cut in two. What the callers look for has none: a `NAME=TOKEN` mark, the
`XDG_*` folders, a tmux `-S` socket under /tmp."""

import os
import subprocess
import sys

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


def alive(pid):
    try:
        os.kill(pid, 0)
    except ProcessLookupError:
        return False
    except OSError:
        return True
    return True
