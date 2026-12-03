#!/usr/bin/env python3
"""The chooser's Chats view, driven in an owned tmux server and read from the screen.

After cargo build --profile itest --locked:
    python3 tests/tmux_chats.py
An owned worker serves the test's tmux server and the real app plugin on loopback,
with two omp stand-ins it started: one in a project, one in Chats. Each answers a
message in its transcript at once, a Markdown reply when asked for one. The chooser,
in a window an attached client shows (the owner's terminal), pairs through the
worker's `service_call app pair` on Ctrl+g and keeps its token 0600. It lists both
chats under their groups, opens one by its digit, draws the Markdown reply (heading,
list, fenced code, table), sends a typed message that reaches the agent once with the
owner's bubble and receipt, and follows the agent going Working and a reply arriving
without a key pressed; `?` shows the shortcuts and Ctrl+g goes back to the switcher.

Then a second chooser, pointed by `VENDETTA_TUI_APP_URL` and `VENDETTA_TUI_APP_TOKEN`
at another real app plugin whose worker is a stand-in, as tests/app_sandbox.py runs
it: its agent asks a native question, the card shows the options, a digit answers,
the stand-in gets that choice once, and the card resolves.
"""
import contextlib
import json
import os
from pathlib import Path
import re
import shlex
import socket
import stat
import subprocess
import sys
import tempfile
import threading
import time

import owned_worker
from app_transport import Client
from fixtures import build, waiting  # noqa: E402

BINARY = build.BIN / 'vendetta'
TUI = build.BIN / 'vendetta-tui'
APP = build.BIN / 'vendetta-app'
# How long a screen state may take to show.
SCREEN_MS = int(os.environ.get('VENDETTA_TEST_TMUX_CHATS_MS', '20000'))
# The chat list's columns, at the test's 160-column client.
LIST_WIDTH = 56

MARKDOWN = '''# Garden plan

- Water the tomatoes
- Prune the roses

```
make compost
```

| Bed | Crop |
|-----|------|
| North | Kale |
| South | Beans |
'''

# An omp stand-in: answers each message in its transcript at once ("Answered:
# TEXT", or MARKDOWN when the text asks for markdown), and writes a reply of its
# own when the test leaves one in `say-PID`.
FAKE = '''#!{python}
import ctypes, datetime, json, os, pathlib, sys, threading, time, tty
ctypes.CDLL(None).prctl(15, b"omp", 0, 0, 0)
temp = pathlib.Path({temp!r})
pid = os.getpid()
start = pathlib.Path(f"/proc/{{pid}}/stat").read_text().rsplit(")", 1)[1].split()[19]
session = "fake-" + str(pid)
hook_path = pathlib.Path({hooks!r}) / (str(pid) + ".json")
record = dict(provider="omp", pid=pid, process_start=start, session_id=session,
              state="idle", detail="Fixture ready", updated_ms=int(time.time() * 1000))
hook_path.with_suffix(".tmp").write_text(json.dumps(record))
hook_path.with_suffix(".tmp").replace(hook_path)
folder = pathlib.Path({sessions!r}) / "sessions" / "fake"
folder.mkdir(parents=True, exist_ok=True)
transcript = folder / ("2026-01-01T00-00-00_" + session + ".jsonl")
lock = threading.Lock()
turns = [0]
def now():
    return datetime.datetime.now(datetime.timezone.utc).isoformat().replace("+00:00", "Z")
def append(record):
    with lock:
        if not transcript.exists():
            with open(transcript, "a") as file:
                file.write(json.dumps(dict(type="session", version=3, id=session, timestamp=now(),
                                           cwd=os.getcwd())) + "\\n")
        with open(transcript, "a") as file:
            file.write(json.dumps(record) + "\\n")
def reply(text):
    turns[0] += 1
    append(dict(type="message", id=f"a{{turns[0]}}", timestamp=now(),
                message=dict(role="assistant", content=[dict(type="text", text=text)], stopReason="stop")))
def says():
    trigger = temp / ("say-" + str(pid))
    while True:
        if trigger.exists():
            text = trigger.read_text()
            trigger.unlink()
            reply(text)
        time.sleep(.05)
threading.Thread(target=says, daemon=True).start()
(temp / ("pid-" + os.path.basename(os.getcwd()))).write_text(str(pid))
tty.setraw(0)
os.write(1, b"\\x1b[2J\\x1b[?2004h\\x1b[HFIXTURE READY")
pending = b""
with open(temp / ("input-" + str(pid)), "ab", buffering=0) as log:
    while True:
        data = os.read(0, 4096)
        if not data:
            break
        log.write(data)
        pending += data
        while b"\\r" in pending:
            line, _, pending = pending.partition(b"\\r")
            text = line.replace(b"\\x1b[200~", b"").replace(b"\\x1b[201~", b"").decode(errors="replace").strip()
            if not text:
                continue
            turns[0] += 1
            append(dict(type="message", id=f"u{{turns[0]}}", timestamp=now(),
                        message=dict(role="user", content=[dict(type="text", text=text)])))
            reply({markdown!r} if "markdown" in text else "Answered: " + text)
'''


def wait(predicate, description, timeout_ms=SCREEN_MS):
    return waiting.wait(predicate, description, timeout_ms / 1000, every=.05)


class Pane:
    """A chooser in a window of the owned tmux server, read as tmux draws it."""

    def __init__(self, tmux, target, client):
        self.tmux, self.target, self.client = tmux, target, client

    def screen(self):
        self.client.drain()
        return subprocess.run([*self.tmux, 'capture-pane', '-p', '-t', self.target], capture_output=True,
                              text=True).stdout.replace(' ', ' ')

    def keys(self, *keys):
        subprocess.run([*self.tmux, 'send-keys', '-t', self.target, *keys], check=True)

    def type(self, text):
        subprocess.run([*self.tmux, 'send-keys', '-t', self.target, '-l', '--', text], check=True)

    def until(self, predicate, description, timeout_ms=SCREEN_MS):
        """The screen once `predicate` holds for it."""
        found = []

        def check():
            text = self.screen()
            if predicate(text):
                found.append(text)
                return True
            return False
        wait(check, lambda: f'{description}\n--- screen ---\n{self.screen()}', timeout_ms)
        return found[0]

    def shows(self, *words, description=None):
        return self.until(lambda text: all(word in text for word in words),
                          description or f'The screen never showed {words}')


def key(kind, *parts):
    """`vendetta:KIND:v1/<len>:<part>/…`, as vendetta-protocol serializes keys."""
    return f'vendetta:{kind}:v1' + ''.join(f'/{len(part.encode())}:{part}' for part in parts)


QUESTION_ID = '0123456789abcdef0123456789abcdef'


class StandIn:
    """A worker's control socket with one omp agent that asks a native question;
    every call is recorded."""

    def __init__(self, path):
        self.path = path
        self.lock = threading.Lock()
        self.calls = []
        self.errors = []
        self.asking = True
        self.subscribers = []
        self.server = socket.socket(socket.AF_UNIX)
        self.server.bind(str(path))
        self.server.listen()
        threading.Thread(target=self.accept, daemon=True).start()

    def agent(self):
        process = key('process', 'boot-q', 'omp', '4242', '9')
        return {'id': 'asker-1', 'provider': 'omp', 'title': 'Asker',
                'state': 'input' if self.asking else 'running', 'question_pending': self.asking,
                'pid': 4242, 'process_key': process,
                'conversation_key': key('conversation', 'boot-q', 'omp', '4242', '9', 'session-q'),
                'session_id': 'session-q', 'project': 'orchard', 'updated_ms': 1_700_000_000_000,
                'cwd': '/tmp/orchard', 'pane': '', 'window': '', 'tmux_session_id': '', 'sessions': [],
                'server_key': '', 'managed': True}

    def question(self):
        return {'id': QUESTION_ID, 'questions': [{
            'id': 'q1', 'question': 'Which tree first?', 'header': 'Planting',
            'options': [{'label': 'Apple'}, {'label': 'Pear'}, {'label': 'Plum'}], 'custom': False}]}

    def accept(self):
        while True:
            connection, _ = self.server.accept()
            threading.Thread(target=self.serve, args=(connection,), daemon=True).start()

    def emit(self, kind):
        with self.lock:
            for connection, counter in self.subscribers:
                counter[0] += 1
                frame = {'type': 'event', 'seq': counter[0], 'event': {'kind': kind}}
                with contextlib.suppress(OSError):
                    connection.sendall(json.dumps(frame).encode() + b'\n')

    def serve(self, connection):
        counter = [0]
        for line in connection.makefile(encoding='utf-8'):
            request = json.loads(line)
            method, params = request['method'], request.get('params') or {}
            with self.lock:
                self.calls.append((method, params))
            try:
                frame = {'type': 'response', 'id': request['id'],
                         'result': self.answer(method, params, connection, counter)}
            except LookupError as error:
                self.errors.append((method, str(error.args[0])))
                frame = {'type': 'response', 'id': request['id'], 'error': str(error.args[0])}
            with self.lock:
                connection.sendall(json.dumps(frame).encode() + b'\n')

    def answer(self, method, params, connection, counter):
        agent = self.agent()
        if method == 'hello':
            return {'protocol': 1, 'tmux_socket': ''}
        if method == 'subscribe':
            with self.lock:
                self.subscribers.append((connection, counter))
            return {}
        if method == 'list_agents':
            return {'agents': [agent]}
        if method == 'list_history':
            return {'entries': [dict(agent, id='history-1', exited=False, resumed=False, named=False)]}
        if method in ('read_agent_messages', 'prepare_agent_messages'):
            return {'id': params['id'], 'cursor': 'c0', 'supported': True, 'has_more': False,
                    'reset': False, 'untrusted': True, 'messages': []}
        if method == 'read_agent_progress':
            return {'id': params['id'], 'supported': False, 'cursor': '', 'text': '',
                    'turn_id': None, 'reset': False}
        if method == 'read_agent_todos':
            return {'id': params['id'], 'supported': False, 'todos': None}
        if method == 'read_agent_question':
            return {'id': params['id'], 'question': self.question() if self.asking else None,
                    'images_supported': False}
        if method == 'answer_agent_question':
            assert params['question_id'] == QUESTION_ID, params
            self.asking = False
            threading.Thread(target=self.emit, args=('agents',), daemon=True).start()
            return {'id': params['id'], 'submitted': True}
        if method == 'read_agent_approval':
            return {'id': params['id'], 'approval': None}
        if method == 'read_agent_dialog':
            return {'id': params['id'], 'dialog': None}
        if method == 'read_agent':
            return {'id': params['id'], 'untrusted': True, 'input_ready': True,
                    'input_blocked_reason': None, 'text': ''}
        if method in ('prompts', 'alerts'):
            return {method: []}
        if method == 'live':
            return {'activities': []}
        if method == 'ui_contributions':
            return {'version': 1, 'contributions': []}
        if method == 'deletions_list':
            return {'requests': []}
        if method == 'teams':
            return {'managers': []}
        if method == 'harnesses':
            return {'harnesses': [{'id': 'omp', 'name': 'OMP',
                                   'icon': {'glyph': '', 'fallback': 'OMP', 'color': '#89b4fa'},
                                   'capabilities': ['launch', 'transcripts', 'native_interaction',
                                                    'question_notes'],
                                   'efforts': [], 'launchable': True, 'running': True}]}
        if method == 'launch_options':
            return {'default_provider': 'omp', 'ephemeral_after_ms': 1_800_000,
                    'master_start': False, 'providers': [{'provider': 'omp'}]}
        if method == 'service_call':
            raise LookupError(f'service_unknown: no service {params.get("service")}')
        if method in ('report_health', 'report_shown', 'set_actions', 'set_services'):
            return {}
        raise LookupError(f'Unknown method {method}')

    def called(self, method):
        with self.lock:
            return [params for name, params in self.calls if name == method]


def hook(hooks, pid, state):
    """Rewrites an omp stand-in's status record, as its harness would."""
    start = Path(f'/proc/{pid}/stat').read_text().rsplit(')', 1)[1].split()[19]
    path = hooks / f'{pid}.json'
    record = dict(provider='omp', pid=pid, process_start=start, session_id=f'fake-{pid}', state=state,
                  detail='Fixture', updated_ms=int(time.time() * 1000))
    path.with_suffix('.tmp').write_text(json.dumps(record))
    path.with_suffix('.tmp').replace(path)


def main():
    for binary in (BINARY, TUI, APP):
        assert binary.is_file(), f'Build the test binaries first: {binary}'
    with tempfile.TemporaryDirectory(prefix='vt-tc-', dir='/tmp') as temporary, contextlib.ExitStack() as stack:
        temp = Path(temporary)
        sock = temp / 'tmux.sock'
        state = temp / 'state'
        hooks = state / 'vendetta'
        hooks.mkdir(parents=True)
        hooks.chmod(0o700)
        fixtures = temp / 'fixtures'
        fixtures.mkdir()
        sessions = temp / 'omp'
        bin_dir = temp / 'bin'
        bin_dir.mkdir()
        fake = bin_dir / 'omp'
        fake.write_text(FAKE.format(python=sys.executable, temp=str(fixtures), hooks=str(hooks),
                                    sessions=str(sessions), markdown=MARKDOWN))
        fake.chmod(0o755)
        env = {k: v for k, v in os.environ.items() if not k.startswith(('TMUX', 'VENDETTA'))}
        env.update({'TERM': 'xterm-256color', 'XDG_STATE_HOME': str(state),
                    'XDG_CONFIG_HOME': str(temp / 'config'), 'XDG_DATA_HOME': str(temp / 'data'),
                    'PI_CODING_AGENT_DIR': str(sessions),
                    'PATH': str(bin_dir) + os.pathsep + os.environ['PATH']})
        port = waiting.free_port()
        config = temp / 'config.toml'
        config.write_text('icons = "text"\n' + owned_worker.tmux_table(sock)
                          + f'[plugins.app]\nlisten = "127.0.0.1:{port}"\n'
                          f'public_url = "wss://app.example.invalid:{port}/v1"\n')
        env['VENDETTA_CONFIG'] = str(config)
        tmux = ['tmux', '-S', str(sock)]
        home = temp / 'home'
        home.mkdir()
        subprocess.run([*tmux, '-f', '/dev/null', 'new-session', '-d', '-s', 'home', '-c', str(home),
                        'sleep 900'], env=env, check=True)
        stack.callback(lambda: subprocess.run([*tmux, 'kill-server'], env=env, capture_output=True))
        log = temp / 'worker.log'
        stack.enter_context(owned_worker.worker(BINARY, sock, config, env, log))
        rpc = owned_worker.Control(env, 'tmux-chats')

        def worker_log():
            return log.read_text(errors='replace')[-4000:]

        # Two omp stand-ins: one in the garden project, one in Chats.
        garden = owned_worker.git_repo(temp / 'garden')
        started = {}
        for name, extra in (('Planner', ['--cwd', str(garden)]), ('Errands', [])):
            created = subprocess.run([str(BINARY), 'agent', 'create', '--provider', 'omp', *extra],
                                     env=env, capture_output=True, text=True, timeout=90)
            assert created.returncode == 0, (created.stdout, created.stderr, worker_log())
            pane = json.loads(created.stdout)['pane']
            agent = wait(lambda: next((a for a in rpc.call('list_agents')['agents']
                                       if a['pane'] == pane and a['session_id']), None),
                         lambda: f'{name} was not listed: {rpc.call("list_agents")} {worker_log()}')
            renamed = subprocess.run([str(BINARY), 'agent', 'rename', agent['conversation_key'], name],
                                     env=env, capture_output=True, text=True, timeout=60)
            assert renamed.returncode == 0, (renamed.stdout, renamed.stderr)
            started[name] = wait(lambda: next((a for a in rpc.call('list_agents')['agents']
                                               if a['pane'] == pane and a['title'] == name), None),
                                 f'{name} kept its old title')
        planner, errands = started['Planner'], started['Errands']
        assert errands['project'] == owned_worker.CHATS, errands

        # The owner's terminal: a client shows the chooser's window.
        client = stack.enter_context(owned_worker.attach(sock, 'home', env, width=160, height=44))
        chooser = subprocess.run([*tmux, 'new-window', '-P', '-F', '#{pane_id}', '-t', 'home:', '-n', 'chooser',
                                  shlex.join([str(TUI), '--socket', str(sock), '--config', str(config)])],
                                 env=env, capture_output=True, text=True, check=True).stdout.strip()
        pane = Pane(tmux, chooser, client)
        pane.shows('VENDETTA', description='The chooser did not draw its switcher')

        # Ctrl+g: Chats pairs with the app plugin through the worker, once.
        pane.keys('C-g')
        listed = pane.shows('Planner', 'Errands', 'garden', 'Chats',
                            description='Chats did not list both agents under their groups')
        device = state / 'vendetta' / 'tui-app.json'
        wait(device.exists, 'The chooser kept no pairing')
        assert stat.S_IMODE(device.stat().st_mode) == 0o600, oct(device.stat().st_mode)
        kept = json.loads(device.read_text())
        assert kept['token'] and kept['url'] == f'ws://127.0.0.1:{port}/v1', kept
        devices = json.loads((state / 'vendetta/notifications/app-devices.json').read_text())['devices']
        assert [d['name'] for d in devices if d['name'].startswith('Terminal on ')], devices
        lines = listed.splitlines()
        group = next(i for i, line in enumerate(lines) if re.search(r'\bgarden\b', line) and 'Planner' not in line)
        assert any('Planner' in line for line in lines[group + 1:group + 4]), listed
        chats = next(i for i, line in enumerate(lines) if re.search(r'\bChats\b', line) and 'Errands' not in line
                     and 'VENDETTA' not in line)
        assert any('Errands' in line for line in lines[chats + 1:chats + 4]), listed
        print('PASS Ctrl+g pairs through the worker as "Terminal on HOST", keeps the token 0600, '
              'and lists the project\'s and Chats\' agents under their groups')

        # Open the Planner by its row digit.
        digit = next(re.search(r'\b(\d)\b', line).group(1) for line in lines
                     if 'Planner' in line and re.search(r'\b\d\b', line))
        pane.keys(digit)
        opened = pane.until(lambda text: re.search(r'Planner\s+Ready', text) and 'Enter to write a message' in text,
                            'Opening the row did not open the Planner\'s chat')
        hint = next(line for line in opened.splitlines() if 'Enter to write a message' in line)
        assert hint.rstrip().endswith('Enter to write a message'), f'The hint line kept other text: {hint!r}'

        # A message typed and sent reaches the agent once; the Markdown reply draws.
        pane.keys('Enter')
        pane.type('markdown please')
        pane.shows('markdown please', description='The composer did not show the typed text')
        pane.keys('Enter')
        inputs = fixtures / f'input-{planner["pid"]}'
        wait(lambda: inputs.exists() and b'markdown please' in inputs.read_bytes(),
             lambda: f'The agent did not get the message: {worker_log()}')
        drawn = pane.shows('Garden plan', 'Water the tomatoes', 'make compost', 'North', 'Kale',
                           description='The Markdown reply was not drawn')
        assert re.search(r'[•·\-] Water the tomatoes', drawn), drawn
        assert any(ch in drawn for ch in '┌╭') and '│' in drawn, f'No boxes for code or table:\n{drawn}'
        table = [line for line in drawn.splitlines() if 'North' in line]
        assert table and '│' in table[0], drawn
        assert '| North |' not in drawn, f'The table was left as Markdown source:\n{drawn}'
        receipts = pane.until(lambda text: re.search(r'markdown please', text)
                              and re.search(r'(Read|✓✓|✓)', text), 'The owner bubble showed no receipt')
        assert inputs.read_bytes().count(b'markdown please') == 1, inputs.read_bytes()
        assert receipts.count('markdown please') >= 1
        print('PASS a typed message reaches the agent once, its bubble shows a receipt, '
              'and the Markdown reply draws its heading, list, code block, and table')

        # Live: the agent goes Working, then a reply arrives with no key pressed.
        hook(hooks, planner['pid'], 'running')
        pane.until(lambda text: sum('Working' in line for line in text.splitlines()) >= 2,
                   'The row and header did not both show Working')
        (fixtures / f'say-{planner["pid"]}').write_text('Seedlings are in.')
        hook(hooks, planner['pid'], 'idle')
        pane.shows('Seedlings are in.', description='A new reply was not drawn without input')
        pane.until(lambda text: 'Working' not in text, 'Working stayed after the turn ended')
        # Read as it arrived, while the owner was in the message box of the open chat.
        pane.until(lambda text: any(re.match(r'^\s*\d \S Planner\s*$', line[:LIST_WIDTH])
                                    for line in text.splitlines()),
                   'The open chat\'s row kept an unread count')
        print('PASS the row and header follow the agent going Working, and a new reply draws without input')

        pane.keys('Escape')
        pane.until(lambda text: 'Keyboard shortcuts' not in text, 'unexpected help')
        pane.keys('?')
        pane.shows('Keyboard shortcuts', description='? did not show the shortcuts')
        pane.keys('Escape')
        pane.until(lambda text: 'Keyboard shortcuts' not in text, 'Esc did not close the shortcuts')
        pane.keys('C-g')
        pane.until(lambda text: 'Projects' in text and 'Keyboard shortcuts' not in text
                   and 'Garden plan' not in text, 'Ctrl+g did not go back to the switcher')
        print('PASS ? shows the shortcuts and Ctrl+g goes back to the switcher')
        pane.keys('q')
        assert inputs.read_bytes().count(b'markdown please') == 1, 'The message went to the agent again'

        # A question from a stand-in worker behind a real app plugin.
        question_root = temp / 'question'
        app_env = dict(env)
        for variable in ('XDG_STATE_HOME', 'XDG_CONFIG_HOME', 'XDG_CACHE_HOME', 'XDG_DATA_HOME'):
            directory = question_root / variable.lower()
            directory.mkdir(parents=True, mode=0o700)
            app_env[variable] = str(directory)
        app_port = waiting.free_port()
        app_config = question_root / 'config.toml'
        app_config.write_text(f'[plugins.app]\nlisten = "127.0.0.1:{app_port}"\n'
                              f'public_url = "wss://q.example.invalid:{app_port}/v1"\n')
        app_env['VENDETTA_CONFIG'] = str(app_config)
        stand_in = StandIn(question_root / 'control.sock')
        app_env['VENDETTA_CONTROL_SOCKET'] = str(stand_in.path)
        app_log = (question_root / 'plugin.log').open('w')
        plugin = subprocess.Popen([str(APP)], env=app_env, stdin=subprocess.PIPE, stdout=app_log,
                                  stderr=subprocess.STDOUT)

        def stop_plugin():
            plugin.stdin.close()
            try:
                plugin.wait(timeout=30)
            except subprocess.TimeoutExpired:
                plugin.kill()
            app_log.close()
        stack.callback(stop_plugin)
        try:
            pairing = subprocess.run([str(APP), 'pair'], env=app_env, capture_output=True, text=True,
                                     timeout=20, check=True).stdout
            code = re.search(r'Pairing code: ([A-Z0-9-]+)', pairing).group(1)
            device = wait(lambda: connect(app_port), 'The stand-in\'s app did not listen')
            device.send({'type': 'pair', 'code': code, 'device_name': 'Question test'})
            token = device.until(lambda f: f['type'] == 'paired', 'paired')['token']
            device.close()
            second = subprocess.run(
                [*tmux, 'new-window', '-P', '-F', '#{pane_id}', '-t', 'home:', '-n', 'asker',
                 '-e', f'VENDETTA_TUI_APP_URL=ws://127.0.0.1:{app_port}/v1', '-e', f'VENDETTA_TUI_APP_TOKEN={token}',
                 shlex.join([str(TUI), '--socket', str(sock), '--config', str(config), '--chats'])],
                env=env, capture_output=True, text=True, check=True).stdout.strip()
            asker = Pane(tmux, second, client)
            listed = asker.shows('Asker', 'orchard', description='Chats did not list the asking agent')
            digit = next(re.search(r'\b(\d)\b', line).group(1) for line in listed.splitlines()
                         if 'Asker' in line and re.search(r'\b\d\b', line))
            asker.keys(digit)
            card = asker.shows('Which tree first?', 'Apple', 'Pear', 'Plum',
                               description='The question card did not show its options')
            pear = next(re.search(r'(\d)\D*Pear', line).group(1) for line in card.splitlines()
                        if re.search(r'\d\D*Pear', line))
            asker.keys(pear)
            wait(lambda: stand_in.called('answer_agent_question'),
                 lambda: f'No answer reached the worker: {stand_in.errors[-10:]}')
            answers = stand_in.called('answer_agent_question')
            assert len(answers) == 1, answers
            chosen = answers[0]['answers']
            assert [a['selected_options'] for a in chosen] == [['Pear']], chosen
            asker.until(lambda text: 'Answered' in text and re.search(r'→ Pear', text) and 'Plum' not in text,
                        'The card did not resolve to its answer')
            print('PASS a question card shows its options, a digit answers it once with that choice, '
                  'and the card resolves')
            asker.keys('q')
        except BaseException:
            app_log.flush()
            print((question_root / 'plugin.log').read_text()[-4000:])
            print('stand-in errors:', stand_in.errors[-10:])
            raise
        rpc.close()
    print('tmux chats passed')


def connect(port):
    try:
        return Client(port)
    except OSError:
        return None


if __name__ == '__main__':
    main()
