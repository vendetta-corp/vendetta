#!/usr/bin/env python3
"""The app transport shows an agent in a project machine, against a stand-in worker.

After cargo build --profile itest --locked -p vendetta-app:
    python3 tests/app_machine.py
Runs the real vendetta-app plugin as a stand-in worker's supervised
plugin: the stand-in serves the control socket and lists one Claude agent of
the machine `groceries` as the host worker does (wrapped keys, pid 0, no host
tmux fields, `machine`). Pairs a device and checks that the agent's chat and
history entry carry the machine, that a prompt the worker refuses for the
machine comes back with the worker's sentence and leaves the chat open, that a
reply's image arrives inline, never from a file here, and that the chat follows
the machine going unreachable. No credentials, tmux, container, or network.
"""
import argparse
import base64
import json
import os
from pathlib import Path
import re
import socket
import subprocess
import sys
import tempfile
import threading
from fixtures import build  # noqa: E402

sys.path.insert(0, str(Path(__file__).resolve().parent))
from app_transport import ROOT, Client, free_port, png, wait_for  # noqa: E402

REFUSAL = 'machine_unreachable: The machine groceries cannot be reached.'


def harness(id, name, capabilities, launchable=True):
    return {'id': id, 'name': name, 'icon': {'glyph': '', 'fallback': name, 'color': '#89b4fa'},
            'capabilities': capabilities, 'efforts': [], 'launchable': launchable, 'running': True}


# The harnesses as the worker lists them, in its order.
HARNESSES = [
    harness('codex', 'Codex', ['launch', 'transcripts', 'usage_limits']),
    harness('omp', 'OMP', ['launch', 'transcripts', 'native_images', 'native_interaction',
                           'native_reports', 'resumes_from_file', 'resets_from_chat',
                           'queues_prompts', 'question_notes', 'changes_model_live',
                           'session_profiles']),
    harness('claude', 'Claude', ['launch', 'transcripts', 'native_interaction', 'mod_bridge',
                                 'native_reports', 'names_at_launch', 'resumes_from_file',
                                 'changes_model_live', 'session_profiles', 'usage_limits',
                                 'machines']),
    harness('opencode', 'OpenCode', ['launch', 'native_images', 'native_interaction']),
    harness('gemini', 'Gemini', [], False),
    harness('aider', 'Aider', [], False),
]


def key(kind, *parts):
    """`vendetta:KIND:v1/<len>:<part>/…`, as vendetta-protocol serializes keys."""
    return f'vendetta:{kind}:v1' + ''.join(f'/{len(part.encode())}:{part}' for part in parts)


PROCESS = key('process', 'boot-m', 'claude', '170', '9')
CONVERSATION = key('conversation', 'boot-m', 'claude', '170', '9', 'session-m')


class StandIn:
    """A worker's control socket with one machine agent; every call is recorded."""

    def __init__(self, path):
        self.path = path
        self.lock = threading.Lock()
        self.calls = []
        self.errors = []
        self.state = 'running'
        self.refuse = False
        self.vanish = False
        self.reply = None
        self.subscribers = []
        self.server = socket.socket(socket.AF_UNIX)
        self.server.bind(str(path))
        self.server.listen()
        threading.Thread(target=self.accept, daemon=True).start()

    def agent(self):
        return {'id': 'machine-1', 'provider': 'claude', 'title': 'Shopping', 'state': 'idle',
                'pid': 0, 'process_key': key('machine', 'groceries', PROCESS),
                'conversation_key': key('machine', 'groceries', CONVERSATION),
                'session_id': 'session-m', 'project': 'groceries', 'updated_ms': 1_700_000_000_000,
                'cwd': '/state/machines/groceries/groceries', 'pane': '', 'window': '',
                'tmux_session_id': '', 'sessions': [], 'server_key': '', 'managed': True,
                'machine': {'name': 'groceries', 'state': self.state, 'pid': 170, 'pane': '%3',
                            'window': '@1', 'session': '$0', 'host_pane': None}}

    def accept(self):
        while True:
            connection, _ = self.server.accept()
            threading.Thread(target=self.serve, args=(connection,), daemon=True).start()

    def emit(self, kind):
        with self.lock:
            for connection, counter in self.subscribers:
                counter[0] += 1
                frame = {'type': 'event', 'seq': counter[0], 'event': {'kind': kind}}
                try:
                    connection.sendall(json.dumps(frame).encode() + b'\n')
                except OSError:
                    pass

    def serve(self, connection):
        counter = [0]
        for line in connection.makefile(encoding='utf-8'):
            request = json.loads(line)
            method, params = request['method'], request.get('params') or {}
            with self.lock:
                self.calls.append((method, params))
            try:
                result = self.answer(method, params, connection, counter)
                frame = {'type': 'response', 'id': request['id'], 'result': result}
            except ConnectionAbortedError:
                with self.lock:
                    self.subscribers = [s for s in self.subscribers if s[0] is not connection]
                connection.close()
                return
            except LookupError as error:
                self.errors.append((method, str(error.args[0])))
                frame = {'type': 'response', 'id': request['id'], 'error': str(error.args[0])}
            with self.lock:
                connection.sendall(json.dumps(frame).encode() + b'\n')

    def answer(self, method, params, connection, counter):
        agent = self.agent()
        if method == 'hello':
            return {'protocol': 1, 'tmux_socket': ''}
        if method == 'subscribe':
            with self.lock:
                self.subscribers.append((connection, counter))
            return {}
        if method == 'list_agents':
            return {'agents': [agent]}
        if method == 'list_history':
            entry = dict(agent, id='history-1', exited=False, resumed=False, named=False)
            return {'entries': [entry]}
        if method in ('read_agent_messages', 'prepare_agent_messages'):
            messages = []
            if method == 'read_agent_messages' and params.get('cursor') == 'c0' and self.reply:
                messages = [self.reply]
            return {'id': params['id'], 'cursor': 'c1' if messages else 'c0', 'supported': True,
                    'has_more': False, 'reset': False, 'untrusted': True, 'messages': messages}
        if method == 'read_agent_progress':
            return {'id': params['id'], 'supported': False, 'cursor': '', 'text': '',
                    'turn_id': None, 'reset': False}
        if method == 'read_agent_todos':
            return {'id': params['id'], 'supported': False, 'todos': None}
        if method == 'read_agent_question':
            return {'id': params['id'], 'question': None, 'images_supported': False}
        if method == 'read_agent_approval':
            return {'id': params['id'], 'approval': None}
        if method == 'read_agent':
            return {'id': params['id'], 'untrusted': True, 'input_ready': True,
                    'input_blocked_reason': None, 'text': ''}
        if method == 'interrupt_agent' and self.vanish:
            # The machine's link ended after the request was written: the host
            # ends the caller's connection without answering.
            connection.shutdown(socket.SHUT_RDWR)
            raise ConnectionAbortedError
        if method == 'send_message':
            if self.refuse:
                raise LookupError(REFUSAL)
            return {'id': params['id'], 'submitted': True, 'completed': False}
        if method in ('prompts', 'alerts'):
            return {method: []}
        if method == 'live':
            return {'activities': []}
        if method == 'ui_contributions':
            return {'version': 1, 'contributions': []}
        if method == 'deletions_list':
            return {'requests': []}
        if method == 'teams':
            return {'managers': []}
        if method == 'service_call' and params.get('service') == 'speech':
            raise LookupError('service_unknown: no service speech')
        if method == 'harnesses':
            return {'harnesses': HARNESSES}
        if method == 'launch_options':
            return {'default_provider': 'omp', 'ephemeral_after_ms': 1_800_000,
                    'master_start': False, 'providers': [{'provider': 'omp'}]}
        if method in ('report_health', 'report_shown', 'set_actions', 'set_services'):
            return {}
        raise LookupError(f'Unknown method {method}')

    def called(self, method):
        with self.lock:
            return [params for name, params in self.calls if name == method]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--binary', type=Path, default=build.BIN / 'vendetta-app')
    plugin = parser.parse_args().binary.resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix='vendetta-app-machine-', dir='/tmp') as temporary:
        root = Path(temporary)
        env = dict(os.environ)
        for variable in ('XDG_STATE_HOME', 'XDG_CONFIG_HOME', 'XDG_CACHE_HOME',
                         'XDG_DATA_HOME', 'XDG_RUNTIME_DIR'):
            directory = root / variable.lower()
            directory.mkdir(mode=0o700)
            env[variable] = str(directory)
        port = free_port()
        config = root / 'config.toml'
        config.write_text(f'[plugins.app]\nlisten = "127.0.0.1:{port}"\n'
                          f'public_url = "wss://example.invalid:{port}/v1"\n')
        env['VENDETTA_CONFIG'] = str(config)
        worker = StandIn(root / 'control.sock')
        env['VENDETTA_CONTROL_SOCKET'] = str(worker.path)
        log = (root / 'plugin.log').open('w')
        process = subprocess.Popen([str(plugin)], env=env, stdin=subprocess.PIPE,
                                   stdout=log, stderr=subprocess.STDOUT)
        try:
            pairing = subprocess.run([str(plugin), 'pair'], env=env, capture_output=True,
                                     text=True, timeout=20, check=True).stdout
            code = re.search(r'Pairing code: ([A-Z0-9-]+)', pairing).group(1)
            client = wait_for(lambda: connect(port), 'the app endpoint did not listen')
            client.send({'type': 'pair', 'code': code, 'device_name': 'Machine smoke'})
            client.until(lambda f: f['type'] == 'paired', 'paired')
            snapshot = client.until(lambda f: f['type'] == 'snapshot', 'snapshot')
            seen = []

            def topic(predicate, description):
                for frame in [*snapshot['topics'], *(f['topic'] for f in seen if f['type'] == 'topic')]:
                    if predicate(frame):
                        return frame
                return client.until(lambda f: seen.append(f) or (f['type'] == 'topic' and predicate(f['topic'])),
                                    description, timeout=30)['topic']

            # The chat may come before the worker names its machine; it follows.
            chat = topic(lambda t: t['title'] == 'Shopping' and 'machine' in t,
                         'the machine agent got no chat with its machine')
            assert chat['machine'] == {'name': 'groceries', 'state': 'running'}, chat
            print('PASS a machine agent\'s chat carries its machine')

            client.send({'type': 'agents', 'request': 'h', 'action': 'history'})
            history = client.until(lambda f: seen.append(f) or f.get('request') == 'h', 'history')
            entry = history['value']['entries'][0]
            assert entry['machine'] == {'name': 'groceries', 'state': 'running'}, entry
            assert entry['conversation_key'].startswith('vendetta:machine:v1/9:groceries/'), entry
            print('PASS its history entry carries the machine and its wrapped key')

            worker.refuse = True
            client.send({'type': 'send', 'client_id': 'refused', 'topic': chat['id'], 'text': 'buy milk'})
            # Refused, the message carries why on itself, not a notice in the chat.
            refused = client.until(
                lambda f: seen.append(f) or (f['type'] == 'outcome' and f.get('reason')),
                'the refusal reason')
            assert refused['outcome'] == 'rejected', refused
            assert refused['reason'] == \
                'Nothing was submitted. The machine groceries cannot be reached.', refused
            worker.refuse = False
            client.send({'type': 'send', 'client_id': 'sent', 'topic': chat['id'], 'text': 'buy bread'})
            wait_for(lambda: any(call['text'] == 'buy bread' for call in worker.called('send_message')),
                     'the next prompt was not sent: the chat stayed blocked')
            print('PASS a refused prompt reads the worker\'s sentence and the next one goes')

            worker.vanish = True
            client.send({'type': 'agents', 'request': 'i', 'action': 'interrupt', 'args': {'topic': chat['id']}})
            interrupted = client.until(lambda f: seen.append(f) or f.get('request') == 'i', 'the interrupt reply')
            assert interrupted['ok'] is False and interrupted['uncertain'] is True, interrupted
            assert 'reason' not in interrupted, interrupted
            worker.vanish = False
            print('PASS an interrupt whose machine link ended reaches the app as uncertain')

            image = png(32)
            worker.reply = {'id': 'reply-1', 'text': 'Here is the list.',
                            'images': [{'mime_type': 'image/png', 'data': base64.b64encode(image).decode()}]}
            worker.emit('transcript')
            reply = client.until(lambda f: seen.append(f) or (f['type'] == 'message' and f['message'].get('blobs')
                                                              and f['message'].get('topic') == chat['id']),
                                 'the reply image', timeout=30)
            blob = reply['message']['blobs'][0]
            assert blob['mime'] == 'image/png', blob
            client.send({'type': 'fetch', 'blob': blob['id'], 'request': 'image'})
            fetched = client.until(lambda f: f['type'] in ('blob', 'error'), 'the image fetch')
            assert base64.b64decode(fetched['data']) == image, 'the fetched image differs'
            assert not worker.called('read_agent_file_image'), 'the reply named a file'
            print('PASS a machine reply\'s image arrives inline')

            worker.state = 'unreachable'
            worker.emit('agents')
            unreachable = topic(lambda t: t['id'] == chat['id'] and (t.get('machine') or {}).get('state')
                                == 'unreachable', 'the chat did not show the machine unreachable')
            assert unreachable['machine']['name'] == 'groceries'
            print('PASS the chat follows the machine going unreachable')
            client.close()
            print('app machine smoke passed')
        except BaseException:
            log.flush()
            print((root / 'plugin.log').read_text()[-4000:])
            print('errors:', worker.errors[-10:])
            print('calls:', [name for name, _ in worker.calls][-40:])
            raise
        finally:
            process.stdin.close()
            try:
                process.wait(timeout=30)
            except subprocess.TimeoutExpired:
                process.kill()
            log.close()


def connect(port):
    try:
        return Client(port)
    except OSError:
        return None


if __name__ == '__main__':
    main()
