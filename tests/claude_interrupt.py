#!/usr/bin/env python3
"""Muxscope interrupts a Claude Code turn as Escape does, and the session goes on.

Uses an owned tmux server, an isolated CLAUDE_CONFIG_DIR with the Mod installed,
and a synthetic loopback model. One turn is interrupted while the model is still
answering, one while its tool runs; an idle session refuses the interrupt, and
the next prompt runs as usual. Then Escape typed in the session's own terminal
stops a running tool: Claude drops prompts from Mods until someone types there,
so Muxscope's next prompt is refused with that reason, and once a prompt is
typed in the terminal, Muxscope's runs again. A prompt held when Escape stops
the tool joins its result and reads read; one held when Escape stops an answer
reads dropped and never runs.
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
import tmux_control  # noqa: E402

BINARY = Path(__file__).resolve().parents[1] / 'target/release/muxscope'
KEY = 'sk-ant-api03-' + 'x' * 80
THINKING = 'SYNTHETIC SLOW ANSWER PROMPT for the owned fixture'
WORKING = 'SYNTHETIC SLOW TOOL PROMPT for the owned fixture'
AFTER = 'SYNTHETIC PROMPT after the interrupts'
REPLY = 'SYNTHETIC REPLY after the interrupts'
TOOL_ID = 'toolu_owned_slow'
ESCAPED = 'SYNTHETIC SLOW TOOL PROMPT the owner stops with Escape'
ESCAPED_ID = 'toolu_owned_escaped'
LATER = 'SYNTHETIC PROMPT after the Escape'
LATER_REPLY = 'SYNTHETIC REPLY after the Escape'
TYPED = 'SYNTHETIC PROMPT typed after the Escape'
HELD = 'SYNTHETIC PROMPT held when the owner presses Escape'
STREAMED = 'SYNTHETIC SLOW ANSWER PROMPT the owner stops with Escape'
DROPPED = 'SYNTHETIC PROMPT held when Escape stops an answer'
TYPED_REPLY = 'SYNTHETIC REPLY to the typed prompt'
MARKER = f'muxscope-interrupt-{os.getpid()}'
SLOW_TOOL = f'python3 -c "import time; time.sleep(120)" {MARKER}'
# The Mod's own title request, as integrations/claude/hooks/titles.js asks it.
TITLE_ASK = 'Write a title of 3 to 6 words'
kinds = []
answering = threading.Event()
released = threading.Event()
streaming = threading.Event()


def event(name, data):
    return f'event: {name}\ndata: {json.dumps(data)}\n\n'.encode()


class Model(http.server.BaseHTTPRequestHandler):
    protocol_version = 'HTTP/1.1'

    def log_message(self, *_):
        pass

    def handle(self):
        # An interrupted answer drops its connection mid-request.
        try:
            super().handle()
        except ConnectionResetError:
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
        # The newest user message: Claude can append a system one after it.
        last = json.dumps([message for message in request.get('messages', [])
                           if message.get('role') == 'user'][-1:])
        tool = None
        if TITLE_ASK in text or 'Write the title' in text:
            kinds.append('title')
            answer = 'Synthetic interrupt fixture'
        elif LATER in last:
            kinds.append('later')
            answer = LATER_REPLY
        elif STREAMED in last:
            kinds.append('streamed')
            # Still answering when the owner presses Escape.
            streaming.set()
            released.wait(120)
            return
        elif DROPPED in last:
            kinds.append('dropped')
            answer = 'The dropped prompt ran.'
        elif TYPED in last:
            kinds.append('typed')
            answer = TYPED_REPLY
        elif ESCAPED_ID in last:
            kinds.append('escaped-result')
            answer = 'The slow tool finished, which Escape should have prevented.'
        elif ESCAPED in last:
            kinds.append('escaped')
            tool = (ESCAPED_ID, 'Bash', {'command': SLOW_TOOL, 'description': 'Owned slow fixture'})
            answer = ''
        elif AFTER in last:
            kinds.append('after')
            answer = REPLY
        elif TOOL_ID in last:
            kinds.append('tool-result')
            answer = 'The slow tool finished, which an interrupt should have prevented.'
        elif WORKING in last:
            kinds.append('working')
            tool = (TOOL_ID, 'Bash', {'command': SLOW_TOOL, 'description': 'Owned slow fixture'})
            answer = ''
        elif THINKING in last:
            kinds.append('thinking')
            # The model is still answering when the interrupt comes.
            answering.set()
            released.wait(120)
            return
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


def slow_tool_running():
    return subprocess.run(['pgrep', '-f', MARKER], capture_output=True).returncode == 0


def main():
    if not shutil.which('claude'):
        print('SKIP claude is not installed')
        return
    root = Path(tempfile.mkdtemp(prefix='muxscope-claude-interrupt-'))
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
            'permissions': {'allow': ['Bash(python3:*)']}}))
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

        tmux('new-session', '-d', '-s', 'interrupt', '-x', '160', '-y', '40', '-c', str(project),
             'claude', '--permission-mode', 'default')
        screen = lambda: tmux('capture-pane', '-p', '-t', 'interrupt')
        wait(lambda: '❯' in screen(), lambda: f'Claude did not start:\n{screen()}')
        rpc = tmux_control.Worker(socket, env)

        call = rpc.call

        def claude(state):
            return next((agent for agent in call('list_agents')['agents']
                         if agent['provider'] == 'claude' and agent['state'] == state), None)

        agent = wait(lambda: claude('idle'), lambda: f'Claude never became ready for Muxscope:\n{screen()}', timeout=60)
        refused = call('interrupt_agent', {'id': agent['id']})
        assert refused == {'id': agent['id'], 'interrupt_sent': False, 'rejected': True,
                           'reason': 'not_running'}, refused
        print('PASS an idle session refuses the interrupt and nothing is sent')

        receipt = call('send_message', {'id': agent['id'], 'text': THINKING})
        assert receipt.get('submitted') is True, receipt
        assert answering.wait(60), f'The model was never asked:\n{screen()}\n{kinds}'
        agent = wait(lambda: claude('running'), lambda: f'Claude did not read running:\n{screen()}')
        started = time.monotonic()
        receipt = call('interrupt_agent', {'id': agent['id']})
        assert receipt == {'id': agent['id'], 'interrupt_sent': True}, receipt
        agent = wait(lambda: claude('idle'), lambda: f'The interrupted answer stayed busy:\n{screen()}')
        print(f'PASS a turn still answering ends at the interrupt, idle {time.monotonic() - started:.1f}s later')

        receipt = call('send_message', {'id': agent['id'], 'text': WORKING})
        assert receipt.get('submitted') is True, receipt
        wait(slow_tool_running, lambda: f'The slow tool never started:\n{screen()}\n{kinds}', timeout=60)
        agent = wait(lambda: claude('running'), lambda: f'Claude did not read running:\n{screen()}')
        started = time.monotonic()
        receipt = call('interrupt_agent', {'id': agent['id']})
        assert receipt == {'id': agent['id'], 'interrupt_sent': True}, receipt
        agent = wait(lambda: claude('idle'), lambda: f'The interrupted tool turn stayed busy:\n{screen()}')
        wait(lambda: not slow_tool_running(), lambda: 'The interrupted tool kept running:\n' + subprocess.run(
            ['pgrep', '-af', MARKER], capture_output=True, text=True).stdout + screen())
        assert 'tool-result' not in kinds, f'The interrupted tool turn went on: {kinds}'
        print(f'PASS a running tool stops at the interrupt, idle {time.monotonic() - started:.1f}s later')

        receipt = call('send_message', {'id': agent['id'], 'text': AFTER})
        assert receipt.get('submitted') is True, receipt
        wait(lambda: REPLY in screen(), lambda: f'The next prompt did not run:\n{screen()}\n{kinds}', timeout=60)
        print('PASS the session takes its next prompt after both interrupts')

        receipt = call('send_message', {'id': agent['id'], 'text': ESCAPED})
        assert receipt.get('submitted') is True, receipt
        wait(slow_tool_running, lambda: f'The slow tool never started:\n{screen()}\n{kinds}', timeout=60)
        wait(lambda: claude('running'), lambda: f'Claude did not read running:\n{screen()}')
        # A prompt Muxscope sent meanwhile is held for the tool's result.
        held = call('send_message', {'id': agent['id'], 'text': HELD})
        assert held.get('submitted') is True and held.get('delivery') == 'waiting', held
        # The owner presses Escape in the session's own (owned) terminal.
        tmux('send-keys', '-t', 'interrupt', 'Escape')
        wait(lambda: not slow_tool_running(), lambda: f'Escape did not stop the tool:\n{screen()}')
        agent = wait(lambda: claude('idle'), lambda: f'After Escape the session never read idle: {call("list_agents")}\n{screen()}')
        assert 'escaped-result' not in kinds, f'The escaped tool turn went on: {kinds}'

        def delivery():
            return next((entry['delivery'] for entry in call('prompts')['prompts']
                         if entry['prompt'] == held['prompt']), None)

        fate = wait(lambda: delivery() if delivery() != 'waiting' else None,
                    lambda: f'The held prompt stayed waiting after Escape:\n{screen()}', timeout=10)
        # Escape stopped the tool, whose result keeps the held prompt for the next turn.
        assert fate == 'read', fate
        # Claude's own rule: a person's Stop stands until they type.
        receipt = call('send_message', {'id': agent['id'], 'text': LATER})
        assert receipt == {'id': agent['id'], 'submitted': False, 'rejected': True, 'reason': 'stopped'}, receipt
        assert 'later' not in kinds, kinds
        tmux('send-keys', '-t', 'interrupt', '-l', TYPED)
        wait(lambda: TYPED in screen(), lambda: f'The typed prompt did not show:\n{screen()}')
        tmux('send-keys', '-t', 'interrupt', 'Enter')
        wait(lambda: TYPED_REPLY in screen(), lambda: f'The typed prompt did not run:\n{screen()}\n{kinds}', timeout=60)
        agent = wait(lambda: claude('idle'), lambda: f'After the typed prompt the session never read idle:\n{screen()}')
        receipt = call('send_message', {'id': agent['id'], 'text': LATER})
        assert receipt.get('submitted') is True, f'After typing, Muxscope\'s prompt was refused: {receipt}\n{screen()}'
        wait(lambda: LATER_REPLY in screen(), lambda: f'Muxscope\'s prompt after typing did not run:\n{screen()}\n{kinds}', timeout=60)
        print('PASS after Escape in the terminal, Muxscope says Claude holds its prompts, and sends again once one is typed there')

        # Escape while the model still answers: no tool result takes the held
        # prompt, and Claude refuses it as the turn ends.
        agent = wait(lambda: claude('idle'), lambda: f'The session never read idle:\n{screen()}')
        receipt = call('send_message', {'id': agent['id'], 'text': STREAMED})
        assert receipt.get('submitted') is True, receipt
        assert streaming.wait(60), f'The model was never asked:\n{screen()}\n{kinds}'
        wait(lambda: claude('running'), lambda: f'Claude did not read running:\n{screen()}')
        held = call('send_message', {'id': agent['id'], 'text': DROPPED})
        assert held.get('submitted') is True and held.get('delivery') == 'waiting', held
        tmux('send-keys', '-t', 'interrupt', 'Escape')
        fate = wait(lambda: delivery() if delivery() != 'waiting' else None,
                    lambda: f'The held prompt stayed waiting after Escape:\n{screen()}', timeout=10)
        assert fate == 'dropped', fate
        assert 'dropped' not in kinds, kinds
        print('PASS a prompt held when Escape stops an answer reads dropped and is never sent')
    finally:
        released.set()
        if rpc is not None:
            rpc.close()
        subprocess.run(['tmux', '-S', socket, 'kill-server'], capture_output=True)
        subprocess.run(['pkill', '-f', MARKER], capture_output=True)
        server.shutdown()
        shutil.rmtree(root, ignore_errors=True)


if __name__ == '__main__':
    try:
        main()
    except AssertionError as error:
        print(f'FAIL {error}', file=sys.stderr)
        sys.exit(1)
