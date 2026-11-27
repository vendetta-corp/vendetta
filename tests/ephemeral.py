#!/usr/bin/env python3
"""Ephemeral conversations through an owned worker on an owned tmux server,
with auto-delete off: `ephemeral_agents` and its refusals (an agent, the
Master, an unknown key), keeping and ephemeral clearing each other, the
listings' `ephemeral` and `deletes_ms`, `launch_options`' `ephemeral_after_ms`,
`create_agent {ephemeral}`, and the worker's minute check deleting a stopped
ephemeral conversation (its app chat too) and stopping then deleting a live
idle one, while a busy one, a recent one, and the rest stay. Messaging runs with no
chat platform, serving its fixture checkpoint as `bound_topics`. Never touches
the owner's agents, chats, or state."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time
from fixtures import build  # noqa: E402

sys.path.insert(0, str(Path(__file__).resolve().parent))
import owned_worker  # noqa: E402
import teams  # noqa: E402

os.environ.pop('VENDETTA_SESSION_PROFILE', None)
BINARY = build.BIN / 'vendetta'
BOOT = Path('/proc/sys/kernel/random/boot_id').read_text().strip()
MINUTE = 60 * 1000
HOUR = 60 * MINUTE
wait_for = teams.wait_for


def key(kind, *values):
    return 'vendetta:' + kind + ':v1' + ''.join(f'/{len(value.encode())}:{value}' for value in values)


def private(path, value):
    path.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
    path.write_text(json.dumps(value))
    path.chmod(0o600)


def main():
    assert BINARY.is_file(), f'Build the test binary first: {BINARY}'
    with tempfile.TemporaryDirectory(prefix='vendetta-ephemeral-') as temporary:
        temp = Path(temporary)
        socket = str(temp / 'tmux.sock')
        state = temp / 'state'
        hooks = state / 'vendetta'
        history = hooks / 'history'
        history.mkdir(parents=True)
        hooks.chmod(0o700)
        history.chmod(0o700)
        notifications = hooks / 'notifications'
        notifications.mkdir(mode=0o700)
        bin_dir = temp / 'bin'
        bin_dir.mkdir()
        fake = bin_dir / 'omp'
        fake.write_text(teams.FAKE.format(python=sys.executable, temp=str(temp), hooks=str(hooks)))
        fake.chmod(0o755)
        workdir = temp / 'work'
        workdir.mkdir()
        env = {**os.environ, 'TERM': 'xterm-256color', 'XDG_STATE_HOME': str(state),
               'XDG_CONFIG_HOME': str(temp / 'config'), 'XDG_DATA_HOME': str(temp / 'data'),
               'CLAUDE_CONFIG_DIR': str(temp / 'claude'),
               # The worker's check of ephemeral conversations, every minute, shortened.
               'VENDETTA_TEST_AUTO_DELETE_CHECK_MS': '5000',
               'PATH': str(bin_dir) + os.pathsep + os.environ['PATH']}
        for name in ('TMUX', 'TMUX_PANE'):
            env.pop(name, None)
        tmux = ['tmux', '-S', socket]

        now = int(time.time() * 1000)
        # name: (project, stopped this long ago)
        fixtures = {
            'stale': ('home', 2 * HOUR),
            'toggled': ('home', 2 * HOUR),
            'plain': ('home', 2 * HOUR),
            'master': (owned_worker.CHATS, 2 * HOUR),
        }
        entries = {}
        for index, (name, (project, age)) in enumerate(fixtures.items()):
            pid = 4_290_000 + index
            assert not Path(f'/proc/{pid}').exists(), pid
            entries[name] = dict(
                boot=BOOT, server=socket, pane=f'%{9100 + index}', tmux_session='$91', provider='omp',
                pid=pid, process_start='100', session_id=f'eph-{name}', state='idle',
                detail='Session ended', activity='stopped', updated_ms=now - age, title=f'Eph {name}',
                project=project, tab='0: agents', session_file='',
                # The Master: in Chats, in its folder.
                cwd=str(owned_worker.master_directory(env, make=True) if name == 'master' else workdir))
        private(history / 'fixture.json', list(entries.values()))
        conversation = {name: key('conversation', 'omp', entry['session_id'])
                        for name, entry in entries.items()}
        process = {name: key('process', BOOT, 'omp', str(entry['pid']), '100')
                   for name, entry in entries.items()}
        # An app chat for the stopped one that goes.
        private(notifications / 'messaging-app-native-owner.json', dict(
            platform='app', account='native', owner='owner', topics=[dict(
                conversation_key=conversation['stale'], process_key=process['stale'],
                destination=dict(channel='app', thread='chat-88'), name='Eph stale',
                deleted=False)]))
        config = temp / 'worker.toml'
        # The app plugin with no device: it only says which chats its checkpoints bind.
        config.write_text(owned_worker.tmux_table(socket) + '[plugins.app]\nlisten = "127.0.0.1:0"\npublic_url = "wss://127.0.0.1/v1"\n'
                          + owned_worker.master_start()
                          + '[auto_delete]\nenabled = false\nephemeral_after = "1m"\n')
        log = temp / 'worker.log'

        def requests():
            folder = notifications / 'lifecycle'
            return [json.loads(path.read_text()) for path in folder.glob('*.json')] \
                if folder.is_dir() else []

        subprocess.run([*tmux, '-f', '/dev/null', 'new-session', '-d', '-s', 'work', '-x', '160',
                        '-y', '40', '-c', str(workdir), 'sleep 900'], env=env, check=True)
        try:
            with owned_worker.worker(BINARY, socket, config, env, log):
                rpc = owned_worker.Control(env, 'ephemeral-test')

                def listed():
                    return {entry['conversation_key']: entry
                            for entry in rpc.call('list_history', {'limit': 200})['entries']}

                def agents():
                    return {agent['conversation_key']: agent
                            for agent in rpc.call('list_agents')['agents']}

                # Messaging says which chats are bound before anything goes.
                wait_for(lambda: any(service['name'] == 'app'
                                     for service in rpc.call('services')['services']),
                         lambda: 'app never served bound_topics:\n'
                         + log.read_text(errors='replace')[-3000:], timeout=60)
                shown = wait_for(lambda: (lambda found: all(value in found for value in conversation.values())
                                          and found)(listed()), 'The fixture conversations were not listed')
                for name, value in conversation.items():
                    assert shown[value]['ephemeral'] is False, (name, shown[value])
                # Nothing dated while off: tests/auto_delete.py.
                assert rpc.call('launch_options')['ephemeral_after_ms'] == MINUTE
                print('PASS listings carry ephemeral, and launch_options its time')

                assert 'Unknown agent' in rpc.call('ephemeral_agents', {
                    'agents': [key('conversation', 'omp', 'nobody')], 'ephemeral': True}, error=True)
                assert 'never ephemeral' in rpc.call('ephemeral_agents', {
                    'agents': [conversation['master']], 'ephemeral': True}, error=True)
                assert 'unknown field' in rpc.call('ephemeral_agents', {
                    'agents': [conversation['stale']], 'ephemeral': True, 'soon': True}, error=True)
                # By its process key, as a conversation not yet named would be.
                assert rpc.call('ephemeral_agents', {'agents': [process['stale']], 'ephemeral': True}) == {
                    'agents': [conversation['stale']], 'ephemeral': True}
                stale = listed()[conversation['stale']]
                assert stale['ephemeral'] is True and stale['deletes_ms'] == stale['updated_ms'] + MINUTE, stale
                # Keeping and ephemeral clear each other.
                rpc.call('keep_agents', {'agents': [conversation['toggled']], 'kept': True})
                rpc.call('ephemeral_agents', {'agents': [conversation['toggled']], 'ephemeral': True})
                toggled = listed()[conversation['toggled']]
                assert toggled['ephemeral'] is True and toggled['kept'] is False, toggled
                rpc.call('keep_agents', {'agents': [conversation['toggled']], 'kept': True})
                toggled = listed()[conversation['toggled']]
                assert toggled['ephemeral'] is False and toggled['kept'] is True, toggled
                assert 'deletes_ms' not in toggled, toggled
                assert json.loads((hooks / 'ephemeral.json').read_text()) == [conversation['stale']]
                plan = rpc.call('auto_delete_plan')
                assert plan['enabled'] is False and plan['ephemeral_after'] == '1m', plan
                assert [item['conversation_key'] for item in plan['delete']] == [conversation['stale']], plan
                print('PASS ephemeral_agents marks by either key, refuses the Master and unknown keys, '
                      'and keeping clears it and the reverse')

                # A new agent, ephemeral from its start; another, plain.
                fleeting = rpc.call('create_agent', {'provider': 'omp', 'cwd': str(workdir), 'project': 'work',
                                                     'ephemeral': True}, timeout=90)
                assert fleeting['ephemeral'] is True, fleeting
                busy = rpc.call('create_agent', {'provider': 'omp', 'cwd': str(workdir), 'project': 'work',
                                                 'ephemeral': True}, timeout=90)
                lasting = rpc.call('create_agent', {'provider': 'omp', 'cwd': str(workdir), 'project': 'work'},
                                   timeout=90)
                assert lasting['ephemeral'] is False, lasting
                assert 'Master is never' in rpc.call('create_agent', {
                    'provider': 'omp', 'cwd': str(owned_worker.master_directory(env)), 'project': owned_worker.CHATS,
                    'ephemeral': True}, error=True)
                assert 'not a terminal window' in rpc.call('create_agent', {
                    'provider': 'omp', 'cwd': str(workdir), 'placement': 'terminal', 'ephemeral': True},
                    error=True)

                def pid_of(receipt):
                    path = temp / f'pid-{receipt["pane"]}'
                    return int(wait_for(lambda: path.exists() and path.read_text(),
                                        'The fixture agent did not start'))

                pids = {name: pid_of(receipt) for name, receipt in
                        (('fleeting', fleeting), ('busy', busy), ('lasting', lasting))}
                live = wait_for(lambda: (lambda found: len([a for a in found.values() if a['pid'] in pids.values()
                                                            and a['session_id']]) == 3 and found)(agents()),
                                'The new agents were not listed')
                by_pid = {agent['pid']: agent for agent in live.values()}
                assert by_pid[pids['fleeting']]['ephemeral'] is True, by_pid[pids['fleeting']]
                assert by_pid[pids['lasting']]['ephemeral'] is False
                assert 'deletes_ms' not in by_pid[pids['lasting']]
                fleeting_key = by_pid[pids['fleeting']]['conversation_key']
                busy_key = by_pid[pids['busy']]['conversation_key']
                # The process key followed its conversation once named.
                wait_for(lambda: fleeting_key in json.loads((hooks / 'ephemeral.json').read_text()),
                         'The ephemeral process key did not follow its conversation')
                live_one = agents()[fleeting_key]
                assert live_one['deletes_ms'] == live_one['updated_ms'] + MINUTE, live_one
                print('PASS create_agent makes a new agent ephemeral, dated while idle; refused for the Master '
                      'and a terminal window')

                # An agent may not make one ephemeral.
                trigger = temp / f'run-{pids["lasting"]}'
                trigger.write_text(json.dumps([str(BINARY), 'agent', 'ephemeral', conversation['plain']]))
                ran = json.loads(wait_for(lambda: (temp / f'ran-{pids["lasting"]}').exists()
                                          and (temp / f'ran-{pids["lasting"]}').read_text(),
                                          'The fixture agent did not run the CLI'))
                assert ran['code'] == 1 and 'Only the owner makes conversations ephemeral' in ran['stderr'], ran
                assert listed()[conversation['plain']]['ephemeral'] is False
                print('PASS an agent may not make a conversation ephemeral')

                # Backdated: the idle one is due, the busy one works.
                def status(pid, **changes):
                    path = hooks / f'{pid}.json'
                    record = {**json.loads(path.read_text()), **changes}
                    path.with_suffix('.tmp').write_text(json.dumps(record))
                    path.with_suffix('.tmp').replace(path)

                old = int(time.time() * 1000) - 5 * MINUTE
                status(pids['fleeting'], updated_ms=old)
                status(pids['busy'], state='running', updated_ms=old)
                status(pids['lasting'], updated_ms=old)
                wait_for(lambda: agents().get(busy_key, {}).get('state') == 'running',
                         'The busy agent did not run')
                assert 'deletes_ms' not in agents()[busy_key]
                wait_for(lambda: conversation['stale'] not in listed()
                         and not Path(f'/proc/{pids["fleeting"]}').exists()
                         and fleeting_key not in listed(),
                         lambda: 'The ephemeral conversations did not go:\n'
                         + log.read_text(errors='replace')[-3000:], timeout=150)
                assert Path(f'/proc/{pids["busy"]}').exists() and busy_key in agents()
                assert Path(f'/proc/{pids["lasting"]}').exists()
                for name in ('toggled', 'plain', 'master'):
                    assert conversation[name] in listed(), name
                chats = sorted((request['conversation_key'],
                                tuple(topic['destination']['thread'] for topic in request['topics']))
                               for request in requests())
                assert (conversation['stale'], ('chat-88',)) in chats, chats
                assert any(conversation_key == fleeting_key for conversation_key, _ in chats), chats
                text = log.read_text(errors='replace')
                assert 'Auto-delete: stopped and deleted ephemeral' in text, text[-3000:]
                assert json.loads((hooks / 'ephemeral.json').read_text()) == [busy_key]
                print('PASS the minute check deletes a stopped ephemeral conversation with its chat, stops and '
                      'deletes an idle live one, and leaves a busy one and the rest, auto-delete off')
                rpc.close()
        finally:
            subprocess.run([*tmux, 'kill-server'], env=env, capture_output=True)
    return 0


if __name__ == '__main__':
    sys.exit(main())
