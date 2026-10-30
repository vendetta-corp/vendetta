#!/usr/bin/env python3
"""A Claude Code turn that ran a background subagent reads idle once it ends.

Uses an owned tmux server, an isolated CLAUDE_CONFIG_DIR with the Mod installed,
and a synthetic loopback model whose turn starts a background subagent, keeps
working until the subagent's report joins it, and then answers, as a long
research turn does. Nothing touches the terminal.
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
PROMPT = 'SYNTHETIC SUBAGENT PROMPT about the owned fixture'
TASK = 'SYNTHETIC SUBAGENT TASK for the owned fixture'
REPORT = 'SYNTHETIC SUBAGENT REPORT'
REPLY = 'SYNTHETIC SUBAGENT REPLY'
SECOND = 'SYNTHETIC SECOND PROMPT after the subagent'
SECOND_REPLY = 'SYNTHETIC SECOND REPLY'
SPAWN_ID = 'toolu_owned_spawn'
READ_ID = 'toolu_owned_read'
# The Mod's own title request, as integrations/claude/hooks/titles.js asks it.
TITLE_ASK = 'Write a title of 3 to 6 words'
kinds = []
reported = threading.Event()


def event(name, data):
    return f'event: {name}\ndata: {json.dumps(data)}\n\n'.encode()


class Model(http.server.BaseHTTPRequestHandler):
    protocol_version = 'HTTP/1.1'
    notes = None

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
        if TITLE_ASK in text or 'Write the title' in text:
            kinds.append('title')
            answer = 'Synthetic subagent fixture'
        elif SECOND in text:
            kinds.append('second')
            answer = SECOND_REPLY
        elif READ_ID in text:
            # The subagent's report joined the turn at this tool result.
            kinds.append('answer' if REPORT in text else 'answer-without-report')
            answer = REPLY
        elif SPAWN_ID in text:
            kinds.append('working')
            # The main loop works on while the subagent runs, until its report is queued.
            reported.wait(60)
            time.sleep(2)
            tool = (READ_ID, 'Read', {'file_path': str(self.notes)})
            answer = ''
        elif PROMPT in text:
            kinds.append('spawn')
            tools = {tool.get('name') for tool in request.get('tools', [])}
            spawn = next((name for name in ('Agent', 'Task') if name in tools), None)
            assert spawn, f'No subagent tool offered: {sorted(tools)}'
            tool = (SPAWN_ID, spawn, {'description': 'Owned fixture survey', 'prompt': TASK,
                                      'subagent_type': 'general-purpose', 'run_in_background': True})
            answer = ''
        elif TASK in text:
            kinds.append('subagent')
            answer = REPORT
            reported.set()
        else:
            kinds.append('other')
            answer = 'ok'
        message = {'id': f'msg_{len(kinds)}', 'type': 'message', 'role': 'assistant',
                   'model': 'claude-sonnet-4-5', 'stop_sequence': None,
                   'usage': {'input_tokens': 1, 'output_tokens': 1}}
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
    root = Path(tempfile.mkdtemp(prefix='muxscope-claude-subagent-'))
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
        Model.notes = project / 'notes.txt'
        Model.notes.write_text('Owned fixture notes.\n')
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

        # Auto mode would stop the subagent at a notice about the loopback gateway.
        tmux('new-session', '-d', '-s', 'subagent', '-x', '160', '-y', '40', '-c', str(project),
             'claude', '--permission-mode', 'default')
        screen = lambda: tmux('capture-pane', '-p', '-t', 'subagent')
        wait(lambda: '❯' in screen(), lambda: f'Claude did not start:\n{screen()}')
        with (root / 'mcp.log').open('wb') as errors:
            rpc = tmux_mcp.Rpc(socket, env, errors, lambda: None)
            rpc.initialize()

            def call(name, arguments=None):
                result = rpc.request('tools/call', {'name': name, 'arguments': arguments or {}})
                assert not result.get('isError'), result
                return json.loads(result['content'][0]['text'])

            def claude(state):
                return next((agent for agent in call('list_agents')['agents']
                             if agent['provider'] == 'claude' and agent['state'] == state), None)

            agent = wait(lambda: claude('idle'), lambda: f'Claude never became ready for Muxscope:\n{screen()}', timeout=60)
            receipt = call('send_message', {'id': agent['id'], 'text': PROMPT})
            assert receipt.get('submitted') is True, receipt
            wait(lambda: 'answer' in kinds, lambda: f'The subagent never reported into the turn:\n{screen()}\n{kinds}',
                 timeout=90)
            wait(lambda: REPLY in screen(), lambda: f'The turn did not finish:\n{screen()}', timeout=60)
            # The turn's end, not the subagent's, makes the session ready.
            agent = wait(lambda: claude('idle'), lambda: f'Claude stayed busy after its turn ran a background subagent:\n{screen()}')
            receipt = call('send_message', {'id': agent['id'], 'text': SECOND})
            assert receipt.get('submitted') is True, receipt
            wait(lambda: SECOND_REPLY in screen(), lambda: f'The next prompt did not run:\n{screen()}', timeout=60)
        print('PASS a Claude turn that ran a background subagent reads idle and takes the next prompt')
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
