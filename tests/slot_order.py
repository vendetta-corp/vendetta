#!/usr/bin/env python3
"""tests/slot gives a free slot to whoever has waited longest, and says what a waiter waits for.

With lock folders of the test's own, whose locks the test holds as a tests/slot that knows no line
does. A build waits behind one that is killed and one that is stopped: both are passed, and the
stopped one still has its turn once it goes on. Each goes by the number of slots it came with: one with
more takes those beyond, and changes nothing for the others. Among the checks of a kind one that wants a
taken resource holds up nobody; one that runs alone keeps its turn, but not while it is stopped. A check
run inside one of its kind waits only for a resource it names, a build inside a check for nothing.

It signals only the tests/slot it started.

Run: python3 tests/slot_order.py
"""

import faulthandler
import fcntl
import os
import signal
import subprocess
import sys
import tempfile
from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
SLOT = str(ROOT / 'tests/slot')
sys.path.insert(0, str(ROOT / 'tests/fixtures'))
import reaper  # noqa: E402

# A guard no case comes near but on a very busy machine.
PATIENCE = 240


def environment(locks, slots=1):
    env = {**os.environ, 'VENDETTA_SLOT_LOCKS': str(locks), 'VENDETTA_SLICE': '0', 'RUSTC_WRAPPER': 'true',
           'VENDETTA_MAX_CPU_PRESSURE': '101', 'VENDETTA_MAX_LOAD': '100000', 'VENDETTA_SLOTS': str(slots),
           'VENDETTA_INTEGRATION_SLOTS': '1', 'VENDETTA_TEST_SLOT_ASK_MS': '50', 'VENDETTA_TEST_SLOT_SILENT_MS': '3000'}
    for name in ('VENDETTA_SLOT_HELD', 'VENDETTA_CHECK_HELD', 'VENDETTA_TEST_RUN', 'VENDETTA_SLOT_TOKEN'):
        env.pop(name, None)
    if slots is None:
        env.pop('VENDETTA_SLOTS')
    return env


@contextmanager
def holding(path, how=fcntl.LOCK_EX):
    with open(path, 'a') as file:
        fcntl.flock(file, how)
        yield file


class Waiters:
    """Those waiting, in the order they came; each writes its name once it runs."""

    def __init__(self, folder):
        folder.mkdir()
        self.folder, self.locks, self.started = folder, folder / 'locks', []
        self.locks.mkdir()
        os.mkfifo(folder / 'ran')
        # For both, so it never ends when no one writes.
        self.ran = open(os.open(folder / 'ran', os.O_RDWR), encoding='utf-8')

    def __enter__(self):
        return self

    def __exit__(self, *_):
        for process in self.started:
            if process.poll() is None:
                process.kill()
            process.communicate()
        self.ran.close()

    def add(self, name, *flags, says=None, slots=1, mark=''):
        """Starts one; with `says` returns once it has said it waits for that."""
        process = subprocess.Popen([SLOT, *flags, 'sh', '-c', f'echo {name} > {self.folder}/ran {mark}'], cwd=self.folder,
                                   # An iOS check is one checkout's at a time.
                                   env={**environment(self.locks, slots), 'LINUX_CHECK_OUT': name},
                                   stdin=subprocess.DEVNULL, stderr=subprocess.PIPE, text=True)
        self.started.append(process)
        if says:
            said = process.stderr.readline()
            assert said == f'tests/slot: waiting for {says}\n', (name, said)
        return process

    def next(self):
        return self.ran.readline().strip()


def builds(temp):
    with Waiters(temp / 'builds') as line:
        # Files that are no place of a waiter's as this version names them, one of them locked.
        places = line.locks / 'line-slot'
        places.mkdir()
        for name in ('.DS_Store', '0-77-', '00-notes'):
            (places / name).touch()
        with holding(places / '000 another version'):
            with holding(line.locks / 'slot1'):
                killed = line.add('killed', says='a slot (slot)')
                stopped = line.add('stopped', says='a slot (slot), 1 before this one')
                line.add('third', says='a slot (slot), 2 before this one')
                line.add('fourth', says='a slot (slot), 3 before this one')
                killed.kill()
                stopped.send_signal(signal.SIGSTOP)
            assert [line.next(), line.next()] == ['third', 'fourth']
            stopped.send_signal(signal.SIGCONT)
            assert line.next() == 'stopped'
            assert [path.name for path in places.iterdir()] == ['000 another version']


def counts(temp):
    """With VENDETTA_SLOTS=4 and without it, side by side: the last to come changes nothing for the others."""
    with Waiters(temp / 'counts') as line:
        with holding(line.locks / 'slot2'), holding(line.locks / 'slot1') as first:
            with holding(line.locks / 'slot3'), holding(line.locks / 'slot4'):
                line.add('four', slots=4, says='a slot (slot)')
                line.add('two', slots=None, says='a slot (slot), 1 before this one')
            assert line.next() == 'four'
            six = [f'two{number}' for number in range(6)]
            for number, name in enumerate(six, 1):
                line.add(name, slots=None, says=f'a slot (slot), {number} before this one')
            assert line.add('eight', slots=8).wait(timeout=PATIENCE) == 0
            assert line.next() == 'eight' and len(list(line.locks.glob('line-slot/*'))) == 7
            # One slot at a time, so that they write in turn.
            fcntl.flock(first, fcntl.LOCK_UN)
            assert [line.next() for _ in range(7)] == ['two', *six]


KINDS = ('integration', '', 'integration'), ('web', '# bun run e2e', 'web-checks'), ('ios', '# isim', 'ios')


def alone(temp, kind, mark, lock):
    """A check of any kind that runs alone does so among its kind. It keeps its turn, but not while it is
    stopped, or waits for a resource as others do: then it holds up nobody."""
    with Waiters(temp / f'alone-{kind}') as line:
        desk = 'the desk, which one check at a time may use'
        with holding(line.locks / 'resource-desk'):
            with holding(line.locks / lock, fcntl.LOCK_SH):
                line.add('desk', '--integration', '--exclusive=desk', mark=mark, says=desk)
                line.add('both', '--integration', '--exclusive', '--exclusive=desk', mark=mark, says=desk)
                line.add('plain', '--integration', mark=mark)
                assert line.next() == 'plain'
                first = line.add('alone', '--integration', '--exclusive', mark=mark, says='the running tests to end, to run alone')
                line.add('after', '--integration', mark=mark, says=f'a slot ({kind}), 1 before this one')
                line.add('other', '--integration', mark='# isim' if kind == 'web' else '# bun run e2e')
                assert line.next() == 'other'
                first.send_signal(signal.SIGSTOP)
                assert line.next() == 'after'
                first.send_signal(signal.SIGCONT)
            assert line.next() == 'alone'
        assert [line.next(), line.next()] == ['desk', 'both']
        for process in line.started:
            assert process.wait(timeout=PATIENCE) == 0
        assert not list(line.locks.glob('line-*/*')), 'left in the line'


def crossed(temp):
    """A check that runs alone and builds, beside builds that each run a check, with as many slots."""
    with Waiters(temp / 'crossed') as line:
        os.mkfifo(line.folder / 'go')
        env = environment(line.locks, 2)
        def start(*words):
            process = subprocess.Popen([SLOT, *words], cwd=line.folder, env=env, stdin=subprocess.DEVNULL,
                                       stderr=subprocess.PIPE, text=True)
            line.started.append(process)
            return process
        start('--integration', '--exclusive', 'sh', '-c', f'echo up > ran; read -r _ < go; "{SLOT}" true')
        assert line.next() == 'up'
        jobs = [start('sh', '-c', f'"{SLOT}" --integration true') for _ in range(2)]
        for job in jobs:
            # The one that came second may first have said it waits for the other to take its slot.
            assert any(line == 'tests/slot: waiting for a test that runs alone to end\n' for line in job.stderr), 'not said'
        (line.folder / 'go').write_text('\n')
        assert [process.wait(timeout=PATIENCE) for process in line.started] == [0, 0, 0]


def refused(temp):
    """What can never come is said at once."""
    for variable, value, flags in (('VENDETTA_SLOTS', '0', []), ('VENDETTA_SLOTS', '-1', []), ('VENDETTA_GATE_SLOTS', 'four', ['--gate']),
                                   ('VENDETTA_INTEGRATION_SLOTS', '0', ['--integration']), ('--exclusive', 'a/b', ['--integration', '--exclusive=a/b'])):
        done = subprocess.run([SLOT, *flags, 'true'], cwd=temp, env={**environment(temp / 'refused'), variable: value},
                              capture_output=True, text=True, timeout=PATIENCE)
        assert done.returncode == 64 and f'{variable}={value} ' in done.stderr, done


def nested(temp):
    """A check in a check runs in place when it is of the same kind, but waits for a resource it names."""
    folder, locks = temp / 'nested', temp / 'nested/locks'
    locks.mkdir(parents=True)
    env = environment(locks)
    # No locale: the command gets none either.
    for name in ('LANG', 'LC_ALL', 'LC_CTYPE', 'E2E_MOCK_PORT', 'E2E_WEB_PORT', 'E2E_WEBKIT_PORT'):
        env.pop(name, None)

    def script(name, *lines):
        (folder / name).write_text('\n'.join(('#!/bin/sh', *lines, '')))
        (folder / name).chmod(0o755)
        return str(folder / name)
    # By a script of its own, as tests/slot tells the kind by the command's words.
    kinds = script('kinds', f'"{SLOT}" --integration --exclusive echo check',
                   f'"{SLOT}" --integration sh -c \'echo "$E2E_WEB_PORT" # bun run e2e\'')
    with holding(locks / 'web'):
        done = subprocess.run([SLOT, '--integration', kinds], cwd=temp, env=env, capture_output=True, text=True, timeout=PATIENCE)
    assert done.returncode == 0 and done.stdout.splitlines() == ['check', '5191'], done
    done = subprocess.run([SLOT, 'sh', '-c', 'echo "[$LC_CTYPE]"'], cwd=temp, env=env, capture_output=True, text=True, timeout=PATIENCE)
    assert done.stdout == '[]\n', done
    done = subprocess.run([SLOT, 'sh', '-c', 'echo "[$LC_CTYPE]"'], cwd=temp, env={**env, 'LC_CTYPE': 'C'}, capture_output=True,
                          text=True, timeout=PATIENCE)
    assert done.stdout == '[C]\n', done
    desk = script('desk', f'"{SLOT}" --integration --exclusive=desk echo desk')
    done = subprocess.run([SLOT, '--integration', '--exclusive=desk', desk], cwd=temp, env=env, capture_output=True,
                          text=True, timeout=PATIENCE)
    assert done.returncode == 0 and done.stdout == 'desk\n', done
    with holding(locks / 'resource-desk'):
        waiter = subprocess.Popen([SLOT, '--integration', desk], cwd=temp, env=env, stdout=subprocess.PIPE,
                                  stderr=subprocess.PIPE, text=True)
        said = waiter.stderr.readline()
        assert said == 'tests/slot: waiting for the desk, which one check at a time may use\n', said
    assert waiter.communicate(timeout=PATIENCE)[0] == 'desk\n' and waiter.returncode == 0


def main():
    # Whatever it waits for, it ends: with every thread's stack, and the reaper ends what it started.
    reaper.start()
    faulthandler.dump_traceback_later(PATIENCE, exit=True)
    with tempfile.TemporaryDirectory(prefix='vt-order-') as directory, ThreadPoolExecutor(8) as pool:
        temp = Path(directory)
        cases = [pool.submit(check, temp) for check in (builds, counts, crossed, refused, nested)]
        for case in [*cases, *(pool.submit(alone, temp, *kind) for kind in KINDS)]:
            case.result()
    print('PASS a free slot goes to whoever waited longest, past those killed, stopped or waiting for their own')


if __name__ == '__main__':
    main()
