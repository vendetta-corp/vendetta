#!/usr/bin/env python3
"""An open Claude Code permission dialog, the session's or a subagent's, reads as an approval.

Uses an owned tmux server, an isolated CLAUDE_CONFIG_DIR with the Mod installed,
and a synthetic loopback model. The main loop runs a shell command that asks for
permission; then it starts a background subagent whose shell command asks after
the main turn has ended. While each dialog is open Muxscope lists the agent as
needing approval and refuses input; the test declines each dialog with Escape,
as the owner would in the terminal, and the session reads idle again. Nothing is
ever approved.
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
ROOT_PROMPT = 'SYNTHETIC ROOT PERMISSION PROMPT'
SUB_PROMPT = 'SYNTHETIC SUBAGENT PERMISSION PROMPT'
SUB_LAUNCHED = 'SYNTHETIC SUBAGENT LAUNCHED'
TASK = 'SYNTHETIC SUBAGENT TASK for the owned fixture'
REPORT = 'SYNTHETIC SUBAGENT REPORT'
TITLE_ASK = 'Write a title of 3 to 6 words'
DIALOG = 'Do you want to proceed?'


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
        if TITLE_ASK in text or 'Write the title' in text:
            answer = 'Synthetic permission fixture'
        elif SUB_PROMPT in text:
            if 'toolu_owned_spawn' in text:
                answer = SUB_LAUNCHED
            else:
                tools = {tool.get('name') for tool in request.get('tools', [])}
                spawn = next((name for name in ('Agent', 'Task') if name in tools), None)
                assert spawn, f'No subagent tool offered: {sorted(tools)}'
                tool = ('toolu_owned_spawn', spawn, {'description': 'Owned fixture sheets', 'prompt': TASK,
                                                     'subagent_type': 'general-purpose', 'run_in_background': True})
        elif TASK in text:
            if 'toolu_owned_sub_shell' in text:
                answer = REPORT
            else:
                tool = ('toolu_owned_sub_shell', 'Bash', {'command': 'touch owned-subagent.txt',
                                                          'description': 'Owned fixture file'})
        elif ROOT_PROMPT in text and 'toolu_owned_root_shell' not in text:
            tool = ('toolu_owned_root_shell', 'Bash', {'command': 'touch owned-root.txt',
                                                       'description': 'Owned fixture file'})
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
    root = Path(tempfile.mkdtemp(prefix='muxscope-claude-permission-'))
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
        (config / 'settings.json').write_text(json.dumps({
            'permissions': {'allow': ['Agent', 'Task']}}))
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

        # The default mode asks for every shell command the settings don't allow.
        tmux('new-session', '-d', '-s', 'permission', '-x', '160', '-y', '45', '-c', str(project),
             'claude', '--permission-mode', 'default')
        screen = lambda: tmux('capture-pane', '-p', '-t', 'permission')
        wait(lambda: '❯' in screen(), lambda: f'Claude did not start:\n{screen()}')
        with (root / 'mcp.log').open('wb') as errors:
            rpc = tmux_mcp.Rpc(socket, env, errors, lambda: None)
            rpc.initialize()

            def call(name, arguments=None):
                result = rpc.request('tools/call', {'name': name, 'arguments': arguments or {}})
                assert not result.get('isError'), result
                return json.loads(result['content'][0]['text'])

            def claude():
                return next((agent for agent in call('list_agents')['agents']
                             if agent['provider'] == 'claude'), None)

            def state(expected):
                agent = claude()
                return agent if agent and agent['state'] == expected else None

            def refused(agent):
                result = rpc.request('tools/call', {'name': 'send_message',
                                                    'arguments': {'id': agent['id'], 'text': 'SYNTHETIC REFUSED'}})
                text = result['content'][0]['text']
                assert result.get('isError') or json.loads(text).get('submitted') is not True, result
                assert 'approval' in text.lower(), text

            def asks(reason):
                wait(lambda: DIALOG in screen(), lambda: f'No permission dialog {reason}:\n{screen()}', timeout=60)
                agent = wait(lambda: state('approval'),
                             lambda: f'An open dialog {reason} did not read as an approval: {claude()}\n{screen()}')
                refused(agent)
                # Declined, as in the terminal; the dialog is never approved.
                tmux('send-keys', '-t', 'permission', 'Escape')
                wait(lambda: DIALOG not in screen(), lambda: f'The dialog {reason} stayed open:\n{screen()}')

            agent = wait(lambda: state('idle'), lambda: f'Claude never became ready for Muxscope:\n{screen()}', timeout=60)
            receipt = call('send_message', {'id': agent['id'], 'text': ROOT_PROMPT})
            assert receipt.get('submitted') is True, receipt
            asks('in the main loop')
            # Declining interrupts the main turn, as Escape does.
            agent = wait(lambda: state('idle'), lambda: f'Declined, the session did not read idle: {claude()}\n{screen()}')

            receipt = call('send_message', {'id': agent['id'], 'text': SUB_PROMPT})
            assert receipt.get('submitted') is True, receipt
            wait(lambda: SUB_LAUNCHED in screen(), lambda: f'The subagent was not launched:\n{screen()}', timeout=60)
            # The main turn has ended; only the subagent's dialog holds the session.
            asks('in a background subagent')
            wait(lambda: state('idle'), lambda: f'Declined, the session did not read idle: {claude()}\n{screen()}', timeout=60)
            assert not (project / 'owned-root.txt').exists() and not (project / 'owned-subagent.txt').exists()
        print('PASS an open permission dialog, the session\'s or a background subagent\'s, reads as an approval')
    finally:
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
