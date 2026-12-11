#!/usr/bin/env python3
"""Real Claude Code with the Vendetta Mod at its account's usage limit.

A synthetic loopback model refuses the turn with a usage-limit 429 it says not to retry, as
the API does once a plan's 5-hour window is spent. Claude ends the turn on `rate_limit`, and
the Mod's helper records the session limited; the Mod does not continue the turn. Signed in
with an API key, Claude's words name no reset and its status line reads no plan windows, so
the record has none (the words a subscription gets, which do, are read in the helper's unit
tests). A prompt typed once the model takes requests again ends the limit.

Uses an owned tmux server, an isolated CLAUDE_CONFIG_DIR with the Mod installed, and an
owned state folder; no worker runs, so the native record is read where the helper writes it.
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
from fixtures.waiting import soon, wait  # noqa: E402
from fixtures import build  # noqa: E402
from fixtures import git_env  # noqa: E402

BINARY = build.BIN / 'vendetta'
KEY = 'sk-ant-api03-' + 'x' * 80
PROMPT = 'SYNTHETIC LIMIT PROMPT'
AFTER = 'SYNTHETIC AFTER PROMPT'
REPLY = 'SYNTHETIC REPLY AFTER THE LIMIT'
# The 5-hour window resets two hours from now, whole seconds as the API says it.
RESETS = int(time.time()) + 2 * 3600
requests = []
limited = threading.Event()
limited.set()


def event(name, data):
    return f'event: {name}\ndata: {json.dumps(data)}\n\n'.encode()


class Model(http.server.BaseHTTPRequestHandler):
    protocol_version = 'HTTP/1.1'

    def log_message(self, *_):
        pass

    def reply(self, status, kind, body, headers=()):
        self.send_response(status)
        self.send_header('content-type', kind)
        self.send_header('content-length', str(len(body)))
        for name, value in headers:
            self.send_header(name, value)
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        self.reply(200, 'application/json', b'{"data":[]}')

    def do_POST(self):
        body = self.rfile.read(int(self.headers['content-length']))
        if 'count_tokens' in self.path:
            return self.reply(200, 'application/json', b'{"input_tokens":1}')
        text = body.decode()
        requests.append(text)
        if limited.is_set() and 'Write the title' not in text:
            error = {'type': 'error', 'error': {'type': 'rate_limit_error',
                                                'message': 'This request would exceed your rate limit.'}}
            # A spent window is no transient error: the API says not to retry it.
            return self.reply(429, 'application/json', json.dumps(error).encode(), [
                ('x-should-retry', 'false'),
                ('anthropic-ratelimit-unified-status', 'rejected'),
                ('anthropic-ratelimit-unified-reset', str(RESETS)),
                ('anthropic-ratelimit-unified-representative-claim', 'five_hour'),
                ('anthropic-ratelimit-unified-5h-status', 'rejected'),
                ('anthropic-ratelimit-unified-5h-reset', str(RESETS)),
                ('anthropic-ratelimit-unified-5h-utilization', '1.0'),
            ])
        start = event('message_start', {'type': 'message_start', 'message': {
            'id': f'msg_{len(requests)}', 'type': 'message', 'role': 'assistant', 'model': 'claude-sonnet-4-5',
            'content': [], 'stop_reason': None, 'stop_sequence': None,
            'usage': {'input_tokens': 1, 'output_tokens': 1}}})
        rest = b''.join([
            event('content_block_start', {'type': 'content_block_start', 'index': 0,
                                          'content_block': {'type': 'text', 'text': ''}}),
            event('content_block_delta', {'type': 'content_block_delta', 'index': 0,
                                          'delta': {'type': 'text_delta', 'text': REPLY}}),
            event('content_block_stop', {'type': 'content_block_stop', 'index': 0}),
            event('message_delta', {'type': 'message_delta', 'delta': {'stop_reason': 'end_turn', 'stop_sequence': None},
                                    'usage': {'output_tokens': 1}}),
            event('message_stop', {'type': 'message_stop'}),
        ])
        self.reply(200, 'text/event-stream', start + rest)


def main():
    if not shutil.which('claude'):
        print('SKIP claude is not installed')
        return
    root = Path(tempfile.mkdtemp(prefix='vt-cl-'))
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
        subprocess.run(['git', 'init', '-q', str(project)], check=True, env=git_env.clean())
        (root / 'config.toml').write_text('')
        state = root / 'state'
        env = {key: value for key, value in os.environ.items()
               if not key.startswith(('CLAUDE', 'ANTHROPIC', 'TMUX', 'VENDETTA'))}
        # Never override HOME; Claude's sessions and the Mod stay in the owned config.
        env.update(CLAUDE_CONFIG_DIR=str(config), ANTHROPIC_API_KEY=KEY,
                   ANTHROPIC_BASE_URL=f'http://127.0.0.1:{server.server_address[1]}',
                   XDG_STATE_HOME=str(state), VENDETTA_CONFIG=str(root / 'config.toml'),
                   DISABLE_AUTOUPDATER='1', CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC='1')
        subprocess.run([str(BINARY.with_name('vendetta-harness-claude')), 'install'], check=True, env=env, capture_output=True)
        projects = json.loads((config / '.claude.json').read_text())
        projects['projects'][str(project)] = {'hasTrustDialogAccepted': True}
        (config / '.claude.json').write_text(json.dumps(projects))

        def tmux(*args):
            return subprocess.run(['tmux', '-f', '/dev/null', '-S', socket, *args],
                                  capture_output=True, text=True, env=env).stdout

        tmux('new-session', '-d', '-s', 'limit', '-x', '160', '-y', '40', '-c', str(project), 'claude')
        screen = lambda: tmux('capture-pane', '-p', '-t', 'limit')
        wait(lambda: '❯' in screen(), f'Claude did not start:\n{screen()}')

        def submit(prompt, count):
            def typed():
                if prompt not in screen():
                    tmux('send-keys', '-t', 'limit', '-l', prompt)
                    return soon(lambda: prompt in screen(), 1)
                return True
            wait(typed, f'Claude did not take the prompt:\n{screen()}')

            def submitted():
                if len(requests) < count:
                    tmux('send-keys', '-t', 'limit', 'Enter')
                    soon(lambda: len(requests) >= count, 2)
                return len(requests) >= count
            wait(submitted, f'Claude did not submit the prompt:\n{screen()}')

        def record():
            for path in sorted((state / 'vendetta').rglob('claude-native-*.json')):
                try:
                    value = json.loads(path.read_text())
                except (OSError, json.JSONDecodeError):
                    continue
                if value.get('state') != 'unknown':
                    return value
            return None

        submit(PROMPT, 1)
        found = wait(lambda: (lambda value: value and value['state'] == 'limited' and value)(record()),
                     lambda: f'The session was not recorded limited: {record()}\n{screen()}', timeout=90)
        assert found['detail'] == 'claude-native-limited' and 'limit_resets_ms' not in found, found
        print('PASS a turn ended on the usage limit is recorded limited')

        # Claude's own words, as its transcript keeps them; the Mod continued nothing.
        transcript = next((config / 'projects').glob('*/*.jsonl'))
        records = [json.loads(line) for line in transcript.read_text().splitlines() if line.strip()]
        errors = [r for r in records if r.get('isApiErrorMessage')]
        assert [r.get('error') for r in errors] == ['rate_limit'], errors
        said = json.dumps(errors[0]['message']['content'])
        assert 'rate limit' in said, said
        assert not any(r.get('origin', {}).get('kind') == 'plugin' for r in records), records
        print(f'PASS Claude says {said} and the turn is not continued')

        limited.clear()
        submit(AFTER, len(requests) + 1)
        wait(lambda: REPLY in screen(), f'Claude did not answer after the limit:\n{screen()}', timeout=60)
        after = wait(lambda: (lambda value: value and value['state'] != 'limited' and value)(record()),
                     lambda: f'The limit was kept after a new turn: {record()}')
        assert 'limit_resets_ms' not in after, after
        print('PASS a new turn ends the limit')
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
