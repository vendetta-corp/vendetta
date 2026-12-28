#!/usr/bin/env python3
"""No message is lost and none runs twice, whatever dies while it is on its way.

Uses an owned tmux server, an owned worker with the app plugin, an isolated CLAUDE_CONFIG_DIR with
the Mod installed, and a synthetic loopback model. First each kind of slash command goes to an idle
Claude with a text behind it, and all of them settle. Then a voice
note keeps its place before a text while it is transcribed, and lets one go ahead once its app is
gone for a while. Then numbered messages go to one Claude Code
session, some of them commands or text that starts with a slash, each under a request id of its own:
from a caller of the worker, which sends one again under the same id until it hears that it was
accepted, some with a file that has to be there afterwards, and from a paired device of the app, which
sends again what it is told was lost, some of them voice notes a stand-in transcribes. Meanwhile
the worker, the app plugin, the Mod's helper, its program, the Mod and Claude itself are killed or
replaced at random moments, Claude resumed after. In the end every message is in Claude's transcript
once and in the log as read; one that was on its way as Claude died may be told as "may have
arrived", and is then there once or not at all.

Last, new chats are made with a first message, some of them managers with a request, from the app and
by a call as `vendetta agent create` makes it, and the worker or the app plugin is killed meanwhile. The app goes on with those it
answered, and each of their messages goes once. One a killed call left goes once too, or ends as
not sent. None waits for ever, and none that is told as not sent reached a Claude. A manager whose
team changes afterwards gets no second brief.

Then some of those chats are closed, and a message goes to each, from the app or by a call, while its
Claude stops or after, the worker or the app plugin killed again. Some go by `vendetta agent send`, which
settles itself what a killed worker did not answer. Each starts its Claude, which reads
it once. A chat whose message was sent before it was closed stays closed.

`claude_saved.py [COUNT [SEED]]`; the seed of a run is printed.
"""
import base64
import collections
import contextlib
import hashlib
import http.server
import json
import os
from pathlib import Path
import random
import re
import shutil
import signal
import sqlite3
import subprocess
import sys
import tempfile
import threading
import time
import uuid
from fixtures import build
from fixtures import git_env
from fixtures import tmux_end

sys.path.insert(0, str(Path(__file__).resolve().parent))
import owned_worker  # noqa: E402
from app_transport import Client, free_port  # noqa: E402

BUILT = build.BIN
KEY = 'sk-ant-api03-' + 'x' * 80
DAY = 24 * 60 * 60
CHATS = 12
CLOSED = 8
COUNT = int(sys.argv[1]) if len(sys.argv) > 1 else 100
SEED = int(sys.argv[2]) if len(sys.argv) > 2 else random.randrange(10000)
MARK = re.compile(r'SAVEDMSG (\d{4})')
# Run at once by an idle Claude: kept as a line of the system, as input, with a panel, or not at all.
COMMANDS = ('/rename one', '/context', '/usage', '/model haiku', '/compact', '/mcp', '/tmp is no command')
# Of a message that a restart of the app met on its way, when nothing sends it again by itself.
CUT_SHORT = 'A previous owner update was interrupted. It will not be replayed.'
# Says the number of a voice note, told by its length in tenths of a second, once no file holds it up.
CLIPS = ((800, 9500), (600, 8000), (3, 0))
STAND_IN = '''import pathlib, struct, sys, time
wav = sys.stdin.buffer.read()
rate = struct.unpack('<I', wav[24:28])[0]
size = struct.unpack('<I', wav[wav.index(b'data') + 4:][:4])[0]
tenths = round(size / 2 / rate * 10)
while pathlib.Path(sys.argv[1]).exists():
    time.sleep(.05)
number = next(first + tenths - least for least, first in %r if tenths >= least)
# One is silent.
print('SAVEDMSG %%04d' %% number if number != 8004 else '')
''' % (CLIPS,)
chance = random.Random(SEED)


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
        request = json.loads(body)
        message = {'id': 'msg_' + uuid.uuid4().hex, 'type': 'message', 'role': 'assistant',
                   'model': 'claude-sonnet-4-5', 'stop_sequence': None,
                   'usage': {'input_tokens': 1, 'output_tokens': 1}}
        time.sleep(random.choice((0, .1, 1)))  # sleep-ok: a turn long enough that messages come during it
        content = {'type': 'text', 'text': 'ok'}
        if not request.get('stream'):
            return self.reply('application/json', json.dumps(
                {**message, 'content': [content], 'stop_reason': 'end_turn'}).encode())
        events = [
            {'type': 'message_start', 'message': {**message, 'content': [], 'stop_reason': None}},
            {'type': 'content_block_start', 'index': 0, 'content_block': {'type': 'text', 'text': ''}},
            {'type': 'content_block_delta', 'index': 0, 'delta': {'type': 'text_delta', 'text': 'ok'}},
            {'type': 'content_block_stop', 'index': 0},
            {'type': 'message_delta', 'delta': {'stop_reason': 'end_turn', 'stop_sequence': None},
             'usage': {'output_tokens': 1}},
            {'type': 'message_stop'}]
        self.reply('text/event-stream', b''.join(
            f'event: {event["type"]}\ndata: {json.dumps(event)}\n\n'.encode() for event in events))


def wait(predicate, message, timeout=60, step=.1):
    """Waits for predicate; message is a callable, so it shows the state at the timeout."""
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        result = predicate()
        if result:
            return result
        time.sleep(step)
    raise AssertionError(message())


def children(pid):
    """The processes under `pid`, with their command lines."""
    table = subprocess.run(['ps', '-axo', 'pid=,ppid=,command='], capture_output=True, text=True).stdout
    rows = [line.split(None, 2) for line in table.splitlines()]
    under, found = {str(pid)}, []
    for _ in range(4):
        for row in rows:
            if len(row) == 3 and row[1] in under and row[0] not in under:
                under.add(row[0])
                found.append((int(row[0]), row[2]))
    return found


def words(number):
    """What message `number` says: most plain, some a command or like one."""
    text = f'SAVEDMSG {number:04d}'
    return {3: f'/tmp {text}', 7: f'/rename {text}'}.get(number % 10, text)


class Note(str):
    """The words of a message that goes as a voice note."""

    def attachment(self):
        number = int(MARK.search(self).group(1))
        tenths = next(number - first + least for least, first in CLIPS if number >= first)
        data = bytes(3200 * tenths)
        wav = (b'RIFF' + (36 + len(data)).to_bytes(4, 'little') + b'WAVEfmt ' + (16).to_bytes(4, 'little')
               + b'\1\0\1\0' + (16000).to_bytes(4, 'little') + (32000).to_bytes(4, 'little')
               + b'\2\0\x10\0data' + len(data).to_bytes(4, 'little') + data)
        return {'kind': 'voice', 'mime': 'audio/wav', 'data': base64.b64encode(wav).decode(), 'duration': tenths // 10 + 1}


class Device:
    """A paired device of the app: it keeps what it sent until the app says it has it, and sends
    that, and whatever the app says was lost, again under the same id. What the app refuses while
    Claude is dead, which it says with a reason, the owner sends again as a new message."""

    def __init__(self, port, token, chat, accepted):
        self.port, self.token, self.chat, self.accepted = port, token, chat, accepted
        self.ids, self.refused, self.failed = {}, collections.Counter(), collections.Counter()
        self.unsent, self.sent, self.resent = {}, {}, 0
        self.client = None
        self.over = self.held = self.resent_anew = False
        self.lock = threading.Lock()
        threading.Thread(target=self.run, daemon=True).start()

    def send(self, request, text):
        with self.lock:
            self.unsent[request] = text
            self.post(request, text)

    def post(self, request, text):
        with contextlib.suppress(OSError):
            if self.client and not self.held:
                said = {'attachments': [text.attachment()]} if isinstance(text, Note) else {'text': text}
                self.client.send({'type': 'send', 'client_id': request, 'topic': self.chat, **said})

    def hold(self, held):
        """Holds what it sends, or sends what it held: to a dead Claude it would have the router
        resume it, beside the one the test starts."""
        with self.lock:
            self.held = held
            for request, text in self.unsent.items():
                self.post(request, text)

    def run(self):
        while not self.over:
            try:
                client = Client(self.port)
                client.send({'type': 'hello', 'token': self.token})
                client.until(lambda frame: frame['type'] == 'snapshot', 'snapshot')
                client.sock.settimeout(None)
                with self.lock:
                    self.client = client
                    for request, text in self.unsent.items():
                        self.post(request, text)
                while True:
                    self.take(client.receive())
            except (OSError, EOFError, ValueError, AssertionError):
                with self.lock:
                    self.client = None
                time.sleep(.2)

    def take(self, frame):
        if frame['type'] == 'closed':
            raise EOFError
        with self.lock:
            if frame['type'] == 'sent' and frame['client_id'] in self.unsent:
                self.sent[frame['client_id']] = self.unsent.pop(frame['client_id'])
                self.ids[frame['id']] = frame['client_id']
            elif frame['type'] == 'outcome' and frame['outcome'] == 'rejected' and frame.get('reason'):
                refused = self.ids.pop(frame['id'], None)
                if refused in self.sent and refused in self.accepted:
                    self.refused[frame['reason']] += 1
                    request = str(uuid.uuid4())
                    self.accepted[request] = self.accepted.pop(refused)
                    self.unsent[request] = self.sent.pop(refused)
                    time.sleep(.5)  # sleep-ok: the owner reads why before they send it again
                    self.post(request, self.unsent[request])
            elif frame['type'] == 'send_failed' and frame['client_id'] in self.unsent:
                # As the app's own: what is not taken stays with the device, and goes again.
                self.failed[frame['message']] += 1
                time.sleep(.5)  # sleep-ok: the pause between two tries
                self.post(frame['client_id'], self.unsent[frame['client_id']])
            elif frame['type'] == 'error' and frame.get('client_id') in self.unsent:
                raise AssertionError(frame)
            elif frame['type'] == 'lost':
                for lost in frame['sends']:
                    request = lost['client_id']
                    if request in self.sent:
                        self.unsent[request] = self.sent.pop(request)
                        self.resent += 1
                        self.post(request, self.unsent[request])


def log_rows(state, copy):
    """The messages the worker's log under `state` has: request, words, state and why. The worker holds
    the log alone, so a copy is read: one made while it writes may not open, and reads as none."""
    shutil.rmtree(copy, ignore_errors=True)
    copy.mkdir()
    try:
        for file in (state / 'vendetta/log').glob('log.db*'):
            shutil.copy(file, copy)
        with contextlib.closing(sqlite3.connect(copy / 'log.db')) as db:
            return db.execute("SELECT request, text, state, why FROM row "
                              "WHERE kind = 'message' AND request IS NOT NULL").fetchall()
    except (OSError, sqlite3.DatabaseError):
        return None


def heard(lines):
    """The records of a transcript that say each numbered message."""
    seen = collections.defaultdict(set)
    for line in lines:
        record = json.loads(line)
        if record.get('type') == 'user':
            said = json.dumps(record['message'])
            # A rename's reminder to the model.
            if 'The user named this session' in said:
                continue
        elif record.get('type') == 'attachment':
            said = json.dumps(record.get('attachment'))
        elif record.get('subtype') == 'local_command':
            said = record['content'] if '<command-name>' in record['content'] else ''
        else:
            continue
        for number in MARK.findall(said):
            seen[int(number)].add(record['uuid'])
    return seen


def remove(folder):
    """Removes it, with what the last of its processes still writes there."""
    for _ in range(50):
        shutil.rmtree(folder, ignore_errors=True)
        if not folder.exists():
            return
        time.sleep(.1)


def main():
    if not shutil.which('claude'):
        print('SKIP claude is not installed')
        return
    print(f'{COUNT} messages, seed {SEED}', flush=True)
    root = Path(tempfile.mkdtemp(prefix='vt-cs-')).resolve()
    server = http.server.ThreadingHTTPServer(('127.0.0.1', 0), Model)
    # Claude dies in the middle of its calls here.
    server.handle_error = lambda *_: None
    threading.Thread(target=server.serve_forever, daemon=True).start()
    socket = str(root / 'tmux.sock')
    workers = []
    device = None
    try:
        # Programs of its own, which an install replaces.
        binary = root / 'bin/vendetta'
        binary.parent.mkdir()
        for program in ('vendetta', 'vendetta-harness-claude', 'vendetta-terminal-tmux', 'vendetta-app',
                        'vendetta-speech'):
            shutil.copy2(BUILT / program, binary.parent)
        harness = binary.with_name('vendetta-harness-claude')
        config = root / 'claude-config'
        config.mkdir()
        project = root / 'project'
        (config / '.claude.json').write_text(json.dumps({
            'hasCompletedOnboarding': True, 'theme': 'dark',
            'projects': {str(project): {'hasTrustDialogAccepted': True}},
            'customApiKeyResponses': {'approved': [KEY[-20:]], 'rejected': []}}))
        (config / 'settings.json').write_text('{}')
        subprocess.run(['git', 'init', '-q', str(project)], check=True, env=git_env.clean())
        port = free_port()
        (root / 'transcribe.py').write_text(STAND_IN)
        gate = root / 'transcribes-later'
        (root / 'config.toml').write_text(
            owned_worker.tmux_table(socket) + f'[plugins.app]\nlisten = "127.0.0.1:{port}"\n'
            f'public_url = "wss://example.invalid:{port}/v1"\n'
            f'[plugins.speech.transcription]\nprovider = "command"\n'
            f'command = ["{sys.executable}", "{root / "transcribe.py"}", "{gate}"]\n')
        state = root / 'state'
        state.mkdir(mode=0o700)
        env = {key: value for key, value in os.environ.items()
               if not key.startswith(('CLAUDE', 'ANTHROPIC', 'TMUX'))}
        # Never override HOME; Claude's sessions and the Mod stay in the owned config.
        env.update(CLAUDE_CONFIG_DIR=str(config), ANTHROPIC_API_KEY=KEY,
                   ANTHROPIC_BASE_URL=f'http://127.0.0.1:{server.server_address[1]}',
                   XDG_STATE_HOME=str(state), VENDETTA_CONFIG=str(root / 'config.toml'),
                   DISABLE_AUTOUPDATER='1', CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC='1',
                   VENDETTA_TEST_MESSAGE_LOG_FIRST_MS='1', VENDETTA_TEST_LOG_ROOM='1',
                   VENDETTA_TEST_INBOX_STARTED_MS='15000', VENDETTA_TEST_HEARING_MS='4000')
        for variable, name in (('XDG_DATA_HOME', 'd'), ('XDG_CACHE_HOME', 'k')):
            (root / name).mkdir(mode=0o700)
            env[variable] = str(root / name)
        subprocess.run([str(harness), 'install'], check=True, env=env, capture_output=True)
        mod = config / 'skills/vendetta/hooks/bridge.js'

        def tmux(*args):
            return subprocess.run(['tmux', '-f', '/dev/null', '-S', socket, *args],
                                  capture_output=True, text=True, env=env).stdout.strip()

        tmux('new-session', '-d', '-s', 'saved', '-x', '160', '-y', '50', '-c', str(project))
        pane = [None]

        def transcripts():
            return sorted(config.glob('projects/*/*.jsonl'), key=lambda file: file.stat().st_mtime)

        session = str(uuid.uuid4())

        def start_claude():
            args = ['--resume', session] if transcripts() else ['--session-id', session]
            pane[0] = tmux('new-window', '-P', '-F', '#{pane_id}', '-t', 'saved', '-c', str(project),
                           'claude', '--permission-mode', 'default', *args)

        def start_worker():
            owned = owned_worker.worker(binary, socket, root / 'config.toml', env, root / 'worker.log')
            workers.append((owned, owned.__enter__()))

        screen = lambda: tmux('capture-pane', '-p', '-t', pane[0])
        start_claude()
        start_worker()
        accepted, tries, failures = {}, collections.Counter(), []
        media = state / 'claude-saved.media'
        media.mkdir(mode=0o700)

        def send_all():
            control = None
            for number in range(COUNT):
                request = str(uuid.uuid4())
                text = words(number)
                if number % 3 == 0:
                    accepted[request] = number
                    device.send(request, Note(text) if number % 6 == 0 else text)
                    time.sleep(random.choice((0, 0, .1, .5)))
                    continue
                files = {}
                if number % 5 == 1 and text.startswith('SAVEDMSG'):
                    file = media / f'{number}.txt'
                    file.write_text('a file')
                    # Older than its folder keeps one: only its message does.
                    os.utime(file, (time.time() - 2 * DAY,) * 2)
                    text, files = f'{text} {file}', {'files': [str(file)]}
                deadline = time.monotonic() + 120
                while True:
                    assert time.monotonic() < deadline, f'{text} was never accepted'
                    try:
                        control = control or owned_worker.Control(env, 'claude-saved-test')
                        listed = next((agent for agent in control.call('list_agents')['agents']
                                       if agent['provider'] == 'claude' and agent.get('saves_messages')), None)
                        if listed:
                            tries[number] += 1
                            answer = control.call('send_message', {'id': listed['id'], 'text': text, 'request': request,
                                                                   **files})
                            if answer.get('submitted'):
                                assert answer['prompt'] == request, answer
                                accepted[request] = number
                                break
                            assert answer.get('rejected'), answer
                    except (AssertionError, OSError, ValueError, KeyError):
                        # The worker may die again as this connects: the next try does.
                        if control:
                            control.close()
                        control = None
                    time.sleep(.1)
                time.sleep(random.choice((0, 0, .1, .5)))

        def sending():
            try:
                send_all()
            except BaseException as error:  # noqa: BLE001  (told by the main thread)
                failures.append(error)

        wait(lambda: '❯' in screen(), lambda: f'Claude did not start:\n{screen()}')

        def logged(asked):
            rows = log_rows(state, root / 'log-copy') or ()
            return {request: (row, why) for request, _, row, why in rows if request in asked}

        def settled(asked):
            rows = logged(asked)
            return rows if len(rows) == len(asked) and \
                all(row not in ('waiting', 'given') for row, _ in rows.values()) else None

        def open_ones(asked):
            rows = logged(asked)
            left = {asked[request]: rows.get(request) for request in asked
                    if rows.get(request, ('waiting',))[0] in ('waiting', 'given')}
            return f'{len(rows)} rows; still open: {left}\n{screen()}\n{(root / "worker.log").read_text()[-3000:]}'

        control = owned_worker.Control(env, 'claude-saved-commands')

        def saving():
            return next((agent for agent in control.call('list_agents')['agents']
                         if agent['provider'] == 'claude' and agent.get('saves_messages')), None)
        agent = wait(saving, lambda: f'Claude was not listed:\n{screen()}')
        key = agent['conversation_key']
        first = {}
        for command in COMMANDS:
            for text in (command, f'behind {command[1:]}'):
                # The one behind goes without a request, as an agent's: it is saved under an id of the worker's.
                named = {'request': str(uuid.uuid4())} if text == command else {}
                sent = control.call('send_message', {'id': saving()['id'], 'text': text, **named})
                assert sent.get('submitted') and named.get('request') in (None, sent['prompt']), (text, sent)
                first[sent['prompt']] = text
        rows = wait(lambda: settled(first), lambda: open_ones(first), timeout=150, step=1)
        assert {row for row, _ in rows.values()} == {'read'}, {first[r]: row for r, row in rows.items()}
        print(f'PASS a text goes behind each of {", ".join(COMMANDS)}', flush=True)

        plugin = binary.with_name('vendetta-app')
        pairing = wait(lambda: (lambda ran: ran.returncode == 0 and ran.stdout)(subprocess.run(
            [str(plugin), 'pair'], env=env, capture_output=True, text=True, timeout=20)), lambda: 'no pairing')
        pair = Client(port)
        pair.send({'type': 'pair', 'device_name': 'Owned test device',
                   'code': re.search(r'Pairing code: ([A-Z0-9-]+)', pairing).group(1)})
        token = pair.until(lambda frame: frame['type'] == 'paired', 'paired')['token']
        hashed = hashlib.sha256(key.encode()).hexdigest()[:32]

        def chat_in(frame):
            topics = [*frame.get('topics', []), *([frame['topic']] if frame['type'] == 'topic' else [])]
            return next((topic['id'] for topic in topics if topic.get('conversation') == hashed), None)
        chat = chat_in(pair.until(chat_in, 'the chat of Claude', timeout=60))
        pair.close()
        device = Device(port, token, chat, accepted)
        wait(lambda: device.client, lambda: 'The device did not connect')

        def app_plugins():
            return [pid for pid, command in children(workers[-1][1].pid) if 'vendetta-app' in command]

        def connected():
            with contextlib.suppress(OSError, EOFError, ValueError, AssertionError):
                client = Client(port)
                client.send({'type': 'hello', 'token': token})
                return client, client.until(lambda frame: frame['type'] == 'snapshot', 'snapshot')

        def transcribes():
            client, snapshot = connected() or (None, {})
            if client:
                client.close()
            return snapshot.get('features', {}).get('transcription')
        wait(transcribes, lambda: 'The app has no transcription')

        def said():
            return [int(number) for file in transcripts() for line in file.read_text().splitlines()
                    for number in MARK.findall(line) if json.loads(line).get('type') == 'user' and number[0] == '8']

        def row(request):
            return logged([request]).get(request)

        asked = [str(uuid.uuid4()) for _ in range(4)]
        gate.touch()
        device.send(asked[0], Note('SAVEDMSG 8000'))
        wait(lambda: row(asked[0]) == ('waiting', 'transcribing'), lambda: f'{row(asked[0])}')
        device.send(asked[1], 'SAVEDMSG 8001')
        wait(lambda: row(asked[1]), lambda: 'The text behind a voice note has no row')
        time.sleep(6)  # sleep-ok: longer than one nobody transcribes holds up others
        assert (row(asked[0]), row(asked[1])[0], said()) == (('waiting', 'transcribing'), 'waiting', []), \
            (row(asked[0]), row(asked[1]), said())
        gate.unlink()
        wait(lambda: settled(asked[:2]), lambda: f'{row(asked[0])} {row(asked[1])}')
        assert said() == [8000, 8001], said()
        gate.touch()
        device.send(asked[2], Note('SAVEDMSG 8002'))
        wait(lambda: row(asked[2]) == ('waiting', 'transcribing'), lambda: f'{row(asked[2])}')
        stopped = app_plugins()
        for pid in stopped:
            os.kill(pid, signal.SIGSTOP)
        control.call('send_message', {'id': saving()['id'], 'text': 'SAVEDMSG 8003', 'request': asked[3]})
        wait(lambda: settled(asked[3:]), lambda: f'{row(asked[3])}')
        assert row(asked[2]) == ('waiting', 'not_transcribed'), row(asked[2])
        gate.unlink()
        for pid in stopped:
            with contextlib.suppress(ProcessLookupError):
                os.kill(pid, signal.SIGCONT)
        wait(lambda: settled(asked[2:]), lambda: f'{row(asked[2])}', timeout=90)
        assert said() == [8000, 8001, 8003, 8002], said()
        silent = str(uuid.uuid4())
        device.send(silent, Note('SAVEDMSG 8004'))
        wait(lambda: row(silent) == ('refused', 'not_heard'), lambda: f'{row(silent)}')
        device.sent.pop(silent, None)
        print('PASS a voice note keeps its place while it is transcribed, is refused when silent, and holds up nothing without its app', flush=True)

        sender = threading.Thread(target=sending)
        sender.start()
        killed = collections.Counter()

        def replace(program):
            fresh = program.with_suffix('.new')
            shutil.copy2(BUILT / program.name, fresh)
            fresh.replace(program)

        def rewrite():
            mod.write_text(mod.read_text() + f'\n// {sum(killed.values())}')

        def claude():
            pid = tmux('display-message', '-p', '-t', pane[0], '#{pane_pid}')
            return int(pid) if pid else None

        def listed_again():
            """The new Claude is listed, and it alone."""
            with contextlib.suppress(Exception):
                control = owned_worker.Control(env, 'claude-saved-again')
                with contextlib.closing(control.socket):
                    listed = [agent for agent in control.call('list_agents')['agents']
                              if agent['conversation_key'] == key]
                return len(listed) == 1 and listed[0]['pid'] == claude()

        def firsts():
            # Of the first messages, by their number.
            rows = log_rows(state, root / 'log-firsts')
            # A manager's is in its brief.
            marked = [(MARK.search(text), row, why) for _, text, row, why in rows or ()]
            return rows and [(int(mark.group(1)), row, why) for mark, row, why in marked
                             if mark and mark.group(1).startswith('9')]

        def kill_one(app):
            if app:
                for pid in app_plugins():
                    with contextlib.suppress(ProcessLookupError):
                        os.kill(pid, signal.SIGKILL)
            else:
                workers[-1][1].send_signal(signal.SIGKILL)
                workers[-1][1].wait()
                start_worker()

        def read_by_claude():
            taken = collections.Counter()
            for file in transcripts():
                for line in file.read_text().splitlines():
                    record = json.loads(line)
                    if record.get('type') == 'user':
                        taken.update({int(number) for number in MARK.findall(json.dumps(record['message']))})
            return taken

        def managers_keep_their_brief(numbers):
            """A change of a briefed manager's team is told to it, without its brief again."""
            assert numbers, 'no manager was made'

            def briefs():
                return collections.Counter(
                    int(number) for file in transcripts() for line in file.read_text().splitlines()
                    if json.loads(line).get('type') == 'user' and 'Vendetta manager brief:' in line
                    for number in set(MARK.findall(line)))

            def agents():
                with contextlib.suppress(Exception):
                    return owned_worker.Control(env, 'claude-saved-teams').call('list_agents')['agents']
                return []
            sessions = {number: file.stem for file in transcripts() for number in numbers
                        if f'SAVEDMSG {number}' in file.read_text()}
            assert set(sessions) == set(numbers), (sessions, numbers)
            for number, manager in sessions.items():
                def idle():
                    listed = agents()
                    lead = next((agent for agent in listed if manager in agent['conversation_key']), None)
                    member = next((agent for agent in listed if agent['conversation_key'] and not agent.get('manager')
                                   and lead and lead['conversation_key'] not in (agent.get('managers') or ())), None)
                    return lead and lead['state'] == 'idle' and member and (lead, member)
                lead, member = wait(idle, lambda: f'{number}: {agents()}', timeout=90)
                told = owned_worker.Control(env, 'claude-saved-teams').call('assign_agents', {
                    'manager': lead['conversation_key'], 'members': [member['conversation_key']]}, timeout=60)
                assert told.get('notified'), told
            assert briefs() == {number: 1 for number in numbers}, (briefs(), numbers)

        def new_chats():
            made, chats, unmade, ends = {}, set(), set(), collections.Counter()
            base = {'provider': 'claude', 'cwd': str(project), 'project': 'new'}

            def leads(number):
                return number % 3 == 0

            def asked(number):
                words = f'SAVEDMSG {number}'
                return {**base, 'manager': True, 'task': words} if leads(number) else {**base, 'prompt': words}

            def call(number):
                with contextlib.suppress(Exception):
                    control = owned_worker.Control(env, 'claude-saved-create')
                    control.call('create_agent', asked(number), timeout=60)

            def create(number):
                # As a phone: the same request again after a lost link, which makes no second chat.
                while True:
                    client, snapshot = wait(connected, lambda: 'The app did not come back')
                    with contextlib.suppress(OSError, EOFError), contextlib.closing(client.sock):
                        client.send({'type': 'agents', 'request': f'new-{number}', 'action': 'create',
                                     'args': asked(number)})
                        answer = client.until(lambda frame: frame['type'] == 'agents_result', 'the new chat',
                                              timeout=60)
                        if answer['ok']:
                            assert answer['value']['topic'] not in chats, (answer, chats)
                            chats.add(answer['value']['topic'])
                        elif f'SAVEDMSG {number}' not in json.dumps(snapshot):
                            # Said to have failed, or to be looked for: no chat has it, so no agent may.
                            print(f'{number} made no chat: {answer.get("message")}')
                            unmade.add(number)
                        return
            for number in range(9000, 9000 + CHATS):
                by_app = number % 2 == 0
                if by_app:
                    create(number)
                else:
                    threading.Thread(target=call, args=(number,), daemon=True).start()
                made[number] = by_app
                time.sleep(chance.uniform(0, 2.5))  # sleep-ok: anywhere from the row to the message taken
                kill_one(by_app and chance.random() < .5)

            def over():
                rows = firsts()
                if rows is None:
                    return None
                stand = {number: state for number, state, _ in rows if number not in unmade}
                if any(state in ('waiting', 'given') for state in stand.values()):
                    return None
                return rows if all(number in stand for number in made if made[number] and number not in unmade) else None
            rows = wait(over, lambda: f'{firsts()}\n{(root / "worker.log").read_text()[-3000:]}', timeout=240, step=1)
            taken = read_by_claude()
            assert len({number for number, _, _ in rows}) == len(rows), rows
            for number, state, why in rows:
                if number in unmade:
                    assert taken[number] == 0 and state in ('waiting', 'refused'), (number, state, why, rows)
                    continue
                ends[state] += 1
                right = {'read': taken[number] == 1, 'may_have_arrived': taken[number] <= 1,
                         'refused': taken[number] == 0 and not made[number] and why == 'not_started'}
                assert right.get(state), (number, state, why, taken[number], made, rows)
            missing = [number for number in made if taken[number] and number not in {row[0] for row in rows}]
            assert not missing, (missing, rows)
            assert len(unmade) <= len(made) / 4, (unmade, made)
            managers_keep_their_brief([number for number, state, _ in rows if leads(number) and state == 'read'])
            print(f'PASS {len(made) - len(unmade)} new chats: first messages {dict(ends)}, none twice, none left waiting')

        def stopped_chats():
            def claudes():
                with contextlib.suppress(Exception):
                    control = owned_worker.Control(env, 'claude-saved-stopped')
                    with contextlib.closing(control.socket):
                        return {agent['conversation_key']: agent for agent in control.call('list_agents')['agents']
                                if agent['provider'] == 'claude' and agent.get('saves_messages')}

            def ask(key, method, args):
                """Asks the worker about the chat `key`, by its agent's handle or that of the past one."""
                control = owned_worker.Control(env, 'claude-saved-stopped')
                with contextlib.closing(control.socket):
                    listed = [*control.call('list_agents')['agents'],
                              *control.call('list_history', {'conversation_key': key})['entries']]
                    entry = next(entry for entry in listed if entry['conversation_key'] == key)
                    return control.call(method, {'id': entry['id'], **args}, timeout=60)

            def say(key, request, text):
                deadline = time.monotonic() + 120
                while time.monotonic() < deadline:
                    with contextlib.suppress(Exception):
                        if ask(key, 'send_message', {'text': text, 'request': request}).get('submitted'):
                            return
                    time.sleep(.3)

            def command(key, request, text):
                """`vendetta agent send`, as an agent or a script runs it: once, unless it says nothing was sent."""
                deadline = time.monotonic() + 120
                while time.monotonic() < deadline:
                    ran = subprocess.run([str(binary), 'agent', 'send', key, text], env=env,
                                         capture_output=True, text=True, timeout=180)
                    if ran.returncode == 0:
                        answer = json.loads(ran.stdout)
                        assert answer['submitted'] is True and answer['prompt'], answer
                        sent[answer['prompt']] = sent.pop(request)
                        return
                    if ran.returncode != 1:
                        failures.append(AssertionError(f'{text}: {ran.returncode} {ran.stdout} {ran.stderr}'))
                        return
                    time.sleep(.3)

            def close(key):
                with contextlib.suppress(Exception):
                    ask(key, 'close_agent', {})

            def end(key):
                # A worker just started lists it in a moment.
                wait(lambda: (claudes() or {}).get(key), lambda: f'{key} is not listed')
                assert ask(key, 'close_agent', {})['terminated'], key

            def take_back(key, request):
                def asked():
                    with contextlib.suppress(OSError, EOFError):
                        control = owned_worker.Control(env, 'claude-saved-stopped')
                        with contextlib.closing(control.socket):
                            return control.call('cancel_prompt', {'prompt': request})
                if wait(asked, lambda: 'The worker did not answer')['cancelled']:
                    taken_back[key] = sent.pop(request)

            chosen = sorted(wait(lambda: len(claudes() or ()) >= CLOSED and claudes(), lambda: f'{claudes()}'))[:CLOSED]
            hashed = {key: hashlib.sha256(key.encode()).hexdigest()[:32] for key in chosen}

            def topics_of_all():
                client, snapshot = connected() or (None, {'topics': []})
                if client:
                    client.close()
                found = {topic['conversation']: topic['id'] for topic in snapshot['topics'] if topic.get('conversation')}
                return found if found.keys() >= set(hashed.values()) else None
            topics = wait(topics_of_all, lambda: 'The app does not show every chat')
            sent, devices, shut, taken_back, commands = {}, [], [], {}, []
            try:
                for number, key in enumerate(chosen, 9500):
                    text, request = f'SAVEDMSG {number}', str(uuid.uuid4())
                    sent[request] = number
                    if number - 9500 >= CLOSED - 2:
                        end(key)
                        say(key, request, text)
                        time.sleep(chance.uniform(0, (4, .5)[number % 2]))  # sleep-ok: anywhere from the row to the message read
                        take_back(key, request)
                        continue
                    elif number % 3 == 2:
                        say(key, request, text)
                        end(key)
                        shut.append(key)
                    else:
                        threading.Thread(target=close, args=(key,), daemon=True).start()
                        time.sleep(chance.uniform(0, 3))  # sleep-ok: anywhere from the stop to a chat long closed
                        if number % 3:
                            commands.append(threading.Thread(target=command, args=(key, request, text), daemon=True))
                            commands[-1].start()
                        else:
                            topic = topics[hashed[key]]
                            devices.append(Device(port, token, topic, sent))
                            devices[-1].send(request, Note(text) if number % 2 == 0 else text)
                    time.sleep(chance.uniform(0, 3))  # sleep-ok: anywhere from the row to the message taken
                    kill_one(number % 3 == 0 and chance.random() < .5)
                before = {9500 + chosen.index(key) for key in shut}

                def cut_short(device):
                    """The app said in the chat that a restart cut its message short, and that it does not go."""
                    client, snapshot = connected() or (None, {'messages': []})
                    if client:
                        client.close()
                    return any(CUT_SHORT in json.dumps(message) for message in snapshot['messages']
                               if message.get('topic') == device.chat)

                def over():
                    rows = firsts()
                    ends = collections.defaultdict(set)
                    for number, state, _ in rows or ():
                        if number >= 9500:
                            ends[number].add(state)
                    asked = set(sent.values()) - before
                    for device in devices:
                        with device.lock:
                            missing = [request for request in device.sent if sent.get(request) not in ends]
                        # As its owner, who reads that it was cut short: sent anew, once.
                        if rows is not None and missing and not device.resent_anew and cut_short(device):
                            device.resent_anew = True
                            number = sent.pop(missing[0])
                            request = str(uuid.uuid4())
                            sent[request] = number
                            device.send(request, f'SAVEDMSG {number}')
                            print(f'{number} was cut short, as its chat says, and sent anew', flush=True)
                    # What a closed chat's Claude was given gets its end too, a little after Claude's own.
                    if any('given' in states for states in ends.values()):
                        return None
                    return ends if not any(device.unsent for device in devices) and asked <= ends.keys() and \
                        not any('waiting' in ends[number] for number in asked) else None
                ends = wait(over, lambda: f'{firsts()}\n{(root / "worker.log").read_text()[-3000:]}', timeout=240, step=1)
            finally:
                for device in devices:
                    device.over = True
            for thread in commands:
                thread.join(180)
            assert not failures, failures
            taken, running = read_by_claude(), wait(claudes, lambda: 'The worker did not answer')
            assert not any(taken[number] for number in taken_back.values()), (taken_back, taken)
            assert not any(device.refused for device in devices), [device.refused for device in devices]
            assert not set(shut) & running.keys(), (shut, running)
            for number, states in ends.items():
                assert taken[number] == 1 if 'read' in states else taken[number] <= ('may_have_arrived' in states), \
                    (number, states, taken[number])
            started = [number for number in ends if number not in before and 'read' in ends[number]]
            assert len(started) >= len(set(sent.values()) - before) - 1, (ends, before)
            print(f'PASS {len(started)} closed chats went on with a message each, {len(shut)} stayed closed, '
                  f'{len(taken_back)} messages taken back reached none')

        while sender.is_alive():
            time.sleep(chance.uniform(.2, 3))
            what = chance.choice(('worker', 'app', 'app', 'helper', 'mod', 'install', 'claude'))
            if what == 'worker':
                workers[-1][1].send_signal(signal.SIGKILL)
                workers[-1][1].wait()
                time.sleep(chance.random())
                start_worker()
            elif what == 'app':
                apps = app_plugins()
                if not apps:
                    continue
                for pid in apps:
                    with contextlib.suppress(ProcessLookupError):
                        os.kill(pid, signal.SIGKILL)
            elif what == 'helper':
                helpers = [pid for pid, command in children(claude() or 0)
                           if 'vendetta-harness-claude' in command and 'bridge' in command]
                if not helpers:
                    continue
                for pid in helpers:
                    with contextlib.suppress(ProcessLookupError):
                        os.kill(pid, signal.SIGKILL)
            elif what == 'mod':
                rewrite()
            elif what == 'install':
                # The helper goes on in the new program, then again in the Mod read anew.
                replace(harness)
                time.sleep(chance.random())
                rewrite()
                replace(harness)
            else:
                pid = claude()
                if pid is None:
                    continue
                device.hold(True)
                time.sleep(.3)  # sleep-ok: what the app has goes on to Claude or its row
                os.kill(pid, signal.SIGKILL)
                wait(lambda: claude() is None or screen() == '', lambda: 'Claude did not end')
                start_claude()
                wait(lambda: '❯' in screen(), lambda: f'Claude did not start again:\n{screen()}')
                wait(listed_again, lambda: f'Claude was not listed again:\n{screen()}')
                device.hold(False)
            killed[what] += 1
        sender.join()
        if failures:
            raise AssertionError(f'{failures[0]}\n{screen()}\n{(root / "worker.log").read_text()[-3000:]}')
        print(f'accepted {len(accepted)}, {sum(tries.values())} tries; killed {dict(killed)}', flush=True)

        rows = wait(lambda: not device.unsent and settled(dict(accepted)),
                    lambda: f'{device.unsent} {dict(device.refused)} {open_ones(dict(accepted))}', timeout=240, step=1)
        seen = heard(line for file in transcripts() for line in file.read_text().splitlines())
        states = collections.Counter(row for row, _ in rows.values())
        twice = {number: records for number, records in seen.items() if len(records) > 1}
        unheard = sorted(accepted[request] for request, (row, _) in rows.items()
                         if row != 'may_have_arrived' and not seen[accepted[request]])
        print(f'in the log: {dict(states)}; the device sent {device.resent} again, '
              f'and as new after {dict(device.refused)}', flush=True)
        if twice or unheard or set(states) - {'read', 'may_have_arrived'}:
            raise AssertionError(f'twice: {twice}; lost: {unheard}; {dict(states)}')
        now = time.time()
        dates = {file.name: file.stat().st_mtime for file in media.iterdir()}
        expected = {f'{number}.txt' for number in range(COUNT)
                    if number % 5 == 1 and number % 3 and words(number).startswith('SAVEDMSG')}
        assert set(dates) == expected and all(now - DAY < at <= now for at in dates.values()), (dates, expected)
        # Only Claude's own end leaves it unsaid, of two at most: one it had read and not written yet,
        # and the next, given to it since.
        assert states['may_have_arrived'] <= 2 * killed['claude'], (states, killed)
        print(f'PASS {len(accepted)} messages went once each, whatever died meanwhile', flush=True)
        device.over = True
        new_chats()
        stopped_chats()
    except BaseException:
        keep = Path(tempfile.gettempdir()) / f'claude-saved-{SEED}'
        # Claude and the worker still write there: what vanishes meanwhile is left out.
        with contextlib.suppress(OSError):
            shutil.copytree(root, keep, ignore=shutil.ignore_patterns('*.sock', 'containers'), dirs_exist_ok=True)
        print(f'kept in {keep}', flush=True)
        raise
    finally:
        if device:
            device.over = True
        tmux_end.kill_server(['tmux', '-S', socket])
        if workers:
            workers[-1][0].__exit__(None, None, None)
        server.shutdown()
        remove(root)


if __name__ == '__main__':
    try:
        main()
    except AssertionError as error:
        print(f'FAIL {error}', file=sys.stderr)
        sys.exit(1)
