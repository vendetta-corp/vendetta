"""The ElevenLabs half of tests/voice_live.py: a real call, by hand.

An owned worker runs the real `voice-elevenlabs` provider, the real `voice-brain`
(Sonnet, low effort, on your Claude login through a wrapper only its model process
runs), a stand-in hub, and the real `tailscale` plugin, which publishes the
provider's `/voice` with Funnel on 8443 through a guard that runs only the reads
and that one path's `funnel` commands. The agent is real Claude Code with the owned
Mod on a tiny repository, answering from a scripted loopback model. A scripted
ElevenLabs client speaks synthesized turns (espeak-ng) into the call's signed URL:
a discussion that must not send, "go ahead" that sends, "what is it doing", a
barge-in during the answer, and "stop it", which interrupts the agent. Prints each
turn's end of speech to first audio.

`--dry-run` needs no key and no ElevenLabs: the same worker, Funnel publish and
restore, and agent, with the hub making the brain's send (`plugin_prompt` as
Voice) and stop (`interrupt_agent`) itself, and every turn synthesized.

Your node and account are left as they were: `tailscale serve status` must match
before and after (8443 free before, `/voice` turned off after if it stayed); the
one engine the provider keeps, "Vendetta", is patched back to what it was when it
existed, and any other engine the run creates is deleted and checked gone (404).
The key is read only from the file `vendetta secret exec --file` names.
"""
import array
import base64
import http.server
import json
import os
from pathlib import Path
import shutil
import socket
import ssl
import statistics
import struct
import subprocess
import sys
import tempfile
import threading
import time
import urllib.error
import urllib.parse
import urllib.request

sys.path.insert(0, str(Path(__file__).resolve().parent))
import owned_worker  # noqa: E402
import tmux_control  # noqa: E402
from fixtures import git_env  # noqa: E402
from fixtures.waiting import free_port  # noqa: E402

KEY_FILE = 'VENDETTA_TEST_ELEVENLABS_KEY_FILE'
BINARY = tmux_control.BINARY
PROVIDER = BINARY.with_name('vendetta-voice-elevenlabs')
BRAIN = BINARY.with_name('vendetta-voice-brain')
CLAUDE = BINARY.with_name('vendetta-harness-claude')
TAILSCALE = BINARY.with_name('vendetta-tailscale')
KIND = 'elevenlabs-websocket'
CALL = 'feedface' * 4
API = 'https://api.elevenlabs.io'
ENGINE = 'Vendetta'
# What the provider sets on its engine; only these are put back.
ENGINE_KEYS = ('name', 'speech_engine', 'asr', 'tts', 'turn', 'conversation', 'privacy', 'auth',
               'language', 'cascade_timeout_seconds')
DUMMY_KEY = 'sk-ant-api03-' + 'v' * 80
SEED = 'Add a divide function to calc.py.'
# The agent's reply to it, about 90 s read out: the read-out turn's text.
SEED_REPLY = (
    'I added divide(a, b) to calc.py. It returns a / b and raises ZeroDivisionError when b is zero. '
    'It does not check that the inputs are numbers yet, and there are no tests for it. '
    'Before writing it I read the whole module. It is small: add is the only function, it has no '
    'docstring, and nothing imports calc from anywhere else in the repository, so the change cannot '
    'break a caller. I kept divide beside add and wrote it the same way, two plain arguments and one '
    'return, so the file still reads as one piece. I chose true division rather than floor division, '
    'because a calculator that turns seven divided by two into three surprises people, and anyone who '
    'wants whole numbers can still round the answer. For zero I let Python raise its own error instead '
    'of returning infinity or None, since a silent value would travel on and fail somewhere harder to '
    'find. There are three things I would do next. First, check that both inputs are numbers, and '
    'decide whether strings that look like numbers count. Second, add a tests file with cases for '
    'whole numbers, fractions, negative values, and zero. Third, give both functions short docstrings, '
    'so the module explains itself when someone opens it for the first time. None of that is started; '
    'say which you want and I will begin with it.')
CHUNK = 3200  # 100 ms of 16 kHz 16-bit mono


def wait(predicate, message, timeout=30, step=.1):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        value = predicate()
        if value:
            return value
        time.sleep(step)
    raise AssertionError(message() if callable(message) else message)


# The agent's model: the seed prompt gets a short report; any later prompt a slow
# command, which only an interrupt ends; a command's result, a last line.
def event(name, data):
    return f'event: {name}\ndata: {json.dumps(data)}\n\n'.encode()


class Model(http.server.BaseHTTPRequestHandler):
    protocol_version = 'HTTP/1.1'
    prompts = []
    seen = []  # one line per request, for a failure's report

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
        # This turn's input: every user message since the model last spoke
        # (Claude Code puts system messages between them).
        blocks = []
        for message in reversed(request['messages']):
            if message['role'] == 'assistant':
                break
            if message['role'] != 'user':
                continue
            content = message['content']
            blocks[:0] = content if isinstance(content, list) else [{'type': 'text', 'text': content}]
        tool = None
        if not request.get('tools'):
            answer = 'Divide function'
        elif any(block.get('type') == 'tool_result' for block in blocks):
            answer = 'The validation is in and its tests pass.'
        elif SEED in json.dumps(blocks):
            answer = SEED_REPLY
        else:
            Model.prompts.append(json.dumps(blocks))
            tool = ('toolu_live_work', 'Bash', {
                'command': 'python3 -c "import time; time.sleep(240)"',
                'description': 'Run the divide tests'})
            answer = ''
        shape = [(m['role'], [b.get('type') for b in m['content']] if isinstance(m['content'], list) else 'str')
                 for m in request['messages'][-4:]]
        Model.seen.append(f"shape={shape} stream={bool(request.get('stream'))} tools={len(request.get('tools') or [])} "
                          f"last={[b.get('type') for b in blocks]} text={json.dumps(blocks)[-160:]!r} "
                          f"-> {'tool' if tool else repr(answer[:30])}")
        message = {'id': 'msg_live', 'type': 'message', 'role': 'assistant', 'model': 'claude-sonnet-4-5',
                   'stop_sequence': None, 'usage': {'input_tokens': 1, 'output_tokens': 1}}
        if not request.get('stream'):
            return self.reply('application/json', json.dumps({
                **message, 'content': [{'type': 'text', 'text': answer or 'ok'}],
                'stop_reason': 'end_turn'}).encode())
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
            out.write(event('content_block_delta', {'type': 'content_block_delta', 'index': 0,
                                                    'delta': {'type': 'text_delta', 'text': answer}}))
            stop = 'end_turn'
        out.write(event('content_block_stop', {'type': 'content_block_stop', 'index': 0}))
        out.write(event('message_delta', {'type': 'message_delta', 'delta': {
            'stop_reason': stop, 'stop_sequence': None}, 'usage': {'output_tokens': 1}}))
        out.write(event('message_stop', {'type': 'message_stop'}))
        out.flush()


# The stand-in hub: serves `voice`, logs each call to hub.jsonl, and runs the
# test's calls (JSON lines in hub.commands) as its own, logging each reply.
HUB = r'''
import json, os, socket, sys, threading, time
folder = sys.argv[1]
threading.Thread(target=lambda: (sys.stdin.read(), os._exit(0)), daemon=True).start()
lock = threading.Lock()
def log(entry):
    with lock, open(os.path.join(folder, "hub.jsonl"), "a") as out:
        out.write(json.dumps(dict(entry, at=time.time())) + "\n")
class Connection:
    def __init__(self, topics=()):
        self.socket = socket.socket(socket.AF_UNIX)
        self.socket.connect(os.environ["VENDETTA_CONTROL_SOCKET"])
        self.stream = self.socket.makefile()
        self.counter, self.events = 0, []
        self.call("hello", {"plugin": "voicehub", "protocol": 1})
        if topics:
            self.call("subscribe", {"topics": list(topics)})
    def call(self, method, params):
        self.counter += 1
        self.socket.sendall((json.dumps({"type": "request", "id": self.counter, "method": method,
                                         "params": params}) + "\n").encode())
        for line in self.stream:
            frame = json.loads(line)
            if frame.get("type") == "event":
                self.events.append(frame["event"])
            elif frame.get("id") == self.counter:
                return frame
    def event(self):
        if self.events:
            return self.events.pop(0)
        frame = json.loads(self.stream.readline())
        return frame.get("event") if frame.get("type") == "event" else None
asks = Connection()
def commands():
    done = 0
    while True:
        path = os.path.join(folder, "hub.commands")
        lines = open(path).read().splitlines() if os.path.exists(path) else []
        for line in lines[done:]:
            command = json.loads(line)
            if command["service"] is None:
                reply = asks.call(command["method"], command["args"])
            else:
                reply = asks.call("service_call", {"service": command["service"], "method": command["method"],
                                                   "args": command["args"]})
            log({"result": command["id"], "reply": reply})
        done = len(lines)
        time.sleep(.05)
threading.Thread(target=commands, daemon=True).start()
serving = Connection(["service_calls"])
method = lambda name: {"name": name, "callers": ["plugin"], "deadline_ms": 2000}
serving.call("set_services", {"services": [
    {"name": "voice", "methods": [method(m) for m in ("live", "phase", "event", "focus", "ended")]}]})
serving.call("report_health", {"state": "running"})
while True:
    event = serving.event()
    if not event or event.get("kind") != "service_call":
        continue
    taken = serving.call("service_take", {"call": event["call"]}).get("result")
    if not taken:
        continue
    log({"got": taken["method"], "args": taken["args"], "from": taken.get("caller", {}).get("plugin")})
    result = {"topic": "topic-1"} if taken["method"] == "focus" else {}
    serving.call("service_reply", {"call": event["call"], "result": result})
'''

# Runs only what publishing the provider's path needs; anything else is refused
# and logged, so no other entry on the node is touched.
GUARD = r'''#!{python}
import json, os, sys
args = sys.argv[1:]
allowed = [["status", "--json", "--peers=false"], ["serve", "status", "--json"],
           ["funnel", "--bg", "--https=8443", "--set-path", "/voice", "http://127.0.0.1:{port}/voice"],
           ["funnel", "--https=8443", "--set-path", "/voice", "off"]]
with open({log!r}, "a") as out:
    out.write(json.dumps({{"args": args, "allowed": args in allowed}}) + "\n")
if args not in allowed:
    print("refused by the test's guard", file=sys.stderr)
    sys.exit(1)
os.execv({tailscale!r}, [{tailscale!r}, *args])
'''


class Hub:
    def __init__(self, folder):
        self.folder, self.sent, self.lock = folder, 0, threading.Lock()

    def entries(self):
        path = self.folder / 'hub.jsonl'
        return [json.loads(line) for line in path.read_text().splitlines()] if path.exists() else []

    def got(self, method):
        return [entry for entry in self.entries() if entry.get('got') == method]

    def call(self, service, method, args, timeout=30):
        with self.lock:
            self.sent += 1
            ident = self.sent
            with (self.folder / 'hub.commands').open('a') as out:
                out.write(json.dumps({'id': ident, 'service': service, 'method': method, 'args': args}) + '\n')
        entry = wait(lambda: next((e for e in self.entries() if e.get('result') == ident), None),
                     f'the hub\'s {method}', timeout)
        return entry['reply']


class Rest:
    """ElevenLabs' REST API with the key read from its file, never shown."""

    def __init__(self, key_file):
        self.key = Path(key_file).read_text().strip()

    def request(self, method, path, body=None):
        data = json.dumps(body).encode() if body is not None else None
        request = urllib.request.Request(API + path, data=data, method=method, headers={
            'xi-api-key': self.key, 'content-type': 'application/json'})
        try:
            with urllib.request.urlopen(request, timeout=20) as response:
                raw = response.read()
                return response.status, json.loads(raw) if raw else None
        except urllib.error.HTTPError as error:
            return error.code, None

    def engines(self):
        found, cursor = {}, None
        while True:
            query = '?page_size=100' + (f'&cursor={urllib.parse.quote(cursor)}' if cursor else '')
            status, page = self.request('GET', '/v1/speech-engine' + query)
            assert status == 200, f'listing engines: HTTP {status}'
            for engine in page['speech_engines']:
                found[engine['speech_engine_id']] = engine['name']
            cursor = page.get('next_cursor')
            if not (page.get('has_more') and cursor):
                return found

    def engine(self, ident):
        status, engine = self.request('GET', f'/v1/speech-engine/{ident}')
        assert status == 200, f'reading engine: HTTP {status}'
        return engine


class Upstream:
    """ElevenLabs' client side of a call, as the device's transport module: a TLS
    WebSocket to the signed URL, the microphone a stream of 100 ms PCM chunks."""

    def __init__(self, url):
        parts = urllib.parse.urlsplit(url)
        raw = socket.create_connection((parts.hostname, parts.port or 443), timeout=20)
        self.sock = ssl.create_default_context().wrap_socket(raw, server_hostname=parts.hostname)
        key = base64.b64encode(os.urandom(16)).decode()
        target = parts.path + (f'?{parts.query}' if parts.query else '')
        self.sock.sendall((f'GET {target} HTTP/1.1\r\nHost: {parts.hostname}\r\nUpgrade: websocket\r\n'
                           f'Connection: Upgrade\r\nSec-WebSocket-Key: {key}\r\n'
                           'Sec-WebSocket-Version: 13\r\n\r\n').encode())
        response = b''
        while b'\r\n\r\n' not in response:
            chunk = self.sock.recv(4096)
            assert chunk, 'ElevenLabs closed the handshake'
            response += chunk
        head, self.buffer = response.split(b'\r\n\r\n', 1)
        assert head.split()[1] == b'101', head.split(b'\r\n')[0]
        self.sock.settimeout(None)
        self.writing = threading.Lock()
        self.lock = threading.Lock()
        self.log = []          # (monotonic, message type, the message)
        self.queue = []        # what the microphone says next
        self.speech_end = None
        self.playing_until = 0.0
        self.played = []       # (when it plays, event_id, 16 kHz PCM) per audio chunk
        self.closed = False
        threading.Thread(target=self.read, daemon=True).start()
        threading.Thread(target=self.microphone, daemon=True).start()

    def frame(self, opcode, payload):
        mask = os.urandom(4)
        size = len(payload)
        header = bytes([0x80 | opcode])
        if size < 126:
            header += bytes([0x80 | size])
        elif size < 65536:
            header += bytes([0x80 | 126]) + struct.pack('!H', size)
        else:
            header += bytes([0x80 | 127]) + struct.pack('!Q', size)
        masked = bytes(byte ^ mask[index % 4] for index, byte in enumerate(payload))
        with self.writing:
            self.sock.sendall(header + mask + masked)

    def send(self, value):
        self.frame(0x1, json.dumps(value).encode())

    def exact(self, size):
        while len(self.buffer) < size:
            chunk = self.sock.recv(65536)
            if not chunk:
                raise EOFError
            self.buffer += chunk
        data, self.buffer = self.buffer[:size], self.buffer[size:]
        return data

    def read(self):
        message = b''
        try:
            while True:
                first, second = self.exact(2)
                opcode, size = first & 0x0F, second & 0x7F
                if size == 126:
                    size = struct.unpack('!H', self.exact(2))[0]
                elif size == 127:
                    size = struct.unpack('!Q', self.exact(8))[0]
                payload = self.exact(size)
                if opcode == 0x8:
                    break
                if opcode == 0x9:
                    self.frame(0xA, payload)
                    continue
                if opcode in (0x0, 0x1, 0x2):
                    message += payload
                    if first & 0x80:
                        self.heard(json.loads(message))
                        message = b''
        except (EOFError, OSError, ValueError):
            pass
        self.closed = True

    def heard(self, message):
        kind = message.get('type')
        now = time.monotonic()
        if kind == 'ping':
            self.send({'type': 'pong', 'event_id': message['ping_event']['event_id']})
            return
        if kind == 'audio':
            audio = base64.b64decode(message['audio_event'].get('audio_base_64') or '')
            with self.lock:
                start = max(self.playing_until, now)
                self.playing_until = start + len(audio) / 32000
                self.played.append((start, message['audio_event'].get('event_id'), audio))
                message = {'type': 'audio', 'audio_event': {'event_id': message['audio_event'].get('event_id')}}
        with self.lock:
            self.log.append((now, kind, message))

    def microphone(self):
        current, next_at = b'', time.monotonic()
        while not self.closed:
            with self.lock:
                if not current and self.queue:
                    current = self.queue.pop(0)
            if current:
                chunk, current = current[:CHUNK], current[CHUNK:]
                chunk += b'\0' * (CHUNK - len(chunk))
                if not current:
                    with self.lock:
                        self.speech_end = time.monotonic() + .1
            else:
                chunk = b'\0' * CHUNK
            try:
                self.send({'user_audio_chunk': base64.b64encode(chunk).decode()})
            except OSError:
                return
            next_at += .1
            time.sleep(max(0, next_at - time.monotonic()))

    def say(self, pcm):
        """Speaks `pcm`; returns when its last chunk went, the end of speech."""
        with self.lock:
            self.speech_end = None
            self.queue.append(pcm)
        return wait(lambda: self.speech_end, 'the microphone stalled', timeout=60, step=.02)

    def since(self, at, kind):
        with self.lock:
            return [(t, m) for t, k, m in self.log if k == kind and t >= at]

    def answered(self, spoke, timeout=45):
        """Seconds from the end of speech to the first audio after it, and its
        words, once the answer has played out."""
        first = wait(lambda: self.since(spoke, 'audio'), 'no audio answered the turn', timeout)[0][0]
        wait(lambda: time.monotonic() > self.playing_until + 1.5
             and not self.since(time.monotonic() - 1.5, 'audio'), 'the answer never ended', timeout)
        words = ' '.join(m['agent_response_event']['agent_response']
                         for _, m in self.since(spoke, 'agent_response'))
        return first - spoke, words

    def close(self):
        self.closed = True
        try:
            self.frame(0x8, b'')
            self.sock.close()
        except OSError:
            pass


class Nudger:
    """The device's transport module's nudges, by its rules: each one the provider sends
    the hub goes upstream as `user_message` once both sides were quiet 0.5 s, no turn is
    being thought about, and the last turn's answer started (or 6 s passed); a
    `continue` one as soon as the piece before it played; an `unanswered` turn is not
    waited for. Held ones older than 30 s are dropped."""

    def __init__(self, hub, upstream):
        self.hub, self.upstream, self.held, self.sent = hub, upstream, [], []
        self.done = threading.Event()
        threading.Thread(target=self.run, daemon=True).start()

    def answered(self, after, now, entries=()):
        wall = time.time() - time.monotonic()
        return (after is None or now - after >= 6 or self.upstream.since(after, 'audio')
                or any(e.get('got') == 'event' and e['args']['event'].get('kind') == 'unanswered'
                       and e['at'] - wall >= after for e in entries))

    def run(self):
        seen = 0
        while not self.done.is_set():
            entries = self.hub.entries()
            now = time.monotonic()
            nudges = [e['args']['event'] for e in entries
                      if e.get('got') == 'event' and e['args']['event'].get('kind') == 'nudge']
            for e in nudges[seen:]:
                more = e.get('continue') is True
                # A held nonce again, marked: it became a continuation.
                if any(nonce == e['nonce'] for nonce, _, _ in self.held):
                    self.held = [(n, at, m or (more and n == e['nonce'])) for n, at, m in self.held]
                else:
                    self.held.append((e['nonce'], now, more))
            seen = len(nudges)
            self.held = [(nonce, at, more) for nonce, at, more in self.held if now - at <= 30]
            phases = [e['args']['thinking'] for e in entries if e.get('got') == 'phase']
            wait = 0 if self.held and self.held[0][2] else .5
            with self.upstream.lock:
                spoke = self.upstream.speech_end
                quiet = (spoke is not None and now - spoke >= .5
                         and now - self.upstream.playing_until >= wait)
            last = self.sent[-1][0] if self.sent else None
            quiet = quiet and (last is None or now - last >= wait)
            if (self.held and quiet and not (phases and phases[-1])
                    and self.answered(spoke, now, entries) and self.answered(last, now, entries)):
                nonce = self.held.pop(0)[0]
                self.upstream.send({'type': 'user_message', 'text': f'\u27e6vt {nonce}\u27e7'})
                self.sent.append((now, nonce))
                self.hub.call('voice-elevenlabs', 'client',
                              {'call': CALL, 'event': {'kind': 'nudged', 'nonce': nonce}})
            time.sleep(.05)


def timeline(hub, upstream, nudger, since):
    """The read-out's nudges and turns in order, in seconds from the end of speech."""
    wall = time.time() - time.monotonic()
    def what(args):
        event = args.get('event')
        if event:
            return f"{event['kind']} {event.get('nonce', '')[:6]}{' continue' if event.get('continue') else ''}"
        return json.dumps(args.get('thinking'))
    rows = [(e['at'] - wall - since, f"hub {e['got']} {what(e['args'])}")
            for e in hub.entries() if e.get('got') in ('event', 'phase')]
    rows += [(t - since, f'client sent nudge {n[:6]}') for t, n in nudger.sent]
    with upstream.lock:
        rows += [(t - since, f'client got {k}') for t, k, _ in upstream.log if k not in ('audio', 'ping', 'vad_score')]
        firsts, ends = {}, {}
        for at, event_id, audio in upstream.played:
            firsts.setdefault(event_id, at)
            ends[event_id] = at + len(audio) / 32000
        rows += [(t - since, f'audio of {e} starts') for e, t in firsts.items()]
        loud = {}
        for at, event_id, audio in upstream.played:
            pcm = array.array('h', audio[:len(audio) // 2 * 2])
            for n in range(0, len(pcm), 320):
                part = pcm[n:n + 320]
                if part and (sum(x * x for x in part) / len(part)) ** .5 >= 200:
                    loud.setdefault(event_id, [at + n / 16000, 0])[1] = at + (n + len(part)) / 16000
    rows += [(t - since, f'audio of {e} ends; silent {loud[e][0] - firsts[e]:.2f} s at its start, '
                         f'{t - loud[e][1]:.2f} s at its end' if e in loud else f'audio of {e} ends')
             for e, t in ends.items()]
    for at, what in sorted(rows):
        if at >= -1:
            print(f'            {at:7.2f}  {what}')


def joins(upstream, since):
    """The silence at each join of a reply's pieces (turns) as played, and the
    longest pause inside them: 20 ms frames below an RMS of 200 are silent."""
    chunks = [(t, e, a) for t, e, a in upstream.played if t >= since]
    if not chunks:
        return [], 0.0
    origin, frame = chunks[0][0], 320
    loud, starts = {}, []
    for index, (at, event_id, audio) in enumerate(chunks):
        first = round((at - origin) / .02)
        if index and event_id != chunks[index - 1][1]:
            starts.append(first)
        pcm = array.array('h', audio[:len(audio) // 2 * 2])
        for n in range(0, len(pcm), frame):
            part = pcm[n:n + frame]
            loud[first + n // frame] = (sum(x * x for x in part) / len(part)) ** .5 >= 200
    end = max(loud) + 1
    runs, run = [], None
    for n in range(end + 1):
        silent = n < end and not loud.get(n, False)
        if silent and run is None:
            run = n
        elif not silent and run is not None:
            runs.append((run, n))
            run = None
    gaps = [next(((b - a) * .02 for a, b in runs if a <= start <= b), 0.0) for start in starts]
    inner = [(b - a) * .02 for a, b in runs if a > 0 and not any(a <= s <= b for s in starts)]
    return gaps, max(inner, default=0.0)


def speech(text):
    """`text` as 16 kHz mono PCM, from espeak-ng."""
    wav = subprocess.run(['espeak-ng', '-v', 'en-us', '-s', '165', '--stdout', text],
                         capture_output=True, check=True).stdout
    pcm = subprocess.run(['ffmpeg', '-loglevel', 'error', '-i', '-', '-ar', '16000', '-ac', '1',
                          '-f', 's16le', '-'], input=wav, capture_output=True, check=True).stdout
    return b'\0' * 6400 + pcm


def serve_status(tailscale):
    raw = subprocess.run([tailscale, 'serve', 'status', '--json'], capture_output=True, text=True,
                         check=True, timeout=20).stdout
    return json.loads(raw) if raw.strip() else {}


def holds_8443(status):
    return '8443' in (status.get('TCP') or {}) or any(
        host.endswith(':8443') for host in (status.get('Web') or {}))


TURNS = {
    'read': 'Read me its last reply in full, word for word.',
    'discussion': 'I am thinking about checking that divide gets numbers. What do you think?',
    'go ahead': 'Yes, go ahead and ask it to add that check.',
    'doing': 'What is it doing right now?',
    'barge-in': 'Wait, hold on a second.',
    'stop': 'Stop it.',
}


def missing(dry):
    for program in ('claude', 'tailscale', 'espeak-ng', 'ffmpeg', 'tmux'):
        if not shutil.which(program):
            return f'no {program} on PATH'
    if not dry and not os.environ.get(KEY_FILE):
        return (f'no key: run under vendetta secret exec --file {KEY_FILE}='
                '"pass://Agent Infrastructure/ElevenLabs API key (voice: TTS, STT)/API key"')
    return None


def run(dry=False, turn_ms=None):
    why = missing(dry)
    if why:
        print(f'SKIP the ElevenLabs half: {why}')
        return
    for binary in (BINARY, PROVIDER, BRAIN, CLAUDE, TAILSCALE):
        assert binary.is_file(), f'Build it first: {binary}'
    speeches = {label: speech(text) for label, text in TURNS.items()}
    assert all(len(pcm) > 16000 for pcm in speeches.values()), 'espeak-ng made no speech'
    print(f'PASS synthesized {len(speeches)} turns')
    tailscale = shutil.which('tailscale')
    temp = Path(tempfile.mkdtemp(prefix='vt-vlc-'))
    if dry:
        key_file = temp / 'dry-key'
        key_file.write_text('dry-run-key\n')
        rest = engines_before = kept = kept_before = None
    else:
        key_file = os.environ[KEY_FILE]
        rest = Rest(key_file)
        engines_before = rest.engines()
        kept = next((ident for ident, name in engines_before.items() if name == ENGINE), None)
        kept_before = rest.engine(kept) if kept else None
    before = serve_status(tailscale)
    assert not holds_8443(before), 'port 8443 already serves something on this node; free it first'
    print('funnel before:', subprocess.run([tailscale, 'funnel', 'status'], capture_output=True,
                                           text=True).stdout.strip() or '(none)')
    model = http.server.ThreadingHTTPServer(('127.0.0.1', 0), Model)
    threading.Thread(target=model.serve_forever, daemon=True).start()
    tmux_socket = str(temp / 'tmux.sock')
    env = None
    try:
        listen = free_port()
        claude = shutil.which('claude')
        bin_dir = temp / 'bin'
        bin_dir.mkdir()
        guard = bin_dir / 'tailscale-guard'
        guard.write_text(GUARD.format(python=sys.executable, port=listen, log=str(temp / 'tailscale.jsonl'),
                                      tailscale=tailscale))
        guard.chmod(0o755)
        # The brain's model process alone reads your Claude login.
        wrapper = bin_dir / 'claude-own-login'
        wrapper.write_text('#!/bin/sh\nunset CLAUDE_CONFIG_DIR ANTHROPIC_API_KEY ANTHROPIC_BASE_URL\n'
                           f'exec {claude} "$@"\n')
        wrapper.chmod(0o755)
        (temp / 'hub.py').write_text(HUB)
        claude_config = temp / 'claude-config'
        claude_config.mkdir()
        (claude_config / '.claude.json').write_text(json.dumps({
            'hasCompletedOnboarding': True, 'theme': 'dark', 'projects': {},
            'customApiKeyResponses': {'approved': [DUMMY_KEY[-20:]], 'rejected': []}}))
        (claude_config / 'settings.json').write_text(json.dumps({'permissions': {'allow': ['Bash(python3:*)']}}))
        repo = temp / 'calc'
        subprocess.run(['git', 'init', '-q', str(repo)], check=True, env=git_env.clean())
        (repo / 'calc.py').write_text('def add(a, b):\n    return a + b\n')
        state = temp / 'state'
        state.mkdir(mode=0o700)
        config_home = temp / 'config'
        (config_home / 'vendetta').mkdir(parents=True)
        config = temp / 'config.toml'
        config.write_text(owned_worker.tmux_table(tmux_socket) + f'''
[harnesses.claude]
command = ["{wrapper}"]

[plugins.voicehub]
command = {json.dumps([sys.executable, str(temp / 'hub.py'), str(temp)])}

[plugins.voice-elevenlabs]
command = ["{PROVIDER}"]
token = {{ command = ["/usr/bin/cat", "{key_file}"] }}
voice = "JBFqnCBsd6RMkjVDRZzb"
listen = "127.0.0.1:{listen}"
{f'endpoint = "http://127.0.0.1:{free_port()}"' if dry else ''}

[plugins.voice-brain]
command = ["{BRAIN}"]
model = "sonnet"
effort = "low"

[plugins.tailscale]
command = ["{TAILSCALE}"]
tailscale = ["{guard}"]
admin = ""
prefix = ""
public = ["voice-elevenlabs"]
''')
        env = {key: value for key, value in os.environ.items()
               if not key.startswith(('TMUX', 'VENDETTA', 'CLAUDE', 'ANTHROPIC'))}
        env.update(TERM='xterm-256color', XDG_STATE_HOME=str(state), XDG_CONFIG_HOME=str(config_home),
                   XDG_RUNTIME_DIR=str(temp / 'run'), CLAUDE_CONFIG_DIR=str(claude_config),
                   VENDETTA_CONFIG=str(config), DISABLE_AUTOUPDATER='1',
                   CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC='1')
        if turn_ms:
            env['VENDETTA_TEST_VOICE_TURN_MS'] = str(turn_ms)
        (temp / 'run').mkdir(mode=0o700)
        subprocess.run([str(CLAUDE), 'install'], check=True, env=env, capture_output=True)
        projects = json.loads((claude_config / '.claude.json').read_text())
        projects['projects'][str(repo)] = {'hasTrustDialogAccepted': True}
        (claude_config / '.claude.json').write_text(json.dumps(projects))
        # The agent alone talks to the scripted model.
        agent_env = dict(env, ANTHROPIC_API_KEY=DUMMY_KEY,
                         ANTHROPIC_BASE_URL=f'http://127.0.0.1:{model.server_address[1]}')
        tmux = ['tmux', '-f', '/dev/null', '-S', tmux_socket]
        subprocess.run([*tmux, 'new-session', '-d', '-s', 'calc', '-x', '160', '-y', '50', '-c', str(repo),
                        'claude', '--permission-mode', 'default'], env=agent_env, check=True)
        screen = lambda: subprocess.run([*tmux, 'capture-pane', '-p', '-t', 'calc'], env=env,
                                        capture_output=True, text=True).stdout
        wait(lambda: '❯' in screen(), lambda: f'Claude did not start:\n{screen()}', timeout=60)
        log = temp / 'worker.log'
        with owned_worker.worker(BINARY, tmux_socket, config, env, log):
            rpc = owned_worker.Control(env, 'voice-live-call')
            try:
                call(rpc, Hub(temp), speeches, screen, dry)
            except BaseException:
                print(log.read_text(errors='replace')[-5000:], file=sys.stderr)
                print('model requests:', *Model.seen, sep='\n  ', file=sys.stderr)
                raise
            finally:
                rpc.close()
    finally:
        subprocess.run(['tmux', '-S', tmux_socket, 'kill-server'], capture_output=True, timeout=10)
        if env:
            tmux_control.cleanup_servers(tmux_socket, env)
        model.shutdown()
        restore(tailscale, before, rest, engines_before, kept, kept_before)
        guarded = temp / 'tailscale.jsonl'
        refused = [json.loads(line)['args'] for line in guarded.read_text().splitlines()
                   if not json.loads(line)['allowed']] if guarded.exists() else []
        shutil.rmtree(temp, ignore_errors=True)
        assert not refused, f'the guard refused: {refused}'


def restore(tailscale, before, rest, engines_before, kept, kept_before):
    """Your node's serve config and your engines, as they were."""
    after = serve_status(tailscale)
    if after != before and '/voice' in json.dumps(after):
        subprocess.run([tailscale, 'funnel', '--https=8443', '--set-path', '/voice', 'off'],
                       capture_output=True, timeout=20)
        after = serve_status(tailscale)
    print('funnel after:', subprocess.run([tailscale, 'funnel', 'status'], capture_output=True,
                                          text=True).stdout.strip() or '(none)')
    assert after == before, 'tailscale serve status differs from before the run'
    print('PASS tailscale serve status is as it was')
    if rest is None:
        return
    for ident, name in rest.engines().items():
        if ident in engines_before:
            continue
        if name == ENGINE and not kept:
            print(f'kept the engine the provider keeps: {ident}')
            continue
        status, _ = rest.request('DELETE', f'/v1/speech-engine/{ident}')
        gone, _ = rest.request('GET', f'/v1/speech-engine/{ident}')
        assert gone == 404, f'engine {ident} still answers {gone} after DELETE ({status})'
        print(f'deleted engine {ident} (404)')
    if kept and kept_before:
        now = rest.engine(kept)
        changed = {key: kept_before[key] for key in ENGINE_KEYS
                   if key in kept_before and now.get(key) != kept_before[key]}
        if changed:
            status, _ = rest.request('PATCH', f'/v1/speech-engine/{kept}', changed)
            assert status == 200, f'restoring engine {kept}: HTTP {status}'
            again = rest.engine(kept)
            still = [key for key in changed if again.get(key) != kept_before[key]]
            assert not still, f'engine {kept} differs in {still} after restoring'
        print(f'PASS engine {kept} is as it was (restored: {sorted(changed) or "nothing"})')


def call(rpc, hub, speeches, screen, dry):
    def agent():
        return next((a for a in rpc.call('list_agents')['agents'] if a['provider'] == 'claude'), None)

    seeded = wait(lambda: (a := agent()) and a['state'] == 'idle' and a,
                  lambda: f'Claude never became ready:\n{screen()}', timeout=60)
    sent = rpc.call('send_message', {'id': seeded['id'], 'text': SEED})
    assert sent.get('submitted') is True, sent
    wait(lambda: (a := agent()) and a['state'] == 'idle' and a.get('session_id') and a,
         lambda: f'The seed turn did not end:\n{screen()}', timeout=60)
    key = agent()['conversation_key']

    def voiced():
        prompts = rpc.call('prompts', {'conversation_key': key})['prompts']
        return [p for p in prompts if p.get('origin') == {'kind': 'plugin', 'name': 'Voice'}]

    def working():
        return wait(lambda: Model.prompts and agent()['state'] == 'running',
                    lambda: f'the agent is not running: {agent()["state"]}\n{screen()}', timeout=30)

    def stopped():
        wait(lambda: agent()['state'] != 'running',
             lambda: f'the agent was not interrupted:\n{screen()}', timeout=30)

    wait(lambda: {'voice', 'voice-elevenlabs', 'voice-brain'} <= {
        s['name'] for s in rpc.call('services')['services']}, 'the services were not served', timeout=60)
    offered = wait(lambda: (o := hub.call('voice-elevenlabs', 'offer', {})).get('result', {}).get('transports')
                   and o, 'no transport: Funnel did not publish /voice', timeout=90)
    assert offered['result']['transports'] == [KIND], offered
    public = rpc.call('tailnet')
    print('published:', [t.get('url') for t in public.get('targets', [])])
    assert [t['id'] for t in public['targets']] == ['public:voice-elevenlabs:voice'], public
    print('PASS the provider\'s /voice is published with Funnel on 8443')
    if dry:
        # The brain's own calls, made by the hub, a supervised plugin as the brain is,
        # with an id of its own connection's listing.
        listed = hub.call(None, 'list_agents', {})['result']['agents']
        own = next(a['id'] for a in listed if a['conversation_key'] == key)
        prompted = hub.call(None, 'plugin_prompt', {'id': own, 'label': 'Voice',
                                                   'text': 'Check that both divide inputs are numbers.'})
        assert prompted.get('result', {}).get('submitted') is True, prompted
        working()
        wait(lambda: len(voiced()) == 1, lambda: rpc.call('prompts', {'conversation_key': key}), timeout=10)
        print('PASS a Voice send reaches the agent, which runs')
        interrupted = hub.call(None, 'interrupt_agent', {'id': own})
        assert interrupted.get('result', {}).get('interrupt_sent') is True, interrupted
        stopped()
        print('PASS an interrupt stops it')
        return
    opened = hub.call('voice-brain', 'open', {'call': CALL, 'provider': 'voice-elevenlabs',
                                              'conversation_key': key}, timeout=60)
    assert opened.get('result') == {}, opened
    started = hub.call('voice-elevenlabs', 'start', {'call': CALL, 'brain': 'voice-brain',
                                                      'transports': [KIND], 'max_seconds': 600})
    assert 'result' in started, started
    upstream = Upstream(started['result']['transport']['url'])
    try:
        wait(lambda: hub.got('live'), 'ElevenLabs never reached the provider at its Funnel address', 30)
        print('PASS ElevenLabs reached the provider through Funnel on 8443')
        times = []

        def turn(label):
            spoke = upstream.say(speeches[label])
            seconds, words = upstream.answered(spoke)
            times.append(seconds)
            print(f'{seconds:6.2f} s  {label}: {TURNS[label]!r}\n          {words[:160]!r}')
            if os.environ.get('VOICE_LIVE_TIMELINE'):
                timeline(hub, upstream, nudger, spoke)

        nudger = Nudger(hub, upstream)
        spoke = upstream.say(speeches['read'])
        first = wait(lambda: upstream.since(spoke, 'audio'), 'no audio answered the read-out', 45)[0][0]
        times.append(first - spoke)
        wait(lambda: time.monotonic() > upstream.playing_until + 4 and not nudger.held
             and not upstream.since(time.monotonic() - 4, 'audio'), 'the read-out never ended', 300)
        played = upstream.playing_until - 4 - first
        words = [m['agent_response_event']['agent_response'] for _, m in upstream.since(spoke, 'agent_response')]
        gaps, pause = joins(upstream, first)
        print(f'{first - spoke:6.2f} s  read: {played:.1f} s played in {len(gaps) + 1} pieces, '
              f'{len(nudger.sent)} nudges; joins {[round(g, 2) for g in gaps]} s silent, '
              f'longest pause inside {pause:.2f} s')
        print(f'          read out {sum(map(len, words))} of {len(SEED_REPLY)} characters; responses end '
              f'{[w[-30:] for w in words]}')
        if os.environ.get('VOICE_LIVE_TIMELINE'):
            timeline(hub, upstream, nudger, spoke)
        turn('discussion')
        assert not voiced(), f'the discussion sent: {voiced()}'
        print('PASS the discussion sent nothing')
        turn('go ahead')
        prompt = wait(voiced, 'the confirmed send never reached the agent', timeout=30)
        working()
        print(f'PASS one send reached the agent as Voice\'s: {prompt[0]["prompt"][:120]!r}')
        asked = upstream.say(speeches['doing'])
        first = wait(lambda: upstream.since(asked, 'audio'), 'no answer to what is it doing', 45)[0][0]
        times.append(first - asked)
        print(f'{first - asked:6.2f} s  doing: {TURNS["doing"]!r}')
        time.sleep(.6)  # sleep-ok: speaks over the answer while it plays
        assert time.monotonic() < upstream.playing_until, 'the answer ended before the barge-in'
        barged = upstream.say(speeches['barge-in'])
        wait(lambda: upstream.since(asked, 'interruption'), 'speaking over the answer did not interrupt it', 15)
        print('PASS a barge-in interrupted the answer')
        try:
            seconds, words = upstream.answered(barged, timeout=20)
            times.append(seconds)
            print(f'{seconds:6.2f} s  barge-in: {words[:160]!r}')
        except AssertionError:
            print('  silent  barge-in: no answer to "hold on"')
        assert agent()['state'] == 'running', 'the agent stopped before it was told to'
        turn('stop')
        stopped()
        print('PASS stop it interrupted the agent')
        print(f'end of speech to first audio: median {statistics.median(times):.2f} s, '
              f'max {max(times):.2f} s, over {len(times)} turns')
        assert len(voiced()) == 1, f'more than one send: {voiced()}'
    finally:
        hub.call('voice-elevenlabs', 'stop', {'call': CALL, 'reason': 'hangup'})
        hub.call('voice-brain', 'close', {'call': CALL})
        upstream.close()
