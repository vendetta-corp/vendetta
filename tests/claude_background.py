#!/usr/bin/env python3
"""A Claude Code session waiting on a background subagent reads running.

Uses an owned tmux server, an owned worker, an isolated CLAUDE_CONFIG_DIR with
the Mod installed, and a synthetic loopback model. The session's turn starts a
background subagent and ends while the subagent runs a slow shell command.
Until the subagent's report has run, Muxscope lists the session as running,
never idle, and shows the subagent's command among its tool calls; a prompt
sent meanwhile runs at once, as one typed then would. Nothing touches the
terminal.
"""
import http.server
import json
import os
from pathlib import Path
import shutil
import socket as unix
import subprocess
import sys
import tempfile
import threading
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
import owned_worker  # noqa: E402

BINARY = Path(__file__).resolve().parents[1] / 'target/release/muxscope'
KEY = 'sk-ant-api03-' + 'x' * 80
PROMPT = 'SYNTHETIC BACKGROUND PROMPT about the owned fixture'
LAUNCHED = 'SYNTHETIC SUBAGENT LAUNCHED'
TASK = 'SYNTHETIC BACKGROUND TASK for the owned fixture'
# Claude refuses a long foreground sleep, so the command waits another way.
SLEEP = 'python3 -c "import time; time.sleep(25)"'
REPORT = 'SYNTHETIC BACKGROUND REPORT'
NOTIFIED = 'SYNTHETIC REPORT READ'
SECOND = 'SYNTHETIC SECOND PROMPT while the subagent works'
SECOND_REPLY = 'SYNTHETIC SECOND REPLY'


def event(name, data):
    return f'event: {name}\ndata: {json.dumps(data)}\n\n'.encode()


class Model(http.server.BaseHTTPRequestHandler):
    protocol_version = 'HTTP/1.1'

    def log_message(self, *_):
        pass

    def reply(self, kind, body):
        self.send_response(200)
        self.send_header('content-type', kind)
        self.send_header('content-length', str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        self.reply('application/json', b'{"data":[]}')

    def do_POST(self):
        body = self.rfile.read(int(self.headers['content-length']))
        if 'count_tokens' in self.path:
            return self.reply('application/json', b'{"input_tokens":1}')
        text = body.decode()
        request = json.loads(text)
        tool = None
        answer = ''
        if 'Write a title' in text or 'Write the title' in text:
            answer = 'Synthetic background fixture'
        elif PROMPT in text:
            # The main loop: its history holds every earlier turn.
            if REPORT in text:
                answer = NOTIFIED
            elif SECOND in text:
                answer = SECOND_REPLY
            elif 'toolu_owned_spawn' not in text:
                tools = {tool.get('name') for tool in request.get('tools', [])}
                spawn = next((name for name in ('Agent', 'Task') if name in tools), None)
                assert spawn, f'No subagent tool offered: {sorted(tools)}'
                tool = ('toolu_owned_spawn', spawn, {'description': 'Owned fixture wait', 'prompt': TASK,
                                                     'subagent_type': 'general-purpose', 'run_in_background': True})
            else:
                answer = LAUNCHED
        elif TASK in text:
            if 'toolu_owned_sleep' in text:
                answer = REPORT
            else:
                tool = ('toolu_owned_sleep', 'Bash', {'command': SLEEP, 'description': 'Owned fixture wait'})
        else:
            answer = 'ok'
        message = {'id': 'msg_owned', 'type': 'message', 'role': 'assistant',
                   'model': 'claude-sonnet-4-5', 'stop_sequence': None,
                   'usage': {'input_tokens': 1, 'output_tokens': 1}}
        if not request.get('stream'):
            return self.reply('application/json', json.dumps({
                **message, 'content': [{'type': 'text', 'text': answer or 'ok'}], 'stop_reason': 'end_turn'}).encode())
        if tool:
            block = {'type': 'tool_use', 'id': tool[0], 'name': tool[1], 'input': {}}
            delta = {'type': 'input_json_delta', 'partial_json': json.dumps(tool[2])}
            stop = 'tool_use'
        else:
            block = {'type': 'text', 'text': ''}
            delta = {'type': 'text_delta', 'text': answer}
            stop = 'end_turn'
        self.reply('text/event-stream', b''.join([
            event('message_start', {'type': 'message_start', 'message': {
                **message, 'content': [], 'stop_reason': None}}),
            event('content_block_start', {'type': 'content_block_start', 'index': 0, 'content_block': block}),
            event('content_block_delta', {'type': 'content_block_delta', 'index': 0, 'delta': delta}),
            event('content_block_stop', {'type': 'content_block_stop', 'index': 0}),
            event('message_delta', {'type': 'message_delta', 'delta': {'stop_reason': stop, 'stop_sequence': None},
                                    'usage': {'output_tokens': 1}}),
            event('message_stop', {'type': 'message_stop'}),
        ]))


class Control:
    """A client of the owned worker's control socket."""

    def __init__(self, path):
        self.socket = unix.socket(unix.AF_UNIX)
        self.socket.settimeout(30)
        self.socket.connect(str(path))
        self.stream = self.socket.makefile('rw')
        self.calls = 0
        self.call('hello', {'plugin': 'claude-background-test', 'protocol': 1})

    def call(self, method, params=None):
        self.calls += 1
        self.stream.write(json.dumps({'type': 'request', 'id': self.calls, 'method': method,
                                      'params': params or {}}) + '\n')
        self.stream.flush()
        while True:
            frame = json.loads(self.stream.readline())
            if frame.get('type') == 'response' and frame.get('id') == self.calls:
                assert frame.get('error') is None, frame
                return frame['result']

    def close(self):
        self.socket.close()


def wait(predicate, message, timeout=30):
    """Waits for predicate; message is a callable, so it shows the state at the timeout."""
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        result = predicate()
        if result:
            return result
        time.sleep(.2)
    raise AssertionError(message())


def main():
    if not shutil.which('claude'):
        print('SKIP claude is not installed')
        return
    root = Path(tempfile.mkdtemp(prefix='muxscope-claude-background-'))
    server = http.server.ThreadingHTTPServer(('127.0.0.1', 0), Model)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    socket = str(root / 'tmux.sock')
    control = None
    try:
        config = root / 'claude-config'
        config.mkdir()
        (config / '.claude.json').write_text(json.dumps({
            'hasCompletedOnboarding': True, 'theme': 'dark', 'projects': {},
            'customApiKeyResponses': {'approved': [KEY[-20:]], 'rejected': []}}))
        (config / 'settings.json').write_text(json.dumps({
            'permissions': {'allow': ['Agent', 'Task', 'Bash(python3:*)']}}))
        project = root / 'project'
        subprocess.run(['git', 'init', '-q', str(project)], check=True)
        (root / 'config.toml').write_text(f'[plugins.host-tmux]\nsocket = {json.dumps(socket)}\n')
        state = root / 'state'
        state.mkdir(mode=0o700)
        env = {key: value for key, value in os.environ.items()
               if not key.startswith(('CLAUDE', 'ANTHROPIC', 'TMUX'))}
        # Never override HOME; Claude's sessions and the Mod stay in the owned config.
        env.update(CLAUDE_CONFIG_DIR=str(config), ANTHROPIC_API_KEY=KEY,
                   ANTHROPIC_BASE_URL=f'http://127.0.0.1:{server.server_address[1]}',
                   XDG_STATE_HOME=str(state), MUXSCOPE_CONFIG=str(root / 'config.toml'),
                   DISABLE_AUTOUPDATER='1', CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC='1')
        subprocess.run([str(BINARY), 'install-claude'], check=True, env=env, capture_output=True)
        projects = json.loads((config / '.claude.json').read_text())
        projects['projects'][str(project)] = {'hasTrustDialogAccepted': True}
        (config / '.claude.json').write_text(json.dumps(projects))

        def tmux(*args):
            return subprocess.run(['tmux', '-f', '/dev/null', '-S', socket, *args],
                                  capture_output=True, text=True, env=env).stdout

        tmux('new-session', '-d', '-s', 'background', '-x', '160', '-y', '45', '-c', str(project),
             'claude', '--permission-mode', 'default')
        screen = lambda: tmux('capture-pane', '-p', '-t', 'background')
        wait(lambda: '❯' in screen(), lambda: f'Claude did not start:\n{screen()}')
        with owned_worker.worker(BINARY, socket, root / 'config.toml', env, root / 'worker.log'):
            control = Control(owned_worker.control_socket(env))

            def claude():
                return next((agent for agent in control.call('list_agents')['agents']
                             if agent['provider'] == 'claude'), None)

            def state(expected):
                agent = claude()
                return agent if agent and agent['state'] == expected else None

            agent = wait(lambda: state('idle'), lambda: f'Claude never became ready for Muxscope:\n{screen()}', timeout=60)
            receipt = control.call('send_message', {'id': agent['id'], 'text': PROMPT})
            assert receipt.get('submitted') is True, receipt
            wait(lambda: LAUNCHED in screen(), lambda: f'The subagent was not launched:\n{screen()}', timeout=60)

            def working(reason):
                agent = claude()
                assert agent and agent['state'] == 'running', \
                    f'Waiting on its subagent {reason}, the session read {agent and agent["state"]}:\n{screen()}'
                return agent

            # The main turn is over; only the subagent works.
            for _ in range(10):
                agent = working('after its turn ended')
                time.sleep(.2)

            def calls():
                return control.call('read_agent_progress', {'id': agent['id']})['tools']

            tools = wait(lambda: [tool for tool in calls() if tool.get('detail') == SLEEP],
                         lambda: f'The subagent\'s command was not among the calls: {calls()}')
            assert tools == [{'name': 'Bash', 'detail': SLEEP}], tools

            receipt = control.call('send_message', {'id': agent['id'], 'text': SECOND})
            assert receipt.get('submitted') is True, receipt
            wait(lambda: SECOND_REPLY in screen(), lambda: f'The prompt sent meanwhile did not run:\n{screen()}')
            assert NOTIFIED not in screen(), f'The subagent ended too soon:\n{screen()}'
            wait(lambda: state('running'), lambda: f'After the prompt sent meanwhile ran, the session read {claude()}')
            working('after a prompt sent meanwhile ran')

            wait(lambda: NOTIFIED in screen(), lambda: f'The subagent\'s report did not run:\n{screen()}', timeout=60)
            agent = wait(lambda: state('idle'), lambda: f'Its subagent done, the session stayed busy: {claude()}\n{screen()}')
            assert calls() == [], calls()
        print('PASS a Claude session waiting on a background subagent reads running and shows its calls')
    finally:
        if control is not None:
            control.close()
        subprocess.run(['tmux', '-S', socket, 'kill-server'], capture_output=True)
        server.shutdown()
        shutil.rmtree(root, ignore_errors=True)


if __name__ == '__main__':
    try:
        main()
    except AssertionError as error:
        print(f'FAIL {error}', file=sys.stderr)
        sys.exit(1)
