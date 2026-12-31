#!/usr/bin/env python3
"""A prompt Vendetta sends a Claude Code session shows in its terminal at once.

Uses an owned tmux server, an owned worker, an isolated CLAUDE_CONFIG_DIR with
the Mod installed, and a synthetic loopback model. Idle, the prompt runs at
once. Mid-turn, while the model writes a long answer and while a tool runs, it
shows above Claude's prompt, marked sent from Vendetta, within a second of its
receipt; it joins the tool result, or runs once the turn ends, exactly once,
and leaves the band. Each prompt's delivery reads waiting until Claude has it
in its input, then read. One sent while a tool call is still being checked
is accepted too and joins that call's result. Nothing touches the terminal.
One held as `/clear` is typed there never runs in the conversation after, and
reads dropped.
The message log then knows the row Claude stored each one as.
"""
import contextlib
import http.server
import json
import os
from pathlib import Path
import shutil
import sqlite3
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
IDLE = 'SYNTHETIC IDLE PROMPT for the owned fixture'
SLOW = 'SYNTHETIC SLOW PROMPT for a long answer'
STREAMING = 'SYNTHETIC PROMPT SENT WHILE STREAMING'
TOOL = 'SYNTHETIC TOOL PROMPT for a slow command'
DURING = 'SYNTHETIC PROMPT SENT DURING A TOOL'
CHECKED = 'SYNTHETIC CHECKED PROMPT for a command checked first'
MEANWHILE = 'SYNTHETIC PROMPT SENT DURING A CHECK'
CLEARING = 'SYNTHETIC CLEARED PROMPT for a long answer'
LEFT = 'SYNTHETIC PROMPT SENT BEFORE A CLEAR'
JOINED = 'The user sent a new message while you were working:\n'
CHECKED_ID = 'toolu_owned_checked'
CHECKED_COMMAND = 'python3 -c "print(12345)"'
# A second Mod, named to load first and so run beneath Vendetta's, makes the check of that command ask this server, which
# answers once the prompt sent meanwhile was: as auto mode's review, whose own runs on Anthropic's server alone.
CHECKING, SENT_MEANWHILE = threading.Event(), threading.Event()
SLOW_CHECK = '''export const register = on => {
  on('tool.check', async ($, e, next) => {
    if (JSON.stringify(e).includes('12345')) await $.http.fetch('%s/checking');
    return next(e);
  });
};
'''
# The tool waits, at most a minute, for the test to open this gate, and the long answer streams
# for at most 8 s, until STREAMED: each long enough for a prompt sent meanwhile to be seen
# waiting, and no longer.
GATE = Path(tempfile.gettempdir()) / f'vendetta-claude-held-{os.getpid()}.gate'
SLEEP = (f'python3 -c "import os, time; any(os.path.exists(\'{GATE}\') or time.sleep(0.1) '
         f'for _ in range(600))"')
STREAMED = threading.Event()
CLEARED = threading.Event()
TOOL_ID = 'toolu_owned_sleep'
# The Mod's band above the prompt.
SENT = 'Sent from Vendetta'
MARKERS = (IDLE, SLOW, STREAMING, TOOL, DURING, TOOL_ID, CHECKED, MEANWHILE, CHECKED_ID,
           CLEARING, LEFT)
# The markers each model request carried, with their counts, in order.
requests = []
lock = threading.Lock()


def read(marker):
    """The synthetic model's answer to the newest prompt, which never repeats it."""
    return f'SYNTHETIC READ #{MARKERS.index(marker)}'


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
        if self.path == '/checking':
            CHECKING.set()
            SENT_MEANWHILE.wait(10)
        self.reply('application/json', b'{"data":[]}')

    def do_POST(self):
        body = self.rfile.read(int(self.headers['content-length']))
        if 'count_tokens' in self.path:
            return self.reply('application/json', b'{"input_tokens":1}')
        text = body.decode()
        request = json.loads(text)
        tool = None
        delay, answered = 0, STREAMED
        if 'Write a title' in text or 'Write the title' in text:
            answer = 'Synthetic held fixture'
        else:
            places = {marker: text.rfind(marker) for marker in MARKERS}
            newest = max(places, key=places.get)
            with lock:
                requests.append({marker: text.count(marker) for marker in MARKERS if places[marker] >= 0})
            if places[newest] < 0:
                answer = 'ok'
            elif newest == SLOW:
                answer = 'SYNTHETIC LONG ANSWER ' + 'word ' * 40
                delay = 8
            elif newest == CLEARING:
                answer = 'SYNTHETIC CLEARED ANSWER ' + 'word ' * 40
                delay, answered = 8, CLEARED
            elif newest == TOOL:
                tool = (TOOL_ID, 'Bash', {'command': SLEEP, 'description': 'Owned fixture wait'})
            elif newest == CHECKED:
                tool = (CHECKED_ID, 'Bash', {'command': CHECKED_COMMAND, 'description': 'Owned fixture check'})
            else:
                answer = read(newest)
        message = {'id': 'msg_owned', 'type': 'message', 'role': 'assistant',
                   'model': 'claude-sonnet-4-5', 'stop_sequence': None,
                   'usage': {'input_tokens': 1, 'output_tokens': 1}}
        if not request.get('stream'):
            return self.reply('application/json', json.dumps({
                **message, 'content': [{'type': 'text', 'text': answer}], 'stop_reason': 'end_turn'}).encode())
        # Streamed as written, so a long answer takes its time.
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
            words = answer.split(' ')
            for word in words:
                out.write(event('content_block_delta', {'type': 'content_block_delta', 'index': 0,
                                                        'delta': {'type': 'text_delta', 'text': word + ' '}}))
                out.flush()
                if delay:
                    answered.wait(delay / len(words))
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


def main():
    if not shutil.which('claude'):
        print('SKIP claude is not installed')
        return
    root = Path(tempfile.mkdtemp(prefix='vt-ch-')).resolve()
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
                   VENDETTA_TEST_MESSAGE_LOG_FIRST_MS='1', VENDETTA_TEST_LOG_ROOM='1')
        subprocess.run([str(BINARY.with_name('vendetta-harness-claude')), 'install'], check=True, env=env, capture_output=True)
        slow = config / 'skills/aa-slow-check'
        for folder in ('.claude-plugin', 'hooks'):
            (slow / folder).mkdir(parents=True)
        (slow / '.claude-plugin/plugin.json').write_text(json.dumps({
            'name': 'aa-slow-check', 'version': '1.0.0', 'description': 'Owned fixture: a slow check'}))
        (slow / 'hooks/hooks.json').write_text(json.dumps({'modules': ['./register.js']}))
        (slow / 'hooks/register.js').write_text(SLOW_CHECK % env['ANTHROPIC_BASE_URL'])
        projects = json.loads((config / '.claude.json').read_text())
        projects['projects'][str(project)] = {'hasTrustDialogAccepted': True}
        (config / '.claude.json').write_text(json.dumps(projects))

        def tmux(*args):
            return subprocess.run(['tmux', '-f', '/dev/null', '-S', socket, *args],
                                  capture_output=True, text=True, env=env).stdout

        tmux('new-session', '-d', '-s', 'held', '-x', '160', '-y', '50', '-c', str(project),
             'claude', '--permission-mode', 'default')
        screen = lambda: tmux('capture-pane', '-p', '-t', 'held')
        wait(lambda: '❯' in screen(), lambda: f'Claude did not start:\n{screen()}')
        with owned_worker.worker(BINARY, socket, root / 'config.toml', env, root / 'worker.log'):
            control = owned_worker.Control(env, 'claude-held-test')

            def claude():
                return next((agent for agent in control.call('list_agents')['agents']
                             if agent['provider'] == 'claude'), None)

            def idle():
                agent = claude()
                return agent if agent and agent['state'] == 'idle' else None

            receipts = {}

            def send(text):
                # Refused, with nothing typed, while the bridge settles after a turn: a chat sends again too.
                deadline = time.monotonic() + 10
                while True:
                    start = time.monotonic()
                    receipt = control.call('send_message', {'id': claude()['id'], 'text': text})
                    if receipt.get('reason') != 'native_inspection' or receipt.get('submitted') is not False \
                            or start > deadline:
                        break
                    time.sleep(0.05)
                assert receipt.get('submitted') is True, receipt
                assert receipt.get('prompt') and receipt.get('delivery') in ('waiting', 'read'), receipt
                receipts[text] = receipt
                return start, time.monotonic()

            def delivery(text):
                prompt = receipts[text]['prompt']
                return next((entry['delivery'] for entry in control.call('prompts')['prompts']
                             if entry['prompt'] == prompt), None)

            def was_read(text):
                wait(lambda: delivery(text) == 'read',
                     lambda: f'{text} never read as read: {delivery(text)}', timeout=10)

            def shown(text, received, banded):
                wait(lambda: text in (now := screen()) and (SENT in now) == banded,
                     lambda: f'{text} was not shown within a second of its receipt:\n{screen()}', timeout=1)
                return time.monotonic() - received

            def joined(text, answer):
                wait(lambda: answer in screen(), lambda: f'{text} was never read:\n{screen()}', timeout=60)
                wait(lambda: SENT not in screen(), lambda: f'{text} stayed above the prompt once read:\n{screen()}',
                     timeout=5)
                assert screen().count(text) == 1, f'{text} is shown more than once:\n{screen()}'

            wait(idle, lambda: f'Claude never became ready for Vendetta:\n{screen()}', timeout=60)
            start, received = send(IDLE)
            print(f'idle: accepted in {received - start:.2f}s, shown {shown(IDLE, received, False):.2f}s later')
            wait(lambda: read(IDLE) in screen(), lambda: f'The idle prompt did not run:\n{screen()}')
            was_read(IDLE)
            wait(idle, lambda: f'Claude did not end its turn:\n{screen()}')

            send(SLOW)
            wait(lambda: 'SYNTHETIC LONG ANSWER' in screen(), lambda: f'The long answer did not start:\n{screen()}')
            start, received = send(STREAMING)
            print(f'while streaming: accepted in {received - start:.2f}s, '
                  f'shown {shown(STREAMING, received, True):.2f}s later')
            assert receipts[STREAMING]['delivery'] == 'waiting' and delivery(STREAMING) == 'waiting', receipts
            with lock:
                assert not any(STREAMING in carried for carried in requests), 'Read before the turn ended'
            STREAMED.set()
            joined(STREAMING, read(STREAMING))
            was_read(STREAMING)
            wait(idle, lambda: f'Claude did not end its turn:\n{screen()}')

            send(TOOL)
            wait(lambda: 'os.path.exists' in screen(), lambda: f'The tool did not start:\n{screen()}')
            start, received = send(DURING)
            print(f'during a tool: accepted in {received - start:.2f}s, '
                  f'shown {shown(DURING, received, True):.2f}s later')
            assert receipts[DURING]['delivery'] == 'waiting' and delivery(DURING) == 'waiting', receipts
            GATE.touch()
            joined(DURING, read(DURING))
            was_read(DURING)
            with lock:
                # Joined to the tool's result, the turn's next request, as a typed prompt is.
                result = next(carried for carried in requests if TOOL_ID in carried)
                assert DURING in result, f'The prompt sent during the tool did not join its result: {requests}'
            wait(idle, lambda: f'Claude did not end its turn:\n{screen()}')

            send(CHECKED)
            wait(CHECKING.is_set, lambda: f'The command was never checked:\n{screen()}')
            start, received = send(MEANWHILE)
            SENT_MEANWHILE.set()
            print(f'during a check: accepted in {received - start:.2f}s')
            joined(MEANWHILE, read(MEANWHILE))
            was_read(MEANWHILE)
            with lock:
                result = next(carried for carried in requests if CHECKED_ID in carried)
                assert MEANWHILE in result, f'The prompt sent during the check did not join its result: {requests}'
                for marker in (IDLE, STREAMING, DURING, MEANWHILE):
                    assert max(carried.get(marker, 0) for carried in requests) == 1, \
                        f'{marker} was read more than once: {requests}'

            log, copy = state / 'vendetta/log', root / 'log-copy'

            marked = set()

            def logged():
                # The worker holds the log alone, so a copy is read: one made while it writes may not open.
                shutil.rmtree(copy, ignore_errors=True)
                copy.mkdir()
                try:
                    for file in log.glob('log.db*'):
                        shutil.copy(file, copy)
                    with contextlib.closing(sqlite3.connect(copy / 'log.db')) as db:
                        # Not the commands typed in the session, such as this fixture's `/rename`: no prompt of Vendetta's.
                        return db.execute("SELECT text, state, source, part, request FROM row WHERE kind = 'message' "
                                          "AND json_extract(data, '$.command') IS NULL").fetchall()
                except (OSError, sqlite3.DatabaseError):
                    return []

            def stored():
                # Which record holds each text, and which of the messages joined there it is.
                found = {}
                for file in config.glob('projects/*/*.jsonl'):
                    for line in file.read_text().splitlines():
                        record = json.loads(line)
                        if record.get('type') != 'user':
                            continue
                        for text in receipts:
                            if text in json.dumps(record['message']):
                                found[text] = (record['uuid'], 0)
                        for block in record['message']['content']:
                            if isinstance(block, dict) and str(block.get('text')).startswith(JOINED):
                                assert block['text'].endswith('\n'), f'A joined message lost its mark: {block}'
                                marked.add(record['uuid'])
                return found

            def tied():
                rows = logged()
                return len(rows) == len(receipts) and all(row[1] == 'read' and row[4] for row in rows) and \
                    {row[0]: row[2:4] for row in rows} == stored()
            wait(tied, lambda: f'The log does not know each message\'s row: {logged()}\n{stored()}', timeout=60, step=1)
            assert marked, 'No message joined a result'

            wait(idle, lambda: f'Claude did not end its turn:\n{screen()}')
            before = claude()['id']
            send(CLEARING)
            wait(lambda: 'SYNTHETIC CLEARED ANSWER' in screen(), lambda: f'The long answer did not start:\n{screen()}')
            send(LEFT)
            # Typed as a person does: Claude queues it until the turn ends, ahead of what was held.
            tmux('send-keys', '-t', 'held', '-l', '/clear')
            wait(lambda: '❯ /clear' in screen(), lambda: f'/clear was not typed:\n{screen()}')
            tmux('send-keys', '-t', 'held', 'Enter')
            wait(lambda: 'ueued' in screen(), lambda: f'/clear was not queued:\n{screen()}')
            CLEARED.set()
            wait(lambda: delivery(LEFT) == 'dropped',
                 lambda: f'{LEFT} never read as dropped: {delivery(LEFT)}\n{screen()}', timeout=20)
            wait(lambda: (agent := idle()) and agent['id'] != before,
                 lambda: f'The new conversation never took prompts: {claude()}\n{screen()}')
            with lock:
                assert not any(LEFT in carried for carried in requests), f'Read after /clear: {requests}'
        print('PASS a prompt Vendetta sends a Claude session shows in its terminal within a second, '
              'reads waiting, then read, is read once, and has its row in the log')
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
