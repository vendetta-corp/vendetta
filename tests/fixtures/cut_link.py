#!/usr/bin/env python3
"""A runtime whose links are cut where a test asks: the fake provisioner's sandboxes, each link's
exec behind a relay that watches its lines.

`install(folder, env)` puts it on `env`'s PATH as provisioner `cut` (`runtime = "cut"`), and
returns the `Cuts` a test plans with. A cut waits for the next request of a method (and text),
and is made `when`

  before    nothing of its line was passed on
  half      half of its line was
  after     all of it was
  answered  it ran, and its answer is not passed on

by what `how` does to the exec:

  kill       it dies
  freeze     it stops (SIGSTOP), and the host gives its link up
  close-in   its end toward the sandbox closes
  close-out  its end toward the host closes
  lost       it dies, and nothing tells the sandbox's reporter: its pipe stays open

A plan with `down` keeps every later link from being made, until `Cuts.up`.
"""
import fcntl
import json
import os
from pathlib import Path
import signal
import subprocess
import sys
import threading
import time

HOWS = ('kill', 'freeze', 'close-in', 'close-out', 'lost')
WHENS = ('before', 'half', 'after', 'answered')


class Cuts:
    def __init__(self, folder):
        self.folder = Path(folder)

    def plan(self, method, when, how, text='', down=False):
        """Cuts the link at the next request of `method` holding `text`, once more for each plan."""
        with locked(self.folder) as path:
            plans = json.loads(path.read_text())
            plans.append({'method': method, 'text': text, 'when': when, 'how': how, 'down': down})
            path.write_text(json.dumps(plans))

    def up(self):
        """Lets links be made again."""
        (self.folder / 'down').unlink()

    def left(self):
        with locked(self.folder) as path:
            return json.loads(path.read_text())

    def relay(self):
        """The PID of the newest link's relay."""
        return int((self.folder / 'relay').read_text())


class locked:
    """The plans' file, held against another relay's."""

    def __init__(self, folder):
        self.path = Path(folder) / 'plans.json'

    def __enter__(self):
        self.file = open(self.path)
        fcntl.flock(self.file, fcntl.LOCK_EX)
        return self.path

    def __exit__(self, *_):
        self.file.close()


def install(folder, env, fake):
    folder = Path(folder)
    (folder / 'bin').mkdir(parents=True)
    (folder / 'plans.json').write_text('[]')
    program = folder / 'bin/vendetta-provision-cut'
    program.write_text(f'#!/bin/sh\nexec {sys.executable} {Path(__file__).resolve()} "$@"\n')
    program.chmod(0o755)
    env['PATH'] = f'{folder / "bin"}:{env["PATH"]}'
    env['CUT_LINK_FOLDER'] = str(folder)
    env['CUT_LINK_FAKE'] = str(fake)
    return Cuts(folder)


def provision(arguments):
    """The fake's answer; for a link's exec, the relay before its command."""
    fake = os.environ['CUT_LINK_FAKE']
    request = json.loads(arguments[1]) if arguments[:1] == ['call'] and len(arguments) == 2 else {}
    if request.get('method') != 'exec_command' or 'sandbox-report' not in request['params']['command']:
        os.execv(fake, [fake, *arguments])
    answer = json.loads(subprocess.run([fake, *arguments], capture_output=True, text=True).stdout)
    if 'ok' in answer:
        answer['ok']['argv'] = [sys.executable, str(Path(__file__).resolve()), 'relay', *answer['ok']['argv']]
    print(json.dumps(answer))


def write(fd, data):
    while data:
        data = data[os.write(fd, data):]


class Relay:
    def __init__(self, argv):
        self.folder = Path(os.environ['CUT_LINK_FOLDER'])
        if (self.folder / 'down').exists():
            sys.exit('the sandbox is out of reach')
        self.child = subprocess.Popen(argv, stdin=subprocess.PIPE, stdout=subprocess.PIPE)
        self.inward = self.child.stdin.fileno()
        self.unanswered = {}
        newest = self.folder / f'relay.{os.getpid()}'
        newest.write_text(str(os.getpid()))
        newest.rename(self.folder / 'relay')

    def planned(self, line):
        """The plan `line` meets, which is then done with."""
        if b'"request"' not in line:
            return None
        with locked(self.folder) as path:
            plans = json.loads(path.read_text())
            for plan in plans:
                if f'"{plan["method"]}"'.encode() in line and plan['text'].encode() in line:
                    plans.remove(plan)
                    if plan['down']:
                        (self.folder / 'down').touch()
                    path.write_text(json.dumps(plans))
                    return plan
        return None

    def cut(self, how):
        if how == 'lost':
            if os.fork() == 0:
                # Holds the reporter's pipe open until it ends by itself.
                os.close(0)
                os.close(1)
                os.setsid()
                end = time.monotonic() + 120
                while time.monotonic() < end and running(self.child.pid):
                    time.sleep(.2)
                os._exit(0)
            os._exit(1)
        if how == 'kill':
            os.kill(os.getpid(), signal.SIGKILL)
        if how == 'freeze':
            os.kill(os.getpid(), signal.SIGSTOP)
        if how == 'close-in':
            os.close(self.inward)
        if how == 'close-out':
            os.close(1)
        threading.Event().wait()

    def outward(self):
        for line in self.child.stdout:
            if self.unanswered and b'"response"' in line:
                frame = json.loads(line).get('frame') or {}
                how = self.unanswered.pop((frame.get('c'), (frame.get('frame') or {}).get('id')), None)
                if how:
                    self.cut(how)
            write(1, line)
        os._exit(self.child.wait())

    def run(self):
        threading.Thread(target=self.outward, daemon=True).start()
        for line in sys.stdin.buffer:
            plan = self.planned(line)
            if plan and plan['when'] == 'answered':
                frame = json.loads(line)['frame']
                self.unanswered[(frame['c'], frame['frame']['id'])] = plan['how']
            elif plan:
                part = {'before': 0, 'half': len(line) // 2, 'after': len(line)}[plan['when']]
                write(self.inward, line[:part])
                self.cut(plan['how'])
            write(self.inward, line)
        # The host closed its end: the reporter hears it, and ends.
        self.child.stdin.close()
        threading.Event().wait()


def running(pid):
    """Whether `pid` runs: one that ended and nobody reaped does not."""
    try:
        return Path(f'/proc/{pid}/stat').read_text().rsplit(')', 1)[1].split()[0] not in 'ZX'
    except OSError:
        return False


if __name__ == '__main__':
    if sys.argv[1:2] == ['relay']:
        Relay(sys.argv[2:]).run()
    else:
        provision(sys.argv[1:])
