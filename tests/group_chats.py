#!/usr/bin/env python3
"""Group chats end to end: real workers, a coordinator, their app plugins and real Claude Code.

As the owner would, from a paired device alone: a group of a headless Claude and one in a terminal on one
worker; whom a message asks and what each reads; agents that ask each other, held after 6, and Stop; a
member's approval and question; a picture; the worker killed in a turn. Then the worker joins a coordinator
with the group, a member of a second worker comes in, and the coordinator goes away in a turn. A member
ends, is cleared, moves and is deleted. Last what lists and pushes say, and the switch off and on.

The model is a stand-in that does what it is asked (`DOES …`) and says which words its prompt had. Every
word said starts with `quillwort`: at the end no file of Vendetta's but the message log has one.

  --hold  keeps all running after the steps, and says where, until Enter.

Run after the itest build: tests/slot --integration python3 tests/group_chats.py"""
import argparse
import base64
import contextlib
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

    def until(self, name):
        return self.held.setdefault(name, threading.Event())

    def __call__(self, text, request):
        if not request.get('tools'):
            return 'A title'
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
        does = re.search(r'DOES (\w+) ?([\w-]*)', asked)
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
            path = re.search(r'with 1 file: "([^"]+)"', prompt)
            return anthropic_model.tool(call, 'Read', {'file_path': path[1]}) if path else f'{said} NO FILE'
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
        log = self.topics[topic].get('log')
        if not log:
            return []
        answer = self.ask('log', 'page', {**log, 'limit': 100})
        return answer['value']['rows'] if answer.get('ok') else []


class World:
    """The device's view of the group, and what the steps share."""

    def __init__(self, stack, root, model):
        self.stack, self.root, self.model = stack, root, model
        self.agents = {}
        self.sides = {}

    def pair(self, port, code, name):
        self.device = Device(port, {'type': 'pair', 'code': code, 'device_name': name})
        self.stack.callback(lambda device=self.device: device.close())
        return self.device

    def why(self):
        logs = ''.join(f'--- {path.name}\n{path.read_text(errors="replace")[-1500:]}' for path in self.root.glob('*.log'))
        said = [(row['kind'], one.get('in_group'), one.get('text') or one.get('line')) for row, one in self.told()]
        group = self.device.topics.get(getattr(self, 'group', None), {}).get('group_chat')
        own = {name: self.device.topics.get(topic, {}).get('state') for name, topic in self.agents.items()}
        return f'\n{json.dumps(group)}\n{own}\n' + '\n'.join(map(str, said)) + f'\n{logs}'

    def told(self):
        if not getattr(self, 'group', None) or self.group not in self.device.topics:
            return []
        return [(row, row['message']) for row in self.device.rows(self.group) if row.get('message')]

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

    def no(self, name):
        return next(one['no'] for one in self.chat()['members'] if one['name'] == name and not one.get('left'))

    def say(self, text, **more):
        """The owner's message to the group: its place there."""
        client_id = self.device.write(self.group, text, **more)
        return self.place(text) if more.get('taken', True) else client_id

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

    def card(self, name, what):
        """The open card of a member, which its group shows too: the group stands as that member does."""
        topic = self.agents[name]
        wanted = {'question': 'question', 'approval': 'buttons'}[what]

        def opened():
            cards = [one for one in self.device.messages.get(topic, {}).values() if one.get('buttons') and one.get(wanted)]
            return cards and self.device.topics[self.group]['state'] == what and cards[-1]
        return self.device.wait(opened, lambda: f'No {what} of {name}: {self.device.messages.get(topic)}{self.why()}')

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
    after = w.say(f'@Ada @Bo {SAID}-goes DOES nothing')
    w.stand(after, Ada='answered', Bo='answered')


def the_owner_decides_once(w):
    row = w.say(f'@Ada {SAID}-run DOES run {SAID}-ran')
    card = w.card('Ada', 'approval')
    allow = next(button for line in card['buttons'] for button in line if button['data'].endswith(':approve'))
    press = {'type': 'press', 'topic': w.agents['Ada'], 'message': card['id'], 'data': allow['data']}
    w.device.send(press)
    w.device.send(press)
    w.stand(row, Ada='answered')
    ran = list(w.root.rglob(f'{SAID}-ran.txt'))
    assert len(ran) == 1 and len(ran[0].read_text().splitlines()) == 1, (ran, w.why())
    w.hears('Ada', row, 'over', 'stopped', 'waits', 'goes', 'run', 'ran', exactly=False)
    for name in ('Ada', 'Bo'):
        row = w.say(f'@{name} {SAID}-pick DOES pick')
        card = w.card(name, 'question')
        large = next(one for one in card['question']['options'] if one['label'] == 'Large')
        w.device.send({'type': 'press', 'topic': w.agents[name], 'message': card['id'], 'data': large['data']})
        w.stand(row, **{name: 'answered'})
    took = [json.dumps(result) for result in w.model.results['pick']]
    assert len(took) == 2 and all('Large' in result for result in took), took


def a_picture_comes_along(w):
    for name in ('Ada', 'Bo'):
        row = w.say(f'@{name} {SAID}-look DOES look', attachments=[
            {'kind': 'photo', 'mime': 'image/png', 'data': base64.b64encode(PICTURE).decode()}])
        w.stand(row, **{name: 'answered'})
    took = [json.dumps(result) for result in w.model.results['look']]
    assert len(took) == 2 and all('"image"' in result for result in took), took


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


STEPS = [
    ('a message asks whom it names, each reads what it missed, and answers once', whom_it_asks),
    ('agents ask each other 6 times, more is held until the owner lets it go', they_ask_each_other),
    ("Stop ends the group's turns and what waits, and not a private one", stop_ends_the_groups),
    ("an approval and questions are the member's own cards, each decided once", the_owner_decides_once),
    ('a picture reaches the agent that is asked', a_picture_comes_along),
    ('a killed worker goes on with what ran and what waited', the_worker_is_killed),
]


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--hold', action='store_true')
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
            for says, step in STEPS:
                step(w)
                print(f'PASS {says} ({time.monotonic() - began:.0f} s)', flush=True)
            if options.hold:
                print(f'HOLD {root}', flush=True)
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
