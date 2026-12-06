#!/usr/bin/env python3
"""The voice provider plugin on an owned worker, against stand-ins: a scripted
hub plugin (serving `voice`), a scripted brain plugin (`fake-brain`), a loopback
ElevenLabs REST API, a scripted ElevenLabs upstream client, and the real
Tailscale plugin on the stand-in `tailscale` (tests/stand_in_instances.py).

Checks: without `public_url`, the provider's `expose_public` is published with
Funnel and its address read back; the engine is kept to it with privacy on; only the hub is
offered and starts calls, with a signed URL per call; ElevenLabs' unsigned call
is refused, a signed one goes live; an owner turn reaches the brain and its words
come back under the turn's event_id, the hub hearing thinking then not; a newer
turn makes the older one stale, "..." ends unspoken, a repeat is ignored; a turn
past its bound ends and the rest is cut; the brain's speak becomes a nudge the
client's nudged turn answers as a floor turn; pings are answered; the brain may
not stop a call; the hub's stop closes ElevenLabs' side, and ElevenLabs' close
ends the next call with `upstream`. No ElevenLabs, credentials, or network.

Usage, after cargo build --profile itest --locked: tests/voice_provider.py
"""
import base64
import hashlib
import hmac
import http.server
import json
import os
from pathlib import Path
import socket
import subprocess
import sys
import tempfile
import threading
import time
from fixtures import build  # noqa: E402

sys.path.insert(0, str(Path(__file__).resolve().parent))
import owned_worker  # noqa: E402,F401  (own terminal; stops this test's processes)
from app_transport import Client, wait_for  # noqa: E402
from fixtures.waiting import free_port  # noqa: E402

HERE = Path(__file__).resolve().parent
BINARY = build.BIN / 'vendetta'
PROVIDER = BINARY.parent / 'vendetta-voice-elevenlabs'
TAILSCALE = BINARY.parent / 'vendetta-tailscale'
KIND = 'elevenlabs-websocket'
KEY = 'test-elevenlabs-key'
UPSTREAM_KEY = hashlib.sha256(KEY.encode()).digest()
# Where the stand-in node's Funnel publishes the provider's path.
PUBLIC_URL = 'wss://arch.test.ts.net:8443/voice'
TURN_MS = 1500

# A scripted plugin: serves its methods with `answer`, logs every call it gets,
# and runs the test's commands (JSON lines in a file) as its own service calls.
COMMON = r'''
import json, os, socket, sys, threading, time
log = open(sys.argv[1], 'a', buffering=1)
commands = sys.argv[2]
threading.Thread(target=lambda: (sys.stdin.read(), os._exit(0)), daemon=True).start()
control = socket.socket(socket.AF_UNIX); control.connect(os.environ["VENDETTA_CONTROL_SOCKET"])
stream = control.makefile()
lock = threading.Lock()
pending = {}
counter = [0]
events = []
def call(method, params):
    with lock:
        counter[0] += 1
        ident = counter[0]
        waiter = threading.Event()
        pending[ident] = [waiter, None]
        control.sendall((json.dumps({"type": "request", "id": ident, "method": method, "params": params}) + "\n").encode())
    waiter.wait(30)
    return pending.pop(ident)[1] or {}
def reader():
    for line in stream:
        frame = json.loads(line)
        if frame.get("type") == "response":
            entry = pending.get(frame["id"])
            if entry:
                entry[1] = frame
                entry[0].set()
        elif frame.get("type") == "event":
            events.append(frame["event"])
threading.Thread(target=reader, daemon=True).start()
def say(*words):
    log.write(" ".join(str(word) for word in words) + "\n")
def service(name, method, args):
    return call("service_call", {"service": name, "method": method, "args": args})
def run_commands():
    done = 0
    while True:
        lines = open(commands).read().splitlines() if os.path.exists(commands) else []
        for line in lines[done:]:
            command = json.loads(line)
            reply = service(command["service"], command["method"], command["args"])
            outcome = reply.get("result") if "result" in reply else {"error": reply.get("error")}
            say("result", command["id"], json.dumps(outcome, sort_keys=True))
        done = len(lines)
        time.sleep(0.05)
def serve(name, methods, answer):
    call("hello", {"plugin": name, "protocol": 1})
    declared = [{"name": method, "callers": ["plugin"]} for method in methods]
    call("set_services", {"services": [{"name": service_name, "methods": declared}]})
    call("subscribe", {"topics": ["service_calls"]})
    call("report_health", {"state": "running"})
    threading.Thread(target=run_commands, daemon=True).start()
    say("ready")
    def one(event):
        taken = call("service_take", {"call": event["call"]}).get("result")
        if not taken:
            return
        args = dict(taken["args"])
        say("got", taken["method"], json.dumps(args, sort_keys=True))
        after = answer(taken["method"], args)
        call("service_reply", {"call": event["call"], "result": {}})
        if after:
            after()
    while True:
        while events:
            event = events.pop(0)
            if event.get("kind") == "service_call":
                threading.Thread(target=one, args=(event,), daemon=True).start()
        time.sleep(0.02)
'''

HUB = COMMON + r'''
service_name = "voice"
serve("fake-hub", ["live", "phase", "event", "focus", "ended"], lambda method, args: None)
'''

BRAIN = COMMON + r'''
service_name = "fake-brain"
def answer(method, args):
    if method != "turn":
        return None
    def words(*pieces):
        for index, text in enumerate(pieces):
            reply = service("voice-elevenlabs", "say", {"call": args["call"], "turn": args["turn"],
                                                         "text": text, "final": index == len(pieces) - 1})
            say("said", args["turn"], json.dumps(reply.get("result", reply.get("error")), sort_keys=True))
    if args["kind"] == "floor":
        return lambda: words("Floor words.")
    if args["text"] == "hello":
        return lambda: words("Hi", " there.")
    return None
serve("fake-brain", ["open", "turn", "focus", "close"], answer)
'''


class Rest(http.server.BaseHTTPRequestHandler):
    """ElevenLabs' REST API, as much as the provider uses."""
    engines = []
    minted = [0]

    def log_message(self, *_):
        pass

    def answer(self, status, body):
        data = json.dumps(body).encode()
        self.send_response(status)
        self.send_header('Content-Type', 'application/json')
        self.send_header('Content-Length', str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def handle_any(self):
        if self.headers.get('xi-api-key') != KEY:
            return self.answer(401, {'detail': 'invalid key'})
        length = int(self.headers.get('Content-Length') or 0)
        body = json.loads(self.rfile.read(length) or b'null')
        path = self.path.split('?')[0]
        if self.command == 'GET' and path == '/v1/speech-engine':
            listed = [{'speech_engine_id': id, 'name': engine['name']} for id, engine in self.engines]
            return self.answer(200, {'speech_engines': listed, 'has_more': False})
        if self.command == 'POST' and path == '/v1/speech-engine':
            self.engines.append(('seng_1', body))
            return self.answer(200, {'speech_engine_id': 'seng_1'})
        if self.command == 'PATCH' and path == '/v1/speech-engine/seng_1':
            self.engines[0] = ('seng_1', body)
            return self.answer(200, {'speech_engine_id': 'seng_1'})
        if self.command == 'GET' and path == '/v1/convai/conversation/get-signed-url':
            self.minted[0] += 1
            n = self.minted[0]
            return self.answer(200, {'signed_url': f'wss://api.elevenlabs.invalid/v1/c?conversation_id=conv_{n}',
                                     'conversation_id': f'conv_{n}'})
        return self.answer(404, {})

    do_GET = do_POST = do_PATCH = handle_any


def token(conversation=None, key=UPSTREAM_KEY):
    def part(value):
        return base64.urlsafe_b64encode(json.dumps(value).encode()).rstrip(b'=').decode()
    now = int(time.time())
    claims = {'iss': 'https://api.elevenlabs.io/convai/speech-engine', 'sub': 'convai_speech_engine_upstream',
              'iat': now, 'exp': now + 300}
    if conversation:
        claims['conversation_id'] = conversation
    signed = part({'alg': 'HS256', 'typ': 'JWT'}) + '.' + part(claims)
    signature = hmac.new(key, signed.encode(), hashlib.sha256).digest()
    return signed + '.' + base64.urlsafe_b64encode(signature).rstrip(b'=').decode()


class ElevenLabs(Client):
    """ElevenLabs' side of the upstream: one call, signed or not."""

    def __init__(self, port, signed=None):
        self.sock = socket.create_connection(('127.0.0.1', port), timeout=10)
        key = base64.b64encode(os.urandom(16)).decode()
        auth = f'X-Elevenlabs-Speech-Engine-Authorization: {signed}\r\n' if signed else ''
        self.sock.sendall((f'GET /voice HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nUpgrade: websocket\r\n'
                           f'Connection: Upgrade\r\nSec-WebSocket-Key: {key}\r\n{auth}'
                           'Sec-WebSocket-Version: 13\r\n\r\n').encode())
        response = b''
        while b'\r\n\r\n' not in response:
            chunk = self.sock.recv(4096)
            assert chunk, 'handshake closed'
            response += chunk
        head, self.buffer = response.split(b'\r\n\r\n', 1)
        self.status = int(head.split()[1])
        self.pending = []

    def turn(self, event_id, text):
        self.send({'type': 'user_transcript', 'event_id': event_id, 'user_transcript': [
            {'role': 'user', 'content': 'earlier words'}, {'role': 'agent', 'content': 'ok'},
            {'role': 'user', 'content': text}]})

    def response(self, event_id, timeout=10):
        frame = self.until(lambda f: f['type'] in ('agent_response', 'closed'), f'turn {event_id}', timeout)
        assert frame.get('event_id') == event_id, (event_id, frame)
        return frame

    def spoken(self, event_id, timeout=10):
        """What turn `event_id` says, through its final."""
        words = ''
        while True:
            frame = self.response(event_id, timeout)
            if frame['is_final']:
                return words
            words += frame['content']


class Plugin:
    """A scripted plugin's log and command file."""

    def __init__(self, root, name):
        self.log = root / f'{name}.log'
        self.commands = root / f'{name}.commands'
        self.sent = 0

    def lines(self):
        return self.log.read_text().splitlines() if self.log.exists() else []

    def logged(self, predicate, description, timeout=20):
        return wait_for(lambda: next((line for line in self.lines() if predicate(line)), None),
                        f'{self.log.name}: {description}; it has {self.lines()[-12:]}', timeout)

    def got(self, method, count=1, timeout=20):
        """The args of the `count`th `method` call it got."""
        def found():
            calls = [json.loads(line.split(' ', 2)[2]) for line in self.lines()
                     if line.startswith(f'got {method} ')]
            return calls[count - 1] if len(calls) >= count else None
        return wait_for(found, f'{self.log.name}: {method} x{count}; it has {self.lines()[-12:]}', timeout)

    def calls(self, method):
        return [line for line in self.lines() if line.startswith(f'got {method} ')]

    def run(self, service, method, args):
        """Runs a service call as this plugin and returns its outcome."""
        self.sent += 1
        ident = self.sent
        with self.commands.open('a') as file:
            file.write(json.dumps({'id': ident, 'service': service, 'method': method, 'args': args}) + '\n')
        line = self.logged(lambda line: line.startswith(f'result {ident} '), f'result {ident}')
        return json.loads(line.split(' ', 2)[2])


def main():
    assert BINARY.exists() and PROVIDER.exists() and TAILSCALE.exists(), \
        'Build first: cargo build --profile itest --locked'
    with tempfile.TemporaryDirectory(prefix='vt-vp-', dir='/tmp') as temporary:
        root = Path(temporary)
        env = {key: value for key, value in os.environ.items() if not key.startswith(('TMUX', 'VENDETTA'))}
        for variable in ('XDG_STATE_HOME', 'XDG_CONFIG_HOME', 'XDG_CACHE_HOME', 'XDG_DATA_HOME', 'XDG_RUNTIME_DIR'):
            directory = root / variable.lower()
            directory.mkdir(mode=0o700)
            env[variable] = str(directory)
        env['VENDETTA_TEST_VOICE_TURN_MS'] = str(TURN_MS)
        # The stand-in keeps its node in this test's folder.
        (root / 'bin').mkdir()
        for program in ('tailscale', 'curl'):
            (root / 'bin' / program).symlink_to(HERE / 'stand_in_instances.py')
        env['VENDETTA_INSTANCE_ROOT'] = str(root / 'instances')
        rest = http.server.ThreadingHTTPServer(('127.0.0.1', 0), Rest)
        threading.Thread(target=rest.serve_forever, daemon=True).start()
        listen = free_port()
        tmux = root / 'tmux.sock'
        hub, brain = Plugin(root, 'hub'), Plugin(root, 'brain')
        (root / 'hub.py').write_text(HUB)
        (root / 'brain.py').write_text(BRAIN)
        (Path(env['XDG_CONFIG_HOME']) / 'vendetta').mkdir()
        (Path(env['XDG_CONFIG_HOME']) / 'vendetta/config.toml').write_text(
            f'[plugins.terminal-tmux]\nsocket = "{tmux}"\n'
            f'[plugins.voice-elevenlabs]\ncommand = ["{PROVIDER}"]\n'
            f'token = {{ command = ["/bin/sh", "-c", "printf {KEY}"] }}\nvoice = "JBFqnCBsd6RMkjVDRZzb"\n'
            f'listen = "127.0.0.1:{listen}"\n'
            f'endpoint = "http://127.0.0.1:{rest.server_address[1]}"\n'
            f'[plugins.tailscale]\ncommand = ["{TAILSCALE}"]\ntailscale = ["{root}/bin/tailscale"]\n'
            f'curl = "{root}/bin/curl"\npublic = ["voice-elevenlabs"]\n'
            f'[plugins.fake-hub]\ncommand = ["{sys.executable}", "{root / "hub.py"}", "{hub.log}", "{hub.commands}"]\n'
            f'[plugins.fake-brain]\ncommand = ["{sys.executable}", "{root / "brain.py"}", "{brain.log}", '
            f'"{brain.commands}"]\n')
        command = [str(BINARY), '--socket', str(tmux), 'notify']
        log = (root / 'worker.log').open('w')
        worker = subprocess.Popen(command + ['run'], env=env, stdin=subprocess.DEVNULL,
                                  stdout=log, stderr=subprocess.STDOUT)
        try:
            wait_for(lambda: all(f'{name}=running' in subprocess.run(
                command + ['status'], env=env, capture_output=True, text=True, timeout=20).stdout
                for name in ('voice-elevenlabs', 'fake-hub', 'fake-brain', 'tailscale')), 'the plugins running',
                timeout=60)
            hub.logged(lambda line: line == 'ready', 'ready')
            brain.logged(lambda line: line == 'ready', 'ready')

            # Offered once Funnel publishes its path and the worker has the report.
            wait_for(lambda: hub.run('voice-elevenlabs', 'offer', {}) == {'transports': [KIND]},
                     'offered at its public address', timeout=60)
            logged = [json.loads(line) for line in (root / 'log.jsonl').read_text().splitlines()]
            assert ['tailscale', 'funnel', '--bg', '--https=8443', '--set-path', '/voice',
                    f'http://127.0.0.1:{listen}/voice'] in logged, logged
            assert 'refused' in json.dumps(brain.run('voice-elevenlabs', 'offer', {})), 'the brain is not the hub'
            print('PASS its path is published with Funnel, and only the hub is offered')

            call = 'c1' * 16
            start = {'call': call, 'brain': 'fake-brain', 'transports': [KIND], 'max_seconds': 600}
            assert 'refused' in json.dumps(brain.run('voice-elevenlabs', 'start', start))
            started = hub.run('voice-elevenlabs', 'start', start)
            assert started['transport'] == {'kind': KIND, 'url': 'wss://api.elevenlabs.invalid/v1/c?conversation_id=conv_1'}, started
            assert started['expires_ms'] > time.time() * 1000, started
            engine = Rest.engines[-1][1]
            assert engine['speech_engine']['ws_url'] == PUBLIC_URL, engine
            assert engine['privacy'] == {'record_voice': False, 'retention_days': 0,
                                         'delete_transcript_and_pii': True, 'delete_audio': True}, engine
            assert engine['auth'] == {'enable_auth': True} and engine['cascade_timeout_seconds'] == 15, engine
            assert ElevenLabs(listen).status == 403
            assert ElevenLabs(listen, token(key=b'x' * 32)).status == 403
            upstream = ElevenLabs(listen, token('conv_1'))
            assert upstream.status == 101
            upstream.send({'type': 'init', 'conversation_id': 'conv_1'})
            assert hub.got('live') == {'call': call}
            print('PASS the hub starts a call with its signed URL on an engine kept to the Funnel address, '
                  'and only its signed upstream goes live')

            upstream.turn(1, 'hello')
            assert brain.got('turn') == {'call': call, 'turn': 1, 'kind': 'owner', 'text': 'hello', 'max_ms': TURN_MS}
            assert upstream.spoken(1) == 'Hi there.'
            assert hub.got('phase', 1) == {'call': call, 'thinking': True}
            assert hub.got('phase', 2) == {'call': call, 'thinking': False}
            print('PASS an owner turn reaches the brain and its words come back under its event_id')

            upstream.turn(2, 'tell me everything')
            brain.got('turn', 2)
            assert brain.run('voice-elevenlabs', 'say', {'call': call, 'turn': 2, 'text': 'Part one.'}) == {}
            assert upstream.response(2)['content'] == 'Part one.'
            upstream.turn(3, '...')
            assert upstream.response(3)['is_final'] is True
            assert brain.run('voice-elevenlabs', 'say', {'call': call, 'turn': 2, 'text': 'Part two.'}) == {'stale': True}
            upstream.turn(3, '...')
            upstream.turn(2, 'tell me everything')
            upstream.turn(4, 'take your time')
            # The brain's next turn is 4: the repeats never reached it.
            assert brain.got('turn', 3)['turn'] == 4, brain.calls('turn')
            print('PASS a newer turn makes the older stale, "..." ends unspoken, repeats are ignored')

            started_at = time.monotonic()
            assert upstream.response(4, timeout=10)['is_final'] is True
            assert time.monotonic() - started_at >= TURN_MS / 1000 - 0.3
            assert brain.run('voice-elevenlabs', 'say', {'call': call, 'turn': 4, 'text': 'Late.'}) == {'cut': True}
            print('PASS a turn past its bound ends and the rest is cut')

            assert brain.run('voice-elevenlabs', 'speak', {'call': call, 'continue': True}) == {}
            # The wordless turns before ("..." and the cut one) told the client no answer comes.
            events = wait_for(lambda: (lambda e: e if e and e[-1]['kind'] == 'nudge' else None)(
                [json.loads(line.split(' ', 2)[2])['event'] for line in hub.calls('event')]), 'the nudge')
            assert len(events) >= 3 and all(e == {'kind': 'unanswered'} for e in events[:-1]), events
            nudge = events[-1]
            assert nudge['kind'] == 'nudge' and len(nudge['nonce']) == 32, nudge
            # The rest of a cut answer: the client sends it once the piece before it played.
            assert nudge['continue'] is True, nudge
            assert hub.run('voice-elevenlabs', 'client', {'call': call, 'event': {'kind': 'nudged', 'nonce': nudge['nonce']}}) == {}
            upstream.turn(5, f'⟦vt {nudge["nonce"]}⟧')
            assert brain.got('turn', 4) == {'call': call, 'turn': 5, 'kind': 'floor', 'text': '', 'max_ms': TURN_MS}
            assert upstream.spoken(5) == 'Floor words.'
            print('PASS the brain\'s speak is a nudge whose turn is the brain\'s floor')

            upstream.send({'type': 'ping', 'event_id': 9})
            assert upstream.until(lambda f: f['type'] == 'pong', 'pong') == {'type': 'pong', 'event_id': 9}
            assert 'refused' in json.dumps(brain.run('voice-elevenlabs', 'stop', {'call': call, 'reason': 'x'}))
            assert hub.run('voice-elevenlabs', 'stop', {'call': call, 'reason': 'stopped'}) == {}
            upstream.until(lambda f: f['type'] == 'closed', 'the upstream closed')
            assert not hub.calls('ended'), 'the hub stopped it'
            print('PASS pings are answered, only the hub stops a call, and its stop closes the upstream')

            second = 'c2' * 16
            hub.run('voice-elevenlabs', 'start', dict(start, call=second))
            upstream = ElevenLabs(listen, token())
            upstream.send({'type': 'init', 'conversation_id': 'conv_2'})
            assert hub.got('live', 2) == {'call': second}
            upstream.send({'type': 'close'})
            assert hub.got('ended') == {'call': second, 'reason': 'upstream'}
            print('PASS ElevenLabs\' close ends the call with upstream')
        except BaseException:
            log.flush()
            print((root / 'worker.log').read_text()[-4000:])
            for plugin in (hub, brain):
                print(plugin.log.name, plugin.lines()[-30:])
            raise
        finally:
            subprocess.run(command + ['stop'], env=env, capture_output=True, timeout=30)
            try:
                worker.wait(timeout=30)
            except subprocess.TimeoutExpired:
                worker.kill()
            log.close()
            rest.shutdown()
    print('voice provider passed')


if __name__ == '__main__':
    try:
        main()
    except AssertionError as error:
        print(f'FAIL {error}', file=sys.stderr)
        sys.exit(1)
