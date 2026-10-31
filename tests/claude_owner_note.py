#!/usr/bin/env python3
"""Claude Code with the installed Mod lists the muxscope skill and carries its note.

Uses an owned tmux server, an isolated CLAUDE_CONFIG_DIR where `muxscope
install-claude` writes the Mod, and a synthetic loopback model that records
the request for one typed prompt in the owned pane.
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

BINARY = Path(__file__).resolve().parents[1] / 'target/release/muxscope'
KEY = 'sk-ant-api03-' + 'x' * 80
PROMPT = 'SYNTHETIC OWNER NOTE PROMPT'
REPLY = 'SYNTHETIC OWNER NOTE REPLY'
NOTE = 'Read the `muxscope` skill'
requests = []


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
        request = json.loads(body)
        requests.append(request)
        message = {'id': f'msg_{len(requests)}', 'type': 'message', 'role': 'assistant',
                   'model': 'claude-sonnet-4-5', 'stop_sequence': None,
                   'usage': {'input_tokens': 1, 'output_tokens': 1}}
        if not request.get('stream'):
            return self.reply('application/json', json.dumps({
                **message, 'content': [{'type': 'text', 'text': 'Synthetic owner note'}],
                'stop_reason': 'end_turn'}).encode())
        self.reply('text/event-stream', b''.join([
            event('message_start', {'type': 'message_start', 'message': {
                **message, 'content': [], 'stop_reason': None}}),
            event('content_block_start', {'type': 'content_block_start', 'index': 0,
                                          'content_block': {'type': 'text', 'text': ''}}),
            event('content_block_delta', {'type': 'content_block_delta', 'index': 0,
                                          'delta': {'type': 'text_delta', 'text': REPLY}}),
            event('content_block_stop', {'type': 'content_block_stop', 'index': 0}),
            event('message_delta', {'type': 'message_delta', 'delta': {'stop_reason': 'end_turn', 'stop_sequence': None},
                                    'usage': {'output_tokens': 1}}),
            event('message_stop', {'type': 'message_stop'}),
        ]))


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
    root = Path(tempfile.mkdtemp(prefix='muxscope-claude-owner-note-'))
    server = http.server.ThreadingHTTPServer(('127.0.0.1', 0), Model)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    socket = str(root / 'tmux.sock')
    try:
        config = root / 'claude-config'
        config.mkdir()
        project = root / 'project'
        subprocess.run(['git', 'init', '-q', str(project)], check=True)
        (config / '.claude.json').write_text(json.dumps({
            'hasCompletedOnboarding': True, 'theme': 'dark',
            'projects': {str(project): {'hasTrustDialogAccepted': True}},
            'customApiKeyResponses': {'approved': [KEY[-20:]], 'rejected': []}}))
        (root / 'config.toml').write_text('')
        env = {key: value for key, value in os.environ.items()
               if not key.startswith(('CLAUDE', 'ANTHROPIC', 'TMUX'))}
        # Never override HOME; Claude's sessions and the Mod stay in the owned config.
        env.update(CLAUDE_CONFIG_DIR=str(config), ANTHROPIC_API_KEY=KEY,
                   ANTHROPIC_BASE_URL=f'http://127.0.0.1:{server.server_address[1]}',
                   XDG_STATE_HOME=str(root / 'state'), MUXSCOPE_CONFIG=str(root / 'config.toml'),
                   DISABLE_AUTOUPDATER='1', CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC='1')
        subprocess.run([str(BINARY), 'install-claude'], check=True, env=env, capture_output=True)

        def tmux(*args):
            return subprocess.run(['tmux', '-f', '/dev/null', '-S', socket, *args],
                                  capture_output=True, text=True, env=env).stdout

        tmux('new-session', '-d', '-s', 'note', '-x', '160', '-y', '40', '-c', str(project),
             'claude', '--permission-mode', 'default')
        screen = lambda: tmux('capture-pane', '-p', '-t', 'note')
        wait(lambda: '❯' in screen(), lambda: f'Claude did not start:\n{screen()}', timeout=60)
        # Owned pane: type the prompt as the owner would.
        tmux('send-keys', '-t', 'note', '-l', PROMPT)
        time.sleep(.5)
        tmux('send-keys', '-t', 'note', 'Enter')
        wait(lambda: REPLY in screen(), lambda: f'The prompt did not run:\n{screen()}', timeout=60)
        request = next(item for item in reversed(requests) if PROMPT in json.dumps(item.get('messages')))
        system = json.dumps(request.get('system'))
        assert system.count(NOTE) == 1, f'The Mod\'s note is not in the system prompt once: {system[-600:]}'
        listing = [line for line in json.dumps(request['messages']).split('\\n') if line.startswith('- muxscope:')]
        assert listing, 'Claude does not list the muxscope skill'
        print('PASS Claude lists the muxscope skill and its system prompt points at it once')
    finally:
        subprocess.run(['tmux', '-S', socket, 'kill-server'], capture_output=True)
        server.shutdown()
        shutil.rmtree(root, ignore_errors=True)


if __name__ == '__main__':
    try:
        main()
    except AssertionError as error:
        print(f'FAIL {error}', file=sys.stderr)
        sys.exit(1)
