#!/usr/bin/env python3
"""Teams and mutes held by the coordinator, on owned processes only: an owned coordinator
and two owned workers, A and B, with fixture agents (never a real provider). A manager on
A starts a member on B, which A's `team` lists; the member's finished turn on B reaches
the manager on A as a team update; a webhook on A runs a schedule for the manager's
conversation while A lists B's member too; a mute made on B shows on A; and with the
coordinator down, reads still work and a mute change is refused coordinator_unreachable."""
import contextlib
import http.client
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
import teams
from fixtures import build, waiting

BINARY = build.BIN / 'vendetta'
HOOK_TOKEN = 'teams-hook-token-Qx81Vb'


def main():
    assert BINARY.is_file() and (BINARY.parent / 'vendetta-webhooks').is_file(), \
        f'Build the test binaries first: {BINARY}, vendetta-webhooks'
    with tempfile.TemporaryDirectory(prefix='vt-ct-') as temporary, contextlib.ExitStack() as stack:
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

        def run_coordinator():
            log = open(temp / 'coordinator.log', 'ab')
            process = subprocess.Popen([str(BINARY), 'coordinator', 'run'], env=coordinator_env,
                                       stdout=log, stderr=log)

            def answers():
                try:
                    coordinated.Coordinator(coordinator_env, 'teams-test').call('list_workers')
                    return True
                except OSError:
                    return False
            waiting.wait(answers, 'The coordinator did not start', 30)
            return process
        coordinator = [run_coordinator()]
        stack.callback(lambda: coordinator[0].poll() is None and (coordinator[0].terminate(),
                                                                 coordinator[0].wait(timeout=30)))
        url = f'http://127.0.0.1:{port}'

        # B starts what it is asked to in a stand-in terminal: the fixture agent.
        fake_bin = temp / 'bin'
        fake_bin.mkdir()
        (fake_bin / 'codex').write_text('#!/bin/sh\nexit 0\n')
        (fake_bin / 'codex').chmod(0o755)
        launcher = temp / 'agent.py'
        launcher.write_text(coordinated.AGENT)
        member_ready = temp / 'member-ready'
        terminal = temp / 'terminal'
        terminal.write_text(f'#!{sys.executable}\nimport subprocess, sys\n'
                            f'subprocess.run([sys.executable, {str(launcher)!r}, {str(temp / "b/s/vendetta")!r}, '
                            f'{str(member_ready)!r}], cwd=sys.argv[2], check=True)\n')
        terminal.chmod(0o755)

        workers = {}
        hooks_port = waiting.free_port()
        for name in ('a', 'b'):
            env = environment(name)
            hooks = temp / name / 's/vendetta'
            (hooks / 'history').mkdir(parents=True)
            hooks.chmod(0o700)
            env['PATH'] = str(fake_bin) + os.pathsep + env['PATH']
            if name == 'b':
                # What B starts for omp: the relay's fixture, which logs and takes states.
                (temp / 'b/fixture').mkdir(parents=True)
                (temp / 'b/bin').mkdir()
                (temp / 'b/bin/omp').write_text(team_relay.FAKE.format(
                    python=sys.executable, temp=str(temp / 'b/fixture'), hooks=str(hooks)))
                (temp / 'b/bin/omp').chmod(0o755)
                (temp / 'b/omp/sessions/work').mkdir(parents=True)
                env['PATH'] = str(temp / 'b/bin') + os.pathsep + env['PATH']
            socket = str(temp / name / 'tmux.sock')
            config = temp / name / 'worker.toml'
            text = owned_worker.tmux_table(socket) + '[harnesses]\ndefault = "codex"\n[launch]\n' \
                f'window = [{json.dumps(str(terminal))}, "--directory", "{{cwd}}", "--"]\n'
            if name == 'a':
                env['HOOK_TOKEN'] = HOOK_TOKEN
                text += (f'[plugins.webhooks]\nlisten = "127.0.0.1:{hooks_port}"\n'
                         '[plugins.webhooks.hooks.lead]\nschedule = "to-lead"\nsecret = { env = "HOOK_TOKEN" }\n')
            config.write_text(text)
            env['VENDETTA_CONFIG'] = str(config)
            tmux = ['tmux', '-S', socket]
            subprocess.run([*tmux, '-f', '/dev/null', 'new-session', '-d', '-s', 'Work', 'sleep 900'],
                           env=env, check=True)
            stack.callback(lambda tmux=tmux, env=env: subprocess.run([*tmux, 'kill-server'], env=env,
                                                                    capture_output=True))
            stack.enter_context(owned_worker.worker(BINARY, socket, config, env, temp / f'{name}.log'))
            workers[name] = dict(env=env, config=config, tmux=tmux, hooks=hooks,
                                 control=owned_worker.Control(env, f'teams-{name}'))
        a, b = workers['a'], workers['b']

        # The manager on A: the relay's fixture, which logs what it is sent.
        fixtures = temp / 'a/fixture'
        fixtures.mkdir()
        lead_script = temp / 'a/lead'
        lead_script.write_text(team_relay.FAKE.format(python=sys.executable, temp=str(fixtures),
                                                      hooks=str(a['hooks'])))
        lead_script.chmod(0o755)
        work = temp / 'work'
        (work / '.git').mkdir(parents=True)
        pane = subprocess.check_output([*a['tmux'], 'new-window', '-d', '-t', 'Work:', '-P', '-F', '#{pane_id}',
                                        '-c', str(work), str(lead_script)], env=a['env'], text=True).strip()
        lead_pid = int(waiting.wait(lambda: (fixtures / f'pid-{pane}').exists()
                                    and (fixtures / f'pid-{pane}').read_text(), 'The manager did not start', 30))
        typed = lambda: (fixtures / f'input-{pane}').read_bytes().decode(errors='replace') \
            if (fixtures / f'input-{pane}').exists() else ''
        lead = waiting.wait(lambda: next((agent for agent in a['control'].call('list_agents')['agents']
                                          if agent['pid'] == lead_pid and agent['session_id']), None),
                            'A does not list its manager', 30)
        lead_key = lead['conversation_key']
        # A first member on A, as a team needs one.
        helper_pane = subprocess.check_output([*a['tmux'], 'new-window', '-d', '-t', 'Work:', '-P', '-F',
                                               '#{pane_id}', '-c', str(work), str(lead_script)],
                                              env=a['env'], text=True).strip()
        helper_pid = int(waiting.wait(lambda: (fixtures / f'pid-{helper_pane}').exists()
                                      and (fixtures / f'pid-{helper_pane}').read_text(), 'The helper did not start', 30))
        helper = waiting.wait(lambda: next((agent for agent in a['control'].call('list_agents')['agents']
                                            if agent['pid'] == helper_pid and agent['session_id']), None),
                              'A does not list the helper', 30)

        # A mute A makes alone, before it joins: its first link merges it in.
        a['control'].call('mute_agents', {'agents': [helper['conversation_key']], 'muted': True})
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

        def changed(worker, method, params, tries=50):
            # The first link's copy may still be on its way.
            for _ in range(tries):
                frame = worker['control'].receive(worker['control'].send(method, params), 60)
                if frame.get('error') is None:
                    return frame['result']
                assert 'coordinator_unreachable' in frame['error'], frame
                time.sleep(.2)
            raise AssertionError(f'{method} kept failing: {frame}')

        helper_muted = lambda: next(agent for agent in a['control'].call('list_agents')['agents']
                                    if agent['pid'] == helper_pid).get('muted') is True
        waiting.wait(lambda: (temp / 'a/s/vendetta/coordinator/shared-merged').exists(),
                     'A did not merge what it held alone', 30)
        waiting.wait(lambda: any(helper['conversation_key'] in key for key in json.loads(
            (temp / 'coordinator/s/vendetta-coordinator/mutes.json').read_text())['value']),
            'The coordinator does not hold A\'s own mute', 30)
        assert helper_muted(), 'A\'s own mute was lost at its first link'
        print('PASS a worker\'s first link merges the mutes it held alone')
        changed(a, 'assign_agents', {'manager': lead_key, 'members': [helper['conversation_key']]})
        waiting.wait(lambda: 'You are the manager for the' in typed(), 'The manager was not briefed', 30)

        # The places a manager can name, and its team's model and effort for omp.
        options = a['control'].call('launch_options')
        assert 'b' in options['places'] and 'host' in options['places'], options
        print('PASS vendetta agent options lists the other worker among the places')
        a['control'].call('set_team_choice', {'manager': lead_key, 'provider': 'omp',
                                              'model': 'team-model', 'effort': 'high'})

        # The manager on A starts a member on B, as its CLI does.
        project = temp / 'b-project'
        (project / '.git').mkdir(parents=True)
        (fixtures / f'run-{lead_pid}').write_text(json.dumps(
            [str(BINARY), 'agent', 'create', '--provider', 'omp', '--cwd', str(project), '--place', 'b']))
        ran = json.loads(waiting.wait(lambda: (fixtures / f'ran-{lead_pid}').exists()
                                      and (fixtures / f'ran-{lead_pid}').read_text(), 'The create did not run', 90))
        assert ran['code'] == 0, ran
        created = json.loads(ran['stdout'])
        assert created['team'] is True and created['muted'] is True, created
        member_pid = int(waiting.wait(lambda: next((path.read_text() for path in
                                                    (temp / 'b/fixture').glob('pid-*')), None),
                                      'Nothing started on B', 30))
        stack.callback(lambda: coordinated.kill(member_pid))
        team = waiting.wait(lambda: (lambda members: members or None)(
            [member for member in a['control'].call('team', {'manager': lead_key})['members']
             if (member.get('worker') or {}).get('id') == b['id']]), lambda: f'A\'s team does not list B\'s member: '
                            + json.dumps(a['control'].call('team', {'manager': lead_key})), 30)
        assert team[0]['worker']['pid'] == member_pid and team[0]['pid'] == 0, team
        on_b = waiting.wait(lambda: next((agent for agent in b['control'].call('list_agents')['agents']
                                          if agent['pid'] == member_pid), None), 'B does not list its member', 30)
        assert on_b.get('muted') is True, on_b
        assert any(manager.startswith('vendetta:worker:') for manager in on_b.get('managers', [])), on_b
        print('PASS a manager on A starts a member on B with agent create --place: it joins the team, '
              'muted, and A\'s team lists it')
        assert {'--model=team-model', '--thinking=high'} <= set(teams.argv(member_pid)), teams.argv(member_pid)
        print('PASS the member on B runs with the team\'s model and effort')

        # The member's turn on B ends: the manager on A hears it.
        def member_state():
            return next((agent['state'] for agent in b['control'].call('list_agents')['agents']
                         if agent['pid'] == member_pid), None)
        before = typed()
        (temp / f'b/fixture/state-{member_pid}').write_text(json.dumps(dict(state='running', detail='Working')))
        waiting.wait(lambda: member_state() == 'running', 'The member did not run', 30)
        time.sleep(.5)
        now = time.strftime('%Y-%m-%dT%H:%M:%S.000Z', time.gmtime())
        lines = [{'type': 'session', 'version': 1, 'id': f'relay-{member_pid}', 'timestamp': now, 'cwd': str(project)},
                 {'type': 'message', 'id': 'u0', 'parentId': None, 'timestamp': now,
                  'message': {'role': 'user', 'content': [{'type': 'text', 'text': 'Go'}]}},
                 {'type': 'message', 'id': 'a0', 'parentId': 'u0', 'timestamp': now,
                  'message': {'role': 'assistant', 'stopReason': 'stop',
                              'content': [{'type': 'text', 'text': 'MEMBER ON B DONE'}]}}]
        (temp / f'b/omp/sessions/work/2026_relay-{member_pid}.jsonl').write_text(
            ''.join(json.dumps(line) + '\n' for line in lines))
        (temp / f'b/fixture/state-{member_pid}').write_text(json.dumps(dict(state='idle', detail='Done')))
        update = waiting.wait(lambda: (lambda new: team_relay.NOTICE in new and new)(typed()[len(before):]),
                              lambda: 'The manager on A heard nothing:\n'
                              + (temp / 'b.log').read_text(errors='replace')[-2000:], 60)
        assert 'finished its turn' in update, update
        # A, which lists B's agents too, tells of none of them: B's own relay did, once.
        settled = time.monotonic() + 4 * 1.5
        waiting.wait(lambda: time.monotonic() > settled, 'The relay window did not pass', 30)
        told = typed()[len(before):]
        assert told.count('MEMBER ON B DONE') == 1, f'The manager heard the turn more than once:\n{told}'
        assert f'vendetta:worker:v1/{len(b["id"])}:{b["id"]}/' not in told, told
        print('PASS the member\'s finished turn on B reaches the manager on A as a team update, once')

        # A webhook on A runs a schedule for the manager's conversation, while A's listing
        # holds B's member too: the run prompts the manager here, never fails on B's handle.
        assert a['control'].call('start_scheduler')['running'] is True
        stack.callback(lambda: a['control'].call('stop_scheduler', timeout=30))
        a['control'].call('create_schedule', dict(id='to-lead', on_demand=True, provider=lead['provider'],
                                                  session_id=lead['session_id'], prompt='PROMPT TO LEAD',
                                                  cwd=str(work), tmux_session='Work'))

        def post(token):
            connection = http.client.HTTPConnection('127.0.0.1', hooks_port, timeout=15)
            try:
                connection.request('POST', '/hooks/lead', body=b'{}', headers={'Authorization': f'Bearer {token}'})
                response = connection.getresponse()
                return response.status, response.read()
            except OSError as error:
                return None, str(error).encode()
            finally:
                connection.close()
        waiting.wait(lambda: post('wrong-token-0000000')[0] == 401, 'A\'s webhooks never answered', 30)
        before = typed()
        status, raw = post(HOOK_TOKEN)
        assert status == 202, (status, raw)
        run = json.loads(raw)['run']
        entry = waiting.wait(lambda: next((e for e in a['control'].call('schedule_history', {'id': 'to-lead'})['history']
                                           if run in e['occurrence'] and e['finished_ms']), None),
                             'The hook\'s run did not finish', 60)
        assert entry['status'] == 'succeeded' and not entry.get('error'), entry
        waiting.wait(lambda: 'PROMPT TO LEAD' in typed()[len(before):], 'The hook\'s run did not prompt the manager', 30)
        print('PASS a webhook on a linked worker runs a schedule for its own agent while the fleet lists another\'s')

        # A mute made on B shows on A.
        changed(b, 'mute_agents', {'agents': [f'vendetta:worker:v1/{len(a["id"])}:{a["id"]}/{len(lead_key)}:{lead_key}'],
                                   'muted': True})
        waiting.wait(lambda: next((agent for agent in a['control'].call('list_agents')['agents']
                                   if agent['pid'] == lead_pid), {}).get('muted') is True,
                     'B\'s mute of A\'s manager does not show on A', 30)
        print('PASS a mute made on B shows on A')

        # The coordinator down: reads work, changes are refused.
        coordinator[0].terminate()
        coordinator[0].wait(timeout=30)
        waiting.wait(lambda: a['control'].call('coordinator_status')['state'] == 'unreachable',
                     'A did not see the coordinator go', 30)
        refused = a['control'].call('mute_agents', {'agents': [lead_key], 'muted': False}, error=True)
        assert 'coordinator_unreachable' in refused, refused
        assert next(agent for agent in a['control'].call('list_agents')['agents']
                    if agent['pid'] == lead_pid).get('muted') is True
        assert a['control'].call('team', {'manager': lead_key})['members'], 'A\'s team is gone while down'
        print('PASS with the coordinator down, reads work and a mute change is refused coordinator_unreachable')


if __name__ == '__main__':
    sys.exit(main())
