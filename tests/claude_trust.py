#!/usr/bin/env python3
"""A managed launch of real Claude Code into a fresh git folder skips the trust dialog.

Uses an owned tmux server, an isolated CLAUDE_CONFIG_DIR, and a synthetic loopback
model; the same folder launched directly still asks.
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

import tmux_mcp

BINARY = Path(__file__).resolve().parents[1] / 'target/release/muxscope'
KEY = 'sk-ant-api03-' + 'x' * 80
DIALOG = 'Yes, I trust this folder'
REPLY = 'SYNTHETIC TRUST REPLY'


class Model(http.server.BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def reply(self, kind, body):
        self.send_response(200)
        self.send_header('content-type', kind)
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        self.reply('application/json', b'{"data":[]}')

    def do_POST(self):
        self.rfile.read(int(self.headers['content-length']))
        if 'count_tokens' in self.path:
            return self.reply('application/json', b'{"input_tokens":1}')
        events = [
            ('message_start', {'type': 'message_start', 'message': {
                'id': 'msg_trust', 'type': 'message', 'role': 'assistant', 'model': 'claude-sonnet-4-5',
                'content': [], 'stop_reason': None, 'stop_sequence': None,
                'usage': {'input_tokens': 1, 'output_tokens': 1}}}),
            ('content_block_start', {'type': 'content_block_start', 'index': 0,
                                     'content_block': {'type': 'text', 'text': ''}}),
            ('content_block_delta', {'type': 'content_block_delta', 'index': 0,
                                     'delta': {'type': 'text_delta', 'text': REPLY}}),
            ('content_block_stop', {'type': 'content_block_stop', 'index': 0}),
            ('message_delta', {'type': 'message_delta', 'delta': {'stop_reason': 'end_turn', 'stop_sequence': None},
                               'usage': {'output_tokens': 1}}),
            ('message_stop', {'type': 'message_stop'}),
        ]
        self.reply('text/event-stream',
                   ''.join(f'event: {name}\ndata: {json.dumps(data)}\n\n' for name, data in events).encode())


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
    root = Path(tempfile.mkdtemp(prefix='muxscope-claude-trust-'))
    server = http.server.ThreadingHTTPServer(('127.0.0.1', 0), Model)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    sockets = []
    try:
        config = root / 'claude-config'
        config.mkdir()
        (config / '.claude.json').write_text(json.dumps({
            'hasCompletedOnboarding': True, 'theme': 'dark', 'projects': {},
            'customApiKeyResponses': {'approved': [KEY[-20:]], 'rejected': []}}))
        # The default harness bypasses permissions; accept its warning only here.
        (config / 'settings.json').write_text(json.dumps({'skipDangerousModePermissionPrompt': True}))
        (root / 'config.toml').write_text('')
        env = {key: value for key, value in os.environ.items()
               if not key.startswith(('CLAUDE', 'ANTHROPIC', 'TMUX'))}
        # Never override HOME; Claude's trust and sessions stay in the owned config.
        env.update(CLAUDE_CONFIG_DIR=str(config), ANTHROPIC_API_KEY=KEY,
                   ANTHROPIC_BASE_URL=f'http://127.0.0.1:{server.server_address[1]}',
                   XDG_STATE_HOME=str(root / 'state'), MUXSCOPE_CONFIG=str(root / 'config.toml'),
                   DISABLE_AUTOUPDATER='1', CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC='1')

        def fresh(name):
            folder = root / name
            subprocess.run(['git', 'init', '-q', str(folder)], check=True)
            return folder

        def server_for(name):
            socket = str(root / f'{name}.sock')
            sockets.append(socket)
            return socket, lambda *args: subprocess.run(
                ['tmux', '-f', '/dev/null', '-S', socket, *args],
                capture_output=True, text=True, env=env).stdout

        # Control: Claude itself asks for a never-used folder.
        direct = fresh('direct project')
        _, tmux = server_for('direct')
        tmux('new-session', '-d', '-s', 'direct', '-x', '160', '-y', '40', '-c', str(direct), 'claude')
        wait(lambda: DIALOG in tmux('capture-pane', '-p', '-t', 'direct'), 'Claude did not ask to trust a fresh folder')
        print('PASS a direct launch into a fresh folder asks for trust')

        def managed_launch(name, muxscope_config):
            managed = fresh(f'{name} project')
            socket, tmux = server_for(name)
            tmux('new-session', '-d', '-s', 'fixtures', '-x', '160', '-y', '40')
            (root / f'{name}.toml').write_text(muxscope_config)
            tmux_mcp.ensure_tmux_host(socket, env)
            mcp = subprocess.Popen([str(BINARY), '--socket', socket, '--config', str(root / f'{name}.toml'),
                                    'mcp'], stdin=subprocess.PIPE, stdout=subprocess.PIPE, env=env, text=True)

            def request(method, identifier=None, params=None):
                message = {'jsonrpc': '2.0', 'method': method}
                if identifier is not None:
                    message['id'] = identifier
                if params is not None:
                    message['params'] = params
                mcp.stdin.write(json.dumps(message) + '\n')
                mcp.stdin.flush()
                return json.loads(mcp.stdout.readline()) if identifier is not None else None

            request('initialize', 1, {'protocolVersion': '2025-11-25', 'capabilities': {},
                                      'clientInfo': {'name': 'claude-trust', 'version': '1'}})
            request('notifications/initialized')
            result = request('tools/call', 2, {'name': 'create_agent', 'arguments': {
                'provider': 'claude', 'cwd': str(managed), 'project': name,
                'name': 'Trust smoke check'}})['result']
            assert not result.get('isError'), result
            target = result['structuredContent']['target']
            mcp.stdin.close()
            mcp.wait(10)
            screen = lambda: tmux('capture-pane', '-p', '-t', target)
            wait(lambda: '❯' in screen() or DIALOG in screen(), 'Claude did not start')
            time.sleep(1)
            assert DIALOG not in screen(), screen()
            title = lambda: tmux('display-message', '-p', '-t', target, '#{pane_title}')
            wait(lambda: 'Trust smoke check' in title(), 'Claude did not take the launch name')
            tmux('send-keys', '-t', target, '-l', 'hello')
            tmux('send-keys', '-t', target, 'Enter')
            wait(lambda: REPLY in screen(), f'Managed Claude did not reach the model:\n{screen()}')
            projects = json.loads((config / '.claude.json').read_text())['projects']
            assert projects[str(managed)]['hasTrustDialogAccepted'] is True, projects
            assert str(direct) not in projects or not projects[str(direct)].get('hasTrustDialogAccepted'), projects

        managed_launch('managed', '')
        print('PASS a managed launch into a fresh folder starts without the trust dialog')
        # Session profiles and harness environments launch through `env --`.
        managed_launch('environment', '[harnesses.claude]\nenv = { MUXSCOPE_TRUST_SMOKE = "1" }\n')
        print('PASS a managed launch through an env prefix starts without the trust dialog')
    finally:
        for socket in sockets:
            subprocess.run(['tmux', '-S', socket, 'kill-server'], capture_output=True)
        server.shutdown()
        shutil.rmtree(root, ignore_errors=True)


if __name__ == '__main__':
    try:
        main()
    except AssertionError as error:
        print(f'FAIL {error}', file=sys.stderr)
        sys.exit(1)
