"""Keeps tests/slot's locks, which it was started with, until the command has ended.

    python3 tests/fixtures/slot_hold.py PID TOKEN COMMAND...

PID is tests/slot's, which becomes the command once this returns: the locks are then held by a
process of its own session, which no signal to the command's group reaches. When PID has ended it
ends what the command left, whatever carries VENDETTA_TEST_RUN=TOKEN, and only then lets go."""

import os
import select
import signal
import sys

import reaper


def main(pid, token, *command):
    ready, tell = os.pipe()
    if os.fork():
        # tests/slot waits for this, so PID is still its own when the holder starts to watch it. A
        # holder that failed says nothing, and tests/slot then runs nothing.
        os.close(tell)
        sys.exit(not os.read(ready, 1))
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


if __name__ == '__main__':
    main(int(sys.argv[1]), *sys.argv[2:])
