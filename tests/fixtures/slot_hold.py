"""Keeps tests/slot's locks until the command it becomes, and what that left running, have ended.

`hold(TOKEN, COMMAND)` is called by the process that has the locks and is about to become the command:
they are then held by a process of its own session, which no signal to the command's group reaches. When
the command has ended it ends what that left, whatever carries VENDETTA_TEST_RUN=TOKEN, and only then
lets go."""

import os
import select
import signal
import sys

import reaper


def hold(token, command):
    """Returns once the holder watches this process. One that failed says nothing, and nothing may run."""
    pid = os.getpid()
    ready, tell = os.pipe()
    if os.fork():
        # The holder sees this still running, so PID is not another's by then.
        os.close(tell)
        if not os.read(ready, 1):
            sys.exit(1)
        os.close(ready)
        return
    os.setsid()
    for number in (signal.SIGHUP, signal.SIGINT, signal.SIGQUIT, signal.SIGTERM):
        signal.signal(number, signal.SIG_IGN)
    # Its stderr is the command's, to name what it ended; a reader of the output waits for no more.
    null = os.open(os.devnull, os.O_RDWR)
    os.dup2(null, 0)
    os.dup2(null, 1)
    if hasattr(select, 'kqueue'):
        queue = select.kqueue()
        queue.control([select.kevent(pid, select.KQ_FILTER_PROC, select.KQ_EV_ADD, select.KQ_NOTE_EXIT)], 0)
    else:
        ended = os.pidfd_open(pid)
    os.write(tell, b'.')
    if hasattr(select, 'kqueue'):
        queue.control(None, 1)
    else:
        select.select([ended], [], [])
    if token and (left := reaper.kill_marked(reaper.RUN, token)):
        names = ', '.join(f'{pid} {comm}' for pid, comm in sorted(left.items()))
        print(f'tests/slot: stopped what {" ".join(command)[:120]!r} left running: {names}', file=sys.stderr)
    sys.exit()
