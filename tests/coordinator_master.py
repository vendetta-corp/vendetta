#!/usr/bin/env python3
"""The Master on one worker, on owned processes only: an owned coordinator and two owned
workers, A and B, each with its own tmux server and the fixture Master (never a real
provider). A, enrolled first, runs the Master: B's start_master starts it on A, B's command feed
reaches A's Master, and B's autostart starts none, the coordinator down too. Naming B in master_worker moves it: B
starts its own, A's is left running and marked master_moved, and A's start_master
reaches B."""
import contextlib
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

import coordinator as coordinated
import owned_worker
import team_relay
import teams
from fixtures import build, waiting

FEED = 'Vendetta command feed'

# A plugin that sets command mode for one device as a file asks: `on`, `off`, or
# `close` to end its connection. It logs each answer.
COMMANDER = r'''
import json, os, pathlib, socket, sys, threading, time
log = open(sys.argv[1], "a", buffering=1)
request = pathlib.Path(sys.argv[2])
threading.Thread(target=lambda: (sys.stdin.read(), os._exit(0)), daemon=True).start()
def connect():
    control = socket.socket(socket.AF_UNIX)
    control.connect(os.environ["VENDETTA_CONTROL_SOCKET"])
    return control, control.makefile()
control, stream = connect()
counter = [0]
def call(method, params):
    counter[0] += 1
    control.sendall((json.dumps({"type": "request", "id": counter[0], "method": method,
                                 "params": params}) + "\n").encode())
    while True:
        frame = json.loads(stream.readline())
        if frame.get("type") == "response" and frame.get("id") == counter[0]:
            return frame
call("hello", {"plugin": "commander", "protocol": 1})
call("report_health", {"state": "running"})
log.write("ready\n")
while True:
    if request.exists():
        asked = request.read_text().strip()
        request.unlink()
        if asked == "close":
            control.close()
            control, stream = connect()
            call("hello", {"plugin": "commander", "protocol": 1})
            log.write("closed\n")
        else:
            answer = call("set_command_mode", {"device": "phone", "on": asked == "on"})
            log.write(json.dumps(answer.get("result", answer)) + "\n")
    time.sleep(.05)
'''

BINARY = build.BIN / 'vendetta'


def main():
    assert BINARY.is_file(), f'Build the test binary first: {BINARY}'
    with tempfile.TemporaryDirectory(prefix='vt-cm-') as temporary, contextlib.ExitStack() as stack:
        temp = Path(temporary)
        base = {key: value for key, value in os.environ.items() if not key.startswith(('TMUX', 'VENDETTA'))}

        def environment(name):
            env = {**base, 'TERM': 'xterm-256color', 'XDG_STATE_HOME': str(temp / name / 's'),
                   'XDG_CONFIG_HOME': str(temp / name / 'c'), 'XDG_DATA_HOME': str(temp / name / 'd'),
                   'CLAUDE_CONFIG_DIR': str(temp / name / 'claude'),
                   'PI_CODING_AGENT_DIR': str(temp / name / 'omp'),
                   'VENDETTA_TEST_COORDINATOR_POLL_MS': '200',
                   'VENDETTA_TEST_COMMAND_URGENT_MS': '500', 'VENDETTA_TEST_AGENT_SCAN_MS': '250'}
            (temp / name / 'c/vendetta').mkdir(parents=True)
            return env

        coordinator_env = environment('coordinator')
        port = waiting.free_port()
        coordinator_config = temp / 'coordinator/c/vendetta/coordinator.toml'
        coordinator_config.write_text(f'[coordinator]\nlisten = "127.0.0.1:{port}"\n')

        def run_coordinator():
            log = open(temp / 'coordinator.log', 'ab')
            process = subprocess.Popen([str(BINARY), 'coordinator', 'run'], env=coordinator_env,
                                       stdout=log, stderr=log)
            # A stopped coordinator's socket file stays until the next binds it.
            def answers():
                try:
                    coordinated.Coordinator(coordinator_env, 'master-test').call('list_workers')
                    return True
                except OSError:
                    return False
            waiting.wait(answers, 'The coordinator did not start', 30)
            return process
        coordinator = [run_coordinator()]
        stack.callback(lambda: (coordinator[0].terminate(), coordinator[0].wait(timeout=30)))
        url = f'http://127.0.0.1:{port}'

        workers = {}
        for name in ('a', 'b'):
            env = environment(name)
            hooks = temp / name / 's/vendetta'
            (hooks / 'history').mkdir(parents=True)
            hooks.chmod(0o700)
            fixtures = temp / name / 'fixture'
            fixtures.mkdir()
            fake = temp / name / 'bin/omp'
            fake.parent.mkdir()
            fake.write_text(teams.FAKE.format(python=sys.executable, temp=str(fixtures), hooks=str(hooks)))
            fake.chmod(0o755)
            env['PATH'] = str(fake.parent) + os.pathsep + env['PATH']
            socket = str(temp / name / 'tmux.sock')
            config = temp / name / 'worker.toml'
            config.write_text(owned_worker.tmux_table(socket) + owned_worker.master_start([fake]))
            if name == 'b':
                # B's command mode, set by a scripted plugin as the apps' does.
                (temp / 'commander.py').write_text(COMMANDER)
                config.write_text(config.read_text() + '\n[plugins.commander]\ncommand = '
                                  + json.dumps([sys.executable, str(temp / 'commander.py'),
                                                str(temp / 'commander.log'), str(temp / 'commander.request')])
                                  + '\n')
            env['VENDETTA_CONFIG'] = str(config)
            tmux = ['tmux', '-S', socket]
            subprocess.run([*tmux, '-f', '/dev/null', 'new-session', '-d', '-s', 'Work', 'sleep 900'],
                           env=env, check=True)
            stack.callback(lambda tmux=tmux, env=env: subprocess.run([*tmux, 'kill-server'], env=env,
                                                                    capture_output=True))
            stack.enter_context(owned_worker.worker(BINARY, socket, config, env, temp / f'{name}.log'))
            workers[name] = dict(env=env, config=config, tmux=tmux, master=owned_worker.master_directory(env),
                                 control=owned_worker.Control(env, f'master-{name}'))
        for name in ('a', 'b'):
            invited = subprocess.run([str(BINARY), 'coordinator', 'invite'], env=coordinator_env,
                                     capture_output=True, text=True, timeout=30)
            joined = coordinated.cli(workers[name]['env'], workers[name]['config'], 'coordinator', 'join',
                                     url, invited.stdout.strip(), '--name', name)
            assert joined.returncode == 0, joined
            workers[name]['id'] = json.loads((temp / name / 's/vendetta/coordinator/enrollment.json')
                                             .read_text())['worker_id']

        def told(name):
            path = temp / name / 's/vendetta/coordinator/master.json'
            try:
                return (json.loads(path.read_text()) or {}).get('name')
            except (OSError, ValueError):
                return None
        for name in ('a', 'b'):
            waiting.wait(lambda: told(name) == 'a', lambda: f'{name} was not told A runs the Master', 30)
        a, b = workers['a'], workers['b']

        def sessions(worker):
            listed = subprocess.run([*worker['tmux'], 'list-sessions', '-F', '#S'], env=worker['env'],
                                    capture_output=True, text=True)
            return listed.stdout.split()

        def masters(worker):
            return [agent for agent in worker['control'].call('list_agents')['agents'] if agent.get('master')]
        print('PASS both workers hear that A, enrolled first, runs the Master')

        # B's autostart starts none; B's start_master starts A's.
        autostart = subprocess.run([str(BINARY), '--socket', str(temp / 'b/tmux.sock'), 'master-start'],
                                   env=b['env'], capture_output=True, text=True, timeout=60)
        assert autostart.returncode == 0 and 'master_elsewhere' in autostart.stdout, autostart
        assert owned_worker.CHATS not in sessions(b), sessions(b)
        started = b['control'].call('start_master', timeout=120)
        assert started.get('created') is True, started
        assert owned_worker.CHATS in sessions(a) and owned_worker.CHATS not in sessions(b), (sessions(a), sessions(b))
        on_a = teams.wait_for(lambda: next(iter(masters(a)), None), 'A does not list its Master', 60)
        assert Path(on_a['cwd']) == a['master'] and not on_a.get('worker'), on_a
        from_b = teams.wait_for(lambda: next((agent for agent in masters(b)
                                              if (agent.get('worker') or {}).get('id') == a['id']), None),
                                'B does not list A\'s Master as the Master', 30)
        assert from_b['process_key'].startswith('vendetta:worker:'), from_b
        again = b['control'].call('start_master', timeout=60)
        assert again.get('created') is False, again
        print('PASS B starts no Master of its own; its start_master starts the one on A, once')

        # B in command mode: its agent's question reaches the Master on A.
        agent = temp / 'b/agent'
        agent.write_text(team_relay.FAKE.format(python=sys.executable, temp=str(temp / 'b/fixture'),
                                                hooks=str(temp / 'b/s/vendetta')))
        agent.chmod(0o755)
        pane = subprocess.check_output([*b['tmux'], 'new-window', '-d', '-t', 'Work:', '-P', '-F', '#{pane_id}',
                                        '-c', str(temp), str(agent)], env=b['env'], text=True).strip()
        agent_pid = int(waiting.wait(lambda: (temp / f'b/fixture/pid-{pane}').exists()
                                     and (temp / f'b/fixture/pid-{pane}').read_text(), 'B\'s agent did not start', 30))
        waiting.wait(lambda: any(agent['pid'] == agent_pid and agent['session_id']
                                 for agent in b['control'].call('list_agents')['agents']),
                     'B does not list its agent', 30)
        waiting.wait(lambda: (temp / 'commander.log').exists() and 'ready' in (temp / 'commander.log').read_text(),
                     'B\'s commander plugin did not start', 30)
        (temp / 'commander.request').write_text('on')
        waiting.wait(lambda: '"on": true' in (temp / 'commander.log').read_text(), 'B is not in command mode', 30)
        master_input = temp / f'a/fixture/input-{on_a["pane"]}'
        read_input = lambda: master_input.read_bytes().decode(errors='replace') if master_input.exists() else ''
        before = read_input()
        (temp / f'b/fixture/state-{agent_pid}').write_text(json.dumps(
            dict(state='input', question_pending=True, detail='FEED_FROM_B?')))
        fed = waiting.wait(lambda: (lambda new: FEED in new and 'FEED_FROM_B?' in new and new)(
            read_input()[len(before):]), 'A\'s Master got no command feed prompt from B', 40)
        assert 'master_feed' not in fed, fed
        refused = a['control'].call('master_feed', {'text': 'x', 'name': 'Command feed'}, error=True)
        assert "coordinator's link" in refused, refused
        print('PASS B\'s command feed reaches the Master on A as master_feed; a direct master_feed is refused')

        # The coordinator down: B still starts none.
        coordinator[0].terminate()
        coordinator[0].wait(timeout=30)
        waiting.wait(lambda: b['control'].call('coordinator_status')['state'] == 'unreachable',
                     'B did not see the coordinator go', 30)
        refused = b['control'].call('start_master', error=True)
        assert 'master_unreachable' in refused, refused
        autostart = subprocess.run([str(BINARY), '--socket', str(temp / 'b/tmux.sock'), 'master-start'],
                                   env=b['env'], capture_output=True, text=True, timeout=60)
        assert autostart.returncode == 0 and 'master_elsewhere' in autostart.stdout, autostart
        assert owned_worker.CHATS not in sessions(b), sessions(b)
        print('PASS with the coordinator down, B still starts none')

        # Naming B moves it: B starts its own; A's stays, marked as moved.
        coordinator_config.write_text(f'[coordinator]\nlisten = "127.0.0.1:{port}"\nmaster_worker = "b"\n')
        coordinator[0] = run_coordinator()
        for name in ('a', 'b'):
            waiting.wait(lambda: told(name) == 'b', lambda: f'{name} was not told B runs the Master', 30)
        moved = teams.wait_for(lambda: next((agent for agent in a['control'].call('list_agents')['agents']
                                             if agent.get('master_moved') and not agent.get('worker')), None),
                               'A\'s old Master is not marked master_moved', 30)
        assert not moved.get('master') and moved['pid'] == on_a['pid'], moved
        started = b['control'].call('start_master', timeout=120)
        assert started.get('created') is True and owned_worker.CHATS in sessions(b), (started, sessions(b))
        # B's own start finishes confirming first: until then a second is refused, not replayed.
        teams.wait_for(lambda: any(not agent.get('worker') for agent in masters(b)),
                       'B does not list its own Master', 60)

        def reach():
            frame = a['control'].receive(a['control'].send('start_master', {}), 60)
            if 'already in progress' in str(frame.get('error')):
                return None
            assert frame.get('error') is None, frame
            return frame['result']
        reached = waiting.wait(reach, 'A\'s start_master did not reach B\'s Master', 60, every=.5)
        assert reached.get('created') is False, reached
        teams.wait_for(lambda: any((agent.get('worker') or {}).get('id') == b['id'] for agent in masters(a)),
                       'A does not list B\'s Master as the Master', 30)
        print('PASS master_worker = "b" moves it: B starts its own, A\'s is marked moved, A reaches B\'s')


if __name__ == '__main__':
    sys.exit(main())
