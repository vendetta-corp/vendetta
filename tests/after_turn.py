#!/usr/bin/env python3
"""What the owner queues for after the turn waits over restarts and goes once, each in its own turn.

Real Claude Code with the Mod, which is given saved messages, and real OpenCode 2, which gets them the
ordinary way, on an owned tmux server and worker with the app plugin, their folders owned too, with
synthetic models on loopback. For each:

- A paired device queues two messages while a turn runs. The app plugin is killed, then the worker:
  both still wait, in order, and neither has reached the agent.
- The turn over, each goes once, in a turn of its own, and the queue is empty.
- One queued before the agent is stopped stays, paused.

After cargo build --profile itest --locked:
    tests/slot --integration python3 tests/after_turn.py
"""
import contextlib
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import signal
import subprocess
import tempfile
import threading

import owned_worker
from app_transport import Client, free_port
from fixtures import anthropic_model, build, openai_model, procs, tmux_end, waiting

KEY = 'sk-ant-api03-' + 'x' * 80
NOWHERE = 'http://127.0.0.1:9'
WORDS = re.compile(r'(?:HOLD|AFTER|STAYS) \w+ \w+')


def said(content):
    """The words of one message of a request."""
    return content if isinstance(content, str) else ' '.join(part.get('text', '') for part in content or ())


class Turns:
    """The turns a model was asked for: the marked words new in each. One that says HOLD ends once `over`."""

    def __init__(self):
        self.asked, self.known, self.over = [], set(), threading.Event()

    def take(self, messages):
        texts = [text for each in messages if each['role'] == 'user' for text in WORDS.findall(said(each['content']))]
        new = [text for text in dict.fromkeys(texts) if text not in self.known]
        self.known.update(new)
        if new:
            self.asked.append(new)
        return any('HOLD' in text for text in new)

    def claude(self, _body, request):
        # A title is asked for beside the turn, without tools.
        held = request.get('tools') and self.take(request['messages'])
        return anthropic_model.held('ok', self.over) if held else 'ok'

    def opencode(self, request):
        if not request.get('tools'):
            return openai_model.text('Fixture title')
        if self.take(request['messages']):
            self.over.wait(120)
        return openai_model.text('ok')


def wait(predicate, description, timeout=60):
    return waiting.wait(predicate, description, timeout, every=.1)


def opencode():
    program = shutil.which('opencode')
    version = program and subprocess.run([program, '--version'], capture_output=True, text=True, timeout=60).stdout
    return program if version and re.search(r'(^|\s)v?2\.', version) else None


class World:
    def __init__(self, root):
        self.root, self.port, self.token = root, free_port(), None
        self.socket = str(root / 'tmux.sock')
        self.turns = {'claude': Turns(), 'opencode': Turns()}
        for name in ('claude', 'opencode', 's', 'data', 'cache', 'home', 'bin', 'xdg'):
            (root / name).mkdir(mode=0o700)
        self.project = owned_worker.git_repo(root / 'project')
        self.env = {key: value for key, value in os.environ.items()
                    if not key.startswith(('TMUX', 'CLAUDE', 'ANTHROPIC', 'OPENCODE', 'VENDETTA_CHAT', 'VENDETTA_LOGIN'))
                    and not key.lower().endswith('_proxy')}
        messages = anthropic_model.serve(self.turns['claude'].claude)
        completions = openai_model.serve(self.turns['opencode'].opencode)
        # The agent leaves in the middle of a turn here.
        completions.handle_error = lambda *_: None
        # Never override HOME: both harnesses take owned folders by variables of their own.
        self.env.update(
            CLAUDE_CONFIG_DIR=str(root / 'claude'), ANTHROPIC_API_KEY=KEY, ANTHROPIC_BASE_URL=messages.base_url,
            DISABLE_AUTOUPDATER='1', CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC='1',
            OPENCODE_CONFIG_DIR=str(root / 'opencode'), OPENCODE_TEST_HOME=str(root / 'home'),
            OPENCODE_DISABLE_AUTOUPDATE='1', OPENCODE_DISABLE_MODELS_FETCH='1', HTTP_PROXY=NOWHERE,
            HTTPS_PROXY=NOWHERE, NO_PROXY='127.0.0.1,localhost', XDG_CONFIG_HOME=str(root / 'xdg'),
            XDG_STATE_HOME=str(root / 's'), XDG_DATA_HOME=str(root / 'data'), XDG_CACHE_HOME=str(root / 'cache'),
            VENDETTA_CONFIG=str(root / 'config.toml'), VENDETTA_TEST_MESSAGE_LOG_FIRST_MS='1',
            VENDETTA_TEST_LOG_ROOM='1', TERM='xterm-256color',
            PATH=f'{root / "bin"}{os.pathsep}{os.environ["PATH"]}')
        (root / 'claude/.claude.json').write_text(json.dumps({
            'hasCompletedOnboarding': True, 'theme': 'dark',
            'projects': {str(self.project): {'hasTrustDialogAccepted': True}},
            'customApiKeyResponses': {'approved': [KEY[-20:]], 'rejected': []}}))
        (root / 'claude/settings.json').write_text('{}')
        (root / 'opencode/opencode.json').write_text(json.dumps({
            'autoupdate': False, 'share': 'disabled', 'model': 'fixture/m', 'small_model': 'fixture/m',
            'provider': {'fixture': {
                'npm': '@ai-sdk/openai-compatible', 'name': 'Fixture',
                'options': {'baseURL': completions.base_url, 'apiKey': 'none'},
                'models': {'m': {'name': 'M', 'tool_call': True, 'limit': {'context': 100000, 'output': 4000}}}}}}))
        (root / 'config.toml').write_text(
            owned_worker.tmux_table(self.socket) + f'[plugins.app]\nlisten = "127.0.0.1:{self.port}"\n'
            f'public_url = "wss://example.invalid:{self.port}/v1"\n')
        self.hosts = []

    def start_worker(self):
        host = owned_worker.worker(build.BIN / 'vendetta', self.socket, self.root / 'config.toml', self.env,
                                   self.root / 'worker.log')
        self.hosts.append((host, host.__enter__()))

    def install(self, harness):
        subprocess.run([str(build.BIN / f'vendetta-harness-{harness}'), 'install'], env=self.env, check=True,
                       capture_output=True, timeout=60)

    def tmux(self, *arguments):
        return subprocess.run(['tmux', '-f', '/dev/null', '-S', self.socket, *arguments], env=self.env,
                              capture_output=True, text=True).stdout.strip()

    def agent(self, provider):
        """As listed now, by a worker that may just have started; empty when it isn't."""
        with contextlib.suppress(AssertionError, OSError, ValueError, KeyError):
            control = owned_worker.Control(self.env, 'after-turn')
            with contextlib.closing(control):
                listed = control.call('list_agents')['agents']
            return next((agent for agent in listed if agent['provider'] == provider), {})
        return {}

    def call(self, method, provider, **arguments):
        """`method` on the agent of `provider`, whose handle is this connection's."""
        control = owned_worker.Control(self.env, 'after-turn')
        with contextlib.closing(control):
            listed = control.call('list_agents')['agents']
            handle = next(agent['id'] for agent in listed if agent['provider'] == provider)
            return control.call(method, {'id': handle, **arguments})

    def pair(self):
        ran = wait(lambda: (lambda ran: ran.returncode == 0 and ran)(subprocess.run(
            [str(build.BIN / 'vendetta-app'), 'pair'], env=self.env, capture_output=True, text=True, timeout=20)),
            'The app gave no pairing code')
        client = wait(self.connected, 'The app does not listen')
        client.send({'type': 'pair', 'device_name': 'Owned test device',
                     'code': re.search(r'Pairing code: ([A-Z0-9-]+)', ran.stdout).group(1)})
        self.token = client.until(lambda frame: frame['type'] == 'paired', 'paired')['token']

    def connected(self):
        with contextlib.suppress(OSError):
            return Client(self.port)

    def snapshot(self):
        """A device's view on a connection of its own, or none while nothing answers."""
        with contextlib.suppress(OSError, EOFError, ValueError, AssertionError):
            client = Client(self.port)
            client.send({'type': 'hello', 'token': self.token})
            return client, client.until(lambda frame: frame['type'] == 'snapshot', 'snapshot')
        return None, None

    def queue(self, topic):
        """What the app shows of the chat's queue: its words in order and whether it is paused."""
        client, snapshot = self.snapshot()
        if not client:
            return None
        client.sock.close()
        queue = next((queue for queue in snapshot['queues'] if queue['topic'] == topic), None)
        return ([item['text'] for item in queue['items']], queue['paused']) if queue else ([], False)

    def queues(self, topic, text):
        client, _ = self.snapshot()
        client.send({'type': 'queue', 'request': hashlib.sha256(text.encode()).hexdigest()[:16], 'topic': topic,
                     'action': 'add', 'text': text})
        result = client.until(lambda frame: frame['type'] == 'queue_result', 'queue_result')
        client.sock.close()
        assert result['ok'], result

    def kill_plugin(self):
        worker = self.hosts[-1][1].pid
        app = [pid for pid, words in procs.listed()
               if words and words[0].endswith('vendetta-app') and self.is_under(pid, worker)]
        assert app, 'The app plugin does not run'
        for pid in app:
            os.kill(pid, signal.SIGKILL)

    @staticmethod
    def is_under(pid, parent):
        above = subprocess.run(['ps', '-o', 'ppid=', '-p', str(pid)], capture_output=True, text=True).stdout.strip()
        return above == str(parent)

    def kill_worker(self):
        process = self.hosts[-1][1]
        process.kill()
        process.wait()
        self.start_worker()

    def told(self):
        return (self.root / 'worker.log').read_text()[-3000:]


def check(world, provider):
    turns = world.turns[provider]
    screen = lambda: f'{world.agent(provider)}\n{world.tmux("capture-pane", "-p", "-t", provider)}\n{world.told()}'
    ready = lambda: (agent := world.agent(provider)).get('state') in ('idle', 'input') and agent
    wait(ready, lambda: f'{provider} is not ready: {screen()}')
    held, first, second, stays = (f'{word} {provider} {n}' for word, n in
                                  (('HOLD', 'one'), ('AFTER', 'one'), ('AFTER', 'two'), ('STAYS', 'one')))
    sent = world.call('send_message', provider, text=held)
    assert sent.get('submitted'), sent
    wait(lambda: turns.asked == [[held]], lambda: f'No turn runs: {turns.asked} {sent} {screen()}')
    agent = wait(lambda: (agent := world.agent(provider)).get('state') == 'running' and agent, screen)
    hashed = hashlib.sha256(agent['conversation_key'].encode()).hexdigest()[:32]

    def chat():
        client, snapshot = world.snapshot()
        if client:
            client.sock.close()
        topics = snapshot['topics'] if snapshot else ()
        return next((topic['id'] for topic in topics if topic.get('conversation') == hashed), None)
    topic = wait(chat, lambda: f'The app has no chat of {provider}')
    for text in (first, second):
        world.queues(topic, text)
    waits = ([first, second], False)
    wait(lambda: world.queue(topic) == waits, lambda: f'{world.queue(topic)}')
    world.kill_plugin()
    wait(lambda: world.queue(topic) == waits, lambda: f'After the plugin: {world.queue(topic)} {world.told()}')
    world.kill_worker()
    wait(lambda: world.queue(topic) == waits, lambda: f'After the worker: {world.queue(topic)} {world.told()}')
    wait(lambda: world.agent(provider).get('state') == 'running', screen)
    assert turns.asked == [[held]], turns.asked
    print(f'PASS {provider}: what was queued waits over a restart of the app plugin and of the worker', flush=True)

    turns.over.set()
    wait(lambda: turns.asked == [[held], [first], [second]], lambda: f'{turns.asked} {screen()}', 120)
    wait(lambda: world.queue(topic) == ([], False), lambda: f'{world.queue(topic)}')
    print(f'PASS {provider}: each goes once, in a turn of its own', flush=True)

    wait(ready, screen)
    turns.over.clear()
    world.call('send_message', provider, text=held.replace('one', 'two'))
    wait(lambda: len(turns.asked) == 4, lambda: f'{turns.asked} {screen()}')
    world.queues(topic, stays)
    world.call('close_agent', provider)
    wait(lambda: world.queue(topic) == ([stays], True), lambda: f'{world.queue(topic)} {world.told()}')
    turns.over.set()
    assert len(turns.asked) == 4, turns.asked
    print(f'PASS {provider}: one queued before a Stop stays, paused', flush=True)


def main():
    programs = {'claude': shutil.which('claude'), 'opencode': opencode()}
    providers = [provider for provider, program in programs.items() if program]
    for provider in programs.keys() - set(providers):
        print(f'SKIP {provider} is not installed')
    if not providers:
        return
    # A Mac's /tmp is a link, and a private channel lies in no linked folder.
    root = Path(tempfile.mkdtemp(prefix='vt-at-')).resolve()
    world = World(root)
    try:
        for provider in providers:
            os.symlink(programs[provider], root / 'bin' / provider)
            world.install(provider)
        if 'opencode' in providers:
            # Its server listens on one fixed port for the whole user, unless told another.
            subprocess.run(['opencode', 'service', 'set', 'port', str(free_port())], env=world.env, check=True,
                           capture_output=True, timeout=60)
        starts = {'claude': ['claude', '--permission-mode', 'default'], 'opencode': ['opencode']}
        for provider in providers:
            world.tmux('new-session', '-d', '-s', provider, '-x', '140', '-y', '40', '-c', str(world.project),
                       *starts[provider])
        world.start_worker()
        world.pair()
        for provider in providers:
            check(world, provider)
    finally:
        for turns in world.turns.values():
            turns.over.set()
        for host, process in world.hosts:
            if process.poll() is None:
                host.__exit__(None, None, None)
        tmux_end.kill_server(['tmux', '-S', world.socket], world.env)
        if 'opencode' in providers:
            subprocess.run(['opencode', 'service', 'stop'], env=world.env, capture_output=True, timeout=60)
        shutil.rmtree(root, ignore_errors=True)


if __name__ == '__main__':
    main()
