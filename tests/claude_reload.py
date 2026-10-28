#!/usr/bin/env python3
"""A Claude Code session takes Muxscope input after its Mod reloads mid-turn.

Uses an owned tmux server, an isolated CLAUDE_CONFIG_DIR with the Mod installed,
and a synthetic loopback model that holds the first turn open while the Mod is
changed on disk, as an update does. Nothing touches the terminal.
"""
import http.server
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import threading
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
import tmux_mcp  # noqa: E402

BINARY = Path(__file__).resolve().parents[1] / 'target/release/muxscope'
KEY = 'sk-ant-api03-' + 'x' * 80
PROMPT = 'SYNTHETIC RELOAD PROMPT about the owned fixture'
SECOND = 'SYNTHETIC SECOND PROMPT after the reload'
TITLE = 'Synthetic fixture rename'
REPLY = 'SYNTHETIC RELOAD REPLY'
SECOND_REPLY = 'SYNTHETIC SECOND REPLY'
# The Mod's own title request, as integrations/claude/hooks/titles.js asks it.
TITLE_ASK = 'Write a title of 3 to 6 words'
kinds = []
release = threading.Event()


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
        if TITLE_ASK in text:
            kinds.append('title')
            answer = TITLE
        elif SECOND in text and 'Write the title' not in text:
            kinds.append('second')
            answer = SECOND_REPLY
        elif PROMPT in text and 'Write the title' not in text:
            kinds.append('turn')
            # The first turn stays open while the Mod reloads.
            release.wait(60)
            answer = REPLY
        else:
            kinds.append('other')
            answer = 'ok'
        if not json.loads(text).get('stream'):
            return self.reply('application/json', json.dumps({
                'id': f'msg_{len(kinds)}', 'type': 'message', 'role': 'assistant', 'model': 'claude-haiku-4-5',
                'content': [{'type': 'text', 'text': answer}], 'stop_reason': 'end_turn', 'stop_sequence': None,
                'usage': {'input_tokens': 1, 'output_tokens': 1}}).encode())
        self.reply('text/event-stream', b''.join([
            event('message_start', {'type': 'message_start', 'message': {
                'id': f'msg_{len(kinds)}', 'type': 'message', 'role': 'assistant', 'model': 'claude-sonnet-4-5',
                'content': [], 'stop_reason': None, 'stop_sequence': None,
                'usage': {'input_tokens': 1, 'output_tokens': 1}}}),
            event('content_block_start', {'type': 'content_block_start', 'index': 0,
                                          'content_block': {'type': 'text', 'text': ''}}),
            event('content_block_delta', {'type': 'content_block_delta', 'index': 0,
                                          'delta': {'type': 'text_delta', 'text': answer}}),
            event('content_block_stop', {'type': 'content_block_stop', 'index': 0}),
            event('message_delta', {'type': 'message_delta', 'delta': {'stop_reason': 'end_turn', 'stop_sequence': None},
                                    'usage': {'output_tokens': 1}}),
            event('message_stop', {'type': 'message_stop'}),
        ]))


def wait(predicate, message, timeout=30):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        result = predicate()
        if result:
            return result
        time.sleep(.2)
    raise AssertionError(message)


def main():
    if not shutil.which('claude'):
        print('SKIP claude is not installed')
        return
    root = Path(tempfile.mkdtemp(prefix='muxscope-claude-reload-'))
    server = http.server.ThreadingHTTPServer(('127.0.0.1', 0), Model)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    socket = str(root / 'tmux.sock')
    rpc = None
    try:
        config = root / 'claude-config'
        config.mkdir()
        (config / '.claude.json').write_text(json.dumps({
            'hasCompletedOnboarding': True, 'theme': 'dark', 'projects': {},
            'customApiKeyResponses': {'approved': [KEY[-20:]], 'rejected': []}}))
        project = root / 'project'
        subprocess.run(['git', 'init', '-q', str(project)], check=True)
        (root / 'config.toml').write_text('')
        env = {key: value for key, value in os.environ.items()
               if not key.startswith(('CLAUDE', 'ANTHROPIC', 'TMUX'))}
        # Never override HOME; Claude's sessions and the Mod stay in the owned config.
        env.update(CLAUDE_CONFIG_DIR=str(config), ANTHROPIC_API_KEY=KEY,
                   ANTHROPIC_BASE_URL=f'http://127.0.0.1:{server.server_address[1]}',
                   XDG_STATE_HOME=str(root / 'state'), MUXSCOPE_CONFIG=str(root / 'config.toml'),
                   DISABLE_AUTOUPDATER='1', CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC='1')
        subprocess.run([str(BINARY), 'install-claude'], check=True, env=env, capture_output=True)
        projects = json.loads((config / '.claude.json').read_text())
        projects['projects'][str(project)] = {'hasTrustDialogAccepted': True}
        (config / '.claude.json').write_text(json.dumps(projects))

        def tmux(*args):
            return subprocess.run(['tmux', '-f', '/dev/null', '-S', socket, *args],
                                  capture_output=True, text=True, env=env).stdout

        tmux('new-session', '-d', '-s', 'reload', '-x', '160', '-y', '40', '-c', str(project), 'claude')
        screen = lambda: tmux('capture-pane', '-p', '-t', 'reload')
        wait(lambda: '❯' in screen(), f'Claude did not start:\n{screen()}')
        helpers = lambda: set((root / 'state/muxscope').glob('claude-native-*.json'))
        with (root / 'mcp.log').open('wb') as errors:
            rpc = tmux_mcp.Rpc(socket, env, errors, lambda: None)
            rpc.initialize()

            def call(name, arguments=None):
                result = rpc.request('tools/call', {'name': name, 'arguments': arguments or {}})
                assert not result.get('isError'), result
                return json.loads(result['content'][0]['text'])

            idle = lambda: next((agent for agent in call('list_agents')['agents']
                                 if agent['provider'] == 'claude' and agent['state'] == 'idle'), None)
            agent = wait(idle, f'Claude never became ready for Muxscope:\n{screen()}', timeout=60)
            receipt = call('send_message', {'id': agent['id'], 'text': PROMPT})
            assert receipt.get('submitted') is True, receipt
            wait(lambda: 'turn' in kinds, f'The first prompt never ran:\n{screen()}', timeout=60)
            before = helpers()
            # An update rewrites the Mod while the turn runs.
            bridge = config / 'skills/muxscope/hooks/bridge.js'
            bridge.write_text(bridge.read_text() + '\n// An owned test change.\n')
            release.set()
            wait(lambda: REPLY in screen(), f'The first turn did not finish:\n{screen()}', timeout=60)
            # Claude reloads a Mod changed mid-turn once the turn ends.
            wait(lambda: helpers() - before, f'The Mod did not reload:\n{screen()}', timeout=60)
            # Nothing touches the terminal: the reloaded Mod must take input again.
            agent = wait(idle, f'Claude did not take input again after the Mod reloaded mid-turn:\n{screen()}', timeout=30)
            receipt = call('send_message', {'id': agent['id'], 'text': SECOND})
            assert receipt.get('submitted') is True, receipt
            wait(lambda: SECOND_REPLY in screen(), f'The second prompt did not run:\n{screen()}', timeout=60)
        print('PASS a Claude session takes Muxscope input again after its Mod reloads mid-turn, untouched')
    finally:
        release.set()
        if rpc is not None:
            rpc.close()
        subprocess.run(['tmux', '-S', socket, 'kill-server'], capture_output=True)
        server.shutdown()
        shutil.rmtree(root, ignore_errors=True)


if __name__ == '__main__':
    try:
        main()
    except AssertionError as error:
        print(f'FAIL {error}', file=sys.stderr)
        sys.exit(1)
