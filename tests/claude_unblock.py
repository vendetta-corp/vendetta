#!/usr/bin/env python3
"""A chat is never stuck behind what Claude's terminal shows.

Uses an owned tmux server, an owned worker, an isolated CLAUDE_CONFIG_DIR with
the Mod installed, and a synthetic loopback model. Each screen is opened by
typing into Claude's terminal, as a person would, then the owner's message
arrives through the worker. A waiting command is not edited into /clear, which
is refused itself:

- /mcp's panel, which only shows: send_message closes it with Esc, sends the
  message, and names the panel in its receipt (`closed_panel`).
- /mcp's panel again, found by a schedule's message, which may not close it: it
  waits, and so does the owner's behind it, whose receipt says why. The owner's
  has the panel closed, and both go, the schedule's first.
- /model's picker, a dialog of numbered options: the message is refused
  `terminal_prompt`; read_agent_dialog mirrors its real options, then Cancel
  (Esc) and Leave it; Leave it types nothing; the owner's pick, by its digit,
  opens Claude's "Switch model?" in its place, a new dialog, whose Yes closes it,
  and the message goes.
- /resume's list, which Vendetta does not know: the dialog is its screen text
  with Dismiss (Esc) and Leave it; Dismiss closes it, and the message goes.
Every message reaches the model.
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
from fixtures import tmux_end  # noqa: E402

sys.path.insert(0, str(Path(__file__).resolve().parent))
import owned_worker  # noqa: E402
from fixtures import git_env  # noqa: E402

BINARY = build.BIN / 'vendetta'
KEY = 'sk-ant-api03-' + 'x' * 80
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
        request = json.loads(text)
        # Only the turns': the title Vendetta asks for a fresh session's first
        # prompt carries its text too, while that prompt is still held.
        if request.get('stream'):
            with lock:
                requests.append(text)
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
    root = Path(tempfile.mkdtemp(prefix='vt-unbl-'))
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
            control = owned_worker.Control(env, 'claude-unblock-test')

            def claude():
                return next((agent for agent in control.call('list_agents')['agents']
                             if agent['provider'] == 'claude'), None)

            def idle():
                agent = claude()
                return agent if agent and agent['state'] == 'idle' else None

            def send(text):
                return control.call('send_message', {'id': claude()['id'], 'text': text})

            wait(idle, lambda: f'Claude never became ready for Vendetta:\n{screen()}', timeout=60)

            def open_screen(command, shown):
                tmux('send-keys', '-t', 'panels', '-l', command)
                wait(lambda: command in screen(), lambda: f'{command} was not typed:\n{screen()}')
                tmux('send-keys', '-t', 'panels', 'Enter')
                wait(lambda: shown in screen(), lambda: f'{command} did not open:\n{screen()}')

            def reached(text):
                wait(lambda: any(text in request for request in requests),
                     lambda: f'{text!r} never reached the model:\n{screen()}')
                wait(idle, lambda: f'Claude did not settle after {text!r}:\n{screen()}')

            def dialog():
                return control.call('read_agent_dialog', {'id': claude()['id']})['dialog']

            def answer(shown, label):
                option = [o['label'] for o in shown['options']].index(label)
                return control.call('answer_agent_dialog', {'id': claude()['id'], 'dialog_id': shown['id'],
                                                             'option': option})

            # A panel that only shows: closed for the message, which goes.
            open_screen('/mcp', 'MCP servers')
            receipt = send('SENT OVER THE MCP PANEL')
            assert receipt.get('submitted') is True and receipt.get('closed_panel') == '/mcp', receipt
            assert 'MCP servers' not in screen(), screen()
            reached('SENT OVER THE MCP PANEL')
            wait(lambda: any(p['prompt'] == receipt['prompt'] and p['delivery'] == 'read'
                             for p in control.call('prompts')['prompts']),
                 lambda: f'The message never read as read: {control.call("prompts")}')
            print('panel: /mcp closed, the message sent')

            # Another sender's message may not close it, but does not hold the owner's behind it.
            open_screen('/mcp', 'MCP servers')
            held = control.call('send_message', {'id': claude()['id'], 'text': 'A SCHEDULE AT THE PANEL',
                                                 'origin': {'kind': 'schedule', 'name': 'owned'}})
            assert held.get('delivery') == 'waiting' and held.get('reason') == 'terminal_prompt', \
                (held, control.call('prompts'), screen())
            assert 'MCP servers' in screen(), f'A schedule closed the panel:\n{screen()}'
            behind = send('THE OWNER BEHIND THE SCHEDULE')
            assert behind.get('delivery') == 'waiting' and behind.get('reason') == 'terminal_prompt', \
                (behind, control.call('prompts'), screen())
            reached('A SCHEDULE AT THE PANEL')
            reached('THE OWNER BEHIND THE SCHEDULE')
            first = next(r for r in requests if 'A SCHEDULE AT THE PANEL' in r)
            last = next(r for r in requests if 'THE OWNER BEHIND THE SCHEDULE' in r)
            assert requests.index(first) <= requests.index(last), 'The owner\'s overtook the schedule\'s'
            assert 'MCP servers' not in screen(), screen()
            print('behind another: /mcp closed for the owner\'s message behind a schedule\'s, both sent in order')

            # A dialog of numbered options: mirrored, the message held for its answer.
            open_screen('/model', 'Select model')
            held = send('SENT AFTER THE PICK')
            assert held.get('delivery') == 'waiting' and held.get('reason') == 'terminal_prompt', held
            shown = wait(dialog, lambda: f'No dialog read:\n{screen()}')
            labels = [o['label'] for o in shown['options']]
            assert shown['answer'] == {'kind': 'screen', 'picks': len(labels) - 2}, shown
            assert labels[-2:] == ['Cancel (Esc)', 'Leave it'] and 'Haiku' in labels, shown
            assert shown['question'].startswith('Select model'), shown
            left = answer(shown, 'Leave it')
            assert left.get('answered') is False and left.get('reason') == 'left', left
            assert 'Select model' in screen(), 'Leave it typed into the terminal'
            picked = answer(dialog(), 'Haiku')
            assert picked.get('answered') is True, (picked, screen())
            # With the cache warm Claude asks again, a new dialog in its place.
            confirm = wait(lambda: (lambda d: d if d and d['id'] != shown['id'] else None)(dialog()),
                           lambda: f'No dialog after the pick:\n{screen()}')
            labels = [o['label'] for o in confirm['options']]
            assert confirm['question'].startswith('Switch model?'), confirm
            assert labels == ['Yes, switch to Haiku 5.5', 'No, go back', 'Cancel (Esc)', 'Leave it'], confirm
            switched = answer(confirm, 'Yes, switch to Haiku 5.5')
            assert switched.get('answered') is True, (switched, screen())
            wait(lambda: 'Switch model?' not in screen(), lambda: f'The switch stayed open:\n{screen()}')
            reached('SENT AFTER THE PICK')
            print('choice: the /model picker mirrored, Haiku picked, its Switch model? answered, the message sent')

            # A screen Vendetta does not know: its text, Dismiss (Esc), Leave it.
            open_screen('/resume', 'Resume session')
            held = send('SENT AFTER THE DISMISS')
            assert held.get('delivery') == 'waiting' and held.get('reason') == 'terminal_prompt', held
            command = send('/compact')
            assert command.get('delivery') == 'waiting', command
            cleared = send('/clear')
            assert cleared.get('rejected') is True and cleared.get('reason') == 'native_inspection', cleared
            try:
                edited = control.call('edit_prompt', {'prompt': command['prompt'], 'text': '/clear'})
            except Exception as error:
                assert 'native_inspection' in str(error) or 'could not take it' in str(error), error
            else:
                raise AssertionError(f'/compact became /clear: {edited}')
            taken = control.call('cancel_prompt', {'prompt': command['prompt']})
            assert taken.get('cancelled') is True, taken
            shown = wait(dialog, lambda: f'No dialog read:\n{screen()}')
            assert [o['label'] for o in shown['options']] == ['Dismiss (Esc)', 'Leave it'], shown
            assert 'Resume session' in shown['question'], shown
            dismissed = answer(shown, 'Dismiss (Esc)')
            assert dismissed.get('answered') is True, (dismissed, screen())
            reached('SENT AFTER THE DISMISS')
            print('unknown: its text shown, dismissed with Esc, the message sent')
        print('PASS a panel is closed for the message, a choice dialog and an unknown screen are answered '
              'from their mirrored options, and every message reaches the model')
    finally:
        if control is not None:
            control.socket.close()
        tmux_end.kill_server(['tmux', '-S', socket])
        server.shutdown()
        shutil.rmtree(root, ignore_errors=True)


if __name__ == '__main__':
    try:
        main()
    except AssertionError as error:
        print(f'FAIL {error}', file=sys.stderr)
        sys.exit(1)
