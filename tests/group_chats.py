#!/usr/bin/env python3
"""Group chats end to end: real workers, a coordinator, their app plugins and real Claude Code.

As the owner would, from a paired device alone: a group of a headless Claude and one in a terminal on one
worker; whom a message asks and what each reads; agents that ask each other, held after 6, and Stop; a
member's approval and question; a picture, which a Claude without a terminal reads unasked, and the file
beside it not; the worker killed in a turn. Then the worker joins a coordinator
with the group, a member of a second worker comes in, and the coordinator goes away in a turn. A member
ends, is cleared, moves and is deleted. Then what lists and pushes say, the switch off and on, and a person whom
the owner adds and removes, by their link alone.

The model is a stand-in that does what it is asked (`DOES …`) and says which words its prompt had. Every
word said starts with `quillwort`: at the end no file of Vendetta's but the message log has one.

  --hold  keeps all running after the steps, and says where, until Enter.

Run after the itest build: tests/slot --integration python3 tests/group_chats.py"""
import argparse
import base64
import contextlib
import getpass
import json
import os
from pathlib import Path
import re
import select
import shutil
import signal
import socket as sockets
import struct
import subprocess
import sys
import tempfile
import threading
import time
import uuid
import zlib

sys.path.insert(0, str(Path(__file__).resolve().parent))
import coordinator as base  # noqa: E402
import owned_worker  # noqa: E402
from app_transport import Client  # noqa: E402
from claude_move import Claude  # noqa: E402
from fixtures import anthropic_model, build, waiting  # noqa: E402
from fixtures.waiting import wait  # noqa: E402
from web_push import PushService, bun  # noqa: E402

BINARY = build.BIN / 'vendetta'
SAID = 'quillwort'
WORD = re.compile(SAID + r'-\w+')
GROUPS = '\n[features]\ngroups = true\n'
SOON = 60
PICTURE = base64.b64decode('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==')
QUESTION = {'questions': [{'question': f'Which {SAID}-size?', 'header': 'Size', 'multiSelect': False,
                           'options': [{'label': 'Small', 'description': 's'}, {'label': 'Large', 'description': 'l'}]}]}


class Model:
    """What every Claude of the test is: it does what its newest prompt asks and says what it read."""

    def __init__(self):
        # Turns held open, by name.
        self.held = {}
        # The prompts of the groups' turns, by turn, and what came back of the tools called.
        self.turns, self.results = {}, {}
        self.pictures = []
        self.asked = []

    def until(self, name):
        return self.held.setdefault(name, threading.Event())

    def __call__(self, text, request):
        if not request.get('tools'):
            return 'A title'
        self.asked.append(time.time() * 1000)
        prompt, results = '', []
        for turn in request['messages']:
            blocks = turn['content'] if isinstance(turn['content'], list) else [{'type': 'text', 'text': turn['content']}]
            for block in blocks if turn['role'] == 'user' else ():
                if block['type'] == 'tool_result':
                    results.append(block)
                elif SAID in block.get('text', '') and '<system-reminder>' not in block['text']:
                    prompt, results = block['text'], []
        turn = re.search(r'^Vendetta group: ".*", turn (\w{16})$', prompt, re.M)
        me, others, asked = 'ALONE', [], prompt
        if turn:
            self.turns[turn[1]] = prompt
            names = re.findall(r'"([^"]+)"( \(you\))?', re.search(r'^Members: (.*?)\. People', prompt, re.M)[1])
            me = next(name for name, you in names if you)
            others = [name for name, you in names if not you]
            entries = re.split(rf'^\[{turn[1]} (?:\d+|end)\](.*)$', prompt, flags=re.M)[1:]
            asked = '\n'.join(said for head, said in zip(entries[::2], entries[1::2]) if ', to you' in head)
        heard = ' '.join(dict.fromkeys(WORD.findall(prompt)))
        said = f'{me} HEARD {heard}'
        does = re.search(r'DOES (\w+) ?([\w.-]*)', asked)
        does, what = does.groups() if does else ('', '')
        call = f'toolu_{does}_{turn[1] if turn else uuid.uuid4().hex}'
        if results:
            self.results.setdefault(does, []).append(results[-1])
            return said
        if does == 'ring':
            return f'@{others[0]} DOES ring {SAID}-ring'
        if does == 'hold':
            return anthropic_model.held(said, self.until(what))
        if does == 'run':
            return anthropic_model.tool(call, 'Bash', {'command': f'echo {what} >> {what}.txt', 'description': 'Owned'})
        if does == 'pick':
            return anthropic_model.tool(call, 'AskUserQuestion', QUESTION)
        if does == 'look':
            path = re.search(r'"(/[^"]+\.png)"', prompt)
            if not path:
                return f'{said} NO FILE'
            self.pictures.append(Path(path[1]))
            return anthropic_model.tool(call, 'Read', {'file_path': path[1]})
        if does == 'beside':
            return anthropic_model.tool(call, 'Read', {'file_path': str(self.pictures[-1].with_name(what))})
        return said


class Device(Client):
    """A paired device: takes each frame as it comes, and holds what it writes until it is taken, as the apps do."""

    def __init__(self, port, first):
        self.port, self.token = port, None
        self.topics, self.lines, self.messages, self.answers, self.held = {}, {}, {}, {}, {}
        self.features, self.linked, self.failed = {}, False, []
        wait(lambda: self.link(first), f'The app on {port} does not answer', SOON)

    def link(self, first=None):
        try:
            super().__init__(self.port)
        except (OSError, AssertionError):
            return False
        self.sock.setblocking(False)
        self.linked, self.answers = True, {}
        self.send(first or {'type': 'hello', 'token': self.token})
        done = waiting.soon(lambda: self.pump() or not self.linked or 'start' in self.answers, 10)
        if not done or not self.linked:
            return False
        for client_id, message in self.held.items():
            self.send(message)
        return True

    def send(self, value):
        self.sock.setblocking(True)
        try:
            super().send(value)
        except OSError:
            self.linked = False
        finally:
            with contextlib.suppress(OSError):
                self.sock.setblocking(False)

    def pump(self):
        """Takes what came; links again where that ended."""
        while self.linked and select.select([self.sock], [], [], 0)[0]:
            try:
                chunk = self.sock.recv(1 << 20)
            except OSError:
                chunk = b''
            if not chunk:
                self.linked = False
                break
            self.buffer += chunk
        while (frame := self.whole()) is not None:
            for one in frame['events'] if frame.get('type') == 'events' else [frame]:
                self.take(one)

    def whole(self):
        """The next frame that is all here."""
        while len(self.buffer) >= 2:
            code, size = self.buffer[0] & 0xF, self.buffer[1] & 0x7F
            head = {126: 4, 127: 10}.get(size, 2)
            if len(self.buffer) < head:
                return None
            if head > 2:
                size = struct.unpack('!H' if head == 4 else '!Q', self.buffer[2:head])[0]
            if len(self.buffer) < head + size:
                return None
            body, self.buffer = self.buffer[head:head + size], self.buffer[head + size:]
            if code == 1:
                return json.loads(body)
            if code == 2:
                return json.loads(zlib.decompress(body, -15))
            if code == 8:
                self.linked = False
            if code == 9:
                with contextlib.suppress(OSError):
                    self.sock.sendall(bytes([0x8A, 0x80 | len(body)]) + b'\0\0\0\0' + body)
        return None

    def take(self, frame):
        kind = frame.get('type')
        if kind == 'paired':
            self.token = frame['token']
        elif kind in ('snapshot', 'welcome'):
            self.features = frame.get('features', self.features)
            if kind == 'snapshot':
                self.topics = {topic['id']: topic for topic in frame['topics']}
                self.lines = {line['topic']: line for line in frame.get('lines', [])}
                self.messages = {}
                for message in frame['messages']:
                    self.messages.setdefault(message.get('topic'), {})[message['id']] = message
            self.answers['start'] = frame
        elif kind == 'topic':
            self.topics[frame['topic']['id']] = frame['topic']
        elif kind == 'topic_deleted':
            self.topics.pop(frame['topic'], None)
        elif kind == 'chat_line':
            self.lines[frame['topic']] = frame
        elif kind in ('message', 'edit'):
            message = frame['message']
            self.messages.setdefault(message.get('topic'), {})[message['id']] = message
        elif kind == 'buttons_cleared':
            message = self.messages.get(frame.get('topic'), {}).get(frame['id'])
            if message:
                message.pop('buttons', None)
        elif kind == 'sent':
            self.held.pop(frame['client_id'], None)
        elif kind == 'send_failed':
            if frame.get('reason') != 'starting':
                self.held.pop(frame['client_id'], None)
                self.failed.append(frame)
        elif kind == 'web_push_registered':
            self.answers['web_push'] = frame
        elif kind == 'toast':
            self.answers['toast'] = frame
        for name in ('request', 'id'):
            if kind and (kind.endswith('_result') or kind == 'error') and frame.get(name):
                self.answers[frame[name]] = frame

    def wait(self, found, message, timeout=SOON):
        def looked():
            self.pump()
            if not self.linked:
                self.link()
            return self.linked and found()
        return wait(looked, message, timeout, every=.05)

    def ask(self, kind, action, args):
        """The answer to a request, asked again on a new link."""
        request = uuid.uuid4().hex

        def answered():
            if request not in self.answers and answered.link is not self.sock:
                answered.link = self.sock
                self.send({'type': kind, 'request': request, 'action': action, 'args': args})
            return self.answers.get(request)
        answered.link = None
        return self.wait(answered, f'No answer to {action} {args}')

    def does(self, action, **args):
        answer = self.ask('agents', action, args)
        assert answer.get('ok'), (action, args, answer)
        return answer.get('value')

    def write(self, topic, text, re=None, attachments=(), taken=True):
        """Writes to a chat; it goes again until it is taken."""
        client_id = str(uuid.uuid4())
        message = {'type': 'send', 'client_id': client_id, 'topic': topic, 'text': text}
        if re:
            message['reply_to'] = re
        if attachments:
            message['attachments'] = list(attachments)
        self.held[client_id] = message
        self.send(message)
        if taken:
            self.taken()
        return client_id

    def taken(self):
        """Until all it wrote is taken; what was refused for now goes again."""
        again = [time.monotonic() + 1]

        def gone():
            if self.held and time.monotonic() > again[0]:
                again[0] = time.monotonic() + 1
                for message in list(self.held.values()):
                    self.send(message)
            return not self.held
        self.wait(gone, lambda: f'Not taken: {self.held}')
        assert not self.failed, self.failed

    def rows(self, topic):
        """The newest rows of a chat."""
        log = self.topics.get(topic, {}).get('log')
        if not log:
            return []
        answer = self.ask('log', 'page', {**log, 'limit': 100})
        return answer['value']['rows'] if answer.get('ok') else []


class World:
    """The device's view of the group, and what the steps share."""

    def __init__(self, stack, root, model):
        self.stack, self.root, self.model = stack, root, model
        self.began = time.time() * 1000
        self.agents = {}
        self.sides = {}

    def pair(self, port, code, name):
        self.device = Device(port, {'type': 'pair', 'code': code, 'device_name': name})
        self.stack.callback(lambda device=self.device: device.close())
        return self.device

    def why(self):
        """How all stands, for a failure: the words are the test's own."""
        logs = ''.join(f'--- {path.name}\n{path.read_text(errors="replace")[-700:]}' for path in self.root.glob('*.log'))
        said = [(round((row['message']['ts'] - self.began) / 1000, 1), one.get('in_group'), one.get('text')) for row, one in self.told()]
        chats = [(one.get('title'), one['state'], one.get('group_chat')) for one in self.device.topics.values()]
        return '\n'.join(['', *map(str, [*chats, *said, *(self.notices() if self.told() else [])]), logs])

    def told(self):
        if not getattr(self, 'group', None) or self.group not in self.device.topics:
            return []
        return [(row, row['message']) for row in self.device.rows(self.group) if row.get('message')]

    def notices(self):
        return [row['line'] for row in self.device.rows(self.group) if row.get('line')]

    def said(self):
        return [(one['in_group']['n'], one['in_group']['by'], one['text']) for row, one in self.told()
                if row['kind'] in ('message', 'reply')]

    def start(self, name, how, place=None):
        """Has the device start an agent, which begins to talk at once."""
        args = {'provider': 'claude', 'project_id': 'chats', 'placement': how, 'prompt': f'{SAID}-hello', 'name': name}
        if place:
            args['place'] = place
        return self.device.does('create', **args)['topic']

    def ready(self, name, topic):
        self.agents[name] = topic
        self.device.wait(lambda: 'start' not in self.device.topics[topic] and self.device.topics[topic]['state'] == 'idle'
                         and self.device.topics[topic].get('fleet_key'),
                         lambda: f'{name} did not start: {self.device.topics[topic]}\n{self.why()}')

    def chat(self):
        return self.device.topics[self.group]['group_chat']

    def topic(self, name):
        return next(one['topic'] for one in self.chat()['members'] if one['name'] == name)

    def no(self, name):
        return next(one['no'] for one in self.chat()['members'] if one['name'] == name and not one.get('left'))

    def say(self, text, **more):
        """The owner's message to the group: its place there."""
        client_id = self.device.write(self.group, text, **more)
        if not more.get('taken', True):
            return client_id
        place = self.place(text)
        # By that the device knows it as its own, and draws it once.
        assert client_id in [one.get('client_id') for _, one in self.told()], (client_id, self.why())
        return place

    def place(self, text):
        def there():
            return [one['in_group']['n'] for row, one in self.told() if one.get('text') == text and row['kind'] == 'message']
        found = self.device.wait(there, lambda: f'Not there: {text}{self.why()}')
        assert len(found) == 1, (text, found)
        return found[0]

    def asked(self, row):
        """How the asks of a message stand, by member."""
        names = {one['no']: one['name'] for one in self.chat()['members']}
        return {names[ask['member']]: ask['state'] for ask in self.chat()['asks'] if ask['row'] == row}

    def stand(self, row, **states):
        self.device.wait(lambda: self.asked(row) == states,
                         lambda: f'Asks of {row}: {self.asked(row)}, not {states}{self.why()}')

    def replies(self, name, after=0):
        no = next(one['no'] for one in self.chat()['members'] if one['name'] == name)
        return [one['text'] for row, one in self.told()
                if row['kind'] == 'reply' and one['in_group']['by'] == no and one['in_group']['n'] > after]

    def told_by(self, name):
        """The newest reply of `name`, as another message answers it."""
        return next(one['id'] for row, one in reversed(self.told())
                    if row['kind'] == 'reply' and one['in_group']['by'] == self.no(name))

    def own(self, name, text):
        """Until `name` said `text` in its own chat."""
        topic = self.agents[name]
        self.device.wait(lambda: any((row.get('message') or {}).get('text') == text for row in self.device.rows(topic)),
                         lambda: f'{name} does not say {text} in its own chat{self.why()}')

    def card(self, name, what, alone=False):
        """The open card of a member, which its group shows too: the group stands as that member does. `alone`:
        of its own chat's turn."""
        topic = self.agents[name]
        wanted = {'question': 'question', 'approval': 'buttons'}[what]

        def opened():
            cards = [one for one in self.device.messages.get(topic, {}).values() if one.get('buttons') and one.get(wanted)]
            return cards and self.device.topics[topic if alone else self.group]['state'] == what and cards[-1]
        return self.device.wait(opened, lambda: f'No {what} of {name}: {self.device.messages.get(topic)}{self.why()}')

    def allow(self, name, alone=False):
        """Allows what a member asks to do: the press that did."""
        card = self.card(name, 'approval', alone)
        allow = next(button for line in card['buttons'] for button in line if button['data'].endswith(':allow'))
        press = {'type': 'press', 'topic': self.agents[name], 'message': card['id'], 'data': allow['data']}
        self.device.send(press)
        return press

    def hears(self, name, row, *words, exactly=True):
        """The one reply of `name` after `row`, by the words its prompt had."""
        self.device.wait(lambda: self.replies(name, row), lambda: f'{name} does not answer {row}{self.why()}')
        got = self.replies(name, row)
        heard, wanted = set(WORD.findall(got[0])), {f'{SAID}-{word}' for word in words}
        assert len(got) == 1 and (heard == wanted if exactly else heard >= wanted), (got, words, self.why())

    def rests(self):
        self.device.wait(lambda: self.device.topics[self.group]['state'] == 'idle'
                         and not any(one.get('busy') for one in self.chat()['members']),
                         lambda: f'It does not come to rest{self.why()}')


class Side(Claude):
    """One of the owner's computers, with groups on and an app of its own."""

    def lay_out(self):
        harness, _ = super().lay_out()
        self.port = waiting.free_port()
        return harness, (f'[plugins.app]\nlisten = "127.0.0.1:{self.port}"\n'
                         f'public_url = "wss://{self.name}.example.invalid:{self.port}/v1"\n{GROUPS}')

    def tmux(self, *args):
        return subprocess.run(['tmux', '-S', self.socket, *args], env=self.env, check=True, capture_output=True,
                              text=True).stdout

    def shown(self, pane):
        return self.tmux('capture-pane', '-p', '-t', pane)

    def session(self, title):
        agents = json.loads(self.cli('agent', 'list'))['agents']
        return next(one['session_id'] for one in agents if one['title'] == title)

    def pane(self, words):
        """Where `words` are shown."""
        panes = self.tmux('list-panes', '-a', '-F', '#{pane_id}').split()
        return next(pane for pane in panes if words in self.shown(pane))


class Fleet:
    """The coordinator, with groups on and an app of its own."""

    def __init__(self, root):
        self.root = root / 'c'
        (self.root / 'config/vendetta').mkdir(parents=True)
        (self.root / 'run').mkdir(mode=0o700)
        self.port, self.app = waiting.free_port(), waiting.free_port()
        self.log = root / 'c.log'
        self.env = {key: value for key, value in os.environ.items()
                    if not key.startswith(('CLAUDE', 'ANTHROPIC', 'TMUX', 'VENDETTA_AGENT'))}
        self.env.update(XDG_STATE_HOME=str(self.root / 'state'), XDG_CONFIG_HOME=str(self.root / 'config'),
                        XDG_RUNTIME_DIR=str(self.root / 'run'), VENDETTA_TEST_COORDINATOR_POLL_MS='200')
        self.switch(True)
        self.start()

    def switch(self, on):
        (self.root / 'config/vendetta/coordinator.toml').write_text(
            f'[coordinator]\nlisten = "127.0.0.1:{self.port}"\n[plugins.app]\nlisten = "127.0.0.1:{self.app}"\n'
            f'public_url = "wss://c.example.invalid:{self.app}/v1"\n[features]\ngroups = {str(on).lower()}\n')

    def start(self):
        with open(self.log, 'ab') as log:
            self.process = subprocess.Popen([str(BINARY), 'coordinator', 'run'], env=owned_worker.guarded(self.env),
                                            stdout=log, stderr=log)

        def answers():
            try:
                base.Coordinator(self.env, 'group-chats').close()
                return True
            except ConnectionRefusedError:
                # The socket of the one before.
                return False
        waiting.wait(answers, 'The coordinator does not answer', SOON, every=.1)

    def stop(self):
        self.process.terminate()
        self.process.wait(timeout=30)

    def cli(self, *args):
        done = subprocess.run([str(BINARY), 'coordinator', *args], env=self.env, capture_output=True, text=True,
                              timeout=SOON)
        assert done.returncode == 0, done
        return done.stdout.strip()


class Person(owned_worker.Control):
    """Someone of the owner's computer `side`, as their own worker speaks for them over their link. No system user of
    theirs is needed: the link's socket says who they are."""

    def __init__(self, side, name):
        registry = Path(side.env['XDG_STATE_HOME']) / 'vendetta/instances.json'
        registry.write_text(json.dumps({'instances': [{
            'name': name, 'display_name': name.title(), 'port': 18744, 'public_url': 'wss://ana.example.invalid:18744/v1',
            'state': 'ready', 'created': '2026-11-22T00:00:00Z', 'master': False}]}))
        self.link = (Path(side.env['XDG_RUNTIME_DIR']) / 'vendetta/links' / getpass.getuser() / f'{name}.sock')
        super().__init__(side.env, f'peer:{name}')

    def connect(self):
        wait(self.link.exists, lambda: f'No link: {self.link}', SOON, every=.05)
        self.socket = sockets.socket(sockets.AF_UNIX)
        self.socket.connect(str(self.link))
        self.socket.setblocking(False)
        self.buffer, self.sequence = bytearray(), 0
        self.call('hello', {'plugin': self.name, 'protocol': 1})


def whom_it_asks(w):
    ada, bo = w.start('Ada', 'headless'), w.start('Bo', 'tmux')
    w.ready('Ada', ada)
    w.ready('Bo', bo)
    made = w.device.does('group_create', group=uuid.uuid4().hex[:16], title='Trial',
                         agents=[{'topic': ada, 'name': 'Ada'}, {'topic': bo, 'name': 'Bo'}])
    w.group = made['topic']
    w.device.wait(lambda: w.device.topics.get(w.group, {}).get('log'), w.why)
    nobody = w.say(f'{SAID}-a')
    one = w.say(f'@Ada {SAID}-b')
    w.hears('Ada', one, 'a', 'b')
    assert not w.asked(nobody) and not w.replies('Bo'), w.why()
    both = w.say(f'@Ada @Bo {SAID}-c')
    w.hears('Ada', both, 'c')
    w.hears('Bo', both, 'a', 'b', 'c')
    w.rests()
    again = w.say(f'{SAID}-d', re=w.told_by('Bo'))
    w.stand(again, Bo='answered')
    w.hears('Bo', again, 'a', 'b', 'c', 'd')
    # In a member's own chat only what it said there is unread: its first reply, and no answer to the group.
    for name in ('Ada', 'Bo'):
        line = lambda: w.device.lines[w.agents[name]]
        w.device.wait(lambda: line()['preview'] == w.replies(name)[-1], lambda: f'{name} ends with {line()}')
        assert line()['unread'] == 1, line()


def they_ask_each_other(w):
    w.rests()
    first = w.say('@Ada DOES ring')

    def held():
        return [ask for ask in w.chat()['asks'] if ask['state'] == 'held']
    w.device.wait(held, lambda: f'Nothing is held{w.why()}')
    w.rests()
    # The owner's ask, and 6 of the agents'.
    assert len(w.replies('Ada', first)) + len(w.replies('Bo', first)) == 7, w.why()
    [ask] = held()
    w.device.does('group_ask_again', topic=w.group, row=ask['row'], no=ask['member'])
    w.device.wait(lambda: held() and held()[0]['row'] > ask['row'], lambda: f'What was let go did not go on{w.why()}')
    assert len(w.replies('Ada', first)) + len(w.replies('Bo', first)) == 8, w.why()
    # The owner's next message takes back what is held.
    w.say(f'{SAID}-over')
    w.device.wait(lambda: not held(), lambda: f'Still held{w.why()}')


def stop_ends_the_groups(w):
    w.rests()
    w.device.write(w.agents['Bo'], f'{SAID}-own DOES hold own')
    w.device.wait(lambda: w.device.topics[w.agents['Bo']]['state'] == 'running', w.why)
    row = w.say(f'@Ada @Bo {SAID}-stopped DOES hold stopped')
    w.stand(row, Ada='given', Bo='waiting')
    w.device.wait(lambda: 'stopped' in w.model.held, lambda: f'Ada does not begin{w.why()}')
    waits = w.say(f'@Ada {SAID}-waits')
    w.device.does('interrupt', topic=w.group)
    w.stand(row, Ada='unanswered', Bo='cancelled')
    w.stand(waits, Ada='cancelled')
    w.rests()
    assert w.device.topics[w.agents['Bo']]['state'] == 'running', w.why()
    w.model.until('own').set()
    w.own('Bo', f'ALONE HEARD {SAID}-own')
    assert not w.replies('Ada', row) and not w.replies('Bo', row), w.why()
    # What Ada was at saying, for a last look at the end.
    [prompt] = [one for one in w.model.turns.values() if f'{SAID}-stopped' in one]
    w.stopped = f"Ada HEARD {' '.join(dict.fromkeys(WORD.findall(prompt)))}"
    after = w.say(f'@Ada @Bo {SAID}-goes DOES nothing')
    w.stand(after, Ada='answered', Bo='answered')


def the_owner_decides_once(w):
    row = w.say(f'@Ada {SAID}-run DOES run {SAID}-ran')
    w.device.send(w.allow('Ada'))
    w.stand(row, Ada='answered')
    ran = list(w.root.rglob(f'{SAID}-ran.txt'))
    assert len(ran) == 1 and len(ran[0].read_text().splitlines()) == 1, (ran, w.why())
    w.hears('Ada', row, 'stopped', 'waits', 'goes', 'run', 'ran', exactly=False)
    for name in ('Ada', 'Bo'):
        row = w.say(f'@{name} {SAID}-pick DOES pick')
        card = w.card(name, 'question')
        large = next(one for one in card['question']['options'] if one['label'] == 'Large')
        w.device.send({'type': 'press', 'topic': w.agents[name], 'message': card['id'], 'data': large['data']})
        w.stand(row, **{name: 'answered'})
    took = [json.dumps(result) for result in w.model.results['pick']]
    assert len(took) == 2 and all('Large' in result for result in took), took


def attached():
    return [{'kind': 'photo', 'mime': 'image/png', 'data': base64.b64encode(PICTURE).decode()}]


def looks_alone(w, name, word):
    """`name` reads a picture sent in its own chat, and nobody is asked."""
    before = len(w.model.results['look'])
    w.device.write(w.agents[name], f'{SAID}-{word} DOES look', attachments=attached())
    w.own(name, f'ALONE HEARD {SAID}-{word}')
    [took] = [json.dumps(result) for result in w.model.results['look'][before:]]
    assert '"image"' in took, took


def a_picture_comes_along(w):
    # With no terminal Claude starts in the mode that asks before it opens a file outside its folder: not for one
    # that was attached for it.
    for name in ('Ada', 'Bo'):
        row = w.say(f'@{name} {SAID}-look DOES look', attachments=attached())
        w.stand(row, **{name: 'answered'})
    took = [json.dumps(result) for result in w.model.results['look']]
    assert len(took) == 2 and all('"image"' in result for result in took), took
    w.rests()
    looks_alone(w, 'Ada', 'sees')
    # Started again by a message, it reads what comes with that.
    w.device.does('stop', topic=w.agents['Ada'])
    w.device.wait(lambda: w.device.topics[w.agents['Ada']]['state'] == 'exited', w.why)
    looks_alone(w, 'Ada', 'resumed')
    # A file beside it was not attached, and another agent's was not for this one.
    folder = w.model.pictures[-1].parent
    (folder / 'beside.png').write_bytes(PICTURE)
    looks_alone(w, 'Bo', 'other')
    for word, file in (('beside', 'beside.png'), ('others', w.model.pictures[-1].name)):
        w.device.write(w.agents['Ada'], f'{SAID}-{word} DOES beside {file}')
        w.device.send(w.allow('Ada', alone=True))
        w.own('Ada', f'ALONE HEARD {SAID}-{word}')


def the_worker_is_killed(w):
    w.rests()
    row = w.say(f'@Ada @Bo {SAID}-killed DOES hold killed')
    w.stand(row, Ada='given', Bo='given')
    waits = w.say(f'@Ada @Bo {SAID}-queued')
    w.stand(waits, Ada='waiting', Bo='waiting')
    w.sides['a'].killed()
    away = f'@Ada {SAID}-meanwhile'
    w.device.write(w.group, away)
    away = w.place(away)
    w.model.until('killed').set()
    for name in ('Ada', 'Bo'):
        w.device.wait(lambda: w.asked(row)[name] == w.asked(waits)[name] == 'answered', lambda: f'{name}{w.why()}')
    w.stand(away, Ada='answered')
    w.rests()
    assert (len(w.replies('Ada', row)), len(w.replies('Bo', row))) == (2, 2), w.why()
    heard = [word for text in w.replies('Ada', row) + w.replies('Bo', row) for word in WORD.findall(text)]
    assert heard.count(f'{SAID}-meanwhile') >= 1, heard


def it_joins_a_coordinator(w):
    w.rests()
    a, phone, before = w.sides['a'], w.device, w.said()
    row = w.say(f'@Ada @Bo {SAID}-joins DOES hold joins')
    w.stand(row, Ada='given', Bo='given')
    waits = w.say(f'@Bo {SAID}-behind')
    fleet = w.fleet = Fleet(w.root)
    w.stack.callback(fleet.stop)
    b = w.sides['b'] = Side(w.root, 'b')
    w.stack.callback(b.end)
    for side in (a, b):
        side.cli('coordinator', 'join', f'http://127.0.0.1:{fleet.port}', fleet.cli('invite'), '--name', side.name)
    w.phone, w.phones_group = phone, w.group
    w.pair(fleet.app, json.loads(fleet.cli('pair', '--json'))['code'], 'Owned tablet')
    w.group = w.device.wait(lambda: next((topic['id'] for topic in w.device.topics.values()
                                          if topic.get('group_chat') and topic.get('log')), None), w.why)
    w.device.wait(lambda: not w.chat().get('out_of_use') and all(one.get('topic') for one in w.chat()['members']), w.why)
    w.agents = {one['name']: one['topic'] for one in w.chat()['members']}
    assert w.said()[:len(before)] == before, (before, w.said())
    w.model.until('joins').set()
    w.stand(row, Ada='answered', Bo='answered')
    w.stand(waits, Bo='answered')
    w.ready('Cy', w.start('Cy', 'headless', 'b'))
    w.device.does('group_add', topic=w.group, agent=w.agents['Cy'], name='Cy')
    w.device.wait(lambda: any(one['name'] == 'Cy' for one in w.chat()['members']), w.why)
    both = w.say(f'@Ada @Cy {SAID}-three')
    w.hears('Ada', both, 'three', exactly=False)
    w.hears('Cy', both, 'joins', 'behind', 'three', exactly=False)
    # Sent through the coordinator's app, a picture comes another way.
    w.rests()
    looks_alone(w, 'Cy', 'afar')


def the_coordinator_goes_away(w):
    w.rests()
    row = w.say(f'@Ada @Cy {SAID}-away DOES hold away')
    w.stand(row, Ada='given', Cy='given')
    w.fleet.stop()
    chat = lambda: w.phone.topics[w.phones_group]['group_chat']
    w.phone.wait(lambda: chat().get('away'), lambda: f'{chat()}{w.why()}')
    first, second = f'@Bo {SAID}-phone', f'@Bo {SAID}-tablet'
    w.phone.write(w.phones_group, first, taken=False)
    w.model.until('away').set()
    w.device.write(w.group, second, taken=False)
    w.fleet.start()
    w.phone.wait(lambda: not chat().get('away'), lambda: f'{chat()}{w.why()}')
    w.phone.taken()
    w.device.taken()
    w.stand(row, Ada='answered', Cy='answered')
    for text in (first, second):
        w.stand(w.place(text), Bo='answered')
    assert (len(w.replies('Ada', row)), len(w.replies('Cy', row))) == (1, 1), w.why()
    heard = [word for text in w.replies('Bo', row) for word in WORD.findall(text)]
    assert {f'{SAID}-phone', f'{SAID}-tablet'} <= set(heard), heard


def members_come_and_go(w):
    w.rests()
    # Cleared in its terminal, it reads the newest again.
    a = w.sides['a']
    pane = a.pane('Bo HEARD')
    before = a.session('Bo')
    a.tmux('send-keys', '-t', pane, '-l', '/clear')
    w.device.wait(lambda: '/clear' in a.shown(pane), lambda: a.shown(pane))

    def cleared():
        # Its menu of commands may take the first Enter.
        if '❯ /clear' in a.shown(pane):
            a.tmux('send-keys', '-t', pane, 'Enter')
        return a.session('Bo') != before
    wait(cleared, lambda: f'/clear did nothing: {a.shown(pane)}', SOON, every=.5)
    row = w.say(f'@Bo {SAID}-cleared')
    w.hears('Bo', row, 'three', 'cleared', exactly=False)
    # Said once its next turn is asked for.
    w.device.wait(lambda: any('Bo began a new conversation' in line for line in w.notices()),
                  lambda: f'It does not say that Bo was cleared{w.why()}')
    w.rests()
    # Ended, it is started by the owner's ask.
    w.agents['Bo'] = w.topic('Bo')
    w.device.does('stop', topic=w.agents['Bo'])
    w.device.wait(lambda: w.device.topics[w.agents['Bo']]['state'] == 'exited', w.why)
    row = w.say(f'@Bo {SAID}-again')
    w.hears('Bo', row, 'again', exactly=False)
    # Moved, it is the same member there.
    w.rests()
    w.agents['Bo'] = w.topic('Bo')

    def goes():
        return w.device.ask('agents', 'move', {'topic': w.agents['Bo'], 'to': 'b'}).get('ok')
    w.device.wait(goes, lambda: f"{w.device.ask('agents', 'move', {'topic': w.agents['Bo'], 'to': 'b'})}{w.why()}")
    row = w.say(f'@Bo {SAID}-moved')
    w.hears('Bo', row, 'moved', exactly=False)
    assert w.sides['b'].transcripts() and w.no('Bo') == 2, w.why()
    # Deleted, it is out, and what it said stays.
    w.rests()
    said = len(w.replies('Cy'))
    w.device.does('delete', topic=w.agents['Cy'])
    w.device.wait(lambda: any(one['name'] == 'Cy' and one.get('left') for one in w.chat()['members']), w.why)
    row = w.say(f'@Cy @Ada {SAID}-gone')
    w.hears('Ada', row, 'gone', exactly=False)
    assert len(w.replies('Cy')) == said, w.why()


def one_alert_a_reply(w):
    w.rests()
    service, browser, key = PushService(), bun('keys'), w.device.features['web_push_key']
    w.stack.callback(service.server.shutdown)
    w.device.answers.pop('web_push', None)
    w.device.send({'type': 'web_push_subscribe', 'key': key, 'subscription': {
        'endpoint': f'{service.origin}/push/tablet', 'expirationTime': None,
        'keys': {'p256dh': browser['p256dh'], 'auth': browser['auth']}}})
    w.device.wait(lambda: 'web_push' in w.device.answers, 'Not subscribed')

    def pushed():
        opened = []
        for _, headers, body in list(service.requests):
            said = bun('open', stdin=json.dumps({
                'jwk': browser['jwk'], 'p256dh': browser['p256dh'], 'auth': browser['auth'], 'key': key,
                'body': base64.urlsafe_b64encode(body).decode(), 'authorization': headers['authorization']}))
            opened.append(json.loads(said['plaintext']))
        return [(one['topic'], int(one['message']), one['body']) for one in opened]
    line = lambda: w.device.lines[w.group]
    last = max(row['n'] for row, _ in w.told())

    def read():
        # The list may hear of the last reply after its row came.
        w.device.send({'type': 'read', 'topic': w.group, 'n': line()['newest_n'], 'log_chat': line()['log_chat']})
        return line()['newest_n'] >= last and not line()['unread']
    w.device.wait(read, lambda: f'Unread still: {line()}')
    row = w.say(f'@Ada {SAID}-alert')
    w.hears('Ada', row, 'alert', exactly=False)
    w.device.wait(lambda: service.requests, lambda: f'No push{w.why()}')
    w.device.wait(lambda: line()['unread'] == 1, lambda: f'Unread: {line()}')
    # A private reply is pushed after it: by then the group's own is not pushed twice.
    w.device.write(w.agents['Ada'], f'{SAID}-private')
    w.device.wait(lambda: any('private' in body for _, _, body in pushed()), lambda: f'{pushed()}{w.why()}')
    # What was said before may alert after the device subscribed: an alert's id is when it was made, in microseconds.
    replied = next(one['ts'] for at, one in w.told() if at['kind'] == 'reply' and at['n'] > row)
    got = [one for one in pushed() if one[1] >= replied * 1000]
    assert [topic for topic, _, _ in got] == [w.group, w.agents['Ada']], got


def the_switch(w):
    w.rests()
    runs = w.say(f'@Ada {SAID}-runs DOES hold switch')
    w.stand(runs, Ada='given')
    w.device.wait(lambda: 'switch' in w.model.held, lambda: f'Ada does not begin{w.why()}')
    waits = w.say(f'@Ada {SAID}-unasked')
    w.stand(waits, Ada='waiting')
    before = w.said()

    def asked(word):
        return len([one for one in w.model.turns.values() if f'{SAID}-{word}' in one])
    for on in (False, True):
        w.fleet.switch(on)
        w.fleet.stop()
        w.fleet.start()
        for device in (w.device, w.phone):
            device.wait(lambda: device.linked and on == any(topic.get('group_chat') for topic in device.topics.values()),
                        lambda: f'Groups are to be {on}: {[one for one in device.topics.values()]}{w.why()}')
        if not on:
            # The turn that ran ends, and what waited for that stays: the next Ada hears is the owner alone.
            w.model.until('switch').set()
            w.device.write(w.agents['Ada'], f'{SAID}-meanwhile')
            w.own('Ada', f'ALONE HEARD {SAID}-meanwhile')
            assert asked('unasked') == 0, w.model.turns
    w.device.wait(lambda: w.chat() and not w.chat().get('away'), w.why)
    w.stand(runs, Ada='answered')
    w.stand(waits, Ada='answered')
    assert w.said()[:len(before)] == before, (before, w.said())
    assert len(w.replies('Ada', runs)) == 2 and (asked('runs'), asked('unasked')) == (1, 1), w.why()
    row = w.say(f'@Ada {SAID}-on')
    w.stand(row, Ada='answered')


# The message log's folders: a worker's, and the coordinator's own and its copies.
LOGS = {'log', 'group-log', 'message-logs'}


def a_person_takes_part(w):
    w.rests()
    ana = Person(w.sides['a'], 'ana')
    w.stack.callback(lambda: ana.socket.close())
    w.device.wait(lambda: any(one['person'] == 'ana' for one in w.device.does('group_people')['people']),
                  'The app does not list the person')
    w.device.does('group_add_person', topic=w.group, person='ana')
    mine = lambda: ana.call('person_groups')['groups']
    w.device.wait(mine, lambda: f'The person is in no group{w.why()}')
    group = mine()[0]['id']
    read = lambda: ana.call('person_group_read', {'group': group})['rows']
    said = lambda: [(one['kind'], one.get('text')) for one in read() if one['kind'] in ('message', 'reply')]
    # Nothing that was said before.
    assert said() == [], said()
    text = f'@Ada {SAID}-person'
    ana.call('person_group_send', {'group': group, 'client_id': 'ana-1', 'text': text})
    row = w.place(text)
    w.stand(row, Ada='answered')
    # The agent reads whose words they are, and they the answer.
    prompt = next(prompt for prompt in reversed(w.model.turns.values()) if f'{SAID}-person' in prompt)
    assert 'From the person "Ana", to you' in prompt and 'From the owner, to you' not in prompt, prompt
    w.device.wait(lambda: [kind for kind, _ in said()] == ['message', 'reply'], lambda: f'{said()}{w.why()}')
    no = mine()[0]['you']
    w.device.does('group_remove', topic=w.group, no=no)
    w.device.wait(lambda: not mine(), 'The person is still in the group')
    for method, more in (('person_group_read', {}), ('person_group_send', {'client_id': 'ana-2', 'text': text})):
        assert 'group_none' in ana.call(method, {'group': group, **more}, error=True), method
    row = w.say(f'@Ada {SAID}-after')
    w.stand(row, Ada='answered')


def nobody_else_has_the_words(w):
    """No file of Vendetta's but the message log, and no log line; Claude's own files and the agents' folders do."""
    theirs = {side.claude for side in w.sides.values()} | {side.root / 'state/data/vendetta/chats' for side in w.sides.values()}

    def has(path):
        try:
            return SAID.encode() in path.read_bytes()
        except FileNotFoundError:
            return False
    leaked = [str(path.relative_to(w.root)) for path in w.root.rglob('*')
              if path.is_file() and not theirs & set(path.parents)
              and not LOGS & set(path.relative_to(w.root).parts) and has(path)]
    assert not leaked, f'Words of the chats are in {leaked}'


STEPS = [
    ('a message asks whom it names, each reads what it missed, and answers once', whom_it_asks),
    ('agents ask each other 6 times, more is held until the owner lets it go', they_ask_each_other),
    ("Stop ends the group's turns and what waits, and not a private one", stop_ends_the_groups),
    ("an approval and questions are the member's own cards, each decided once", the_owner_decides_once),
    ('a picture reaches the agent that is asked, which reads that unasked and no other file', a_picture_comes_along),
    ('a killed worker goes on with what ran and what waited', the_worker_is_killed),
    ('a worker that joins brings its group along, and an agent of another comes in', it_joins_a_coordinator),
    ('while the coordinator is away turns go on and what is written waits, once', the_coordinator_goes_away),
    ('a member that ended, was cleared or moved goes on, and a deleted one is out', members_come_and_go),
    ("a reply counts and alerts once, and its member's own chat is quiet", one_alert_a_reply),
    ('switched off nothing shows, and on again all is there', the_switch),
    ('a person the owner adds asks and reads from then on, and nothing once removed', a_person_takes_part),
]


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--hold', action='store_true')
    parser.add_argument('--steps', type=lambda said: {int(one) for one in said.split(',')},
                        help='only these after the first, as 3,4: to look at one of them')
    options = parser.parse_args()
    if not shutil.which('claude'):
        print('SKIP claude is not installed')
        return
    # Short: the native bridges keep sockets under it.
    root = Path(tempfile.mkdtemp(prefix='gc-', dir='/tmp')).resolve()
    model = Model()
    server = anthropic_model.serve(model)
    Claude.url = server.base_url
    try:
        with contextlib.ExitStack() as stack:
            w = World(stack, root, model)
            began = time.monotonic()
            a = w.sides['a'] = Side(root, 'a')
            stack.callback(a.end)
            w.pair(a.port, json.loads(a.cli('app', 'pair', '--json'))['code'], 'Owned phone')
            for number, (says, step) in enumerate(STEPS, 1):
                if number > 1 and options.steps and number not in options.steps:
                    continue
                step(w)
                print(f'PASS {says} ({time.monotonic() - began:.0f} s)', flush=True)
            assert w.stopped not in w.replies('Ada') if hasattr(w, 'stopped') else True, f'Said after Stop{w.why()}'
            nobody_else_has_the_words(w)
            print("PASS no file of Vendetta's but the message log has a word said", flush=True)
            if options.hold:
                for name, held in [*w.sides.items(), *([('c', w.fleet)] if hasattr(w, 'fleet') else [])]:
                    of = {key: held.env[key] for key in held.env if key.startswith(('XDG_', 'VENDETTA_', 'CLAUDE_CONFIG'))}
                    print(f"HOLD {name}, its app on port {getattr(held, 'app', held.port)}: env "
                          f"{' '.join(f'{key}={value}' for key, value in of.items())} {BINARY}", flush=True)
                sys.stdin.readline()
            for event in model.held.values():
                event.set()
    finally:
        server.shutdown()
        shutil.rmtree(root, ignore_errors=True)


if __name__ == '__main__':
    try:
        main()
    except AssertionError as error:
        print(f'FAIL {error}', file=sys.stderr)
        sys.exit(1)
