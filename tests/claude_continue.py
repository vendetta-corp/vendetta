#!/usr/bin/env python3
"""Real Claude Code with the Muxscope Mod continues a turn the API cut off.

Uses an owned tmux server, an isolated CLAUDE_CONFIG_DIR with the Mod installed,
and a synthetic loopback model that drops the first response mid-stream.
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
PROMPT = 'SYNTHETIC CONTINUE PROMPT'
PARTIAL = 'SYNTHETIC PARTIAL'
REPLY = 'SYNTHETIC CONTINUED REPLY'
CONTINUE = 'cut off by a temporary API error'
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
        text = body.decode()
        requests.append(text)
        start = event('message_start', {'type': 'message_start', 'message': {
            'id': f'msg_{len(requests)}', 'type': 'message', 'role': 'assistant', 'model': 'claude-sonnet-4-5',
            'content': [], 'stop_reason': None, 'stop_sequence': None,
            'usage': {'input_tokens': 1, 'output_tokens': 1}}})
        block = event('content_block_start', {'type': 'content_block_start', 'index': 0,
                                              'content_block': {'type': 'text', 'text': ''}})
        # Claude's own title request carries the prompt too; only the turn is cut.
        cut = PROMPT in text and CONTINUE not in text and 'Write the title' not in text
        delta = event('content_block_delta', {'type': 'content_block_delta', 'index': 0,
                                              'delta': {'type': 'text_delta', 'text': PARTIAL if cut else REPLY}})
        if cut:
            # A block is complete, then the connection drops: Claude does not retry this itself.
            self.send_response(200)
            self.send_header('content-type', 'text/event-stream')
            self.send_header('transfer-encoding', 'chunked')
            self.end_headers()
            stop = event('content_block_stop', {'type': 'content_block_stop', 'index': 0})
            for part in (start, block, delta, stop):
                self.wfile.write(f'{len(part):x}\r\n'.encode() + part + b'\r\n')
            self.wfile.flush()
            time.sleep(.3)
            self.close_connection = True
            self.connection.shutdown(2)
            return
        rest = b''.join([
            event('content_block_stop', {'type': 'content_block_stop', 'index': 0}),
            event('message_delta', {'type': 'message_delta', 'delta': {'stop_reason': 'end_turn', 'stop_sequence': None},
                                    'usage': {'output_tokens': 1}}),
            event('message_stop', {'type': 'message_stop'}),
        ])
        self.reply('text/event-stream', start + block + delta + rest)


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
    root = Path(tempfile.mkdtemp(prefix='muxscope-claude-continue-'))
    server = http.server.ThreadingHTTPServer(('127.0.0.1', 0), Model)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    socket = str(root / 'tmux.sock')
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

        tmux('new-session', '-d', '-s', 'continue', '-x', '160', '-y', '40', '-c', str(project), 'claude')
        screen = lambda: tmux('capture-pane', '-p', '-t', 'continue')
        wait(lambda: '❯' in screen(), f'Claude did not start:\n{screen()}')
        def typed():
            if PROMPT not in screen():
                tmux('send-keys', '-t', 'continue', '-l', PROMPT)
                time.sleep(1)
            return PROMPT in screen()
        wait(typed, f'Claude did not take the prompt:\n{screen()}')
        def submitted():
            if not requests:
                tmux('send-keys', '-t', 'continue', 'Enter')
                time.sleep(2)
            return requests
        wait(submitted, f'Claude did not submit the prompt:\n{screen()}')
        wait(lambda: REPLY in screen(), f'Claude was not continued:\n{screen()}', timeout=60)

        # Claude writes its transcript after it draws; wait for both records.
        def recorded():
            transcript = next((config / 'projects').glob('*/*.jsonl'), None)
            if transcript is None:
                return None
            records = []
            for line in transcript.read_text().splitlines():
                try:
                    records.append(json.loads(line))
                except json.JSONDecodeError:
                    return None
            plugin = any(r.get('type') == 'user' and r.get('origin', {}).get('kind') == 'plugin' for r in records)
            return records if plugin and any(r.get('isApiErrorMessage') for r in records) else None
        records = wait(recorded, 'Claude did not record the error and its continuation')
        errors = [r for r in records if r.get('isApiErrorMessage')]
        assert [r.get('error') for r in errors] == ['server_error'], errors
        prompts = [r for r in records if r.get('type') == 'user' and r.get('origin', {}).get('kind') == 'plugin']
        assert len(prompts) == 1 and prompts[0]['origin'] == {'kind': 'plugin', 'name': 'muxscope'}, prompts
        assert CONTINUE in json.dumps(prompts[0]['message']['content']), prompts[0]
        # Messaging hides the error only when the continuation is the next conversation record.
        between = records[records.index(errors[0]) + 1:records.index(prompts[0])]
        assert all(r.get('type') not in ('user', 'assistant') for r in between), between
        print('PASS a turn cut off mid-response is continued once, as a framed Muxscope prompt')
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
