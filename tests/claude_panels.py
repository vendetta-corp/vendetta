#!/usr/bin/env python3
"""Claude's panel commands sent from Vendetta never open a panel in its terminal.

Uses an owned tmux server, an owned worker, an isolated CLAUDE_CONFIG_DIR with
the Mod installed, and a synthetic loopback model. The project has a CLAUDE.md,
a settings hook, and an MCP server that fails to start. Sent through the worker,
/mcp, /memory, /hooks, and /doctor are accepted with their answer as `output`,
naming what the session has; /config and a bare /model are refused
`terminal_only` with the Mod's line. No panel shows in the terminal, and the
session takes the next prompt, which reaches the model.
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
from fixtures import build  # noqa: E402

sys.path.insert(0, str(Path(__file__).resolve().parent))
import owned_worker  # noqa: E402
from fixtures import git_env  # noqa: E402

BINARY = build.BIN / 'vendetta'
KEY = 'sk-ant-api03-' + 'x' * 80
AFTER = 'SYNTHETIC PROMPT SENT AFTER THE PANELS'
requests = []
lock = threading.Lock()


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
        with lock:
            requests.append(text)
        request = json.loads(text)
        message = {'id': 'msg_owned', 'type': 'message', 'role': 'assistant',
                   'model': 'claude-sonnet-4-5', 'stop_sequence': None,
                   'usage': {'input_tokens': 1, 'output_tokens': 1}}
        if not request.get('stream'):
            return self.reply('application/json', json.dumps({
                **message, 'content': [{'type': 'text', 'text': 'ok'}], 'stop_reason': 'end_turn'}).encode())
        self.send_response(200)
        self.send_header('content-type', 'text/event-stream')
        self.send_header('connection', 'close')
        self.end_headers()
        self.close_connection = True
        out = self.wfile
        out.write(event('message_start', {'type': 'message_start', 'message': {
            **message, 'content': [], 'stop_reason': None}}))
        out.write(event('content_block_start', {'type': 'content_block_start', 'index': 0,
                                                'content_block': {'type': 'text', 'text': ''}}))
        out.write(event('content_block_delta', {'type': 'content_block_delta', 'index': 0,
                                                'delta': {'type': 'text_delta', 'text': 'ok'}}))
        out.write(event('content_block_stop', {'type': 'content_block_stop', 'index': 0}))
        out.write(event('message_delta', {'type': 'message_delta', 'delta': {'stop_reason': 'end_turn',
                                                                             'stop_sequence': None},
                                          'usage': {'output_tokens': 1}}))
        out.write(event('message_stop', {'type': 'message_stop'}))
        out.flush()


def wait(predicate, message, timeout=30, step=.05):
    """Waits for predicate; message is a callable, so it shows the state at the timeout."""
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        result = predicate()
        if result:
            return result
        time.sleep(step)
    raise AssertionError(message())


def main():
    if not shutil.which('claude'):
        print('SKIP claude is not installed')
        return
    root = Path(tempfile.mkdtemp(prefix='vt-panels-'))
    server = http.server.ThreadingHTTPServer(('127.0.0.1', 0), Model)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    socket = str(root / 'tmux.sock')
    control = None
    try:
        config = root / 'claude-config'
        config.mkdir()
        (config / '.claude.json').write_text(json.dumps({
            'hasCompletedOnboarding': True, 'theme': 'dark', 'projects': {},
            'customApiKeyResponses': {'approved': [KEY[-20:]], 'rejected': []},
            'mcpServers': {'fixture-broken': {'type': 'stdio', 'command': 'false', 'args': []}}}))
        (config / 'settings.json').write_text(json.dumps({'hooks': {'PreToolUse': [
            {'matcher': 'Bash', 'hooks': [{'type': 'command', 'command': 'true fixture-guard'}]}]}}))
        project = root / 'project'
        subprocess.run(['git', 'init', '-q', str(project)], check=True, env=git_env.clean())
        (project / 'CLAUDE.md').write_text('Synthetic fixture memory.\n')
        (root / 'config.toml').write_text(owned_worker.tmux_table(socket))
        state = root / 'state'
        state.mkdir(mode=0o700)
        env = {key: value for key, value in os.environ.items()
               if not key.startswith(('CLAUDE', 'ANTHROPIC', 'TMUX'))}
        # Never override HOME; Claude's sessions and the Mod stay in the owned config.
        env.update(CLAUDE_CONFIG_DIR=str(config), ANTHROPIC_API_KEY=KEY,
                   ANTHROPIC_BASE_URL=f'http://127.0.0.1:{server.server_address[1]}',
                   XDG_STATE_HOME=str(state), VENDETTA_CONFIG=str(root / 'config.toml'),
                   DISABLE_AUTOUPDATER='1', CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC='1')
        subprocess.run([str(BINARY.with_name('vendetta-harness-claude')), 'install'], check=True, env=env,
                       capture_output=True)
        projects = json.loads((config / '.claude.json').read_text())
        projects['projects'][str(project)] = {'hasTrustDialogAccepted': True}
        (config / '.claude.json').write_text(json.dumps(projects))

        def tmux(*args):
            return subprocess.run(['tmux', '-f', '/dev/null', '-S', socket, *args],
                                  capture_output=True, text=True, env=env).stdout

        tmux('new-session', '-d', '-s', 'panels', '-x', '160', '-y', '50', '-c', str(project),
             'claude', '--permission-mode', 'default')
        screen = lambda: tmux('capture-pane', '-p', '-t', 'panels')
        wait(lambda: '❯' in screen(), lambda: f'Claude did not start:\n{screen()}')
        with owned_worker.worker(BINARY, socket, root / 'config.toml', env, root / 'worker.log'):
            control = owned_worker.Control(env, 'claude-panels-test')

            def claude():
                return next((agent for agent in control.call('list_agents')['agents']
                             if agent['provider'] == 'claude'), None)

            def idle():
                agent = claude()
                return agent if agent and agent['state'] == 'idle' else None

            def send(text):
                return control.call('send_message', {'id': claude()['id'], 'text': text})

            wait(idle, lambda: f'Claude never became ready for Vendetta:\n{screen()}', timeout=60)
            sent = len(requests)
            answers = {
                '/mcp': ['fixture-broken (user): failed'],
                '/memory': [f'{project}/CLAUDE.md'],
                '/hooks': ['PreToolUse [Bash]: true fixture-guard'],
                '/doctor': ['Claude Code ', 'fixture-broken (failed)'],
            }
            for text, words in answers.items():
                receipt = send(text)
                assert receipt.get('submitted') is True and receipt.get('completed') is True, (text, receipt)
                output = receipt.get('output', '')
                assert all(word in output for word in words), (text, output)
                print(f'{text}: {output.splitlines()[0]}')
            for text in ('/config', '/model'):
                receipt = send(text)
                assert receipt.get('rejected') is True and receipt.get('reason') == 'terminal_only', (text, receipt)
                assert receipt.get('message') == f"{text} opens a panel in Claude's terminal; run it there.", receipt
            assert len(requests) == sent, 'A panel command reached the model'
            shown = screen()
            for panel in ('Esc to close', 'to switch', 'Settings  Status'):
                assert panel not in shown, f'A panel opened in the terminal:\n{shown}'
            assert idle(), f'The session is not idle after the panels:\n{shown}'
            receipt = send(AFTER)
            assert receipt.get('submitted') is True, receipt
            wait(lambda: any(AFTER in text for text in requests),
                 lambda: f'The next prompt never reached the model:\n{screen()}')
        print('PASS /mcp, /memory, /hooks, and /doctor are answered as output and /config and a bare /model '
              'refused terminal_only, none opening a panel; the next prompt reaches the model')
    finally:
        if control is not None:
            control.socket.close()
        subprocess.run(['tmux', '-S', socket, 'kill-server'], capture_output=True)
        server.shutdown()
        shutil.rmtree(root, ignore_errors=True)


if __name__ == '__main__':
    try:
        main()
    except AssertionError as error:
        print(f'FAIL {error}', file=sys.stderr)
        sys.exit(1)
