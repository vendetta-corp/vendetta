#!/usr/bin/env python3
"""A Claude Edit becomes live edits on the app wire, and none reach a connection that turned them off.

Uses an owned tmux server, an owned worker with the real app plugin, an isolated
CLAUDE_CONFIG_DIR with the Mod installed, and a synthetic loopback model that
reads a file, edits it, and answers. Two app connections watch the turn: one
with live diffs on (the default), one whose hello says `live_diffs: false`. The
first sees the Edit's diff on its running message and the edit's status settle
to `applied`; the second sees no `edits` in any frame. The `live_diffs`
request on the second is accepted. Nothing of an edit is stored but in the message log, which may
hold what a tool was given (AGENTS.md): there the Edit call's own row alone has the edited text, in its
input, and no other state file does.
"""
import json
import os
from pathlib import Path
import re
import shutil
import sqlite3
import subprocess
import sys
import tempfile
import threading

sys.path.insert(0, str(Path(__file__).resolve().parent))
import owned_worker  # noqa: E402
from app_transport import Client, free_port  # noqa: E402
from claude_background import Control  # noqa: E402
from fixtures import anthropic_model, build, git_env, tmux_end  # noqa: E402
from fixtures.waiting import wait  # noqa: E402

BINARY = build.BIN / 'vendetta'
KEY = 'sk-ant-api03-' + 'x' * 80
OPEN = 'SYNTHETIC LIVE DIFFS FIRST PROMPT'
PROMPT = 'SYNTHETIC LIVE DIFFS EDIT PROMPT'
OLD, NEW = 'old_value_sentinel = 1', 'new_value_sentinel = 2'
DONE = 'SYNTHETIC EDIT FINISHED'
MARK = '\ufdd1'


def logged(state):
    """The message log's database files, and its rows, once it has the whole turn. The worker holds
    the database for itself, so a copy is read; one cut mid-write is none yet."""
    files = [path for path in (state / 'vendetta/log').glob('log.db*') if path.is_file()]
    with tempfile.TemporaryDirectory(prefix='vt-ld-log-') as copy:
        for path in files:
            shutil.copy(path, copy)
        try:
            log = sqlite3.connect(Path(copy) / 'log.db')
            log.row_factory = sqlite3.Row
            rows = [dict(row) for row in log.execute('SELECT * FROM row')]
            log.close()
        except sqlite3.Error:
            return None
    return (files, rows) if any(row['kind'] == 'reply' and row['text'] == DONE for row in rows) else None


class Watcher:
    """Every frame a client receives, read on a thread of its own."""

    def __init__(self, client):
        self.client, self.frames, self.lock = client, [], threading.Lock()
        self.thread = threading.Thread(target=self.run, daemon=True)
        self.thread.start()

    def run(self):
        while True:
            try:
                frame = self.client.frame()
            except (OSError, EOFError, ValueError):
                return
            with self.lock:
                # A batch is kept whole, and each event in it too.
                self.frames.append(frame)
                if frame.get('type') == 'events':
                    self.frames.extend(frame['events'])

    def all(self):
        with self.lock:
            return list(self.frames)

    def edits(self):
        """Each edit seen, in arrival order, from messages, `edit` frames and progress deltas."""
        found = []

        def walk(value):
            if isinstance(value, dict):
                found.extend(value['edits']) if isinstance(value.get('edits'), list) else None
                for inner in value.values():
                    walk(inner)
            elif isinstance(value, list):
                for inner in value:
                    walk(inner)
        walk(self.all())
        return found


def main():
    if not shutil.which('claude'):
        print('SKIP claude is not installed')
        return
    root = Path(tempfile.mkdtemp(prefix='vt-ld-'))
    project = root / 'project'
    target = project / 'settings.py'

    release = threading.Event()

    def reply(text, request):
        if 'Write a title' in text or 'Write the title' in text:
            return 'Synthetic live diffs fixture'
        if PROMPT not in text:
            return 'ok'
        done = {block.get('tool_use_id') for message in request.get('messages', [])
                if isinstance(message.get('content'), list)
                for block in message['content'] if block.get('type') == 'tool_result'}
        if 'toolu_edit' in done:
            # The answer waits, so the turn is still running while the wire is read.
            return anthropic_model.held(DONE, release)
        if 'toolu_read' in done:
            return anthropic_model.tool('toolu_edit', 'Edit', {
                'file_path': str(target), 'old_string': OLD, 'new_string': NEW})
        return anthropic_model.tool('toolu_read', 'Read', {'file_path': str(target)})

    server = anthropic_model.serve(reply)
    socket = str(root / 'tmux.sock')
    control, clients = None, []
    try:
        config = root / 'claude-config'
        config.mkdir()
        (config / '.claude.json').write_text(json.dumps({
            'hasCompletedOnboarding': True, 'theme': 'dark', 'projects': {},
            'customApiKeyResponses': {'approved': [KEY[-20:]], 'rejected': []}}))
        subprocess.run(['git', 'init', '-q', str(project)], check=True, env=git_env.clean())
        target.write_text(f'before = 0\n{OLD}\nafter = 3\n')
        port = free_port()
        (root / 'config.toml').write_text(
            f'[plugins.terminal-tmux]\nsocket = {json.dumps(socket)}\n'
            f'[plugins.app]\nlisten = "127.0.0.1:{port}"\n'
            f'public_url = "wss://example.invalid:{port}/v1"\n')
        state = root / 'state'
        state.mkdir(mode=0o700)
        env = {key: value for key, value in os.environ.items()
               if not key.startswith(('CLAUDE', 'ANTHROPIC', 'TMUX'))}
        env.update(CLAUDE_CONFIG_DIR=str(config), ANTHROPIC_API_KEY=KEY,
                   ANTHROPIC_BASE_URL=server.base_url,
                   XDG_STATE_HOME=str(state), VENDETTA_CONFIG=str(root / 'config.toml'),
                   DISABLE_AUTOUPDATER='1', CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC='1')
        subprocess.run([str(BINARY.with_name('vendetta-harness-claude')), 'install'], check=True,
                       env=env, capture_output=True)
        projects = json.loads((config / '.claude.json').read_text())
        projects['projects'][str(project)] = {'hasTrustDialogAccepted': True}
        (config / '.claude.json').write_text(json.dumps(projects))

        def tmux(*args):
            return subprocess.run(['tmux', '-f', '/dev/null', '-S', socket, *args],
                                  capture_output=True, text=True, env=env).stdout

        tmux('new-session', '-d', '-s', 'diffs', '-x', '160', '-y', '45', '-c', str(project),
             'claude', '--permission-mode', 'acceptEdits')
        screen = lambda: tmux('capture-pane', '-p', '-t', 'diffs')
        wait(lambda: '❯' in screen(), lambda: f'Claude did not start:\n{screen()}')
        with owned_worker.worker(BINARY, socket, root / 'config.toml', env, root / 'worker.log'):
            control = Control(owned_worker.control_socket(env))

            def claude():
                return next((agent for agent in control.call('list_agents')['agents']
                             if agent['provider'] == 'claude'), None)

            agent = wait(lambda: (lambda a: a if a and a['state'] == 'idle' else None)(claude()),
                         lambda: f'Claude never became ready for Vendetta:\n{screen()}', timeout=60)
            assert control.call('send_message', {'id': agent['id'], 'text': OPEN}).get('submitted') is True
            agent = wait(lambda: (lambda a: a if a and a['state'] == 'idle' and a.get('conversation_key') else None)(claude()),
                         lambda: f'The first turn did not end:\n{screen()}', timeout=60)
            conversation = agent['conversation_key']

            plugin = BINARY.with_name('vendetta-app')
            pairing = wait(lambda: subprocess.run([str(plugin), 'pair'], env=env, capture_output=True,
                                                  text=True, timeout=20).stdout or None,
                           'the app plugin gave no pairing code', timeout=60)
            code = re.search(r'Pairing code: ([A-Z0-9-]+)', pairing).group(1)
            first = Client(port)
            first.send({'type': 'pair', 'code': code, 'device_name': 'Live diffs device'})
            token = first.until(lambda f: f['type'] == 'paired', 'paired')['token']
            first.close()

            def connect(**hello):
                client = Client(port)
                clients.append(client)
                client.send({'type': 'hello', 'token': token, **hello})
                client.until(lambda f: f['type'] == 'snapshot', 'snapshot')
                return client

            on, off = connect(), connect(live_diffs=False)
            seen = []

            def agents(client, action, args=None):
                request = f'r{len(seen)}'
                seen.append(request)
                client.send({'type': 'agents', 'request': request, 'action': action, 'args': args})
                return client.until(lambda f: f['type'] in ('agents_result', 'error')
                                    and request in (f.get('request'), f.get('id')), f'{action} reply')

            def chat_of():
                entries = agents(on, 'history')['value']['entries']
                return next((e.get('topic') for e in entries if e['conversation_key'] == conversation), None)
            chat = wait(chat_of, 'the agent got no app chat', timeout=60)
            watch_on, watch_off = Watcher(on), Watcher(off)

            receipt = control.call('send_message', {'id': agent['id'], 'text': PROMPT})
            assert receipt.get('submitted') is True, receipt
            wait(lambda: NEW in target.read_text(), lambda: f'Claude never edited the file:\n{screen()}', timeout=60)

            def latest(watch):
                held = {}
                for edit in watch.edits():
                    held[edit['key']] = edit
                return held
            applied = wait(lambda: next((e for e in latest(watch_on).values() if e['status'] == 'applied'), None),
                           lambda: f'No applied edit on the wire: {json.dumps(watch_on.all())[-3000:]}', timeout=30)

            wait(lambda: any(f.get('type') in ('message', 'progress', 'edit') for f in watch_off.all()),
                 'the off connection saw nothing of the turn', timeout=30)
            assert not watch_off.edits(), watch_off.edits()
            # The marks are the tool lines' keys: they reach every connection.
            assert MARK in json.dumps(watch_off.all(), ensure_ascii=False), 'no tool key reached the connection with live diffs off'
            print('PASS a connection with live diffs off gets no edits')

            # Turned on, the running turn's held edits arrive at once; turned off, no more do.
            off.send({'type': 'live_diffs', 'on': True})
            wait(lambda: any(e['status'] == 'applied' and e.get('files') for e in watch_off.edits()),
                 lambda: f'No held edits after turning them on: {json.dumps(watch_off.all())[-2000:]}', timeout=20)
            off.send({'type': 'live_diffs', 'on': False})
            off.send({'type': 'ping'})
            wait(lambda: any(f.get('type') == 'pong' for f in watch_off.all()), 'no pong', timeout=20)
            assert not any(f.get('type') == 'error' for f in watch_off.all()), watch_off.all()[-3:]
            after = len(watch_off.all())
            print('PASS turning live diffs on sends the held edits, and off again stops them')

            # A reply in the same burst as the preference follows it: no edits in `message_copy`.
            message_id = next(f['message']['id'] for f in watch_on.all()
                              if f.get('type') in ('message', 'edit') and f['message'].get('edits'))
            burst = connect()
            burst.send({'type': 'live_diffs', 'on': False})
            burst.send({'type': 'get_message', 'topic': chat, 'id': message_id})
            copy = burst.until(lambda f: f.get('type') == 'message_copy' and f.get('id') == message_id,
                               'the message copy')
            assert (copy.get('message') or {}).get('responses'), copy
            assert 'edits' not in json.dumps(copy), copy
            print('PASS a reply in the same burst as live_diffs off carries no edits')

            # Expanding a tool line asks for the call: its input and its result, read now.
            keys = dict(re.findall(r'\u23fa (\w+)\([^)\n]*\)' + MARK + r'(k[0-9a-f]+)' + MARK,
                                   json.dumps(watch_on.all(), ensure_ascii=False)))
            assert {'Read', 'Edit'} <= set(keys), keys
            details = {}

            def detail(client, key, topic=chat):
                request = f'd{len(details)}-{key}'
                client.send({'type': 'tool_detail', 'request': request, 'topic': topic, 'key': key})
                return client.until(lambda f: f.get('type') == 'tool_detail_result' and f.get('request') == request,
                                    'the tool detail')
            running = detail(burst, keys['Read'])['detail']
            assert running['name'] == 'Read' and running['status'] == 'ok', running
            assert str(target) in [field['text'] for field in running['input']], running
            assert 'before = 0' in running['output'] and not running.get('output_truncated'), running
            edit = detail(burst, keys['Edit'])['detail']
            assert edit['name'] == 'Edit' and edit['status'] == 'ok', edit
            assert {OLD, NEW} <= {field['text'] for field in edit['input']}, edit
            print('PASS a tool line expands to its input and its result while the turn runs')
            assert 'detail' not in detail(burst, 'knosuchcall'), 'an unknown key has a detail'
            assert 'detail' not in detail(burst, keys['Read'], topic=None), 'the root chat has a tool call'
            assert 'detail' not in detail(burst, keys['Read'], topic='t-nosuchchat')
            print('PASS an unknown call, the root chat, and an unknown chat have no detail')
            release.set()
            wait(lambda: (lambda a: a and a['state'] == 'idle')(claude()),
                 lambda: f'The turn did not end:\n{screen()}', timeout=60)

            again = detail(burst, keys['Read'])['detail']
            assert again and again['status'] == 'ok' and 'before = 0' in again['output'], again
            print('PASS a finished turn\'s tool line still expands')

            # The agent exits: its conversation is recorded, found by key as agent_info finds it,
            # on a connection that never listed the history.
            closed = control.call('close_agent', {'id': agent['id']})
            wait(lambda: not any(a.get('conversation_key') == conversation
                                 for a in control.call('list_agents', {})['agents']),
                 lambda: f'the agent did not exit: {closed} {control.call("list_agents", {})}', timeout=30)
            fresh = connect()
            recorded = detail(fresh, keys['Read'])['detail']
            assert recorded and 'before = 0' in recorded['output'], recorded
            print('PASS an exited conversation\'s tool line still expands, with no history listed first')

            ended = watch_off.all()[after:]
            assert not any('edits' in json.dumps(f) for f in ended), \
                'edits reached a connection that turned them off again'
            shown = [edit for edit in watch_on.edits() if edit['key'] == applied['key'] and edit.get('files')]
            assert shown, watch_on.edits()
            lines = [line for file in shown[-1]['files'] for line in file['lines']]
            assert f'-{OLD}' in lines and f'+{NEW}' in lines, lines
            assert shown[-1]['files'][0]['path'].endswith('settings.py'), shown[-1]
            assert (shown[-1]['files'][0]['added'], shown[-1]['files'][0]['removed']) == (1, 1), shown[-1]
            print('PASS an Edit shows its diff on the running message and settles to applied')

            kept, rows = wait(lambda: logged(state), 'the message log never had the whole turn', timeout=60)
            holding = [row for row in rows if any(NEW in str(value) for value in row.values())]
            assert [(row['kind'], row['text']) for row in holding] == [('tool', 'Edit')], holding
            data = json.loads(holding[0]['data'])
            assert data.pop('input')['new_string'] == NEW, holding
            assert NEW not in json.dumps(data), holding
            for path in state.rglob('*'):
                if path.is_file() and path not in kept:
                    assert NEW.encode() not in path.read_bytes() or path.name.endswith('.log'), \
                        f'edited text persisted in {path}'
            print("PASS no state file holds the edited text but the message log, as the Edit call's input")
    finally:
        release.set()
        for client in clients:
            client.close()
        if control:
            control.close()
        tmux_end.kill_server(['tmux', '-S', socket])
        server.shutdown()
        shutil.rmtree(root, ignore_errors=True)


if __name__ == '__main__':
    try:
        main()
    except AssertionError as error:
        print(f'FAIL {error}', file=sys.stderr)
        sys.exit(1)
