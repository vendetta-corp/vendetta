#!/usr/bin/env python3
"""The app transport with a real project machine, on owned containers only.

After cargo build --profile itest --locked:
    python3 tests/app_machine_live.py [--runtime docker|podman] [--keep]
An owned worker on an owned tmux server links an owned machine
(`vendetta-test-*` container, volumes, and image, as tests/machines.py builds
them) whose Claude talks to the synthetic loopback model through the Claude proxy, and
supervises the real messaging plugin's app endpoint. A paired device sees the
machine agent's chat with its machine, a prompt and its reply, a reply's image
inline, a `/photo` of a file inside the machine, a reply's page copied here as
`NAME--plan`, the chat exited once the machine stops, a prompt refused with the
worker's sentence while the runtime cannot be used, and a prompt that resumes
the stopped machine once it can, and removing the project deleting its
conversations, a running one and one that ended, with their chats. Everything
it creates is removed by exact name.
"""
import argparse
import base64
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
import owned_worker  # noqa: E402
from app_transport import Client, free_port  # noqa: E402
from machines import BINARY, RELAY, Owner, proxy_fixture, run, tiny_png, wait  # noqa: E402

PAGES = '/home/agent/.local/state/vendetta/pages'


class Device:
    """A paired app connection that keeps every frame it saw."""

    def __init__(self, port, code):
        self.port = port
        self.client = Client(port)
        self.client.send({'type': 'pair', 'code': code, 'device_name': 'Machine live'})
        self.token = self.client.until(lambda f: f['type'] == 'paired', 'paired')['token']
        snapshot = self.client.until(lambda f: f['type'] == 'snapshot', 'snapshot')
        self.topics = {}
        self.messages = []
        self.take(snapshot)
        self.frames = []
        self.counter = 0
        self.reconnects = 0

    def take(self, snapshot):
        self.epoch, self.seq = snapshot['epoch'], snapshot['seq']
        self.topics.update({topic['id']: topic for topic in snapshot['topics']})
        self.messages.extend(snapshot['messages'])

    def reconnect(self):
        """As the apps do when the endpoint closes: resume from the last event."""
        self.reconnects += 1
        self.client.close()
        self.client = wait(lambda: connect(self.port), 'the app endpoint again', timeout=60)
        self.client.send({'type': 'hello', 'token': self.token, 'epoch': self.epoch, 'cursor': str(self.seq)})
        first = self.client.until(lambda f: f['type'] in ('welcome', 'snapshot', 'error'), 'resume')
        print(f'reconnect {self.reconnects}: {first["type"]} {first.get("code", "")}', flush=True)
        if first['type'] == 'snapshot':
            self.take(first)

    def note(self, frame):
        if isinstance(frame.get('seq'), int):
            self.seq = max(self.seq, frame['seq'])
        self.frames.append(frame)
        if frame['type'] == 'topic':
            self.topics[frame['topic']['id']] = frame['topic']
        if frame['type'] in ('message', 'edit'):
            self.messages.append(frame['message'])
        if frame['type'] == 'messages':
            self.messages.extend(frame['messages'])

    def until(self, predicate, what, timeout=120):
        """Waits for a state `predicate` finds in what the device holds."""
        found = predicate()
        if found:
            return found
        holder = []

        def seen(frame):
            if frame.get('type') == 'closed':
                raise ConnectionResetError
            self.note(frame)
            value = predicate()
            holder.append(value)
            return value
        deadline = time.monotonic() + timeout
        while True:
            try:
                # As the apps do, a ping every so often keeps the connection.
                self.client.until(seen, what, timeout=min(15, max(1, deadline - time.monotonic())))
                return holder[-1]
            except AssertionError:
                if time.monotonic() >= deadline:
                    raise
                self.client.send({'type': 'ping'})
            except (ConnectionResetError, EOFError, OSError) as error:
                print(f'connection ended: {error!r}', flush=True)
                assert time.monotonic() < deadline and self.reconnects < 5, f'{what}: the endpoint kept closing'
                self.reconnect()
                found = predicate()
                if found:
                    return found

    def agent_messages(self, topic, since):
        return [m for m in self.messages[since:] if m.get('topic') == topic and m['from'] == 'agent'
                and not m.get('history')]

    def send(self, topic, text):
        self.counter += 1
        self.client.send({'type': 'send', 'client_id': f'live-{self.counter}', 'topic': topic, 'text': text})
        return len(self.messages)

    def fetch(self, blob):
        self.client.send({'type': 'fetch', 'blob': blob, 'request': blob})
        return self.client.until(lambda f: self.note(f) or (f['type'] in ('blob', 'error')
                                                            and blob in (f.get('blob'), f.get('id'))),
                                 f'fetch {blob}')


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--runtime', choices=['docker', 'podman'], default='docker')
    parser.add_argument('--keep', action='store_true', help='keep the scratch folder')
    options = parser.parse_args()
    runtime = options.runtime
    plugin = BINARY.parent / 'vendetta-app'
    assert BINARY.is_file() and plugin.is_file(), 'Build the test binaries first, then python3 tests/fixtures/machine_build.py'
    assert shutil.which(runtime), f'{runtime} is not installed'
    prefix = f'vendetta-test-{os.getpid()}-'
    name = 'shop'
    container = prefix + name
    scratch = Path(tempfile.mkdtemp(prefix='vendetta-app-machine-', dir=os.environ.get('VENDETTA_TEST_TMP')))
    env = dict(os.environ)
    for variable in ('TMUX', 'TMUX_PANE', 'VENDETTA_CONTROL_SOCKET', 'VENDETTA_CONFIG'):
        env.pop(variable, None)
    runtime_dir = Path(tempfile.mkdtemp(prefix='mxa-'))
    env.update(XDG_STATE_HOME=str(scratch / 'state'), XDG_CONFIG_HOME=str(scratch / 'config'),
               XDG_RUNTIME_DIR=str(runtime_dir))
    tmux_socket = runtime_dir / 'tmux.sock'
    repo = scratch / name
    relay_socket = runtime_dir / 'relay.sock'
    (scratch / 'relay.py').write_text(RELAY)
    port = free_port()
    model, proxy_table = proxy_fixture(scratch)
    config = scratch / 'config.toml'
    # A runtime that cannot be used, for while the machine is stopped.
    broken = scratch / 'broken-runtime'
    broken.write_text('#!/bin/sh\necho "permission denied while trying to connect" >&2\nexit 1\n')
    broken.chmod(0o755)

    def write_config(runtime_path=None):
        config.write_text(owned_worker.tmux_table(tmux_socket) + proxy_table + f'''
[machines]
runtime = "{runtime}"
{f'runtime_path = "{runtime_path}"' if runtime_path else ''}
image = "vendetta-test-machine"
registry = ""
prefix = "{prefix}"
memory = "1g"

[plugins.relay]
command = ["{sys.executable}", "{scratch / 'relay.py'}"]
listen = "{relay_socket}"

[plugins.app]
listen = "127.0.0.1:{port}"
public_url = "wss://example.invalid:{port}/v1"
''')
    write_config()
    owned_worker.container_projects(env, {name: repo})
    env['VENDETTA_CONFIG'] = str(config)
    cli = [str(BINARY), '--config', str(config), 'machine']
    tag = None
    base = 'docker.io/library/debian:trixie-slim'
    had_base = run([runtime, 'image', 'inspect', base], check=False).returncode == 0
    try:
        run(['git', 'init', '-q', '-b', 'main', str(repo)])
        run(['git', '-C', str(repo), '-c', 'user.name=o', '-c', 'user.email=o@x', 'commit', '-q',
             '--allow-empty', '-m', 'init'])
        run([*cli, 'image', 'build'], env=env, timeout=900)
        tag = json.loads((scratch / 'state/vendetta/machines/image.json').read_text())['tag']
        run([*cli, 'create', name], env=env)
        clone = scratch / 'state/vendetta/machines' / name / name
        inside = [runtime, 'exec', container]
        wait(lambda: run([*inside, 'tmux', '-L', 'vendetta', 'has-session', '-t', name],
                         check=False).returncode == 0, 'the machine\'s tmux session')
        png = tiny_png()
        run([*inside, 'python3', '-c', f'open("{clone}/plot.png", "wb").write(bytes.fromhex("{png.hex()}"))'])
        run([*inside, 'sh', '-c', f'mkdir -p {PAGES} && echo "<p>machine plan</p>" > {PAGES}/plan.html'])
        print('PASS image build and machine create, its Claude through the proxy')

        run(['tmux', '-S', str(tmux_socket), '-f', '/dev/null', 'new-session', '-d', '-s', name,
             '-x', '160', '-y', '45', '-c', str(scratch)], env=env)
        with owned_worker.worker(BINARY, tmux_socket, config, env, scratch / 'worker.log'):
            owner = Owner(relay_socket)
            wait(lambda: [m for m in owner.call('list_machines')['machines'] if m['state'] == 'running'],
                 'the machine to link')
            pairing = wait(lambda: (lambda done: done.returncode == 0 and done.stdout)(
                run([str(plugin), 'pair'], env=env, check=False, timeout=20)),
                'pairing (the app endpoint)', timeout=60)
            code = re.search(r'Pairing code: ([A-Z0-9-]+)', pairing).group(1)
            device = wait(lambda: (lambda: Device(port, code))() if listening(port) else None,
                          'the app endpoint to listen')

            owner.call('create_agent', {'project': name, 'provider': 'claude', 'cwd': str(repo)}, timeout=240)
            agent = wait(lambda: next((a for a in owner.call('list_agents')['agents']
                                       if a.get('machine') and a['state'] == 'idle'), None),
                         'the machine agent to idle', timeout=120)
            chat = device.until(lambda: next((t for t in device.topics.values()
                                              if (t.get('machine') or {}).get('name') == name), None),
                                'the machine agent\'s chat', timeout=120)
            assert chat['machine'] == {'name': name, 'state': 'running'}, chat
            topic = chat['id']
            print('PASS the machine agent\'s chat carries its machine')

            def reply(text, what, check=lambda m: True):
                since = device.send(topic, text)
                try:
                    return device.until(lambda: next((m for m in device.agent_messages(topic, since)
                                                      if check(m)), None), what, timeout=180)
                except AssertionError:
                    print('chat said:', [m['text'][:300] for m in device.agent_messages(topic, since)])
                    raise

            answered = reply('hello machine', 'the reply',
                             lambda m: 'SYNTHETIC REPLY' in m['text'])
            assert answered['format'] == 'markdown', answered
            print('PASS a prompt from the app reaches the machine agent and its reply comes back')

            imaged = reply('please send image', 'the reply with its image',
                           lambda m: any(b['mime'] == 'image/png' for b in m.get('blobs') or []))
            blob = next(b for b in imaged['blobs'] if b['mime'] == 'image/png')
            assert base64.b64decode(device.fetch(blob['id'])['data']) == png
            print('PASS a reply\'s image arrives inline from the machine')

            photo = reply(f'/photo {clone}/plot.png', 'the /photo image',
                          lambda m: any(b['mime'] == 'image/png' for b in m.get('blobs') or []))
            blob = next(b for b in photo['blobs'] if b['mime'] == 'image/png')
            assert base64.b64decode(device.fetch(blob['id'])['data']) == png
            print('PASS /photo reads a file inside the machine')

            paged = reply('please send page', 'the reply with its page',
                          lambda m: any(b['mime'] == 'text/html' for b in m.get('blobs') or []))
            blob = next(b for b in paged['blobs'] if b['mime'] == 'text/html')
            assert b'machine plan' in base64.b64decode(device.fetch(blob['id'])['data'])
            copied = scratch / 'state/vendetta/pages' / f'{name}--plan.html'
            assert copied.read_bytes().startswith(b'<p>machine plan'), copied
            assert copied.stat().st_mode & 0o777 == 0o600
            assert '/home/agent' not in paged['text'], paged['text']
            print('PASS a reply\'s page is copied from the machine as NAME--plan and attached')

            # A new agent's first message with a document: refused in a machine, as send refuses it.
            machine_agents = len([a for a in owner.call('list_agents')['agents'] if a.get('machine')])
            device.client.send({'type': 'agents', 'request': 'doc-create', 'action': 'create', 'args': {
                'project': name, 'provider': 'claude', 'cwd': str(repo), 'prompt': 'Read this',
                'attachments': [{'kind': 'document', 'mime': 'text/plain', 'file_name': 'notes.txt',
                                 'data': base64.b64encode(b'notes').decode()}]}})
            refused = device.client.until(lambda f: device.note(f) or (
                f['type'] in ('agents_result', 'error') and 'doc-create' in (f.get('request'), f.get('id'))),
                'the refused create')
            assert refused.get('ok') is False and 'Documents cannot reach' in refused.get('message', ''), refused
            assert len([a for a in owner.call('list_agents')['agents'] if a.get('machine')]) == machine_agents
            print('PASS a new machine agent\'s first message with a document is refused, starting nothing')

            run([*cli, 'stop', name], env=env)
            stopped = device.until(lambda: (t := device.topics[topic])['state'] == 'exited' and t,
                                   'the chat to read exited', timeout=60)
            print(f'PASS the stopped machine\'s chat reads exited (machine {stopped.get("machine")})')

            write_config(broken)
            wait(lambda: owner.call('list_machines')['machines'][0]['state'] == 'unavailable',
                 'the machine to read unavailable', timeout=60)
            for entry in owner.call('list_history')['entries']:
                if entry.get('machine'):
                    print('history entry:', json.dumps({k: entry.get(k) for k in (
                        'id', 'provider', 'exited', 'resumed', 'session_id', 'cwd', 'process_key',
                        'conversation_key', 'machine')}))
            frames = len(device.frames)
            device.send(topic, 'buy milk')
            # Refused, the message carries why on itself, not a notice in the chat.
            refused = device.until(lambda: next((f['reason'] for f in device.frames[frames:]
                                                 if f['type'] == 'outcome' and f['outcome'] == 'rejected'
                                                 and 'Nothing was submitted' in f.get('reason', '')), None),
                                   'the refusal reason', timeout=180)
            # The worker's sentence, without its code: the resume was refused before
            # anything started, and the chat stays open.
            assert 'machine_unavailable' not in refused and 'permission denied' in refused \
                and 'metadata' not in refused, refused
            print(f'PASS a prompt to the stopped machine is refused with the worker\'s sentence: {refused!r}')

            write_config()
            wait(lambda: owner.call('list_machines')['machines'][0]['state'] == 'stopped',
                 'the runtime back', timeout=60)
            since = device.send(topic, 'back again')
            # The prompt starts the machine; its Claude reaches the model on the host again.
            wait(lambda: run([runtime, 'inspect', '--format', '{{.State.Running}}', container],
                             check=False).stdout.strip() == 'true', 'the machine to start', timeout=60)
            try:
                device.until(lambda: next((m for m in device.agent_messages(topic, since)
                                           if 'SYNTHETIC REPLY' in m['text']), None),
                             'the resumed reply', timeout=180)
            except AssertionError:
                print('chat said:', [m['text'][:300] for m in device.agent_messages(topic, since)])
                raise
            print('PASS once the runtime is back, a prompt resumes the machine and is answered')
            assert agent['pid'] == 0

            # A second conversation that ended, beside the one that runs: removing the
            # project lists both, says the running one stops, and deletes both with
            # their chats, as a confirmed deletion.
            running = wait(lambda: next((a for a in owner.call('list_agents')['agents']
                                         if a.get('machine') and a['state'] == 'idle'), None),
                           'the resumed agent idle', timeout=120)
            chats = {t['id'] for t in device.topics.values() if (t.get('machine') or {}).get('name') == name}
            owner.call('create_agent', {'project': name, 'provider': 'claude', 'cwd': str(repo)}, timeout=240)
            second = wait(lambda: next((a for a in owner.call('list_agents')['agents']
                                        if a.get('machine') and a['state'] == 'idle'
                                        and a['process_key'] != running['process_key']), None),
                          'the second machine agent to idle', timeout=120)
            second_chat = device.until(lambda: next((t['id'] for t in device.topics.values()
                                                     if (t.get('machine') or {}).get('name') == name
                                                     and t['id'] not in chats), None),
                                       'the second agent\'s chat', timeout=120)
            # A conversation with a turn, so it has a transcript to list once it ends.
            since = device.send(second_chat, 'hello second')
            device.until(lambda: next((m for m in device.agent_messages(second_chat, since)
                                       if 'SYNTHETIC REPLY' in m['text']), None), 'the second reply', timeout=180)
            second = wait(lambda: next((a for a in owner.call('list_agents')['agents']
                                        if a['process_key'] == second['process_key'] and a['state'] == 'idle'), None),
                          'the second agent idle again', timeout=120)
            owner.call('close_agent', {'id': second['id']}, timeout=120)
            # Matched by its process: a new conversation's key changes once Claude names its session.
            def ended():
                if any(a['process_key'] == second['process_key'] for a in owner.call('list_agents')['agents']):
                    return None
                return next((e for e in owner.call('list_history')['entries']
                             if e['process_key'] == second['process_key'] and e['exited']), None)
            try:
                wait(ended, 'the second conversation exited', timeout=90)
            except AssertionError:
                print('history:', [{k: e.get(k) for k in ('process_key', 'conversation_key', 'exited', 'title')}
                                   for e in owner.call('list_history')['entries'] if e.get('machine')])
                print('second:', {k: second.get(k) for k in ('process_key', 'conversation_key', 'state')})
                raise
            chats = {t['id'] for t in device.topics.values() if (t.get('machine') or {}).get('name') == name}
            assert topic in chats and second_chat in chats, (topic, second_chat, chats)

            def answer(request, action, args):
                device.client.send({'type': 'projects', 'request': request, 'action': action, 'args': args})
                return device.client.until(lambda f: device.note(f) or (f['type'] == 'projects_result'
                                                                        and f.get('request') == request), action)
            planned = wait(lambda: (lambda result: result['ok'] and sum('Its conversation' in line
                                                                        for line in result['value']['lines']) == 2
                                    and result)(answer(f'plan-{time.monotonic()}', 'remove_plan', {'name': name})),
                           'a removal plan listing both conversations', timeout=60)
            lines = planned['value']['lines']
            assert sum('which runs: it stops' in line for line in lines) == 1, lines
            print('PASS the removal plan lists the project\'s conversations, the running one as stopping:', lines)
            removed = answer('remove', 'remove', {'plan': planned['value']['plan']})
            assert removed['ok'], removed
            job = removed['value']['job']['id']
            ended = device.until(lambda: next((j for f in device.frames if f['type'] == 'jobs' for j in f['jobs']
                                               if j['id'] == job and j['state'] != 'running'), None),
                                 'the removal to end', timeout=300)
            assert ended['state'] == 'done', ended
            device.until(lambda: chats <= {f['topic'] for f in device.frames if f['type'] == 'topic_deleted'},
                         'both chats deleted', timeout=60)
            history = owner.call('list_history')['entries']
            left = [e for e in history if e['project'] == name or e.get('machine')]
            assert not left, left
            assert not [a for a in owner.call('list_agents')['agents'] if a.get('machine')]
            print('PASS removing the project deletes its conversations\' history and app chats, the running one stopped')

            # A chat a project removed out of band left behind, as removals did before they
            # took their chats (QA #4, #9): its agent, history, and machine are gone.
            job = owner.call('container_project_create', {'from': {'existing': str(repo)}})['job']
            made = wait(lambda: next((j for j in owner.call('jobs')['jobs']
                                      if j['id'] == job['id'] and j['state'] != 'running'), None),
                        'the project made again', timeout=300)
            assert made['state'] == 'done', made
            wait(lambda: [m for m in owner.call('list_machines')['machines'] if m['state'] == 'running'],
                 'the machine to link again', timeout=120)
            known = set(device.topics)
            owner.call('create_agent', {'project': name, 'provider': 'claude', 'cwd': str(repo)}, timeout=240)
            third = wait(lambda: next((a for a in owner.call('list_agents')['agents']
                                       if a.get('machine') and a['state'] == 'idle'), None),
                         'the third machine agent to idle', timeout=120)
            orphan = device.until(lambda: next((t['id'] for t in device.topics.values()
                                                if (t.get('machine') or {}).get('name') == name
                                                and t['id'] not in known), None), 'its chat', timeout=120)
            since = device.send(orphan, 'hello third')
            device.until(lambda: next((m for m in device.agent_messages(orphan, since)
                                       if 'SYNTHETIC REPLY' in m['text']), None), 'the third reply', timeout=180)
            third = wait(lambda: next((a for a in owner.call('list_agents')['agents']
                                       if a['process_key'] == third['process_key'] and a['state'] == 'idle'), None),
                         'the third agent idle again', timeout=120)
            owner.call('close_agent', {'id': third['id']}, timeout=120)
            wait(lambda: not any(a['process_key'] == third['process_key']
                                 for a in owner.call('list_agents')['agents']), 'the third agent to exit', timeout=90)
            run([runtime, 'rm', '--force', container])
            owned_worker.container_projects(env, {})
            wait(lambda: not owner.call('list_machines')['machines'], 'the machine to be forgotten', timeout=60)
            frames = len(device.frames)
            device.send(orphan, 'still there?')
            refused = device.until(lambda: next((f['reason'] for f in device.frames[frames:]
                                                 if f['type'] == 'outcome' and f['outcome'] == 'rejected'
                                                 and f.get('reason')), None),
                                   'the plain refusal', timeout=120)
            assert "This conversation's project was removed; delete it or start a new chat" in refused, refused
            print(f'PASS a prompt to a chat whose project was removed says so plainly: {refused!r}')
            device.send(orphan, '/delete')
            confirm = device.until(lambda: next((m for m in device.messages
                                                 if m.get('topic') == orphan and m.get('buttons')), None),
                                   'the delete confirmation', timeout=60)
            yes = next(b for row in confirm['buttons'] for b in row if b['text'].startswith('Yes'))
            device.client.send({'type': 'press', 'topic': orphan, 'message': confirm['id'], 'data': yes['data']})
            device.until(lambda: any(f['type'] == 'topic_deleted' and f['topic'] == orphan for f in device.frames),
                         'the orphan chat deleted', timeout=60)
            assert not any('could not be completed' in (m.get('text') or '') for m in device.messages
                           if m.get('topic') == orphan), 'the delete failed as uncertain'
            assert not [e for e in owner.call('list_history')['entries'] if e.get('machine')]
            print('PASS deleting that chat deletes it, with nothing to stop and nothing uncertain')
            device.client.close()
        print('app machine live test passed')
    except BaseException:
        log = scratch / 'worker.log'
        if log.exists():
            print(log.read_text()[-6000:])
        raise
    finally:
        model.terminate()
        model.wait()
        run([runtime, 'rm', '--force', container], check=False)
        for volume in (f'{container}-claude', f'{container}-state'):
            run([runtime, 'volume', 'rm', volume], check=False)
        if tag:
            run([runtime, 'image', 'rm', tag], check=False)
        if not had_base:
            run([runtime, 'image', 'rm', base], check=False)
        run(['tmux', '-S', str(tmux_socket), 'kill-server'], check=False)
        shutil.rmtree(runtime_dir, ignore_errors=True)
        if not options.keep:
            shutil.rmtree(scratch, ignore_errors=True)
        left = run([runtime, 'ps', '-a', '--format', '{{.Names}}'], check=False).stdout.split()
        assert container not in left, f'{container} was left behind'


def connect(port):
    try:
        return Client(port)
    except OSError:
        return None


def listening(port):
    import socket
    try:
        socket.create_connection(('127.0.0.1', port), timeout=1).close()
        return True
    except OSError:
        return False


if __name__ == '__main__':
    main()
