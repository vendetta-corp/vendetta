#!/usr/bin/env python3
"""A team and its mutes survive restarts, on owned processes only: an owned coordinator and
two owned workers, A and B, with fixture agents (never a real provider). A manager on A leads
a member on A and one on B, both muted. B, whose own files fell behind the coordinator's copy
(as a failed write leaves them), changes the teams and mutes: A's team and mutes stay whole.
The manager's and the member's processes on A start again in their panes, resuming their
conversations: the team still lists both, and the manager adopts the member again while its
status reads unknown. Worker A restarts: the team and mutes are still there."""
import contextlib
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time

import coordinator as coordinated
import owned_worker
import team_relay
from fixtures import build, waiting

BINARY = build.BIN / 'vendetta'


def main():
    assert BINARY.is_file(), f'Build the test binary first: {BINARY}'
    with tempfile.TemporaryDirectory(prefix='vt-tr-') as temporary, contextlib.ExitStack() as stack:
        temp = Path(temporary)
        base = {key: value for key, value in os.environ.items() if not key.startswith(('TMUX', 'VENDETTA'))}

        def environment(name):
            env = {**base, 'TERM': 'xterm-256color', 'XDG_STATE_HOME': str(temp / name / 's'),
                   'XDG_CONFIG_HOME': str(temp / name / 'c'), 'XDG_DATA_HOME': str(temp / name / 'd'),
                   'CLAUDE_CONFIG_DIR': str(temp / name / 'claude'),
                   'PI_CODING_AGENT_DIR': str(temp / name / 'omp'),
                   'VENDETTA_TEST_COORDINATOR_POLL_MS': '200', 'VENDETTA_TEST_RELAY_WINDOW_MS': '1500',
                   'VENDETTA_TEST_ALERT_HOLD_MS': '250', 'VENDETTA_TEST_AGENT_SCAN_MS': '250'}
            (temp / name / 'c/vendetta').mkdir(parents=True)
            return env

        coordinator_env = environment('coordinator')
        port = waiting.free_port()
        (temp / 'coordinator/c/vendetta/coordinator.toml').write_text(f'[coordinator]\nlisten = "127.0.0.1:{port}"\n')
        log = open(temp / 'coordinator.log', 'ab')
        coordinator = subprocess.Popen([str(BINARY), 'coordinator', 'run'], env=coordinator_env,
                                       stdout=log, stderr=log)
        stack.callback(lambda: coordinator.poll() is None and (coordinator.terminate(), coordinator.wait(timeout=30)))

        def answers():
            try:
                coordinated.Coordinator(coordinator_env, 'restarts-test').call('list_workers')
                return True
            except OSError:
                return False
        waiting.wait(answers, 'The coordinator did not start', 30)
        url = f'http://127.0.0.1:{port}'
        coordinator_teams = temp / 'coordinator/s/vendetta-coordinator/teams.json'
        coordinator_mutes = temp / 'coordinator/s/vendetta-coordinator/mutes.json'

        fake_bin = temp / 'bin'
        fake_bin.mkdir()
        (fake_bin / 'codex').write_text('#!/bin/sh\nexit 0\n')
        (fake_bin / 'codex').chmod(0o755)
        workers = {}
        for name in ('a', 'b'):
            env = environment(name)
            hooks = temp / name / 's/vendetta'
            (hooks / 'history').mkdir(parents=True)
            hooks.chmod(0o700)
            env['PATH'] = str(fake_bin) + os.pathsep + env['PATH']
            socket = str(temp / name / 'tmux.sock')
            config = temp / name / 'worker.toml'
            config.write_text(owned_worker.tmux_table(socket) + '[harnesses]\ndefault = "codex"\n')
            env['VENDETTA_CONFIG'] = str(config)
            tmux = ['tmux', '-S', socket]
            subprocess.run([*tmux, '-f', '/dev/null', 'new-session', '-d', '-s', 'Work', 'sleep 900'],
                           env=env, check=True)
            stack.callback(lambda tmux=tmux, env=env: subprocess.run([*tmux, 'kill-server'], env=env,
                                                                    capture_output=True))
            fixtures = temp / name / 'fixture'
            fixtures.mkdir()
            script = temp / name / 'agent'
            script.write_text(team_relay.FAKE.format(python=sys.executable, temp=str(fixtures), hooks=str(hooks)))
            script.chmod(0o755)
            running = contextlib.ExitStack()
            stack.callback(running.close)
            running.enter_context(owned_worker.worker(BINARY, socket, config, env, temp / f'{name}.log'))
            workers[name] = dict(env=env, config=config, tmux=tmux, hooks=hooks, fixtures=fixtures,
                                 script=script, socket=socket, running=running,
                                 control=owned_worker.Control(env, f'restarts-{name}'))
        a, b = workers['a'], workers['b']
        work = temp / 'work'
        (work / '.git').mkdir(parents=True)

        def listed(worker, pid):
            return next((agent for agent in worker['control'].call('list_agents')['agents']
                         if agent['pid'] == pid and agent['session_id']), None)

        def start(worker, what):
            pane = subprocess.check_output([*worker['tmux'], 'new-window', '-d', '-t', 'Work:', '-P', '-F',
                                            '#{pane_id}', '-c', str(work), str(worker['script'])],
                                           env=worker['env'], text=True).strip()
            pid_file = worker['fixtures'] / f'pid-{pane}'
            pid = int(waiting.wait(lambda: pid_file.exists() and pid_file.read_text(), f'{what} did not start', 30))
            stack.callback(lambda: coordinated.kill(pid))
            return dict(pane=pane, pid=pid, key=waiting.wait(lambda: listed(worker, pid),
                                                             f'The worker does not list {what}', 30)['conversation_key'])

        def restart(worker, agent, what):
            """The agent's process starts again in its pane and resumes its conversation."""
            (worker['fixtures'] / f'session-{agent["pane"]}').write_text(f'relay-{agent["pid"]}')
            pid_file = worker['fixtures'] / f'pid-{agent["pane"]}'
            pid_file.unlink()
            subprocess.run([*worker['tmux'], 'respawn-pane', '-k', '-t', agent['pane'], str(worker['script'])],
                           env=worker['env'], check=True)
            pid = int(waiting.wait(lambda: pid_file.exists() and pid_file.read_text(), f'{what} did not start again', 30))
            assert pid != agent['pid'], (what, pid)
            stack.callback(lambda: coordinated.kill(pid))
            again = waiting.wait(lambda: listed(worker, pid), f'The worker does not list {what} again', 30)
            assert again['conversation_key'] == agent['key'], (what, again)
            return {**agent, 'pid': pid}

        lead = start(a, 'the manager')
        member = start(a, 'the member on A')
        remote = start(b, 'the member on B')
        other = start(b, 'another agent on B')

        for name in ('a', 'b'):
            invited = subprocess.run([str(BINARY), 'coordinator', 'invite'], env=coordinator_env,
                                     capture_output=True, text=True, timeout=30)
            joined = coordinated.cli(workers[name]['env'], workers[name]['config'], 'coordinator', 'join',
                                     url, invited.stdout.strip(), '--name', name)
            assert joined.returncode == 0, joined
            workers[name]['id'] = json.loads((temp / name / 's/vendetta/coordinator/enrollment.json')
                                             .read_text())['worker_id']
        for name in ('a', 'b'):
            waiting.wait(lambda: workers[name]['control'].call('coordinator_status')['state'] == 'linked',
                         f'{name} did not link', 30)
        wrapped = lambda worker, key: f'vendetta:worker:v1/{len(worker["id"])}:{worker["id"]}/{len(key)}:{key}'

        def changed(worker, method, params, tries=50):
            # The link's copy may still be on its way.
            for _ in range(tries):
                frame = worker['control'].receive(worker['control'].send(method, params), 60)
                if frame.get('error') is None:
                    return frame['result']
                assert 'coordinator_unreachable' in frame['error'], frame
                time.sleep(.2)
            raise AssertionError(f'{method} kept failing: {frame}')

        team_keys = [member['key'], wrapped(b, remote['key'])]
        changed(a, 'assign_agents', {'manager': lead['key'], 'members': team_keys})
        changed(a, 'mute_agents', {'agents': team_keys, 'muted': True})

        def team_whole(why):
            members = {entry['conversation_key'] for entry in a['control'].call('team', {'manager': lead['key']})['members']}
            assert members >= set(team_keys), f'{why}: A\'s team lost members: {members}'
            held = json.loads(coordinator_teams.read_text())['value']['managers']
            assert wrapped(a, lead['key']) in held, f'{why}: the coordinator lost the team: {held}'
            mine = listed(a, member['pid'])
            assert mine and mine.get('muted') is True and lead['key'] in mine.get('managers', []), \
                f'{why}: A\'s member lost its team or mute: {mine}'
            muted = json.loads(coordinator_mutes.read_text())['value']
            assert set(wrapped(a, key) if not key.startswith('vendetta:worker:') else key
                       for key in team_keys) <= set(muted), f'{why}: the coordinator lost the mutes: {muted}'
        waiting.wait(lambda: _quiet(team_whole, 'set up'), 'The team was not made', 30)
        print('PASS a manager on A leads a member on A and one on B, both muted')

        # B's own files fall behind the coordinator's copy, as a failed write leaves them.
        (b['hooks'] / 'teams.json').write_text('{}')
        (b['hooks'] / 'mutes.json').write_text('[]')
        changed(b, 'assign_agents', {'manager': remote['key'], 'members': [other['key']]})
        changed(b, 'mute_agents', {'agents': [other['key']], 'muted': True})
        waiting.wait(lambda: remote['key'] in json.dumps(json.loads(coordinator_teams.read_text())['value']),
                     'B\'s team did not reach the coordinator', 30)
        team_whole('after B changed the teams and mutes from a file behind the coordinator\'s copy')
        print('PASS a worker whose files fell behind changes teams and mutes without losing another\'s')

        # The manager's and the member's processes start again, resuming their conversations.
        lead = restart(a, lead, 'the manager')
        member = restart(a, member, 'the member on A')
        (a['fixtures'] / f'state-{member["pid"]}').write_text(json.dumps(dict(state='unknown', detail='Restarted')))
        waiting.wait(lambda: (listed(a, member['pid']) or {}).get('state') == 'unknown', 'The member did not read unknown', 30)
        waiting.wait(lambda: _quiet(team_whole, 'after the processes started again'),
                     'The team did not survive its processes starting again', 30)
        adopted = changed(a, 'assign_agents', {'manager': lead['key'], 'members': [member['key']]})
        assert adopted is not None, adopted
        print('PASS the manager and a member start again: the team holds both, and a member reading '
              'unknown is adopted by its conversation')

        # Worker A restarts.
        a['running'].close()
        a['running'] = contextlib.ExitStack()
        stack.callback(a['running'].close)
        a['running'].enter_context(owned_worker.worker(BINARY, a['socket'], a['config'], a['env'], temp / 'a.log'))
        waiting.wait(lambda: a['control'].call('coordinator_status')['state'] == 'linked', 'A did not link again', 30)
        waiting.wait(lambda: _quiet(team_whole, 'after worker A restarted'),
                     'The team did not survive the worker restarting', 30)
        log = (temp / 'a.log').read_text(errors='replace') + (temp / 'b.log').read_text(errors='replace')
        assert 'drops manager' not in log and 'unmutes' not in log, log[-4000:]
        print('PASS worker A restarts: the team and its mutes are still there')


def _quiet(check, why):
    try:
        check(why)
        return True
    except AssertionError:
        return False


if __name__ == '__main__':
    sys.exit(main())
