#!/usr/bin/env python3
"""A Telegram or Discord message is in the log before its plugin counts it as taken.

The real plugins, built as their unit tests so that their API address can be a stand-in's here, run
under an owned worker beside a real Claude Code with a synthetic model. The owner writes in the
Claude's chat on each platform, and in the main chat, whose first message starts the Master: messages
that the plugin claims, both killed before the worker has saved them; then more, while the plugins and
the worker are killed at random. Every message is in a transcript once, in the log as read under the one id
its platform's own gives it, and nobody is told that one was lost.

`chat_saved.py [SEED]`, after the itest build and the plugins' unit-test executables.
"""
import collections
import contextlib
import http.server
import itertools
import json
import os
from pathlib import Path
import random
import shlex
import shutil
import signal
import subprocess
import sys
import tempfile
import threading
import time
import urllib.parse
import uuid

SEED = int(sys.argv.pop(1)) if len(sys.argv) > 1 else random.randrange(10000)
sys.path.insert(0, str(Path(__file__).resolve().parent))
import owned_worker  # noqa: E402
import plugin_smoke  # noqa: E402
from claude_saved import BUILT, KEY, Model, children, heard, log_rows, remove, wait  # noqa: E402
from fixtures import git_env, tmux_end  # noqa: E402

TEST = 'tests::runs_as_the_plugin'
BOT, OWNER, GUILD, CATEGORY, CONTROL = '123', '42', '100', '150', '200'
TOKENS = {'telegram': f'{BOT}:' + 'x' * 35, 'discord': 'synthetic.bot.token'}
LATER = 5
# How often the worker may save a message before it can be stopped.
ATTEMPTS = 15
chance = random.Random(SEED)


class Slow(Model):
    """Answers only once what is to be killed was."""
    waits = 0

    def do_POST(self):
        time.sleep(self.waits)  # sleep-ok: how long a turn takes
        super().do_POST()


class Chat:
    """One platform's API: what it was told, and the owner's messages in the Claude's chat."""

    def __init__(self):
        self.lock = threading.RLock()
        self.next = 1000
        self.said = []
        self.sent = []
        self.thread = None
        handler = type('Handler', (http.server.BaseHTTPRequestHandler,), {
            'protocol_version': 'HTTP/1.1', 'log_message': lambda *_: None,
            **{f'do_{method}': lambda request: self.serve(request)
               for method in ('GET', 'POST', 'PATCH', 'PUT', 'DELETE')}})
        self.server = http.server.ThreadingHTTPServer(('127.0.0.1', 0), handler)
        self.server.daemon_threads = True
        self.server.handle_error = lambda *_: None
        threading.Thread(target=self.server.serve_forever, daemon=True).start()
        self.api = f'http://127.0.0.1:{self.server.server_address[1]}'

    def number(self):
        with self.lock:
            self.next += 1
            return self.next

    def serve(self, request):
        body = request.rfile.read(int(request.headers.get('content-length') or 0))
        with contextlib.suppress(ValueError):
            body = json.loads(body or b'{}')
        status, answer = self.answer(request.command, request.path, body if isinstance(body, dict) else {})
        data = json.dumps(answer).encode()
        request.send_response(status)
        request.send_header('content-type', 'application/json')
        request.send_header('content-length', str(len(data)))
        request.end_headers()
        request.wfile.write(data)


class Telegram(Chat):
    """Forgets an update once a poll asks for a later one, as Telegram does."""
    name, config = 'telegram', f'owner_id = {OWNER}\n'

    def write(self, text, main):
        with self.lock:
            number = self.number()
            topic = {} if main else {'message_thread_id': self.thread, 'is_topic_message': True}
            self.sent.append({'update_id': number, 'message': {
                'message_id': number, **topic, 'date': 1,
                'chat': {'id': int(OWNER), 'type': 'private'},
                'from': {'id': int(OWNER), 'is_bot': False}, 'text': text}})
            return f'telegram-{BOT}-{OWNER}-{number}'

    def answer(self, _, path, body):
        method = path.rsplit('/', 1)[-1]
        if method == 'getUpdates':
            offset, end = body.get('offset') or 0, time.monotonic() + 1
            while True:
                with self.lock:
                    self.sent = [update for update in self.sent if update['update_id'] >= offset]
                    given = self.sent[:100]
                if given or time.monotonic() > end:
                    return 200, {'ok': True, 'result': given}
                time.sleep(.05)
        result = True
        if method == 'getMe':
            result = {'id': int(BOT), 'is_bot': True, 'has_topics_enabled': True, 'username': 'saved_bot'}
        elif method == 'createForumTopic':
            thread = self.number()
            result = {'message_thread_id': thread, 'name': body['name']}
            self.thread = self.thread or thread
        elif method.startswith(('send', 'edit')) and method != 'sendChatAction':
            self.said.append(body.get('text') or '')
            result = {'message_id': body.get('message_id') or self.number(), 'chat': {'id': int(OWNER)},
                      'message_thread_id': body.get('message_thread_id')}
        return 200, {'ok': True, 'result': result}


class Discord(Chat):
    """Keeps every message, and gives none again unless it is read."""
    name = 'discord'
    config = (f'owner_id = "{OWNER}"\nguild_id = "{GUILD}"\ncategory_id = "{CATEGORY}"\n'
              f'channel_id = "{CONTROL}"\n')

    def __init__(self):
        rights = [{'id': GUILD, 'type': 0, 'allow': '0', 'deny': '1024'},
                  {'id': OWNER, 'type': 1, 'allow': '1024', 'deny': '0'},
                  {'id': BOT, 'type': 1, 'allow': '1024', 'deny': '0'}]
        self.channels = {
            CATEGORY: {'id': CATEGORY, 'guild_id': GUILD, 'type': 4, 'permission_overwrites': rights},
            CONTROL: {'id': CONTROL, 'guild_id': GUILD, 'type': 0, 'parent_id': CATEGORY,
                      'permission_overwrites': rights}}
        super().__init__()

    def message(self, channel, author, body):
        return {'id': str(self.number()), 'channel_id': channel, 'type': 0, 'content': '', 'attachments': [],
                'author': {'id': author, 'bot': author == BOT}, **body}

    def write(self, text, main):
        with self.lock:
            self.sent.append(self.message(CONTROL if main else self.thread, OWNER, {'content': text}))
            return 'discord-' + self.sent[-1]['id']

    def answer(self, verb, path, body):
        url = urllib.parse.urlsplit(path)
        parts, query = url.path.strip('/').split('/'), dict(urllib.parse.parse_qsl(url.query))
        with self.lock:
            if parts == ['users', '@me']:
                return 200, {'id': BOT, 'bot': True}
            if parts[0] == 'guilds' and parts[2:] == ['channels'] and verb == 'POST':
                channel = {**body, 'id': str(self.number()), 'guild_id': GUILD}
                self.channels[channel['id']] = channel
                if channel['type'] == 0:
                    self.thread = self.thread or channel['id']
                return 200, channel
            if parts[0] == 'guilds' and parts[2:] == ['channels']:
                return 200, list(self.channels.values()) if verb == 'GET' else {}
            if parts[0] != 'channels' or parts[1] not in self.channels:
                return 404, {}
            channel = parts[1]
            if len(parts) == 2:
                self.channels[channel].update(body)
                return 200, self.channels[channel]
            if parts[2:] == ['messages'] and verb == 'POST':
                self.said.append(json.dumps(body))
                self.sent.append(self.message(channel, BOT, body))
                return 200, self.sent[-1]
            if parts[2] != 'messages':
                return 204, {}
            here = [message for message in self.sent if message['channel_id'] == channel]
            if len(parts) == 4:
                message = next((message for message in here if message['id'] == parts[3]), None)
                if message and verb == 'PATCH':
                    message.update(body)
                return (200, message) if message else (404, {})
            if 'after' in query:
                here = [message for message in here if int(message['id']) > int(query['after'])]
                here = here[:int(query['limit'])]
            page = here[::-1][:int(query['limit'])]
        return 200, page


def executable(name):
    """The newest unit-test executable of the plugin `name`."""
    debug = plugin_smoke.ROOT / 'target/debug'
    found = [*debug.glob(f'deps/vendetta_{name}-*'),
             *debug.glob(f'build/vendetta-{name}/*/out/vendetta_{name}-*')]
    for path in sorted(found, key=lambda path: path.stat().st_mtime_ns, reverse=True):
        if not path.suffix and os.access(path, os.X_OK) and f'{TEST}: test' in subprocess.run(
                [str(path), '--list'], capture_output=True, text=True, timeout=15).stdout:
            return path
    raise AssertionError(f'Run cargo test -p vendetta-{name} --lib --locked --no-run first')


def main():
    if not shutil.which('claude'):
        print('SKIP claude is not installed')
        return
    print(f'seed {SEED}', flush=True)
    root = Path(tempfile.mkdtemp(prefix='vt-ch-')).resolve()
    model = http.server.ThreadingHTTPServer(('127.0.0.1', 0), Slow)
    model.handle_error = lambda *_: None
    threading.Thread(target=model.serve_forever, daemon=True).start()
    chats = [Telegram(), Discord()]
    socket = str(root / 'tmux.sock')
    workers = []
    try:
        binary = root / 'bin/vendetta'
        binary.parent.mkdir()
        for program in ('vendetta', 'vendetta-harness-claude', 'vendetta-terminal-tmux'):
            shutil.copy2(BUILT / program, binary.parent)
        table = owned_worker.tmux_table(socket) + '[master.start]\nharness = "claude"\n'
        for chat in chats:
            plugin = binary.with_name(f'vendetta-{chat.name}')
            command = shlex.join([str(executable(chat.name)), '--exact', TEST, '--ignored', '--nocapture'])
            plugin.write_text(f'#!/bin/sh\nexport VENDETTA_CHAT_SAVED_API={chat.api}\nexec {command}\n')
            plugin.chmod(0o755)
            table += f'[plugins.{chat.name}]\n{chat.config}token = {{ env = "CHAT_SAVED_{chat.name}" }}\n'
        (root / 'config.toml').write_text(table)
        config, project, state = root / 'claude-config', root / 'project', root / 'state'
        config.mkdir()
        state.mkdir(mode=0o700)
        (config / '.claude.json').write_text(json.dumps({
            'hasCompletedOnboarding': True, 'theme': 'dark',
            'projects': {str(folder): {'hasTrustDialogAccepted': True}
                         for folder in (project, root / 'd/vendetta/master')},
            'customApiKeyResponses': {'approved': [KEY[-20:]], 'rejected': []}}))
        (config / 'settings.json').write_text('{}')
        subprocess.run(['git', 'init', '-q', str(project)], check=True, env=git_env.clean())
        env = {key: value for key, value in os.environ.items()
               if not key.startswith(('CLAUDE', 'ANTHROPIC', 'TMUX'))}
        # Never override HOME; Claude's sessions and the Mod stay in the owned config.
        env.update(CLAUDE_CONFIG_DIR=str(config), ANTHROPIC_API_KEY=KEY,
                   ANTHROPIC_BASE_URL=f'http://127.0.0.1:{model.server_address[1]}',
                   XDG_STATE_HOME=str(state), VENDETTA_CONFIG=str(root / 'config.toml'),
                   DISABLE_AUTOUPDATER='1', CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC='1',
                   **{f'CHAT_SAVED_{name}': token for name, token in TOKENS.items()},
                   VENDETTA_TEST_DIRS='inherit',
                   VENDETTA_TEST_MESSAGE_LOG_FIRST_MS='1', VENDETTA_TEST_OWED_AGAIN_MS='500',
                   VENDETTA_TEST_ROUTER_REST_MS='500', VENDETTA_TEST_REPLY_HELD_MS='3000')
        for variable, name in (('XDG_DATA_HOME', 'd'), ('XDG_CACHE_HOME', 'k')):
            (root / name).mkdir(mode=0o700)
            env[variable] = str(root / name)
        subprocess.run([str(binary.with_name('vendetta-harness-claude')), 'install'], check=True, env=env,
                       capture_output=True)

        def tmux(*args):
            return subprocess.run(['tmux', '-f', '/dev/null', '-S', socket, *args],
                                  capture_output=True, text=True, env=env).stdout.strip()

        tmux('new-session', '-d', '-s', 'saved', '-x', '160', '-y', '50', '-c', str(project))
        pane = tmux('new-window', '-P', '-F', '#{pane_id}', '-t', 'saved', '-c', str(project), 'claude',
                    '--permission-mode', 'default', '--session-id', str(uuid.uuid4()))

        def shown():
            said = {chat.name: chat.said[-4:] for chat in chats}
            states = [json.loads(file.read_text())
                      for file in (state / 'vendetta/notifications').glob('messaging-*.json')]
            said['topics'] = [(state.get('owed'), topic) for state in states for topic in state.get('topics', ())]
            log = (root / 'worker.log').read_text(errors='replace')[-4000:]
            return f'{tmux("capture-pane", "-p", "-t", pane)}\n{said}\n{log}'

        def start_worker():
            owned = owned_worker.worker(binary, socket, root / 'config.toml', env, root / 'worker.log')
            workers.append((owned, owned.__enter__()))

        def plugins():
            return {chat.name: pid for pid, command in children(workers[-1][1].pid) for chat in chats
                    if f'vendetta_{chat.name}-' in command and TEST in command}

        def kill(pid):
            with contextlib.suppress(ProcessLookupError):
                os.kill(pid, signal.SIGKILL)

        def kill_all():
            """The worker first: it starts no plugin anew."""
            running = plugins()
            kill(workers[-1][1].pid)
            workers[-1][1].wait()
            for pid in running.values():
                kill(pid)

        wait(lambda: '❯' in tmux('capture-pane', '-p', '-t', pane), shown)
        start_worker()
        control = owned_worker.Control(env, 'chat-saved')

        def saving():
            return next((agent for agent in control.call('list_agents')['agents']
                         if agent['provider'] == 'claude' and agent.get('saves_messages')), None)
        # A conversation has its chats once something was said in it.
        control.call('send_message', {'id': wait(saving, shown)['id'], 'text': 'hello'})
        control.socket.close()
        written = {}

        def write(chat, main=False):
            number = len(written)
            written[chat.write(f'SAVEDMSG {number:04d}', main)] = number

        def rows():
            return {request: row for request, _, row, _ in log_rows(state, root / 'log-copy') or ()
                    if request in written}

        def settle():
            wait(lambda: collections.Counter(rows().values()) == {'read': len(written)},
                 lambda: f'{written}\n{rows()}\n{shown()}', timeout=90)

        def owed(chat):
            files = (state / 'vendetta/notifications').glob(f'messaging-{chat.name}-*.json')
            return {owed['request'] for file in files for owed in json.loads(file.read_text()).get('owed', ())}

        for chat in chats:
            # Discord's chat is read from its first look at it on.
            wait(lambda: chat.thread, shown)
            time.sleep(2)  # sleep-ok: nothing outside the plugin tells of that look
            for main in (False, True):
                write(chat, main)
                settle()

        for chat, main in itertools.product(chats, (False, True)):
            for attempt in range(ATTEMPTS):
                before = set(written)
                with chat.lock:
                    write(chat, main)
                    write(chat, main)
                new = set(written) - before
                # The plugin notes a message on disk just before it goes to the worker.
                wait(lambda: new & owed(chat), shown, step=.0002)
                os.kill(workers[-1][1].pid, signal.SIGSTOP)
                left = new & owed(chat) - set(rows())
                if left:
                    kill_all()
                    assert left - set(rows()), 'saved after all: this proves nothing'
                    start_worker()
                else:
                    # The worker was faster.
                    os.kill(workers[-1][1].pid, signal.SIGCONT)
                settle()
                if left:
                    print(f'{chat.name}{" main chat" * main}: killed between claim and save, '
                          f'all came (try {attempt + 1})', flush=True)
                    break
            else:
                raise AssertionError(f'{chat.name}: the worker saved every message before it was stopped')

        def posted():
            files = (state / 'vendetta/notifications').glob('messaging-*.json')
            topics = [topic for file in files for topic in json.loads(file.read_text())['topics']]
            return not any((topic['pending'] or {}).get('kind') == 'reply' for topic in topics)

        Slow.waits = 2
        for _ in range(LATER):
            # A chat takes no message while a reply it was killed with is uncertain, and says so.
            settle()
            count = -1
            while count != (count := sum(len(chat.said) for chat in chats)) or not posted():
                time.sleep(1)  # sleep-ok: until no reply came for that long
            for chat in chats:
                write(chat, chance.random() < .5)
            time.sleep(chance.choice((0, .05, .2, .6)))  # sleep-ok: a random moment to kill at
            target = chance.choice(('worker', *(chat.name for chat in chats)))
            if target == 'worker':
                kill_all()
                start_worker()
            elif target in (running := plugins()):
                kill(running[target])
        settle()
        lines = [line for file in config.glob('projects/*/*.jsonl') for line in file.read_text().splitlines()]
        control = owned_worker.Control(env, 'chat-saved')
        agents = control.call('list_agents')['agents']
        control.socket.close()
        masters = [agent for agent in agents if agent.get('master')]
        assert len(agents) == 2 and len(masters) == 1, f'another was started: {agents}'
        times = {number: len(ids) for number, ids in heard(lines).items()}
        assert times == {number: 1 for number in written.values()}, times
        for chat in chats:
            wrong = [said for said in chat.said if any(word in said for word in
                     ('interrupted', 'cut short', 'not sent', 'may not have arrived', 'end it again'))]
            assert not wrong, wrong
        print(f'PASS {len(written)} messages from two platforms, each read once', flush=True)
    finally:
        for owned, process in workers[-1:]:
            with contextlib.suppress(ProcessLookupError):
                os.kill(process.pid, signal.SIGCONT)
            with contextlib.suppress(Exception):
                owned.__exit__(None, None, None)
        tmux_end.kill_server(['tmux', '-S', socket])
        model.shutdown()
        for chat in chats:
            chat.server.shutdown()
        remove(root)


if __name__ == '__main__':
    main()
