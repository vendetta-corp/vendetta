"""Passes a wrapper's signals on: tests/run.py and own_folders.py start each check in a session of its
own, so a signal to their group does not reach it, and send it each one they get, once."""

import contextlib
import os
import signal
import sys
import time

SIGNALS = (signal.SIGHUP, signal.SIGINT, signal.SIGTERM)
# What this process was sent, in order.
heard = []
_last = {}
_child = None


def _hear(number, _):
    # `timeout` signals its command and then the group: the same signal twice within a second is one.
    now = time.monotonic()
    again = now - _last.get(number, -9) <= 1
    _last[number] = now
    if not again:
        heard.append(number)
        if _child:
            send(_child, number)


def listen(child=None):
    """From here on signals are noted in `heard` and sent to `child`, but those ignored already (`nohup`)."""
    global _child
    _child = child
    for number in SIGNALS:
        if signal.getsignal(number) != signal.SIG_IGN:
            signal.signal(number, _hear)


def send(child, number):
    """Sends `number` to the session `child` leads, unless it has ended."""
    if child.poll() is None:
        with contextlib.suppress(OSError):
            os.killpg(child.pid, number)


def pass_on(child, told):
    """Sends `child` what was heard after its first `told`; returns how many it has been told now."""
    new = heard[told:]
    for number in new:
        send(child, number)
    return told + len(new)


def stop_if_heard():
    if heard:
        raise SystemExit(1)


def end(number):
    """Ends this process of the signal, so a script that called it stops too."""
    sys.stdout.flush()
    signal.signal(number, signal.SIG_DFL)
    os.kill(os.getpid(), number)
