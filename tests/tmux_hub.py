#!/usr/bin/env python3
"""Private Hub authorization from real `vendetta service call personal-hub` children in isolated tmux panes:
the owned worker supervises the real `vendetta-personal-hub` plugin, whose service
only the configured Master's descendants may call."""
import ctypes
import json
import os
from pathlib import Path
import shlex
import signal
import subprocess
import sys
import tempfile
import time

from tmux_control import Worker, atomic_json, process_start
import owned_worker  # noqa: E402
import tmux_control


def wait_for(check, description):
    deadline = time.monotonic() + 20
    while time.monotonic() < deadline:
        value = check()
        if value:
            return value
        time.sleep(.05)
    raise AssertionError(f'Timed out: {description}')


def agent(root, role, socket, binary):
    ctypes.CDLL(None).prctl(15, b'omp', 0, 0, 0)
    pid = os.getpid()
    directory = root / role
    directory.mkdir()
    session = directory / 'session.jsonl'
    session.write_text(json.dumps({'type': 'session', 'id': role, 'cwd': str(root)}) + '\n')
    atomic_json(root / 'state/vendetta' / f'{pid}.json', {
        'provider': 'omp', 'pid': pid, 'process_start': process_start(pid),
        'session_id': role, 'session_file': str(session), 'state': 'idle',
        'detail': 'Isolated Hub authorization fixture', 'updated_ms': int(time.time() * 1000),
    })
    def stop(signum, frame):
        raise SystemExit(0)
    signal.signal(signal.SIGTERM, stop)
    signal.signal(signal.SIGHUP, stop)
    (directory / 'ready').touch()
    while True:
        for request in directory.glob('request-*.json'):
            response = directory / request.name.replace('request-', 'response-', 1)
            if response.exists():
                continue
            # The agent runs the CLI, as its shell would.
            done = subprocess.run([str(binary), 'service', 'call', 'personal-hub',
                                   json.loads(request.read_text())['operation']],
                                  capture_output=True, text=True, timeout=30)
            atomic_json(response, {'code': done.returncode, 'stdout': done.stdout, 'stderr': done.stderr})
        time.sleep(.02)


def main():
    binary = Path(sys.argv[1]).resolve() if len(sys.argv) > 1 else tmux_control.BINARY
    assert binary.is_file(), f'Build vendetta first: {binary}'
    script = Path(__file__).resolve()
    with tempfile.TemporaryDirectory(prefix='vendetta-hub-auth-') as temporary:
        root = Path(temporary)
        hooks = root / 'state/vendetta'
        hooks.mkdir(parents=True, mode=0o700)
        vault = root / 'vault'
        vault.mkdir()
        socket = str(root / 'tmux.sock')
        backend = root / 'hub-backend'
        backend.write_text(
            f'#!{sys.executable}\nimport json, pathlib, sys\n'
            f'path = pathlib.Path({str(root / "backend-calls")!r})\n'
            'with path.open("a") as log: log.write(sys.argv[-1] + "\\n")\n'
            'json.load(sys.stdin)\n'
            'operation = sys.argv[-1]\n'
            'if operation == "validate-reminder": print(json.dumps({"eligible": False}))\n'
            'elif operation == "acknowledge-reminder": print(json.dumps({"ok": True}))\n'
            'else: print(json.dumps({"complete": True, "errors": [], "generation": "g", "enabled": True,\n'
            '    "reminders": [{"key": "fixture-key", "at": "2033-01-01T09:00:00Z", "task_id": "t1"}],\n'
            '    "pending": [], "tasks": [{"id": "private-fixture-task",\n'
            '        "capture_source": {"kind": "messaging-app", "text": "made in the app"}}]}))\n'
        )
        backend.chmod(0o700)
        (root / 'config.toml').write_text(
            f'[plugins.host-tmux]\nsocket = {json.dumps(socket)}\n'
            + owned_worker.master_start() +
            '[plugins.personal-hub]\n'
            f'executable = {json.dumps(str(backend))}\nvault = {json.dumps(str(vault))}\n'
        )
        (root / 'bin').mkdir()
        launcher = root / 'bin/omp'
        launcher.write_text('#!/bin/sh\nexec ' + shlex.join([
            sys.executable, str(script), '--agent', str(root), 'master', socket, str(binary)]) + '\n')
        launcher.chmod(0o700)
        env = {**os.environ, 'XDG_STATE_HOME': str(root / 'state'), 'XDG_DATA_HOME': str(root / 'data'),
               'TERM': 'xterm-256color'}
        env['PATH'] = str(root / 'bin') + os.pathsep + env['PATH']
        for key in ('TMUX', 'TMUX_PANE'):
            env.pop(key, None)
        prefix = ['tmux', '-S', socket, '-f', '/dev/null']
        def tmux(*args):
            return subprocess.check_output([*prefix, *args], env=env, text=True, stderr=subprocess.PIPE).strip()
        def public_processes():
            panes = tmux('list-panes', '-a', '-F',
                         '#{pane_id} #{pane_pid} #{pane_current_command}')
            details = [panes]
            for pane in panes.splitlines():
                pid = pane.split()[1]
                for selector in ('-p', '--ppid'):
                    result = subprocess.run(
                        ['ps', selector, pid, '-o', 'pid,ppid,comm,args'],
                        capture_output=True, text=True, check=False)
                    details.append(result.stdout.strip())
            return '\n'.join(details)
        def launch(role, project, window=False, cwd=root):
            command = shlex.join([sys.executable, str(script), '--agent', str(root), role, socket, str(binary)])
            if window:
                tmux('new-window', '-d', '-t', project, '-c', str(cwd), command)
            else:
                tmux('new-session', '-d', '-s', project, '-c', str(cwd), command)
            wait_for(lambda: (root / role / 'ready').exists(), f'{role} ready')
        sequence = 0
        control = None
        def call(role):
            nonlocal sequence
            sequence += 1
            directory = root / role
            atomic_json(directory / f'request-{sequence}.json', {'operation': 'snapshot'})
            response = directory / f'response-{sequence}.json'
            wait_for(response.exists, f'{role} Hub response')
            return json.loads(response.read_text())
        try:
            # Multiple argv bypasses default-shell -c: fish otherwise remains
            # the pane root with sh as its child, correctly failing the guard.
            # The Master: in Chats, in its folder.
            folder = owned_worker.master_directory(env, make=True)
            tmux('new-session', '-d', '-s', owned_worker.CHATS, '-c', str(folder), '/bin/sh', '-i')
            tmux_control.BINARY = binary
            control = Worker(socket, env, config=root / 'config.toml')
            placement = control.call('create_agent', {
                'provider': 'omp', 'cwd': str(folder), 'project': owned_worker.CHATS})
            assert tmux_control.physical_tmux(placement)[-1] == socket
            assert tmux('display-message', '-p', '-t', placement['pane'], '#{session_name}:#{window_index}') == f'{owned_worker.CHATS}:0'
            wait_for(lambda: (root / 'master/ready').exists(), 'native Master ready')
            wait_for(lambda: any(service['name'] == 'personal-hub' and service['plugin'] == 'personal-hub'
                                 for service in control.call('services')['services']),
                     'the personal-hub plugin serving')
            agents = control.call('list_agents')['agents']
            assert len(agents) == 1 and agents[0]['server_key'] == placement['server_key'], agents
            assert agents[0]['project'] == owned_worker.CHATS and agents[0].get('master'), agents
            # The command is a real descendant of the Master, and the worker
            # checks its ancestry, not its own.
            result = call('master')
            assert result['code'] == 0, (result, public_processes())
            payload = json.loads(result['stdout'])
            assert [task['id'] for task in payload['tasks']] == ['private-fixture-task'], payload
            # The plugin's reminder is its Master schedule, guarded by its service.
            schedules = root / 'state/vendetta/schedules/state.json'
            def reminder():
                if not schedules.exists():
                    return None
                return next((record for record in json.loads(schedules.read_text())['records']
                             if record['schedule'].get('plugin') == 'personal-hub'), None)
            record = wait_for(reminder, 'the reminder schedule')
            schedule = record['schedule']
            assert schedule['master'] is True and schedule['session_id'] == 'master', schedule
            assert schedule['tmux_session'] == owned_worker.CHATS and schedule['at'] == '2033-01-01T09:00:00Z', schedule
            assert schedule['guard'] == {'service': 'personal-hub', 'method': 'guard',
                                         'args': {'kind': 'reminder', 'key': 'fixture-key'}}, schedule
            assert schedule['prompt'].startswith('Personal hub reminder intent, key fixture-key.'), schedule
            # Hidden from a caller that is not the owner.
            listed = owned_worker.call_without_terminal(env, 'list_schedules')['result']['schedules']
            assert not any(entry['schedule']['id'] == schedule['id'] for entry in listed), listed
            assert control.call('service_call', {'service': 'personal-hub', 'method': 'guard',
                                                 'args': {'kind': 'reminder', 'key': 'fixture-key'}}) \
                == {'eligible': False}
            # Run now: the scheduler asks the plugin, which says no: suppressed,
            # nothing sent; the plugin tells the hub and drops the schedule.
            ran = subprocess.run([str(binary), '--socket', socket, '--config', str(root / 'config.toml'),
                                  'schedule', 'run-now', '--id', schedule['id']],
                                 env=env, capture_output=True, text=True, timeout=120)
            assert ran.returncode == 0, (ran.stdout, ran.stderr)
            assert json.loads(ran.stdout) == [{'id': schedule['id'], 'status': 'suppressed'}], ran.stdout
            wait_for(lambda: 'acknowledge-reminder' in (root / 'backend-calls').read_text()
                     and reminder() is None, 'the suppressed reminder settled')
            print('PASS: a reminder is the plugin\'s guarded Master schedule, hidden from agents; '
                  'its guard suppressed a run, and the plugin settled it')
            launch('worker', 'hub-worker')
            denied = call('worker')
            assert denied['code'] == 1, denied
            assert 'service_refused' in denied['stderr'] and 'configured master' in denied['stderr'].lower(), denied
            launch('duplicate', owned_worker.CHATS, window=True, cwd=folder)
            ambiguous = call('master')
            assert ambiguous['code'] == 1, ambiguous
            assert 'ambiguous' in ambiguous['stderr'].lower(), ambiguous
            # The plugin's own passes scan; only the Master's call took a snapshot.
            calls = (root / 'backend-calls').read_text().splitlines()
            assert calls.count('snapshot') == 1, calls
            print('PASS: Master-child Hub access; worker denied; duplicate Master denied; denied calls never reached backend')
        finally:
            if control:
                control.close()
            tmux_control.cleanup_servers(socket, env)


if __name__ == '__main__':
    if len(sys.argv) > 1 and sys.argv[1] == '--agent':
        agent(Path(sys.argv[2]), sys.argv[3], sys.argv[4], Path(sys.argv[5]))
    else:
        main()
