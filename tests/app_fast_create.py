#!/usr/bin/env python3
"""A new agent's chat opens at once (docs/app-protocol.md, A new agent's start),
through the real messaging plugin and an owned worker on an owned tmux server:
`agents create` replies with the chat while the agent is still launching; the
chat goes from starting to ready, its first message taken once and the router
binding the agent to that same chat; a stand-in that exits before it takes
input fails the start with Retry, and Retry starts it again in the same chat,
the message delivered once. Never touches the owner's agents, chats, or state."""
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import time
from fixtures import build  # noqa: E402

sys.path.insert(0, str(Path(__file__).resolve().parent))
import app_transport  # noqa: E402
import owned_worker  # noqa: E402
import teams  # noqa: E402

os.environ.pop('VENDETTA_SESSION_PROFILE', None)
BINARY = build.BIN / 'vendetta'
PLUGIN = BINARY.parent / 'vendetta-app'
wait_for = teams.wait_for


def main():
    assert BINARY.is_file() and PLUGIN.is_file(), f'Build the test binaries first: {BINARY}, {PLUGIN}'
    with tempfile.TemporaryDirectory(prefix='vt-fc-') as temporary:
        temp = Path(temporary)
        env = dict(os.environ)
        for variable in ('XDG_STATE_HOME', 'XDG_CONFIG_HOME', 'XDG_CACHE_HOME', 'XDG_DATA_HOME',
                         'XDG_RUNTIME_DIR'):
            directory = temp / variable.lower()
            directory.mkdir(mode=0o700)
            env[variable] = str(directory)
        for name in ('VENDETTA_CONFIG', 'TMUX', 'TMUX_PANE'):
            env.pop(name, None)
        hooks = Path(env['XDG_STATE_HOME']) / 'vendetta'
        hooks.mkdir(mode=0o700)
        bin_dir = temp / 'bin'
        bin_dir.mkdir()
        # A Codex stand-in, behind a launcher that exits once, before it
        # takes input, while `fail-once` exists.
        real = bin_dir / 'codex-fixture'
        real.write_text(teams.FAKE.format(python=sys.executable, temp=str(temp), hooks=str(hooks))
                        .replace('b"omp"', 'b"codex"').replace('provider="omp"', 'provider="codex"'))
        real.chmod(0o755)
        launcher = bin_dir / 'codex'
        launcher.write_text(f'#!/bin/sh\nif [ -e {temp}/fail-once ]; then rm {temp}/fail-once; '
                            f'echo starting; sleep 1; exit 3; fi\nexec {real} "$@"\n')
        launcher.chmod(0o755)
        env['PATH'] = str(bin_dir) + os.pathsep + env['PATH']
        env['TERM'] = 'xterm-256color'
        workdir = temp / 'work'
        workdir.mkdir()
        socket = str(temp / 'tmux.sock')
        tmux = ['tmux', '-S', socket]
        port = app_transport.free_port()
        config = Path(env['XDG_CONFIG_HOME']) / 'vendetta/config.toml'
        config.parent.mkdir()
        config.write_text(owned_worker.tmux_table(socket)
                          + f'[plugins.app]\nlisten = "127.0.0.1:{port}"\n'
                          + f'public_url = "wss://example.invalid:{port}/v1"\n')
        log = temp / 'worker.log'
        subprocess.run([*tmux, '-f', '/dev/null', 'new-session', '-d', '-s', 'work', '-x', '160',
                        '-y', '40', '-c', str(workdir), 'sleep 900'], env=env, check=True)
        try:
            with owned_worker.worker(BINARY, socket, config, env, log):
                rpc = owned_worker.Control(env, 'fast-create-test')
                pairing = wait_for(lambda: (done := subprocess.run(
                    [str(PLUGIN), 'pair'], env=env, capture_output=True, text=True,
                    timeout=20)).returncode == 0 and done.stdout, 'The app transport did not start', timeout=60)
                code = re.search(r'Pairing code: ([A-Z0-9-]+)', pairing).group(1)
                client = app_transport.Client(port)
                client.send({'type': 'pair', 'code': code, 'device_name': 'Fast create test'})
                client.until(lambda f: f['type'] == 'paired', 'paired')
                client.until(lambda f: f['type'] == 'snapshot', 'snapshot')
                topics = {}
                messages = {}

                def seen(frame):
                    for event in frame.get('events', [frame]):
                        if event.get('type') == 'topic':
                            topics.setdefault(event['topic']['id'], []).append(event['topic'])
                        elif event.get('type') in ('message', 'edit'):
                            message = event['message']
                            messages.setdefault(message.get('topic'), {})[message['id']] = message
                    return False

                def pump(timeout=.2):
                    try:
                        client.until(seen, 'events', timeout=timeout)
                    except AssertionError:
                        pass

                def diagnosis():
                    """What a failed wait leaves to read: agents, the router's chats, the app's starts."""
                    lines = [line for line in log.read_text(errors='replace').splitlines()
                             if 'tap refused' not in line]
                    out = ['log:', *lines[-40:], 'agents:']
                    try:
                        for agent in rpc.call('list_agents')['agents']:
                            out.append(json.dumps({k: agent.get(k) for k in (
                                'provider', 'state', 'session_id', 'process_key', 'conversation_key',
                                'pane', 'question_pending')}))
                    except Exception as error:  # noqa: BLE001
                        out.append(f'unlisted: {error}')
                    state = Path(env['XDG_STATE_HOME'])
                    for path in state.rglob('messaging-app-*.json'):
                        out.append(f'router {path.name}:')
                        for t in json.loads(path.read_text()).get('topics', []):
                            out.append(json.dumps({k: t.get(k) for k in (
                                'destination', 'conversation_key', 'process_key', 'closed', 'pending',
                                'deleted', 'state')}))
                    for path in state.rglob('app-topics.json'):
                        out.append(f'app {path.name}: {path.read_text(errors="replace")[:3000]}')
                    return '\n'.join(out)

                def until(predicate, what, timeout=60):
                    def check():
                        pump()
                        return predicate()
                    return wait_for(check, lambda: f'{what}\n{diagnosis()}', timeout=timeout)

                def request(action, args, timeout=30):
                    name = f'{action}-{time.monotonic_ns()}'
                    client.send({'type': 'agents', 'request': name, 'action': action, 'args': args})
                    return client.until(lambda f: seen(f) or (
                        f['type'] in ('agents_result', 'error') and name in (f.get('request'), f.get('id'))),
                        f'the {action} reply', timeout=timeout)

                def first(topic):
                    return next((m for m in messages.get(topic, {}).values() if m['from'] == 'owner'), None)

                def last(topic):
                    return (topics.get(topic) or [{}])[-1]

                def typed(text):
                    return sum(path.read_bytes().decode(errors='replace').count(text)
                               for path in temp.glob('input-*'))

                def bound(topic):
                    for path in Path(env['XDG_STATE_HOME']).rglob('messaging-app-*.json'):
                        for binding in json.loads(path.read_text()).get('topics', []):
                            if (binding.get('destination') or {}).get('thread') == topic:
                                return binding.get('conversation_key')
                    return None

                base = {'provider': 'codex', 'cwd': str(workdir), 'project': 'work'}

                # Create answers with the chat at once, while the agent launches.
                began = time.monotonic()
                created = request('create', {**base, 'prompt': 'First task'})
                answered = time.monotonic() - began
                assert created['type'] == 'agents_result' and created['ok'], created
                topic = created['value']['topic']
                assert set(created['value']) == {'topic'}, created
                assert answered < 10, f'create took {answered:.1f}s'
                until(lambda: topic in topics, 'The chat was not announced')
                opened = topics[topic][0]
                assert opened['state'] == 'starting' and opened['start']['phase'] == 'launching', opened
                until(lambda: first(topic), 'The first message was not shown')
                assert first(topic)['text'] == 'First task', first(topic)
                print(f'PASS create replies with its chat in {answered:.2f}s, launching, the first message shown')

                until(lambda: 'start' not in last(topic) and len(topics[topic]) > 1,
                      'The start did not end', timeout=90)
                assert last(topic)['state'] != 'exited', last(topic)
                until(lambda: (first(topic) or {}).get('outcome') == 'accepted',
                      'The first message was not taken')
                until(lambda: typed('First task') == 1, 'The agent did not get its first message')
                phases = [t.get('start', {}).get('phase') for t in topics[topic]]
                key = until(lambda: bound(topic), 'The router did not bind the agent to its chat')
                assert key.startswith('vendetta:conversation:'), key
                listed = rpc.call('list_agents')['agents']
                assert len(listed) == 1, listed
                print(f'PASS the chat went {" -> ".join(str(p) for p in phases)} -> ready, '
                      'the message taken once, the agent bound to that same chat')

                # A stand-in that exits before it takes input: failed with Retry.
                (temp / 'fail-once').write_text('')
                created = request('create', {**base, 'prompt': 'Second task'})
                assert created['type'] == 'agents_result' and created['ok'], created
                second = created['value']['topic']
                until(lambda: last(second).get('start', {}).get('phase') == 'failed',
                      'The start did not fail', timeout=90)
                failed = last(second)
                assert failed['state'] == 'exited' and failed['start']['retry'] is True, failed
                assert failed['start'].get('reason'), failed
                assert (first(second) or {}).get('receipt') == 'waiting', first(second)
                assert typed('Second task') == 0
                print(f'PASS a stand-in that exits early fails the start: "{failed["start"]["reason"]}", Retry offered')

                retried = request('retry', {'topic': second})
                assert retried['type'] == 'agents_result' and retried['value'] == {'topic': second}, retried
                until(lambda: 'start' not in last(second), 'The retried start did not end', timeout=90)
                until(lambda: typed('Second task') == 1, 'The retried agent did not get its first message')
                until(lambda: (first(second) or {}).get('outcome') == 'accepted',
                      'The retried first message was not taken')
                until(lambda: bound(second), 'The router did not bind the retried agent to its chat')
                assert bound(second) != bound(topic)
                time.sleep(1)  # sleep-ok: a window in which the first message must not go twice
                assert typed('Second task') == 1, 'the first message went twice'
                assert len(rpc.call('list_agents')['agents']) == 2
                print('PASS Retry starts it again in the same chat, the message delivered once')
                client.close()
                rpc.close()
        finally:
            subprocess.run([*tmux, 'kill-server'], env=env, capture_output=True)
    return 0


if __name__ == '__main__':
    sys.exit(main())
