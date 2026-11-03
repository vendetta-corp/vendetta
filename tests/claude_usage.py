#!/usr/bin/env python3
"""A live Claude Code session's usage reads its own cost and its limits as they are.

Uses an owned tmux server, an owned worker, an isolated CLAUDE_CONFIG_DIR with
the Mod installed, a synthetic subscription login, Claude Code's cache of the
account's usage as /usage last read it, and a synthetic loopback model whose
responses carry the account's rate-limit headers. Before the session has a
response, agent_info shows the cache. While its turn runs a slow command, it
shows the session's cost so far, which Claude records in its transcript only
when the session stops, and for each limit window the highest reading, the
cache's or the responses'. Nothing touches the terminal.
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
# A synthetic subscription login: Claude reports limits only for one. The
# token only ever reaches the loopback model.
TOKEN = 'sk-ant-oat01-' + 'x' * 80
PROMPT = 'SYNTHETIC USAGE PROMPT about the owned fixture'
# Claude refuses a long foreground sleep, so the command waits another way.
SLEEP = 'python3 -c "import time; time.sleep(20)"'
DONE = 'SYNTHETIC USAGE DONE'
RESET = int(time.time()) + 3 * 3600
ACCOUNT = '00000000-0000-4000-8000-0000000000aa'
LIMITS = {
    'anthropic-ratelimit-unified-status': 'allowed',
    'anthropic-ratelimit-unified-5h-status': 'allowed',
    'anthropic-ratelimit-unified-5h-utilization': '0.42',
    'anthropic-ratelimit-unified-5h-reset': str(RESET),
    'anthropic-ratelimit-unified-7d-status': 'allowed',
    'anthropic-ratelimit-unified-7d-utilization': '0.17',
    'anthropic-ratelimit-unified-7d-reset': str(RESET + 86400),
    'anthropic-ratelimit-unified-representative-claim': 'five_hour',
    'anthropic-ratelimit-unified-reset': str(RESET),
}


def iso(seconds):
    return time.strftime('%Y-%m-%dT%H:%M:%S+00:00', time.gmtime(seconds))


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
        for name, value in LIMITS.items():
            self.send_header(name, value)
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
        answer = 'ok'
        if PROMPT in text and 'Write a title' not in text and 'Write the title' not in text:
            if 'toolu_owned_sleep' in text:
                answer = DONE
            else:
                tool = ('toolu_owned_sleep', 'Bash', {'command': SLEEP, 'description': 'Owned fixture wait'})
        message = {'id': f'msg_owned_{time.monotonic_ns()}', 'type': 'message', 'role': 'assistant',
                   'model': 'claude-sonnet-4-5', 'stop_sequence': None,
                   'usage': {'input_tokens': 1000, 'output_tokens': 100}}
        if not request.get('stream'):
            return self.reply('application/json', json.dumps({
                **message, 'content': [{'type': 'text', 'text': answer}], 'stop_reason': 'end_turn'}).encode())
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
                                    'usage': {'output_tokens': 100}}),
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
        self.call('hello', {'plugin': 'claude-usage-test', 'protocol': 1})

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
    root = Path(tempfile.mkdtemp(prefix='muxscope-claude-usage-'))
    server = http.server.ThreadingHTTPServer(('127.0.0.1', 0), Model)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    socket = str(root / 'tmux.sock')
    control = None
    try:
        config = root / 'claude-config'
        config.mkdir()
        (config / '.claude.json').write_text(json.dumps({
            'hasCompletedOnboarding': True, 'theme': 'dark', 'projects': {},
            # What /usage last read: the 5-hour window higher than the headers
            # will say, the weekly lower.
            'oauthAccount': {'accountUuid': ACCOUNT, 'organizationType': 'claude_max',
                             'organizationRateLimitTier': 'default_claude_max_20x'},
            'cachedUsageUtilization': {'accountUuid': ACCOUNT, 'fetchedAtMs': int(time.time() * 1000) - 600_000,
                                       'utilization': {'five_hour': {'utilization': 50.0, 'resets_at': iso(RESET)},
                                                       'seven_day': {'utilization': 10.0, 'resets_at': iso(RESET + 86400)}}}}))
        (config / 'settings.json').write_text(json.dumps({'permissions': {'allow': ['Bash(python3:*)']}}))
        project = root / 'project'
        subprocess.run(['git', 'init', '-q', str(project)], check=True)
        (root / 'config.toml').write_text(f'[plugins.host-tmux]\nsocket = {json.dumps(socket)}\n')
        state = root / 'state'
        state.mkdir(mode=0o700)
        env = {key: value for key, value in os.environ.items()
               if not key.startswith(('CLAUDE', 'ANTHROPIC', 'TMUX'))}
        # Never override HOME; Claude's sessions and the Mod stay in the owned config.
        env.update(CLAUDE_CONFIG_DIR=str(config), CLAUDE_CODE_OAUTH_TOKEN=TOKEN,
                   ANTHROPIC_BASE_URL=f'http://127.0.0.1:{server.server_address[1]}',
                   XDG_STATE_HOME=str(state), MUXSCOPE_CONFIG=str(root / 'config.toml'),
                   DISABLE_AUTOUPDATER='1', CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC='1')
        subprocess.run([str(BINARY), 'install-claude'], check=True, env=env, capture_output=True)
        settings = json.loads((config / '.claude.json').read_text())
        settings['projects'][str(project)] = {'hasTrustDialogAccepted': True}
        (config / '.claude.json').write_text(json.dumps(settings))

        def tmux(*args):
            return subprocess.run(['tmux', '-f', '/dev/null', '-S', socket, *args],
                                  capture_output=True, text=True, env=env).stdout

        tmux('new-session', '-d', '-s', 'usage', '-x', '160', '-y', '45', '-c', str(project),
             'claude', '--permission-mode', 'default')
        screen = lambda: tmux('capture-pane', '-p', '-t', 'usage')
        wait(lambda: '❯' in screen(), lambda: f'Claude did not start:\n{screen()}')
        with owned_worker.worker(BINARY, socket, root / 'config.toml', env, root / 'worker.log'):
            control = Control(owned_worker.control_socket(env))

            def claude():
                return next((agent for agent in control.call('list_agents')['agents']
                             if agent['provider'] == 'claude'), None)

            agent = wait(lambda: (lambda a: a if a and a['state'] == 'idle' else None)(claude()),
                         lambda: f'Claude never became ready for Muxscope:\n{screen()}', timeout=60)

            def info():
                return control.call('agent_info', {'id': agent['id']})

            def shown(read):
                return {limit['name']: limit['used_percent'] for limit in read['limits']}

            # No response yet, so no transcript: the cache, by the helper's configuration.
            read = info()
            assert read['plan'] == 'max 20x' and shown(read) == {'5-hour': 50, 'weekly': 10}, read
            sent = time.time() * 1000
            receipt = control.call('send_message', {'id': agent['id'], 'text': PROMPT})
            assert receipt.get('submitted') is True, receipt
            # Mid-turn, while the command runs: its cost so far, and the limits the
            # responses reported.
            read = wait(lambda: (lambda i: i if (i.get('session') or {}).get('cost_usd') else None)(info()),
                        lambda: f'No cost while the turn ran: {info()}\n{screen()}', timeout=15)
            assert claude()['state'] == 'running', f'The turn ended too soon:\n{screen()}'
            assert read['session']['cost_usd'] > 0, read
            limits = {limit['name']: limit for limit in read['limits']}
            # Each window's highest reading: the cache's 5-hour, the headers' weekly.
            assert shown(read) == {'5-hour': 50, 'weekly': 17}, read['limits']
            assert limits['5-hour']['resets_at_ms'] == RESET * 1000, read['limits']
            assert all(limit['as_of_ms'] >= sent for limit in read['limits']), (sent, read['limits'])
            # Named by its conversation, as the apps name a chat's, it reads the same
            # live limits, never the older cache alone.
            keyed = control.call('agent_info', {'conversation_key': claude()['conversation_key']})
            assert shown(keyed) == shown(read), (keyed['limits'], read['limits'])
            assert all(limit['as_of_ms'] >= sent for limit in keyed['limits']), keyed['limits']
            wait(lambda: DONE in screen(), lambda: f'The turn did not end:\n{screen()}', timeout=40)
        print('PASS a live Claude session\'s usage reads the cache before a response, then its cost mid-turn and each window\'s highest reading, by handle or conversation')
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
