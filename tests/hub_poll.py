#!/usr/bin/env python3
"""Personal Hub passes read the hub only when what it reads changed, and a
reminder already made still fires on its second. An owned worker supervises the
real `vendetta-personal-hub` plugin over a scripted hub (poll_seconds = 1) and a
native Master; the owned scheduler runs the reminder."""
import ctypes
import json
import os
from pathlib import Path
import signal
import subprocess
import sys
import tempfile
import time

from tmux_control import Worker, atomic_json, process_start
import owned_worker
import tmux_control


# How long passes are watched not reading the hub: a pass a second would read it 4 times.
QUIET = 4


def wait_for(check, description, timeout=30):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        value = check()
        if value:
            return value
        time.sleep(.05)
    raise AssertionError(f'Timed out: {description}')


def master(root):
    ctypes.CDLL(None).prctl(15, b'omp', 0, 0, 0)
    pid = os.getpid()
    session = root / 'master.jsonl'
    session.write_text(json.dumps({'type': 'session', 'id': 'master', 'cwd': str(root)}) + '\n')
    atomic_json(root / 'state/vendetta' / f'{pid}.json', {
        'provider': 'omp', 'pid': pid, 'process_start': process_start(pid),
        'session_id': 'master', 'session_file': str(session), 'state': 'idle',
        'detail': 'Hub poll fixture', 'updated_ms': int(time.time() * 1000),
    })
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(0))
    signal.signal(signal.SIGHUP, lambda *_: sys.exit(0))
    (root / 'master-ready').touch()
    while True:
        time.sleep(1)


def main():
    binary = Path(sys.argv[1]).resolve() if len(sys.argv) > 1 else tmux_control.BINARY
    assert binary.is_file(), f'Build vendetta first: {binary}'
    with tempfile.TemporaryDirectory(prefix='vt-hp-') as temporary:
        root = Path(temporary)
        (root / 'state/vendetta').mkdir(parents=True, mode=0o700)
        vault = root / 'vault'
        (vault / 'Tasks').mkdir(parents=True)
        (vault / 'Hub.yaml').write_text('reminders_enabled: true\n')
        socket = str(root / 'tmux.sock')
        # The reminder's second: past the settling and the quiet window below, with room.
        due = int(time.time()) + 12
        at = time.strftime('%Y-%m-%dT%H:%M:%SZ', time.gmtime(due))
        calls = root / 'backend-calls'
        backend = root / 'hub-backend'
        backend.write_text(
            f'#!{sys.executable}\nimport json, pathlib, sys, time\n'
            f'with pathlib.Path({str(calls)!r}).open("a") as log:\n'
            '    log.write(f"{time.time():.3f} {sys.argv[-1]}\\n")\n'
            'json.load(sys.stdin)\n'
            'operation = sys.argv[-1]\n'
            'if operation == "validate-reminder": print(json.dumps({"eligible": True}))\n'
            'elif operation == "acknowledge-reminder": print(json.dumps({"ok": True}))\n'
            'else: print(json.dumps({"complete": True, "errors": [], "generation": "g", "enabled": True,\n'
            f'    "reminders": [{{"key": "poll-key", "at": {at!r}, "task_id": "t1"}}],\n'
            '    "pending": [], "tasks": []}))\n'
        )
        backend.chmod(0o700)
        config = root / 'config.toml'
        config.write_text(
            f'[plugins.terminal-tmux]\nsocket = {json.dumps(socket)}\n'
            + owned_worker.master_start() +
            '[plugins.personal-hub]\n'
            f'executable = {json.dumps(str(backend))}\nvault = {json.dumps(str(vault))}\n'
            'poll_seconds = 1\n'
        )
        (root / 'bin').mkdir()
        launcher = root / 'bin/omp'
        launcher.write_text(f'#!/bin/sh\nexec {sys.executable} {Path(__file__).resolve()} --master {root}\n')
        launcher.chmod(0o700)
        env = {**os.environ, 'XDG_STATE_HOME': str(root / 'state'), 'XDG_DATA_HOME': str(root / 'data'),
               'TERM': 'xterm-256color'}
        env['PATH'] = str(root / 'bin') + os.pathsep + env['PATH']
        for key in ('TMUX', 'TMUX_PANE'):
            env.pop(key, None)
        prefix = ['tmux', '-S', socket, '-f', '/dev/null']
        scheduler = control = None

        def scans(since=0.0, until=float('inf')):
            if not calls.exists():
                return 0
            return sum(1 for line in calls.read_text().splitlines()
                       if line.split()[1] == 'scan' and since <= float(line.split()[0]) < until)

        try:
            # The Master: in Chats, in its folder.
            folder = owned_worker.master_directory(env, make=True)
            subprocess.check_call([*prefix, 'new-session', '-d', '-s', owned_worker.CHATS, '-c', str(folder),
                                   '/bin/sh', '-i'], env=env)
            tmux_control.BINARY = binary
            control = Worker(socket, env, config=config)
            control.call('create_agent', {'provider': 'omp', 'cwd': str(folder), 'project': owned_worker.CHATS})
            wait_for((root / 'master-ready').exists, 'native Master ready')
            schedules = root / 'state/vendetta/schedules/state.json'

            def state():
                return json.loads(schedules.read_text()) if schedules.exists() else {'records': [], 'history': []}

            def reminder():
                return next((record['schedule'] for record in state()['records']
                             if record['schedule'].get('plugin') == 'personal-hub'), None)
            schedule = wait_for(reminder, 'the reminder schedule')
            assert schedule['at'] == at, schedule
            scheduler = subprocess.Popen([str(binary), '--socket', socket, '--config', str(config),
                                          'schedule', 'run'], env=env, stdin=subprocess.DEVNULL,
                                         stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            # Settled: nothing the hub reads changes, so passes stop reading it.
            time.sleep(3)  # sleep-ok: the scheduler starts and the hub settles before the quiet window
            quiet = time.time()
            assert quiet + QUIET < due, 'the reminder is due before the quiet window ends'
            time.sleep(QUIET)  # sleep-ok: the quiet window measured
            read = scans(quiet)
            assert read <= 1, f'{read} hub scans in {QUIET} quiet seconds at poll_seconds = 1'
            print(f'PASS: {read} hub scans in {QUIET} quiet seconds (poll_seconds = 1)')
            # The reminder fires on its second, from the scheduler, not a pass.
            run = wait_for(lambda: next((entry for entry in state()['history']
                                         if entry['id'] == schedule['id']), None),
                           'the reminder run', timeout=max(5, due - time.time() + 10))
            late = run['started_ms'] / 1000 - due
            assert -0.01 <= late < 1.5, (run, due)
            assert scans(quiet, due) <= 2, calls.read_text()
            print(f'PASS: the reminder ran {late:.2f} s after its time, with the hub left unread')
            # A vault edit is read at the next pass.
            edited = time.time()
            (vault / 'Tasks/new.md').write_text('- [ ] new\n')
            wait_for(lambda: scans(edited), 'a pass after a vault edit', timeout=5)
            first = min(float(line.split()[0]) for line in calls.read_text().splitlines()
                        if line.endswith(' scan') and float(line.split()[0]) >= edited)
            print(f'PASS: a vault edit was read {first - edited:.1f} s later')
        finally:
            if scheduler:
                subprocess.run([str(binary), '--socket', socket, '--config', str(config), 'schedule', 'stop'],
                               env=env, capture_output=True, timeout=30)
                try:
                    scheduler.wait(timeout=20)
                except subprocess.TimeoutExpired:
                    scheduler.kill()
            if control:
                control.close()
            tmux_control.cleanup_servers(socket, env)


if __name__ == '__main__':
    if len(sys.argv) > 2 and sys.argv[1] == '--master':
        master(Path(sys.argv[2]))
    else:
        main()
