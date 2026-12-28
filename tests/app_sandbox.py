#!/usr/bin/env python3
"""A stand-in worker's control socket listing one sandbox agent, as the host
worker lists it (wrapped keys, pid 0, no host tmux fields, `sandbox`), for
tests that run the real vendetta-app plugin as its supervised plugin.
The sandbox checks themselves: plugins/app's app_server::tests::sandbox.
"""
import base64
import json
from pathlib import Path
import socket
import sys
import threading

sys.path.insert(0, str(Path(__file__).resolve().parent))
from app_transport import Client  # noqa: E402

REFUSAL = 'sandbox_unreachable: The sandbox groceries cannot be reached.'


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
                                 'sandboxes', 'names_messages']),
    harness('opencode', 'OpenCode', ['launch', 'native_images', 'native_interaction']),
    harness('agy', 'Antigravity', [], False),
]


def key(kind, *parts):
    """`vendetta:KIND:v1/<len>:<part>/…`, as vendetta-protocol serializes keys."""
    return f'vendetta:{kind}:v1' + ''.join(f'/{len(part.encode())}:{part}' for part in parts)


PROCESS = key('process', 'boot-m', 'claude', '170', '9')
CONVERSATION = key('conversation', 'boot-m', 'claude', '170', '9', 'session-m')


class StandIn:
    """A worker's control socket with one sandbox agent; every call is recorded."""

    def __init__(self, path):
        self.path = path
        self.lock = threading.Lock()
        self.calls = []
        self.errors = []
        self.state = 'running'
        self.refuse = False
        self.vanish = False
        self.stopped = False
        self.replies = []
        # What `read_agent_file_image` and `read_agent_page` read inside the sandbox.
        self.files = {}
        self.pages = {}
        self.subscribers = []
        self.server = socket.socket(socket.AF_UNIX)
        self.server.bind(str(path))
        self.server.listen()
        threading.Thread(target=self.accept, daemon=True).start()

    def agent(self):
        return {'id': 'sandbox-1', 'provider': 'claude', 'title': 'Shopping', 'state': 'idle',
                'pid': 0, 'process_key': key('machine', 'groceries', PROCESS),
                'conversation_key': key('machine', 'groceries', CONVERSATION),
                'session_id': 'session-m', 'project': 'groceries', 'updated_ms': 1_700_000_000_000,
                'cwd': '/state/sandboxes/groceries/groceries', 'pane': '', 'window': '',
                'tmux_session_id': '', 'sessions': [], 'server_key': '', 'managed': True,
                'sandbox': {'name': 'groceries', 'state': self.state, 'pid': 170, 'pane': '%3',
                            'window': '@1', 'session': '$0', 'host_pane': None}}

    def accept(self):
        while True:
            connection, _ = self.server.accept()
            threading.Thread(target=self.serve, args=(connection,), daemon=True).start()

    def emit(self, kind, **fields):
        with self.lock:
            for connection, counter in self.subscribers:
                counter[0] += 1
                frame = {'type': 'event', 'seq': counter[0], 'event': {'kind': kind, **fields}}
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
            return {'agents': [] if self.stopped else [agent]}
        if method == 'list_history':
            entry = dict(agent, id='history-1', exited=self.stopped, resumed=False, named=False)
            return {'entries': [entry]}
        if method in ('read_agent_messages', 'prepare_agent_messages'):
            # Cursor `cN`: the replies after the first N.
            cursor = params.get('cursor')
            messages = self.replies[int(cursor[1:]):] if method == 'read_agent_messages' and cursor else []
            return {'id': params['id'], 'cursor': f'c{len(self.replies)}', 'supported': True,
                    'has_more': False, 'reset': False, 'untrusted': True, 'messages': messages}
        if method == 'read_agent_file_image':
            if params['path'] not in self.files:
                raise LookupError('sandbox_unsupported: No such image in the sandbox.')
            return {'id': params['id'], 'image': {'mime_type': 'image/png',
                                                  'data': base64.b64encode(self.files[params['path']]).decode()}}
        if method == 'read_agent_page':
            if params['page'] not in self.pages:
                raise LookupError('sandbox_unsupported: No such page in the sandbox.')
            return {'id': params['id'], 'page': params['page'],
                    'data': base64.b64encode(self.pages[params['page']]).decode()}
        if method == 'read_agent_progress':
            return {'id': params['id'], 'supported': False, 'cursor': '', 'text': '',
                    'turn_id': None, 'reset': False}
        if method == 'read_agent_todos':
            return {'id': params['id'], 'supported': False, 'todos': None}
        if method == 'read_agent_question':
            return {'id': params['id'], 'question': None, 'images_supported': False}
        if method == 'read_agent_approval':
            return {'id': params['id'], 'approvals': []}
        if method == 'read_agent':
            return {'id': params['id'], 'untrusted': True, 'input_ready': True,
                    'input_blocked_reason': None, 'text': ''}
        if method == 'interrupt_agent' and self.vanish:
            # The sandbox's link ended after the request was written: the host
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


def connect(port):
    try:
        return Client(port)
    except OSError:
        return None

