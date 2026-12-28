#!/usr/bin/env python3
"""A slash command Vendetta sends a Claude Code session mid-turn runs once the turn ends.

Uses an owned tmux server, an owned worker, an isolated CLAUDE_CONFIG_DIR with
the Mod installed, and a synthetic loopback model. The project has a command,
/probe, whose body carries a marker. Sent while a tool runs, the command is
accepted, never joins the running turn as text, and runs exactly once after
the turn ends: the model reads its body, with its arguments, in a request of
its own. It settles at once, shows above Claude's prompt until then, and a prompt
sent after it is taken at once and goes after it, in order. Sent idle, it runs at once. A /compact whose
summary takes longer than the helper's deadline is accepted while it runs, and a prompt
sent meanwhile waits held and reaches the model once it has compacted; the agent says since when
it compacts until it has. Nothing touches the terminal.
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
TOOL = 'SYNTHETIC TOOL PROMPT for a slow command'
PROBE = 'SYNTHETIC SLASH PROBE BODY'
MEANWHILE = 'SYNTHETIC PROMPT SENT AFTER THE COMMAND'
IDLE_ARG = 'idle-argument'
AFTER_COMPACT = 'SYNTHETIC PROMPT SENT WHILE COMPACTING'
# The helper's deadline for a slash command here, 8 s for the owner. The summary request takes longer.
SLASH_MS = 4000
COMPACT_SECONDS = 6
BUSY_ARG = 'busy-argument'
GATE = Path(tempfile.gettempdir()) / f'vendetta-claude-slash-{os.getpid()}.gate'
SLEEP = (f'python3 -c "import os, time; any(os.path.exists(\'{GATE}\') or time.sleep(0.1) '
         f'for _ in range(600))"')
TOOL_ID = 'toolu_owned_sleep'
# Each model request's text, in order.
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
        tool = None
        if 'Write a title' in text or 'Write the title' in text:
            answer = 'Synthetic slash fixture'
        elif 'create a detailed summary' in text:
            with lock:
                requests.append('COMPACT SUMMARY REQUEST')
            time.sleep(COMPACT_SECONDS)  # sleep-ok: the stand-in model's slow summary, past the helper's deadline
            answer = '<summary>Synthetic compact summary.</summary>'
        else:
            with lock:
                requests.append(text)
            places = {marker: text.rfind(marker) for marker in (TOOL, PROBE, TOOL_ID)}
            newest = max(places, key=places.get)
            if places[newest] < 0:
                answer = 'ok'
            elif newest == TOOL:
                tool = (TOOL_ID, 'Bash', {'command': SLEEP, 'description': 'Owned fixture wait'})
                answer = ''
            elif newest == PROBE:
                answer = 'SYNTHETIC PROBE RAN'
            else:
                answer = 'SYNTHETIC TOOL DONE'
        message = {'id': 'msg_owned', 'type': 'message', 'role': 'assistant',
                   'model': 'claude-sonnet-4-5', 'stop_sequence': None,
                   'usage': {'input_tokens': 1, 'output_tokens': 1}}
        if not request.get('stream'):
            return self.reply('application/json', json.dumps({
                **message, 'content': [{'type': 'text', 'text': answer or 'ok'}], 'stop_reason': 'end_turn'}).encode())
        self.send_response(200)
        self.send_header('content-type', 'text/event-stream')
        self.send_header('connection', 'close')
        self.end_headers()
        self.close_connection = True
        out = self.wfile
        out.write(event('message_start', {'type': 'message_start', 'message': {
            **message, 'content': [], 'stop_reason': None}}))
        if tool:
            out.write(event('content_block_start', {'type': 'content_block_start', 'index': 0, 'content_block': {
                'type': 'tool_use', 'id': tool[0], 'name': tool[1], 'input': {}}}))
            out.write(event('content_block_delta', {'type': 'content_block_delta', 'index': 0, 'delta': {
                'type': 'input_json_delta', 'partial_json': json.dumps(tool[2])}}))
            stop = 'tool_use'
        else:
            out.write(event('content_block_start', {'type': 'content_block_start', 'index': 0,
                                                    'content_block': {'type': 'text', 'text': ''}}))
            out.write(event('content_block_delta', {'type': 'content_block_delta', 'index': 0,
                                                    'delta': {'type': 'text_delta', 'text': answer}}))
            stop = 'end_turn'
        out.write(event('content_block_stop', {'type': 'content_block_stop', 'index': 0}))
        out.write(event('message_delta', {'type': 'message_delta', 'delta': {'stop_reason': stop, 'stop_sequence': None},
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


def carrying(marker):
    with lock:
        return [text for text in requests if marker in text]


def main():
    if not shutil.which('claude'):
        print('SKIP claude is not installed')
        return
    root = Path(tempfile.mkdtemp(prefix='vt-slash-'))
    server = http.server.ThreadingHTTPServer(('127.0.0.1', 0), Model)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    socket = str(root / 'tmux.sock')
    control = None
    try:
        config = root / 'claude-config'
        config.mkdir()
        (config / '.claude.json').write_text(json.dumps({
            'hasCompletedOnboarding': True, 'theme': 'dark', 'projects': {},
            'customApiKeyResponses': {'approved': [KEY[-20:]], 'rejected': []}}))
        (config / 'settings.json').write_text(json.dumps({'permissions': {'allow': ['Bash(python3:*)']}}))
        project = root / 'project'
        subprocess.run(['git', 'init', '-q', str(project)], check=True, env=git_env.clean())
        (project / '.claude' / 'commands').mkdir(parents=True)
        (project / '.claude' / 'commands' / 'probe.md').write_text(
            f'---\ndescription: Owned fixture probe\n---\n{PROBE} $ARGUMENTS\n')
        (root / 'config.toml').write_text(owned_worker.tmux_table(socket))
        state = root / 'state'
        state.mkdir(mode=0o700)
        env = {key: value for key, value in os.environ.items()
               if not key.startswith(('CLAUDE', 'ANTHROPIC', 'TMUX'))}
        # Never override HOME; Claude's sessions and the Mod stay in the owned config.
        env.update(CLAUDE_CONFIG_DIR=str(config), ANTHROPIC_API_KEY=KEY,
                   ANTHROPIC_BASE_URL=f'http://127.0.0.1:{server.server_address[1]}',
                   XDG_STATE_HOME=str(state), VENDETTA_CONFIG=str(root / 'config.toml'),
                   DISABLE_AUTOUPDATER='1', CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC='1',
                   VENDETTA_TEST_CLAUDE_SLASH_MS=str(SLASH_MS))
        subprocess.run([str(BINARY.with_name('vendetta-harness-claude')), 'install'], check=True, env=env, capture_output=True)
        projects = json.loads((config / '.claude.json').read_text())
        projects['projects'][str(project)] = {'hasTrustDialogAccepted': True}
        (config / '.claude.json').write_text(json.dumps(projects))

        def tmux(*args):
            return subprocess.run(['tmux', '-f', '/dev/null', '-S', socket, *args],
                                  capture_output=True, text=True, env=env).stdout

        tmux('new-session', '-d', '-s', 'slash', '-x', '160', '-y', '50', '-c', str(project),
             'claude', '--permission-mode', 'default')
        screen = lambda: tmux('capture-pane', '-p', '-t', 'slash')
        wait(lambda: '❯' in screen(), lambda: f'Claude did not start:\n{screen()}')
        with owned_worker.worker(BINARY, socket, root / 'config.toml', env, root / 'worker.log'):
            control = owned_worker.Control(env, 'claude-slash-test')

            def claude():
                return next((agent for agent in control.call('list_agents')['agents']
                             if agent['provider'] == 'claude'), None)

            def idle():
                agent = claude()
                return agent if agent and agent['state'] == 'idle' else None

            def send(text):
                receipt = control.call('send_message', {'id': claude()['id'], 'text': text})
                assert receipt.get('submitted') is True, receipt
                return receipt

            wait(idle, lambda: f'Claude never became ready for Vendetta:\n{screen()}', timeout=60)
            # Idle, the command runs at once.
            send(f'/probe {IDLE_ARG}')
            wait(lambda: carrying(IDLE_ARG), lambda: f'The idle command did not run:\n{screen()}')
            wait(idle, lambda: f'Claude did not end its turn:\n{screen()}')

            # Mid-turn, it waits for the turn, then runs once.
            send(TOOL)
            wait(lambda: 'os.path.exists' in screen(), lambda: f'The tool did not start:\n{screen()}')
            start = time.monotonic()
            receipt = send(f'/probe {BUSY_ARG}')
            settled = time.monotonic() - start
            print(f'while a tool runs: settled in {settled:.2f}s')
            # Accepted by the Mod's hold, not left to the helper's deadline.
            assert settled < 1.5, f'The command settled only at the helper deadline: {receipt}'

            # Another prompt is taken while the command waits, and goes after it.
            assert send(MEANWHILE).get('delivery') == 'waiting'
            wait(lambda: f'/probe {BUSY_ARG}' in screen(),
                 lambda: f'The held command is not shown above the prompt:\n{screen()}', timeout=5)
            assert not carrying(BUSY_ARG), 'Read before the turn ended'
            GATE.touch()
            wait(lambda: carrying(TOOL_ID), lambda: f'The tool never finished:\n{screen()}')
            wait(lambda: carrying(BUSY_ARG),
                 lambda: f'The command sent mid-turn never ran after the turn:\n{screen()}', timeout=30)
            first = carrying(BUSY_ARG)[0]
            assert PROBE in first, f'The command ran as text, not as itself: {first[-400:]}'
            assert f'/probe {BUSY_ARG}' not in carrying(TOOL_ID)[0], 'The command joined the turn as text'
            assert MEANWHILE not in first, 'The prompt sent after the command went before it'
            wait(lambda: carrying(MEANWHILE),
                 lambda: f'The prompt sent after the command never reached the model:\n{screen()}')
            wait(idle, lambda: f'Claude did not end the prompt\'s turn:\n{screen()}')
            with lock:
                last = requests[-1]
            assert last.count(f'{PROBE} {BUSY_ARG}') == 1, 'The mid-turn command ran more than once'
            # Its own request, and the prompt's after it, whose history has it.
            assert len(carrying(f'{PROBE} {BUSY_ARG}')) == 2, 'The mid-turn command ran more than once'

            # /compact outlasts the helper's deadline: accepted while it runs, never
            # uncertain, and a prompt sent meanwhile goes once it has compacted.
            start = time.monotonic()
            send('/compact')
            print(f'/compact: settled in {time.monotonic() - start:.2f}s')
            wait(lambda: carrying('COMPACT SUMMARY REQUEST'), lambda: f'/compact did not run:\n{screen()}')
            send(AFTER_COMPACT)
            assert not carrying(AFTER_COMPACT), 'Read while compacting'
            # Said from its start to its end, which the turn after it is past.
            wait(lambda: claude().get('compacting_ms'), lambda: f'/compact is not told:\n{claude()}')
            wait(lambda: carrying(AFTER_COMPACT),
                 lambda: f'The prompt sent while compacting never reached the model:\n{screen()}', timeout=60)
            wait(idle, lambda: f'Claude did not end the turn after compacting:\n{screen()}', timeout=60)
            assert 'compacting_ms' not in claude(), f'Told past its end: {claude()}'
            assert len(carrying(AFTER_COMPACT)) >= 1

            # Prompts ending in a backslash or with backslash-newline reach Claude intact.
            for marker, check in (
                ('CLAUDE_BACKSLASH\\', 'CLAUDE_BACKSLASH\\\\'),
                ('CLAUDE_SLASHNL\\\nSECOND_LINE', 'CLAUDE_SLASHNL\\\\\\nSECOND_LINE'),
            ):
                send(marker)
                wait(lambda c=check: carrying(c),
                     lambda m=marker: f'{m!r} never reached the model:\n{screen()}', timeout=60)
                wait(idle, lambda: f'Claude did not end the backslash turn:\n{screen()}', timeout=60)
        print('PASS a slash command sent to a Claude session runs at once idle, and sent mid-turn '
              'settles at once, runs once after the turn ends, and goes before a prompt sent after it; '
              'a long /compact is accepted and a prompt sent meanwhile goes after it')
    finally:
        if control is not None:
            control.socket.close()
        tmux_end.kill_server(['tmux', '-S', socket])
        server.shutdown()
        GATE.unlink(missing_ok=True)
        shutil.rmtree(root, ignore_errors=True)


if __name__ == '__main__':
    try:
        main()
    except AssertionError as error:
        print(f'FAIL {error}', file=sys.stderr)
        sys.exit(1)
