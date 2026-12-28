#!/usr/bin/env python3
"""Pair and talk to the native app transport of a real worker-supervised plugin.

After cargo build --profile itest --locked:
    python3 tests/app_transport.py
Uses isolated state, a loopback port, and no credentials, tmux server, or
network. Pairs with the CLI, resumes with the issued token, sends a root
command through the router, catches up on missed events in one batch, checks
that message text never reaches disk, lists an owned agent's chat commands,
gives its chat an emoji and an image picture, pins a page to it, opens it by
its web link, saves and loads the page's state, sends from the page, sounds
alerts from the agent and from outside every agent, runs, rings, and cancels
timers from the app and the agent, stops that agent through the app, deletes
the exited conversation from history with its app chat and picture, streams
an owner photo's byte ranges through a media URL, uploads a 200 MiB video in
pieces across a reconnect and sends it as a kept video, and revokes the device,
which ends that URL.
"""
import argparse
import base64
import hashlib
import http.client
import json
import os
from pathlib import Path
import re
import signal
import socket
import struct
import shutil
import subprocess
import sys
import tempfile
import time
import zlib
from fixtures.waiting import free_port  # noqa: E402
import owned_worker  # noqa: E402
from fixtures import build, waiting  # noqa: E402

ROOT = Path(__file__).resolve().parents[1]

# An owned fixture agent outside every tmux server: a process named codex
# that reports its conversation through a status record, holding a pty.
LAUNCHER = r'''
import ctypes, json, os, pathlib, pty, select, subprocess, sys, time
state, ready = sys.argv[1:]
if os.fork():
    os._exit(0)
os.setsid()
pid, master = pty.fork()
if pid == 0:
    ctypes.CDLL(None).prctl(15, b"codex", 0, 0, 0)
    me = os.getpid()
    start = pathlib.Path(f"/proc/{me}/stat").read_text().rsplit(")", 1)[1].split()[19]
    hook = dict(provider="codex", pid=me, process_start=start, session_id="app-delete-" + str(me),
                state="idle", detail="Fixture ready", updated_ms=int(time.time() * 1000))
    path = pathlib.Path(state) / (str(me) + ".json")
    path.with_suffix(".tmp").write_text(json.dumps(hook))
    path.with_suffix(".tmp").replace(path)
    pathlib.Path(ready).write_text(str(me))
    # A command the test leaves runs as this agent's child, as an agent's tool would.
    command = pathlib.Path(ready).with_name("agent-command.json")
    while True:
        if select.select([0], [], [], .1)[0] and not os.read(0, 4096):
            break
        if command.exists():
            argv = json.loads(command.read_text())
            command.unlink()
            run = subprocess.run(argv, capture_output=True, text=True)
            result = command.with_name("agent-command.tmp")
            result.write_text(json.dumps(dict(code=run.returncode, out=run.stdout, err=run.stderr)))
            result.replace(command.with_name("agent-result.json"))
    os._exit(0)
while True:
    try:
        if select.select([master], [], [], 1)[0] and not os.read(master, 4096):
            break
    except OSError:
        break
'''


def png(size):
    """A real square PNG of one color."""
    def chunk(kind, data):
        return struct.pack('!I', len(data)) + kind + data + struct.pack('!I', zlib.crc32(kind + data))
    rows = b''.join(b'\0' + bytes([200, 80, 40]) * size for _ in range(size))
    return (b'\x89PNG\r\n\x1a\n' + chunk(b'IHDR', struct.pack('!IIBBBBB', size, size, 8, 2, 0, 0, 0))
            + chunk(b'IDAT', zlib.compress(rows)) + chunk(b'IEND', b''))


# Waits that end on an event: the limit only catches a hang, so it leaves a
# loaded host's slow steps room.
REPLY = 90


def wait_for(predicate, description, timeout=20):
    return waiting.wait(predicate, description, timeout, every=.05)


class Client:
    """A minimal RFC 6455 text client."""

    def __init__(self, port, origin=None):
        self.sock = socket.create_connection(('127.0.0.1', port), timeout=10)
        # The deadline of the wait under way, which pings never extend.
        self.deadline = None
        key = base64.b64encode(os.urandom(16)).decode()
        self.sock.sendall((f'GET /v1 HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nUpgrade: websocket\r\n'
                           f'Connection: Upgrade\r\nSec-WebSocket-Key: {key}\r\n'
                           + (f'Origin: {origin}\r\n' if origin else '')
                           + 'Sec-WebSocket-Version: 13\r\n\r\n').encode())
        response = b''
        while b'\r\n\r\n' not in response:
            chunk = self.sock.recv(4096)
            assert chunk, 'handshake closed'
            response += chunk
        head, self.buffer = response.split(b'\r\n\r\n', 1)
        assert head.startswith(b'HTTP/1.1 101'), head
        self.pending = []

    def send(self, value):
        payload = json.dumps(value).encode()
        mask = os.urandom(4)
        header = bytes([0x81])
        if len(payload) < 126:
            header += bytes([0x80 | len(payload)])
        elif len(payload) < 65536:
            header += bytes([0x80 | 126]) + struct.pack('!H', len(payload))
        else:
            header += bytes([0x80 | 127]) + struct.pack('!Q', len(payload))
        # Whole-frame XOR: upload pieces are megabytes.
        keys = (mask * (len(payload) // 4 + 1))[:len(payload)]
        masked = (int.from_bytes(payload, 'big') ^ int.from_bytes(keys, 'big')).to_bytes(len(payload), 'big')
        self.sock.sendall(header + mask + masked)

    def older(self, snapshot, topic):
        """Every message of the chat the server holds before the snapshot's, as an
        app reads them scrolling up: a snapshot carries each chat's 20 newest."""
        if (topic or '') not in snapshot.get('older', []):
            return []
        shown = [m for m in snapshot['messages'] if m.get('topic') == topic]
        before = min((m['id'] for m in shown), key=int)
        read = []
        for page in range(20):
            request = f'older-{page}'
            self.send({'type': 'older', 'request': request, 'topic': topic, 'before': before, 'limit': 100})
            result = self.until(lambda f: f['type'] == 'older_result' and f['request'] == request, 'older messages')
            read = result['messages'] + read
            if not result['more'] or not result['messages']:
                break
            before = result['messages'][0]['id']
        return read

    def rows(self, topic, note=lambda frame: None, limit=50):
        """The messages of the newest rows of `topic`, a chat as its last frame has it, as an app
        opening the chat reads them; none while the message log has no such chat. `note` gets every
        frame that comes meanwhile."""
        # One that someone shares names it apart, for apps that know of it.
        log = topic.get('log') or topic.get('shared_log')
        if not log:
            return []
        self.asked = getattr(self, 'asked', 0) + 1
        request = f'rows-{self.asked}'
        self.send({'type': 'log', 'request': request, 'action': 'page', 'args': {**log, 'limit': limit}})

        def answered(frame):
            note(frame)
            return frame['type'] == 'log_result' and frame['request'] == request
        result = self.until(answered, f'the rows of {log["chat"]}', timeout=30)
        return [row['message'] for row in result['value']['rows'] if row.get('message')] if result['ok'] else []

    def read_exact(self, size):
        while len(self.buffer) < size:
            chunk = self.sock.recv(65536)
            if not chunk:
                raise EOFError
            self.buffer += chunk
        data, self.buffer = self.buffer[:size], self.buffer[size:]
        return data

    def receive(self):
        """The next frame, with an `events` batch's events one by one, as clients apply them."""
        if not self.pending:
            frame = self.frame()
            self.pending = frame['events'] if frame.get('type') == 'events' else [frame]
        return self.pending.pop(0)

    def frame(self):
        while True:
            first, second = self.read_exact(2)
            opcode = first & 0x0F
            size = second & 0x7F
            if size == 126:
                size = struct.unpack('!H', self.read_exact(2))[0]
            elif size == 127:
                size = struct.unpack('!Q', self.read_exact(8))[0]
            payload = self.read_exact(size)
            if opcode == 0x1:
                return json.loads(payload)
            if opcode == 0x2:
                # A long frame comes deflated (RFC 1951, no header).
                return json.loads(zlib.decompress(payload, -15))
            if opcode == 0x8:
                return {'type': 'closed'}
            if opcode == 0x9:
                self.sock.sendall(bytes([0x8A, 0x80 | len(payload)]) + b'\0\0\0\0' + payload)
                # Pings alone never hold a wait past its deadline.
                if self.deadline is not None:
                    if time.monotonic() >= self.deadline:
                        raise TimeoutError
                    self.sock.settimeout(max(.1, self.deadline - time.monotonic()))

    def until(self, predicate, description, timeout=20):
        deadline = time.monotonic() + timeout
        seen = []
        while time.monotonic() < deadline:
            self.sock.settimeout(max(.1, deadline - time.monotonic()))
            self.deadline = deadline
            try:
                frame = self.receive()
            except TimeoutError:
                break
            finally:
                self.deadline = None
            seen.append(frame)
            if predicate(frame):
                return frame
            assert frame.get('type') != 'closed', f'closed while waiting for {description}'
        raise AssertionError(f'{description}; received {json.dumps(seen)[:2000]}')

    def close(self):
        self.sock.close()

    def leave(self):
        """Closes as an app does that says so: its close frame, then the server's end."""
        try:
            self.sock.settimeout(5)
            self.sock.sendall(bytes([0x88, 0x80]) + os.urandom(4))
            while self.sock.recv(65536):
                pass
        except OSError:
            pass
        finally:
            self.sock.close()


def delete_history(client, env, root, binary):
    """An exited conversation is planned, deleted with its app chat, and gone from history."""
    seen = []
    counter = iter(range(1000))

    def agents(action, args=None):
        request = f'agents-{next(counter)}'
        client.send({'type': 'agents', 'request': request, 'action': action, 'args': args})
        # A reply ends the wait; the limit only catches a hang. A delete stops,
        # rescans, and deletes, which on a loaded host takes well past 20 s.
        return client.until(lambda f: seen.append(f) or (f['type'] in ('agents_result', 'error')
                                                         and request in (f.get('request'), f.get('id'))),
                            f'{action} reply', timeout=REPLY)

    def entry(conversation):
        reply = agents('history')
        assert reply['ok'], reply
        return next((item for item in reply['value']['entries']
                     if item['conversation_key'] == conversation), None)

    options = agents('options')
    assert options['ok'], options
    claude = next(p for p in options['value']['providers'] if p['provider'] == 'claude')
    assert claude['models'] == [{**model, 'login': 'claude'} for model in (
        {'id': 'claude-opus-5-5', 'name': 'Opus 5.5'}, {'id': 'claude-fable-5-2', 'name': 'Fable 5.2'},
        {'id': 'claude-sonnet-5-5', 'name': 'Sonnet 5.5'}, {'id': 'claude-haiku-5-5', 'name': 'Haiku 5.5'},
        {'id': 'claude-fable-5-2[1m]', 'name': 'Fable 5.2 (1M context)'}, {'id': 'claude-extra', 'name': 'Extra'})], claude
    assert 'efforts' not in claude and 'live' not in claude, claude
    codex = next(p for p in options['value']['providers'] if p['provider'] == 'codex')
    assert [{key: model[key] for key in ('id', 'name')} for model in codex['models']] == [
        {'id': 'gpt-a', 'name': 'gpt-a'}, {'id': 'gpt-b', 'name': 'gpt-b'}], codex
    print('PASS agents options lists each provider\'s models')

    project = root / 'delete-project'
    (project / '.git').mkdir(parents=True)
    hooks = Path(env['XDG_STATE_HOME']) / 'vendetta'
    hooks.mkdir(mode=0o700, exist_ok=True)
    ready = root / 'fixture-ready'
    launcher = root / 'launcher.py'
    launcher.write_text(LAUNCHER)
    subprocess.run([sys.executable, str(launcher), str(hooks), str(ready)], cwd=project, env=env,
                   check=True, timeout=10)
    pid = int(wait_for(lambda: ready.exists() and ready.read_text(), 'fixture agent did not start'))
    try:
        live = wait_for(lambda: next((item for item in agents('history')['value']['entries']
                                      if item['title'] and item['state'] != 'exited'
                                      and f'app-delete-{pid}' in item['conversation_key']), None),
                        'the fixture agent was not listed')
        conversation = live['conversation_key']
        chat = wait_for(lambda: (entry(conversation) or {}).get('topic'), 'the fixture agent got no app chat')
        # A rename retitles the chat for every connected app within a second or so.
        retitled = lambda f: f['type'] == 'topic' and f['topic']['id'] == chat and f['topic']['title'] == 'Smoke name'
        started = time.monotonic()
        renamed = agents('rename', {'topic': chat, 'name': 'Smoke name'})
        assert renamed['ok'], renamed
        if not any(retitled(f) for f in seen):
            client.until(retitled, 'the renamed chat was not retitled', timeout=3)
        print(f'PASS a rename retitles the chat in {time.monotonic() - started:.2f}s')
        chat_commands(agents, chat)
        picture = chat_pictures(agents, client, seen, env, chat)
        page_api(client, seen, env, chat, binary)
        alerts(client, seen, env, root, binary, chat)
        refused = agents('interrupt', {'topic': chat})
        assert refused['type'] == 'agents_result' and not refused['ok'] and not refused['uncertain'], refused
        assert refused['message'] == "The agent isn't working on a turn. Nothing was interrupted.", refused
        assert Path(f'/proc/{pid}').exists(), 'the refused interrupt touched the agent'
        print('PASS interrupt refuses an agent that is not running, through the worker')
        project_colors(agents, chat)
        lead = teams(agents, client, seen, env, root, hooks, entry, chat)
        stop_agent(agents, client, seen, chat, pid)
    except BaseException:
        for process in (pid, *([lead] if 'lead' in locals() else [])):
            try:
                os.kill(process, signal.SIGTERM)
            except ProcessLookupError:
                pass
        raise
    exited = wait_for(lambda: (item := entry(conversation)) and item['state'] == 'exited' and item,
                      'the exited conversation left history')

    # A kept conversation is refused, changing nothing.
    assert agents('keep', {'topic': chat, 'kept': True})['ok']
    refused = agents('delete', {'topic': chat})
    assert refused['type'] == 'agents_result' and not refused['ok'], refused
    assert refused['message'] == 'It is kept; stop keeping it first. Nothing was deleted.', refused
    assert entry(conversation), 'a refused deletion removed the conversation'
    assert agents('keep', {'topic': chat, 'kept': False})['ok']
    start = len(seen)
    deleted = agents('delete', {'topic': chat})
    assert deleted['ok'] and deleted['value'] == {'conversation_key': conversation}, deleted
    # The app chat goes the normal way, and the entry leaves history for good.
    if not any(f['type'] == 'topic_deleted' and f['topic'] == chat for f in seen):
        client.until(lambda f: f['type'] == 'topic_deleted' and f['topic'] == chat, 'topic_deleted')
    sent = [f for f in seen[start:] if f['type'] == 'message']
    assert not sent, f'the deletion added chat messages: {sent}'
    assert entry(conversation) is None, 'deleted conversation still in history'
    lifecycle = Path(env['XDG_STATE_HOME']) / 'vendetta/notifications/lifecycle'
    receipts = wait_for(lambda: [receipt for path in lifecycle.glob('*.json')
                                 if (receipt := json.loads(path.read_text()))['conversation_key'] == conversation
                                 and receipt['state'] == 'deleted'],
                        'the app router did not settle its deletion')
    assert receipts[0]['topics'][0]['destination']['thread'] == chat, receipts
    wait_for(lambda: not picture.exists(), "the deleted chat's picture file was kept")
    # Asked again, it is gone, as its deletion's receipt says; one nobody ever had is refused.
    replayed = agents('delete', {'conversation_key': conversation})
    assert replayed['ok'] and replayed['value'] == {'conversation_key': conversation}, replayed
    never = agents('delete', {'conversation_key': conversation.replace('app-delete-', 'app-nobody-')})
    assert not never['ok'] and 'Unknown agent' in never['message'], never
    saved = json.loads((Path(env['XDG_STATE_HOME']) / 'vendetta/teams.json').read_text())
    assert all(conversation not in team['members'] for team in saved['managers'].values()), saved
    # A live idle agent is stopped first, then deleted with its chat.
    led = next(item for item in agents('history')['value']['entries']
               if f'app-delete-{lead}' in item['conversation_key'])
    led_chat = wait_for(lambda: (entry(led['conversation_key']) or {}).get('topic'), 'the lead got no app chat')
    deleted = agents('delete', {'conversation_key': led['conversation_key']})
    if not deleted['ok']:
        os.kill(lead, signal.SIGTERM)
    assert deleted['ok'] and deleted['value'] == {'conversation_key': led['conversation_key']}, deleted
    wait_for(lambda: not Path(f'/proc/{lead}').exists(), 'the deleted agent kept running')
    assert entry(led['conversation_key']) is None, 'the deleted live conversation stayed in history'
    # Its chat goes too, even when a listing still showed the process as the request was read.
    if not any(f['type'] == 'topic_deleted' and f['topic'] == led_chat for f in seen):
        client.until(lambda f: f['type'] == 'topic_deleted' and f['topic'] == led_chat, 'the live chat was kept')
    wait_for(lambda: [receipt for path in lifecycle.glob('*.json')
                      if (receipt := json.loads(path.read_text()))['conversation_key'] == led['conversation_key']
                      and receipt['state'] == 'deleted'], "the live agent's deletion did not settle")
    print('PASS delete removes an exited conversation with its app chat and stops and deletes an idle one, '
          'sending nothing into the chat; it refuses a kept one and a replay, and leaves its team')


def teams(agents, client, seen, env, root, hooks, entry, chat):
    """Assigning and releasing chats reaches the worker's teams, and each chat's
    `topic` shows its place: the manager marked, the member naming its chat."""
    ready = root / 'lead' / 'ready'
    ready.parent.mkdir()
    launcher = root / 'launcher.py'
    subprocess.run([sys.executable, str(launcher), str(hooks), str(ready)], cwd=root / 'delete-project',
                   env=env, check=True, timeout=10)
    lead = int(wait_for(lambda: ready.exists() and ready.read_text(), 'the lead fixture did not start'))
    try:
        return team_actions(agents, client, seen, entry, chat, lead)
    except BaseException:
        os.kill(lead, signal.SIGTERM)
        raise


def team_actions(agents, client, seen, entry, chat, lead):
    conversation = wait_for(lambda: next((item['conversation_key'] for item in agents('history')['value']['entries']
                                          if f'app-delete-{lead}' in item['conversation_key']), None),
                            'the lead fixture was not in history')
    manager = wait_for(lambda: (entry(conversation) or {}).get('topic'), 'the lead fixture got no app chat')

    def placed(since, topic, **fields):
        def shown(frame):
            return frame['type'] == 'topic' and frame['topic']['id'] == topic and all(
                frame['topic'].get(key) == value for key, value in fields.items())
        if not any(shown(frame) for frame in seen[since:]):
            client.until(lambda frame: seen.append(frame) or shown(frame),
                         f'{topic} did not show {fields}', timeout=10)

    since = len(seen)
    assigned = agents('assign', {'manager': manager, 'members': [chat]})
    assert assigned['ok'], assigned
    assert assigned['value']['manager'] == conversation and len(assigned['value']['members']) == 1, assigned
    # The fixture runs outside tmux with no native prompt channel: it cannot be told.
    assert assigned['value']['notified'] is False and assigned['value']['notice_error'], assigned
    placed(since, manager, manager=True)
    placed(since, chat, manager=False, managers=[manager])
    refused = agents('assign', {'manager': chat, 'members': [manager]})
    assert not refused['ok'] and 'cannot' in refused['message'], refused
    since = len(seen)
    released = agents('release', {'topics': [chat]})
    assert released['ok'] and len(released['value']['released']) == 1, released
    placed(since, chat, managers=None)
    since = len(seen)
    dismissed = agents('release', {'topics': [manager]})
    assert dismissed['ok'] and dismissed['value']['dismissed'] == [conversation], dismissed
    placed(since, manager, manager=False)
    since = len(seen)
    assert agents('assign', {'manager': manager, 'members': [chat]})['ok']
    placed(since, chat, managers=[manager])
    print('PASS app chats join and leave a manager\'s team, and each chat shows its place')

    # Its team's model and effort, by the manager's chat; each provider on its own.
    assert agents('team_choices', {'topic': manager})['value'] == {'choices': {}}
    chosen = agents('set_team_choice', {'topic': manager, 'provider': 'claude',
                                        'model': 'sonnet', 'effort': 'high'})
    assert chosen['value'] == {'choices': {'claude': {'model': 'sonnet', 'effort': 'high'}}}, chosen
    refused = agents('set_team_choice', {'topic': manager, 'provider': 'claude', 'effort': 'enormous'})
    assert not refused['ok'] and 'effort is one of' in refused['message'], refused
    cleared = agents('set_team_choice', {'topic': manager, 'provider': 'claude', 'effort': 'low'})
    assert cleared['value'] == {'choices': {'claude': {'effort': 'low'}}}, cleared
    assert agents('team_choices', {'topic': manager})['value'] == cleared['value']
    print("PASS a manager's chat shows and sets its team's model and effort")
    return lead


def chat_commands(agents, chat):
    """A chat's commands: a terminal-less Codex agent has none of its own, so only the router's."""
    reply = agents('commands', {'topic': chat})
    assert reply['type'] == 'agents_result' and reply['ok'], reply
    value = reply['value']
    assert value['live'] is False, value
    names = [command['name'] for command in value['commands']]
    assert names == sorted(names), names
    assert {'help', 'status', 'stop', 'delete', 'progress'} <= set(names), names
    assert 'queue' not in names and 'session' not in names, names
    assert all(command['source'] == 'vendetta' for command in value['commands']), value
    photo = next(command for command in value['commands'] if command['name'] == 'photo')
    assert photo['hint'] == '<path>' and photo['description'], photo
    refused = agents('commands', {'topic': 'no-such-chat'})
    assert refused['type'] == 'error', refused
    print('PASS a chat lists the commands it can run')


def chat_pictures(agents, client, seen, env, chat):
    """An emoji and then an image picture reach the chat's topic event; the image fetches back whole."""
    def shown(avatar):
        matches = lambda f: f['type'] == 'topic' and f['topic']['id'] == chat and f['topic'].get('avatar') == avatar
        if not any(matches(f) for f in seen):
            client.until(matches, f'the chat did not show {avatar}', timeout=5)

    reply = agents('avatar', {'topic': chat, 'emoji': '🦀'})
    assert reply['type'] == 'agents_result' and reply['ok'] and reply['value'] == {}, reply
    shown({'emoji': '🦀'})
    image = png(64)
    reply = agents('avatar', {'topic': chat, 'image': base64.b64encode(image).decode(), 'mime': 'image/png'})
    assert reply['type'] == 'agents_result' and reply['ok'], reply
    digest = hashlib.sha256(image).hexdigest()
    shown({'image': f'avatar-{digest}'})
    client.send({'type': 'fetch', 'blob': f'avatar-{digest}', 'request': 'picture'})
    blob = client.until(lambda f: f['type'] in ('blob', 'error'), 'the picture fetch')
    assert blob['type'] == 'blob' and blob['mime'] == 'image/png', blob
    assert base64.b64decode(blob['data']) == image, 'the fetched picture differs'
    files = list(Path(env['XDG_STATE_HOME']).rglob(f'app-avatars/{digest}'))
    assert len(files) == 1, files
    assert files[0].stat().st_mode & 0o777 == 0o600 and files[0].parent.stat().st_mode & 0o777 == 0o700
    refused = agents('avatar', {'topic': chat, 'image': base64.b64encode(b'not an image').decode(),
                                'mime': 'image/png'})
    assert refused['type'] == 'error', refused
    print('PASS a chat shows an emoji, then an image picture fetched back whole from a private file')
    return files[0]


PAGE_SENTINEL = 'page smoke private sentinel'


def page_api(client, seen, env, chat, binary):
    """A page pins to a chat by its blob, keeps its JSON state beside it, follows
    a rewrite, and sends text the chat shows with the page's title."""
    pages = Path(env['XDG_STATE_HOME']) / 'vendetta/pages'
    pages.mkdir(parents=True, exist_ok=True)
    counter = iter(range(1000))

    def write(html):
        (pages / 'smoke-tracker.html').write_bytes(html)
        return 'p' + hashlib.sha256(html).hexdigest()[:16] + '.smoke-tracker'

    def page(action, args):
        request = f'page-{next(counter)}'
        client.send({'type': 'page', 'request': request, 'action': action, 'args': args})
        return client.until(lambda f: seen.append(f) or (f['type'] in ('page_result', 'error')
                                                         and request in (f.get('request'), f.get('id'))),
                            f'page {action} reply')

    def shown(pins):
        matches = lambda f: f['type'] == 'topic' and f['topic']['id'] == chat and f['topic'].get('pins', []) == pins
        if not any(matches(f) for f in seen):
            client.until(lambda f: seen.append(f) or matches(f), f'the chat did not show pins {pins}', timeout=10)

    first = write(b'<!doctype html><html><head><title>Smoke &amp; Tracker</title></head><body>1</body></html>')
    reply = page('pin', {'topic': chat, 'blob': first})
    assert reply['type'] == 'page_result' and reply['ok'], reply
    shown([{'page': 'smoke-tracker', 'title': 'Smoke & Tracker', 'blob': first}])
    # Its web link, from the endpoint's public URL, opens it with its chat.
    link = subprocess.run([str(binary), 'page', 'link', str(pages / 'smoke-tracker.html')], env=env,
                          capture_output=True, text=True, timeout=20, check=True).stdout
    port = re.search(r':(\d+)/v1', (Path(env['XDG_CONFIG_HOME']) / 'vendetta/config.toml').read_text()).group(1)
    assert link == f'https://example.invalid:{port}/?page=smoke-tracker\n', link
    opened = page('open', {'page': 'smoke-tracker'})
    assert opened['ok'] and opened['data'] == {'blob': first, 'title': 'Smoke & Tracker', 'topic': chat}, opened
    assert not page('open', {'page': 'missing'})['ok']
    reply = page('load', {'blob': first})
    assert reply['ok'] and 'data' in reply and reply['data'] is None, reply
    data = {'sets': [{'exercise': 'EZ curl', 'kg': 32.5, 'reps': 12}]}
    assert page('save', {'blob': first, 'data': data})['ok']
    state = pages / 'smoke-tracker.state.json'
    assert json.loads(state.read_text()) == data and state.stat().st_mode & 0o777 == 0o600
    assert page('load', {'blob': first})['data'] == data
    refused = page('save', {'blob': first, 'data': 'x' * (256 * 1024)})
    assert not refused['ok'] and '256 KiB' in refused['message'], refused
    for blob in ('p0011223344556677../escape', 'p0011223344556677.missing'):
        refused = page('load', {'blob': blob})
        assert not refused['ok'], refused
    print('PASS a page pins to its chat, opens by its web link, and saves its state beside it')

    # The agent rewrites the page: the pin follows with a blob for the new content,
    # and the old blob still names the page's state.
    second = write(b'<!doctype html><html><head><title>Smoke tracker v2</title></head><body>2</body></html>')
    shown([{'page': 'smoke-tracker', 'title': 'Smoke tracker v2', 'blob': second}])
    client.send({'type': 'fetch', 'blob': second, 'request': 'page'})
    blob = client.until(lambda f: seen.append(f) or f['type'] in ('blob', 'error'), 'the page fetch')
    assert blob['type'] == 'blob' and base64.b64decode(blob['data']).endswith(b'2</body></html>'), blob
    assert page('load', {'blob': first})['data'] == data
    print('PASS a rewritten pinned page arrives with its new content')

    # Sent in the root chat, where no Master runs: the router answers at once with
    # the new-session picker; the fixture agent has no terminal to type into.
    client.send({'type': 'send', 'client_id': 'page-send', 'topic': None, 'text': PAGE_SENTINEL, 'page': first})
    sent = client.until(lambda f: seen.append(f) or f['type'] in ('sent', 'send_failed'), 'page send')
    assert sent['type'] == 'sent', sent
    owner = lambda f: f['type'] == 'message' and f['message']['id'] == sent['id']
    message = next((f for f in seen if owner(f)), None) or client.until(lambda f: seen.append(f) or owner(f),
                                                                        'the page message')
    assert message['message']['page'] == 'Smoke tracker v2', message
    assert message['message']['text'] == PAGE_SENTINEL and message['message']['from'] == 'owner', message
    assert message['message'].get('topic') is None, message
    answered = lambda f: (f['type'] == 'message' and f['message']['from'] == 'agent'
                          and f['message']['text'].startswith('New agent session'))
    picker = next((f for f in seen if answered(f)), None) \
        or client.until(lambda f: seen.append(f) or answered(f), 'the router did not take the page text')
    cancel = next(button for row in picker['message']['buttons'] for button in row
                  if button.get('role') == 'cancel')
    client.send({'type': 'press', 'topic': None, 'message': picker['message']['id'], 'data': cancel['data']})
    print('PASS text a page sends reaches the router and shows with the page title')

    reply = page('unpin', {'topic': chat, 'page': 'smoke-tracker'})
    assert reply['ok'], reply
    shown([])
    print('PASS unpinning removes the page from the chat')


def alerts(client, seen, env, root, binary, chat):
    """`vendetta alert` sounds in the chat of the agent that runs it, or the root
    chat outside every agent, now or after a delay."""
    def arrived(text):
        matches = lambda f: f['type'] == 'message' and f['message'].get('alert') and f['message']['text'] == text
        found = next((f for f in seen if matches(f)), None)
        return (found or client.until(lambda f: seen.append(f) or matches(f), f'the alert {text!r}'))['message']

    command = root / 'agent-command.json'
    result = root / 'agent-result.json'
    command.write_text(json.dumps([str(binary), 'alert', 'Start set 3', '--sound', 'bell']))
    outcome = json.loads(wait_for(lambda: result.exists() and result.read_text(), 'the agent ran no alert'))
    result.unlink()
    assert outcome['code'] == 0, outcome
    assert re.fullmatch(r"Alert (\d+) fires at .+ in this agent's chat; cancel it with vendetta alert --cancel \1\.\n",
                        outcome['out']), outcome
    message = arrived('Start set 3')
    assert (message['topic'], message['alert'], message['from']) == (chat, 'bell', 'agent'), message
    print("PASS an agent's alert sounds in its own chat")

    # A script the agent starts detached alerts in its chat through VENDETTA_AGENT.
    command.write_text(json.dumps([str(binary), 'agent', 'key']))
    outcome = json.loads(wait_for(lambda: result.exists() and result.read_text(), 'the agent ran no agent key'))
    result.unlink()
    assert outcome['code'] == 0 and outcome['out'].strip(), outcome
    key = outcome['out'].strip()
    outside = subprocess.run([str(binary), 'agent', 'key'], env=env, capture_output=True, text=True, timeout=20)
    assert outside.returncode != 0 and 'only inside an agent' in outside.stderr, outside
    printed = subprocess.run([str(binary), 'alert', 'Watcher saw it'], env={**env, 'VENDETTA_AGENT': key},
                             capture_output=True, text=True, timeout=20, check=True).stdout
    assert ' in the chat of ' in printed, printed
    message = arrived('Watcher saw it')
    assert message['topic'] == chat and 'origin' not in message, message
    stray = subprocess.run([str(binary), 'alert', 'Stray watcher'], env={**env, 'VENDETTA_AGENT': 'gone'},
                           capture_output=True, text=True, timeout=20, check=True).stdout
    assert 'in the root chat;' in stray, stray
    stray = arrived('Stray watcher')
    # Credited to no agent, it lands in the root chat naming the process that ran `vendetta`.
    assert stray.get('topic') is None, stray
    assert stray['origin']['kind'] == 'process' and stray['origin']['name'].strip(), stray
    print("PASS VENDETTA_AGENT from `vendetta agent key` credits a detached script's alert to its agent")

    started = time.monotonic()
    printed = subprocess.run([str(binary), 'alert', 'Back to work', '--in', '2s', '--sound', 'chime'], env=env,
                             capture_output=True, text=True, timeout=20, check=True).stdout
    assert "in the root chat;" in printed, printed
    message = arrived('Back to work')
    assert time.monotonic() - started >= 1.5, 'the alert fired early'
    assert message.get('topic') is None and message['alert'] == 'chime', message
    assert message['origin']['kind'] == 'process', message
    for argv in (['alert', ''], ['alert', 'x', '--in', '2d'], ['alert', 'x', '--in', '25h'],
                 ['alert', 'x', '--in', '1m', '--at', '10:00'], ['alert', 'x', '--sound', 'siren'],
                 ['timer', '2d']):
        refused = subprocess.run([str(binary), *argv], env=env, capture_output=True, text=True, timeout=20)
        assert refused.returncode != 0, (argv, refused.stdout)
    print('PASS an alert outside every agent sounds in the root chat when its time comes')
    timers(client, seen, env, root, binary, chat)


def timers(client, seen, env, root, binary, chat):
    """A timer shows its countdown at once and rings in place; the app or the
    agent cancels one, which then stops without a sound."""
    def frame(predicate, description, timeout=20):
        found = next((f for f in seen if predicate(f)), None)
        return found or client.until(lambda f: seen.append(f) or predicate(f), description, timeout=timeout)

    def shown(id, state, kind):
        return frame(lambda f: f['type'] == kind and (f['message'].get('timer') or {}).get('id') == id
                     and f['message']['timer']['state'] == state, f'timer {id} {state}')['message']

    def agent(*argv):
        command, result = root / 'agent-command.json', root / 'agent-result.json'
        command.write_text(json.dumps([str(binary), *argv]))
        outcome = json.loads(wait_for(lambda: result.exists() and result.read_text(), 'the agent ran nothing'))
        result.unlink()
        assert outcome['code'] == 0, outcome
        return re.match(r'Timer (\d+) fires at ', outcome['out']).group(1)

    started = time.monotonic()
    rest = agent('timer', '11s', 'Rest over', '--sound', 'bell')
    running = shown(rest, 'running', 'message')
    assert running['topic'] == chat and running['text'] == 'Rest over' and 'alert' not in running, running
    assert 'origin' not in running, running
    assert abs(running['timer']['ends_ms'] - (time.time() + 11 - (time.monotonic() - started)) * 1000) < 5000
    print("PASS an agent's timer shows its countdown in its chat at once, without a sound")

    # The owner cancels one from the app.
    later = agent('timer', '5m', 'Cancel me')
    shown(later, 'running', 'message')
    for attempt, ok in (('cancel-1', True), ('cancel-2', False)):
        client.send({'type': 'timer', 'request': attempt, 'action': 'cancel', 'id': later})
        reply = frame(lambda f: f['type'] == 'timer_result' and f['request'] == attempt, 'timer_result')
        assert reply['ok'] is ok, reply
        cancelled = shown(later, 'cancelled', 'edit')
        assert 'alert' not in cancelled, cancelled
    assert 'already cancelled' in reply['message'], reply
    # The agent cancels another; outside every agent it is the root chat's.
    printed = subprocess.run([str(binary), 'timer', '5m'], env=env, capture_output=True, text=True,
                             timeout=20, check=True).stdout
    root_timer = re.match(r'Timer (\d+) fires at .+ in the root chat;', printed).group(1)
    running = shown(root_timer, 'running', 'message')
    assert running.get('topic') is None and running['text'] == "Time's up", running
    subprocess.run([str(binary), 'alert', '--cancel', root_timer], env=env, capture_output=True,
                   timeout=20, check=True)
    assert 'alert' not in shown(root_timer, 'cancelled', 'edit')
    again = subprocess.run([str(binary), 'alert', '--cancel', root_timer], env=env, capture_output=True,
                           text=True, timeout=20)
    assert again.returncode != 0 and 'already cancelled' in again.stderr, again
    print('PASS the app and the agent cancel timers, which stop without a sound')

    rung = shown(rest, 'done', 'edit')
    assert rung['alert'] == 'bell' and rung['topic'] == chat, rung
    assert time.monotonic() - started >= 10, 'the timer rang early'
    print('PASS a timer rings in place when it ends')


def project_colors(agents, chat):
    """The live chat's project has a colour, given it the first time it is
    asked for; any project takes another, live or not. The old overview and
    board requests are not the app's."""
    def colors():
        reply = agents('project_colors')
        assert reply['type'] == 'agents_result' and reply['ok'], reply
        return {entry['project']: entry['color'] for entry in reply['value']['colors']}
    history = agents('history')
    assert history['ok'], history
    project = next(entry['project'] for entry in history['value']['entries'] if entry.get('topic') == chat)
    kept = colors()
    assert kept.get(project) in range(12), kept
    recolored = (kept[project] + 5) % 12
    for name, color in [(project, recolored), ('no-live-agent', 4)]:
        assert agents('canvas_color', {'project': name, 'color': color})['ok']
    kept = colors()
    assert kept[project] == recolored and kept['no-live-agent'] == 4, kept
    refused = agents('canvas_color', {'project': 'no-live-agent', 'color': 12})
    assert not refused['ok'], refused
    for gone in ('overview', 'canvas', 'canvas_move', 'canvas_tidy', 'screens'):
        reply = agents(gone)
        assert reply['type'] == 'error' and reply['message'] == 'Unsupported agent action', reply
    print('PASS a live project has its colour, and any project keeps the colour it is given')


def stop_agent(agents, client, seen, chat, pid):
    """Stop ends the exact process; the chat turns exited without any message."""
    start = len(seen)
    reply = agents('stop', {'topic': chat})
    assert reply['type'] == 'agents_result' and reply['ok'] and reply['value'] == {}, reply
    wait_for(lambda: not Path(f'/proc/{pid}').exists(), 'the stopped agent did not exit')
    exited = lambda f: f['type'] == 'topic' and f['topic']['id'] == chat and f['topic']['state'] == 'exited'
    if not any(exited(f) for f in seen[start:]):
        client.until(lambda f: seen.append(f) or exited(f), 'the stopped chat did not turn exited')
    client.send({'type': 'ping'})
    client.until(lambda f: seen.append(f) or f['type'] == 'pong', 'pong after the stop')
    added = [f for f in seen[start:] if f['type'] in ('message', 'edit')
             and chat in (f.get('message', {}).get('topic'), *(m.get('topic') for m in f.get('messages', [])))]
    assert not added, f'the stop added chat messages: {added}'
    print('PASS stop ends the exact agent and its chat turns exited without a message')
    # History lists it as ended.
    def ended():
        reply = agents('history')
        assert reply['ok'], reply
        return [e for e in reply['value']['entries'] if e.get('topic') == chat and e.get('state') == 'exited']
    shown = wait_for(lambda: ended() or None, 'history did not list the ended agent')
    assert len(shown) == 1, shown
    print('PASS history lists the stopped agent as ended')


def harnesses(client, first, env):
    """The snapshot's or welcome's harnesses, or the event that follows once the
    plugin has read them, in the worker's order; their logos come through fetch
    as SVG and PNG."""
    listed = first.get('harnesses') or \
        client.until(lambda f: f['type'] == 'harnesses', 'harnesses event')['harnesses']
    by_id = {harness['id']: harness for harness in listed}
    worker = owned_worker.Control(env, 'app-transport-harnesses')
    try:
        ids = [harness['id'] for harness in worker.call('harnesses')['harnesses']]
    finally:
        worker.close()
    assert list(by_id) == ids, (list(by_id), ids)
    # agy is listed where it is installed.
    agy = shutil.which('agy') is not None
    assert {'claude', 'codex', 'opencode', *(['agy'] if agy else [])} <= set(by_id), list(by_id)
    claude = by_id['claude']
    assert claude['name'] == 'Claude' and claude['launchable'] and claude['running'], claude
    assert claude['efforts'][-1] == 'max' and by_id['opencode']['efforts'] == [], listed
    assert 'changes_model_live' in claude['capabilities'], claude
    assert 'changes_model_live' not in by_id['codex']['capabilities'], by_id['codex']
    assert not agy or by_id['agy']['launchable'] and 'screen_prompts' in by_id['agy']['capabilities'], by_id['agy']
    logo = by_id['codex']['logo']
    for blob, mime, lead in ((logo['png'], 'image/png', b'\x89PNG'), (logo['svg_dark'], 'image/svg+xml', b'<svg')):
        client.send({'type': 'fetch', 'blob': blob, 'request': blob})
        fetched = client.until(lambda f: f['type'] in ('blob', 'error') and blob in (f.get('blob'), f.get('id')),
                               'logo')
        assert fetched['type'] == 'blob' and fetched['mime'] == mime, fetched
        assert base64.b64decode(fetched['data']).startswith(lead), fetched['data'][:40]
    client.send({'type': 'fetch', 'blob': logo['png'].replace('codex', 'nobody'), 'request': 'missing logo'})
    assert client.until(lambda f: f['type'] == 'error' and f.get('id') == 'missing logo',
                        'missing logo refused')
    print('PASS devices get the harnesses, their efforts and capabilities, and their logos')


def owner_media(client, port):
    """An owner photo is kept under its content hash; a media URL streams its
    byte ranges on one keep-alive connection without headers or cookies."""
    photo = png(16)
    client.send({'type': 'send', 'client_id': 'smoke-photo', 'topic': None, 'attachments': [
        {'kind': 'photo', 'mime': 'image/png', 'data': base64.b64encode(photo).decode()}]})
    shown = client.until(lambda f: f['type'] == 'message' and f['message'].get('client_id') == 'smoke-photo',
                         'the photo message')['message']
    blob = shown['blobs'][0]
    assert blob['id'] == 'm-' + hashlib.sha256(photo).hexdigest()[:32], blob
    assert (blob['width'], blob['height'], blob['size']) == (16, 16, len(photo)), blob
    client.send({'type': 'media', 'request': 'smoke-media', 'blob': blob['id']})
    granted = client.until(lambda f: f['type'] == 'media_result' and f['request'] == 'smoke-media', 'media')
    assert granted['ok'] and granted['url'].startswith('/media/'), granted
    client.send({'type': 'media', 'request': 'smoke-gone', 'blob': 'm-' + '0' * 32})
    gone = client.until(lambda f: f['type'] == 'media_result' and f['request'] == 'smoke-gone', 'gone media')
    # Never kept here: unknown, not gone.
    assert not gone['ok'] and 'gone' not in gone and gone['message'] == 'Unknown media', gone
    stream = http.client.HTTPConnection('127.0.0.1', port, timeout=10)
    for headers, status, body in (({'Range': 'bytes=0-1'}, 206, photo[:2]), ({'Range': 'bytes=2-'}, 206, photo[2:]),
                                  ({}, 200, photo), ({'Range': f'bytes={len(photo)}-'}, 416, b'')):
        stream.request('GET', granted['url'], headers=headers)
        response = stream.getresponse()
        assert (response.status, response.read()) == (status, body), (headers, response.status)
        if status != 416:
            assert response.getheader('Content-Type') == 'image/png', response.getheaders()
    stream.request('GET', '/media/not-a-token/x.png')
    response = stream.getresponse()
    assert response.status == 404 and response.read() == b''
    stream.close()
    print('PASS an owner photo is kept by content and its media URL streams byte ranges')
    return granted['url']


def owner_upload(port, token, epoch):
    """A 200 MiB video uploads in pieces, resumes across a reconnect where the
    server is, sends as a playable kept video, and its upload goes once cancelled."""
    video = (ROOT / 'fixtures/media/tiny.mp4').read_bytes()
    video += bytes(200 * 1024 * 1024 - len(video))
    digest = hashlib.sha256(video).hexdigest()

    def connect():
        client = Client(port)
        client.send({'type': 'hello', 'token': token, 'epoch': epoch, 'cursor': '0'})
        client.until(lambda f: f['type'] in ('welcome', 'snapshot'), 'resume')
        return client

    def status(client):
        return client.until(lambda f: f['type'] == 'upload_status', 'upload status', timeout=60)

    start = {'type': 'upload_start', 'upload': 'smoke-video', 'kind': 'video', 'mime': 'video/mp4',
             'size': len(video), 'file_name': 'big.mp4'}
    client = connect()
    client.send(start)
    current = status(client)
    assert current['received'] == 0 and current['chunk'] > 0, current
    chunk = current['chunk']
    started = time.monotonic()
    offset, dropped = 0, False
    while not current.get('complete'):
        assert 'message' not in current, current
        if not dropped and offset >= len(video) // 2:
            # The connection drops mid-upload; a new one resumes at what the server holds.
            client.close()
            client = connect()
            client.send(start)
            current = status(client)
            assert current['received'] == offset, (current, offset)
            dropped = True
        client.send({'type': 'upload_chunk', 'upload': 'smoke-video', 'offset': offset,
                     'data': base64.b64encode(video[offset:offset + chunk]).decode()})
        current = status(client)
        offset = current['received']
    assert offset == len(video) and dropped
    seconds = time.monotonic() - started
    client.send({'type': 'send', 'client_id': 'smoke-video', 'topic': None, 'text': 'the big one',
                 'attachments': [{'kind': 'video', 'mime': 'video/mp4', 'upload': 'smoke-video'}]})
    client.until(lambda f: f['type'] == 'sent' and f['client_id'] == 'smoke-video', 'sent', timeout=60)
    shown = client.until(lambda f: f['type'] == 'message' and f['message'].get('client_id') == 'smoke-video',
                         'the video message')['message']
    assert shown['kind'] == 'video' and shown['from'] == 'owner', shown
    blob = shown['blobs'][0]
    assert blob['id'] == 'm-' + digest[:32], blob
    assert (blob['mime'], blob['size'], blob['file_name']) == ('video/mp4', len(video), 'big.mp4'), blob
    assert blob['duration_ms'] > 0 and blob['width'] > 0, blob
    client.send({'type': 'upload_cancel', 'upload': 'smoke-video'})
    client.send({'type': 'media', 'request': 'smoke-video', 'blob': blob['id']})
    granted = client.until(lambda f: f['type'] == 'media_result' and f['request'] == 'smoke-video', 'media')
    stream = http.client.HTTPConnection('127.0.0.1', port, timeout=10)
    tail = len(video) - 4
    stream.request('GET', granted['url'], headers={'Range': f'bytes={tail}-'})
    response = stream.getresponse()
    assert (response.status, response.read()) == (206, video[tail:]), response.status
    assert response.getheader('Content-Type') == 'video/mp4'
    stream.close()
    # Cancelled: sending it again names nothing.
    client.send({'type': 'send', 'client_id': 'smoke-video-2', 'topic': None,
                 'attachments': [{'kind': 'video', 'mime': 'video/mp4', 'upload': 'smoke-video'}]})
    client.until(lambda f: f['type'] == 'send_failed' and f['client_id'] == 'smoke-video-2', 'refused resend')
    client.close()
    print(f'PASS a 200 MiB video uploads in pieces in {seconds:.1f}s, resumes after a drop, and sends as a kept video')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--binary', type=Path, default=build.BIN / 'vendetta')
    binary = parser.parse_args().binary.resolve(strict=True)
    plugin = binary.parent / 'vendetta-app'
    assert plugin.is_file(), 'Build vendetta-app beside vendetta'
    with tempfile.TemporaryDirectory(prefix='vt-at-', dir='/tmp') as temporary:
        root = Path(temporary)
        env = dict(os.environ)
        for variable in ('XDG_STATE_HOME', 'XDG_CONFIG_HOME', 'XDG_CACHE_HOME',
                         'XDG_DATA_HOME', 'XDG_RUNTIME_DIR'):
            directory = root / variable.lower()
            directory.mkdir(mode=0o700)
            env[variable] = str(directory)
        env.pop('VENDETTA_CONFIG', None)
        # What Claude Code and Codex cached for their pickers, read fresh by `options`.
        claude_config = root / 'claude'
        (claude_config / 'cache/model-catalog').mkdir(parents=True)
        organization = '00000000-0000-4000-8000-000000000001'
        (claude_config / '.claude.json').write_text(json.dumps({
            'oauthAccount': {'organizationUuid': organization},
            'additionalModelOptionsCache': [
                {'value': 'claude-fable-5-2[1m]', 'label': 'Fable', 'description': ''},
                {'value': 'claude-extra', 'label': 'Extra', 'description': ''}]}))
        (claude_config / f'cache/model-catalog/{organization}-0d72942d47fd-cc.json').write_text(json.dumps({
            'fetchedAt': 1, 'catalog': {'config': {
                'models': [{'id': f'claude-{name}', 'name': shown, 'section': 'main'}
                           for name, shown in (('opus-5-5', 'Opus 5.5'), ('fable-5-2', 'Fable 5.2'),
                                               ('sonnet-5-5', 'Sonnet 5.5'), ('haiku-5-5', 'Haiku 5.5'))],
                'provider_alias_targets': {alias: {'default': f'claude-{alias}-{version}'} for alias, version
                                           in (('opus', '5-5'), ('fable', '5-2'), ('sonnet', '5-5'), ('haiku', '5-5'))}}}}))
        codex_home = root / 'codex'
        codex_home.mkdir()
        (codex_home / 'models_cache.json').write_text(json.dumps({'models': [
            {'slug': 'gpt-b', 'visibility': 'list', 'priority': 2},
            {'slug': 'gpt-hidden', 'visibility': 'hide', 'priority': 1},
            {'slug': 'gpt-a', 'visibility': 'list', 'priority': 1}]}))
        env['CLAUDE_CONFIG_DIR'] = str(claude_config)
        env['CODEX_HOME'] = str(codex_home)
        port = free_port()
        (Path(env['XDG_CONFIG_HOME']) / 'vendetta').mkdir()
        tmux = root / 'tmux.sock'
        (Path(env['XDG_CONFIG_HOME']) / 'vendetta/config.toml').write_text(
            f'[plugins.terminal-tmux]\nsocket = "{tmux}"\n'
            f'[plugins.app]\nlisten = "127.0.0.1:{port}"\n'
            f'public_url = "wss://example.invalid:{port}/v1"\n')
        command = [str(binary), '--socket', str(tmux), 'notify']
        log = (root / 'worker.log').open('w')
        worker = subprocess.Popen(command + ['run'], env=env, stdin=subprocess.DEVNULL,
                                  stdout=log, stderr=subprocess.STDOUT)
        try:
            wait_for(lambda: 'app=running' in subprocess.run(
                command + ['status'], env=env, capture_output=True, text=True, timeout=20).stdout,
                'messaging plugin running', REPLY)

            pairing = subprocess.run([str(plugin), 'pair'], env=env, capture_output=True,
                                     text=True, timeout=20, check=True).stdout
            code = re.search(r'Pairing code: ([A-Z0-9-]+)', pairing).group(1)
            assert f'example.invalid%3A{port}' in pairing or 'example.invalid' in pairing

            client = Client(port)
            client.send({'type': 'hello', 'token': 'guess'})
            assert client.until(lambda f: f['type'] == 'error', 'refusal')['code'] == 'unauthorized'
            client.close()

            client = Client(port)
            client.send({'type': 'pair', 'code': code, 'device_name': 'Smoke iPhone'})
            paired = client.until(lambda f: f['type'] == 'paired', 'paired')
            snapshot = client.until(lambda f: f['type'] == 'snapshot', 'snapshot')
            token = paired['token']
            client.close()

            client = Client(port)
            client.send({'type': 'hello', 'token': token, 'epoch': snapshot['epoch'],
                         'cursor': str(snapshot['seq'])})
            welcome = client.until(lambda f: f['type'] in ('welcome', 'snapshot'), 'resume')
            assert welcome['type'] == 'welcome', welcome
            harnesses(client, welcome, env)
            # No Master here: /agents in the root opens the new-session picker, New chat first.
            client.send({'type': 'send', 'client_id': 'smoke-1', 'topic': None, 'text': '/agents'})
            frames = []
            client.until(lambda f: frames.append(f) or f['type'] == 'delivered', 'router consumed the input')
            sent = next(f for f in frames if f['type'] == 'sent')
            assert any(f['type'] == 'delivered' and f['id'] == sent['id'] for f in frames)
            reply = next((f for f in frames if f['type'] == 'message' and f['message']['from'] == 'agent'), None) \
                or client.until(lambda f: f['type'] == 'message' and f['message']['from'] == 'agent', 'router reply')
            assert reply['message'].get('topic') is None
            assert reply['message']['text'].startswith('New agent session'), reply
            assert reply['message']['buttons'][0][0]['text'] == 'New chat', reply
            sentinel = 'app smoke private sentinel'
            client.send({'type': 'send', 'client_id': 'smoke-2', 'topic': None, 'text': sentinel})
            # While the picker is open, root text goes to no agent; it says so in the chat.
            held = client.until(lambda f: f['type'] == 'message' and f['message']['from'] == 'agent'
                                and 'Session selection is active' in f['message']['text'], 'picker guard')
            assert held['message'].get('topic') is None, held
            # Cancel closes the picker; root text is the router's again.
            cancel = next(button for row in reply['message']['buttons'] for button in row
                          if button.get('role') == 'cancel')
            client.send({'type': 'press', 'topic': None, 'message': reply['message']['id'],
                         'data': cancel['data']})
            client.until(lambda f: f['type'] == 'message' and f['message']['from'] == 'agent'
                         and 'Session selection is active' not in f['message']['text'], 'picker closed')
            client.send({'type': 'ping'})
            client.until(lambda f: f['type'] == 'pong', 'pong')

            delete_history(client, env, root, binary)
            media_url = owner_media(client, port)
            owner_upload(port, token, snapshot['epoch'])

            # Missed events arrive as one batch after the welcome.
            behind = Client(port)
            behind.send({'type': 'hello', 'token': token, 'epoch': snapshot['epoch'],
                         'cursor': str(snapshot['seq'])})
            assert behind.frame()['type'] == 'welcome'
            batch = behind.frame()
            assert batch['type'] == 'events', batch
            assert batch['seq'] >= max(event['seq'] for event in batch['events'])
            texts = [event['message']['text'] for event in batch['events'] if event['type'] == 'message']
            assert any(text.startswith('New agent session') for text in texts), texts
            assert sentinel in texts, texts
            behind.close()

            state = Path(env['XDG_STATE_HOME'])
            for path in state.rglob('*'):
                if path.is_file():
                    assert sentinel.encode() not in path.read_bytes(), f'message text persisted in {path}'
                    assert PAGE_SENTINEL.encode() not in path.read_bytes(), f'page text persisted in {path}'
                    assert token.encode() not in path.read_bytes(), f'device token persisted in {path}'

            devices = json.loads(subprocess.run([str(plugin), 'devices'], env=env,
                                                capture_output=True, text=True, check=True).stdout)
            assert [device['name'] for device in devices] == ['Smoke iPhone'], devices
            subprocess.run([str(plugin), 'revoke', '--', devices[0]['id']], env=env,
                           capture_output=True, check=True)
            assert client.until(lambda f: f['type'] == 'error', 'revocation')['code'] == 'unauthorized'
            client.close()
            revoked = http.client.HTTPConnection('127.0.0.1', port, timeout=10)
            revoked.request('GET', media_url, headers={'Range': 'bytes=0-1'})
            assert revoked.getresponse().status == 404, 'a revoked device kept its media URL'
            revoked.close()
            print('PASS revoking the device ends its media URLs')
            print('app transport smoke passed')
        except BaseException:
            log.flush()
            print((root / 'worker.log').read_text()[-4000:])
            raise
        finally:
            subprocess.run(command + ['stop'], env=env, capture_output=True, timeout=30)
            try:
                worker.wait(timeout=30)
            except subprocess.TimeoutExpired:
                worker.kill()
            log.close()


if __name__ == '__main__':
    main()
