#!/usr/bin/env python3
"""Voice calls through the real app plugin's hub, on an owned worker, with a
scripted provider plugin (`fake-voice`) and brain plugin (`fake-brain`) and a
paired device.

Checks: the device is offered calls; `voice_start` opens the brain and starts
the provider, whose caller is the app; the device gets `voice_started` with the
provider's transport, then `connecting`, `live`, and `thinking`; an owner turn
goes provider → brain → `say` back to the provider; the provider's nudge reaches
the device as `voice_provider`, and the device's `nudged` reaches the provider,
whose floor turn the brain answers; `voice_focus` reaches the brain; the brain is
refused a provider's method; `voice_stop` ends the call with `stop` and `close`;
the provider plugin's end ends the next call (`provider`); and a dropped device
ends the one after (`connection`).

Usage, after cargo build --profile itest --locked: tests/voice_call.py
"""
import json
import os
from pathlib import Path
import re
import signal
import subprocess
import sys
import tempfile
import time
from fixtures import build  # noqa: E402

sys.path.insert(0, str(Path(__file__).resolve().parent))
import owned_worker  # noqa: E402,F401  (own terminal; stops this test's processes)
from app_transport import Client, wait_for  # noqa: E402
from fixtures.waiting import free_port  # noqa: E402

BINARY = build.BIN / 'vendetta'
KIND = 'elevenlabs-websocket'
NONCE = 'ab' * 16

COMMON = r'''
import json, os, socket, sys, threading, time
log = open(sys.argv[1], 'a', buffering=1)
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
def serve(name, methods, answer):
    call("hello", {"plugin": name, "protocol": 1})
    declared = [{"name": method, "callers": ["plugin"]} for method in methods]
    call("set_services", {"services": [{"name": name, "methods": declared}]})
    call("subscribe", {"topics": ["service_calls"]})
    call("report_health", {"state": "running"})
    say("ready")
    def one(event):
        taken = call("service_take", {"call": event["call"]}).get("result")
        if not taken:
            return
        result, after = answer(taken["method"], taken["args"], taken["caller"])
        call("service_reply", {"call": event["call"], "result": result})
        if after:
            after()
    while True:
        while events:
            event = events.pop(0)
            if event.get("kind") == "service_call":
                threading.Thread(target=one, args=(event,), daemon=True).start()
        time.sleep(0.02)
'''

PROVIDER = COMMON + r'''
NONCE = "''' + NONCE + r'''"
def answer(method, args, caller):
    say("call", method, caller.get("plugin"))
    call_id = args.get("call")
    if method == "offer":
        return {"transports": ["''' + KIND + r'''"]}, None
    if method == "start":
        def after():
            say("live", json.dumps(service("voice", "live", {"call": call_id}).get("error")))
            service("voice", "phase", {"call": call_id, "thinking": True})
            service("fake-brain", "turn", {"call": call_id, "turn": 1, "kind": "owner", "text": "how is it going"})
        return {"transport": {"kind": "''' + KIND + r'''", "url": "wss://example.invalid/voice"},
                "expires_ms": int(time.time() * 1000) + 120000}, after
    if method == "say":
        say("said", args["turn"], args.get("final", False), args["text"])
        if args["turn"] == 1 and not args.get("final"):
            return {}, lambda: service("voice", "phase", {"call": call_id, "thinking": False})
        if args["turn"] == 1:
            return {}, lambda: service("voice", "event", {"call": call_id, "event": {"kind": "nudge", "nonce": NONCE}})
        return {}, None
    if method == "client":
        say("client", json.dumps(args["event"], sort_keys=True))
        if args["event"].get("kind") == "nudged":
            return {}, lambda: service("fake-brain", "turn", {"call": call_id, "turn": 2, "kind": "floor", "text": ""})
        return {}, None
    if method == "stop":
        say("stop", args["reason"])
    return {}, None
serve("fake-voice", ["offer", "start", "client", "say", "speak", "stop"], answer)
'''

BRAIN = COMMON + r'''
def answer(method, args, caller):
    say("call", method, caller.get("plugin"))
    call_id = args.get("call")
    if method == "open":
        say("open", args["provider"], json.dumps(args["conversation_key"]))
        # Only the provider goes live.
        return {}, lambda: say("brain live", json.dumps(service("voice", "live", {"call": call_id}).get("error")))
    if method == "turn":
        say("turn", args["turn"], args["kind"], json.dumps(args["text"]))
        def after():
            service("fake-voice", "say", {"call": call_id, "turn": args["turn"], "text": "Fine."})
            service("fake-voice", "say", {"call": call_id, "turn": args["turn"], "text": " Thanks.", "final": True})
        return {}, after
    if method == "focus":
        say("focus", json.dumps(args["conversation_key"]))
    if method == "close":
        say("close")
    return {}, None
serve("fake-brain", ["open", "turn", "focus", "close"], answer)
'''


def lines(path):
    return path.read_text().splitlines() if path.exists() else []


def logged(path, text, count=1, timeout=20):
    return wait_for(lambda: sum(line == text for line in lines(path)) >= count,
                    f'{path.name}: {text!r} x{count}; it has {lines(path)[-12:]}', timeout)


def pid_of(script):
    for entry in Path('/proc').iterdir():
        if entry.name.isdigit():
            try:
                if str(script).encode() in (entry / 'cmdline').read_bytes():
                    return int(entry.name)
            except OSError:
                pass
    return None


class Device:
    """A paired device, keeping every frame it saw."""

    def __init__(self, port, code=None, token=None):
        self.client = Client(port)
        self.seen = []
        if code:
            self.client.send({'type': 'pair', 'code': code, 'device_name': 'Voice test'})
            self.token = self.until(lambda f: f['type'] == 'paired', 'paired')['token']
        else:
            self.client.send({'type': 'hello', 'token': token})
            self.token = token
        self.until(lambda f: f['type'] == 'snapshot', 'snapshot')

    def send(self, frame):
        self.client.send(frame)

    def until(self, predicate, description, timeout=20):
        found = next((frame for frame in self.seen if predicate(frame)), None)
        if found:
            self.seen.remove(found)
            return found
        frame = self.client.until(lambda f: predicate(f) or self.seen.append(f), description, timeout)
        return frame

    def voice(self, session, phase, timeout=20, **fields):
        return self.until(lambda f: f['type'] == 'voice' and f['session'] == session and f['phase'] == phase
                          and all(f.get(k) == v for k, v in fields.items()),
                          f'voice {phase} {fields}', timeout)

    def start(self, request):
        self.send({'type': 'voice_start', 'request': request, 'transports': ['other-kind', KIND]})
        started = self.until(lambda f: f['type'] == 'voice_started' and f['request'] == request, 'voice_started')
        assert started['ok'], started
        return started


def main():
    assert BINARY.exists(), 'Build first: cargo build --profile itest --locked'
    assert (BINARY.parent / 'vendetta-app').is_file(), 'Build vendetta-app beside vendetta'
    with tempfile.TemporaryDirectory(prefix='vt-vc-', dir='/tmp') as temporary:
        root = Path(temporary)
        env = {key: value for key, value in os.environ.items() if not key.startswith(('TMUX', 'VENDETTA'))}
        for variable in ('XDG_STATE_HOME', 'XDG_CONFIG_HOME', 'XDG_CACHE_HOME', 'XDG_DATA_HOME', 'XDG_RUNTIME_DIR'):
            directory = root / variable.lower()
            directory.mkdir(mode=0o700)
            env[variable] = str(directory)
        port = free_port()
        tmux = root / 'tmux.sock'
        provider, brain = root / 'provider.py', root / 'brain.py'
        provider.write_text(PROVIDER)
        brain.write_text(BRAIN)
        said, thought = root / 'provider.log', root / 'brain.log'
        (Path(env['XDG_CONFIG_HOME']) / 'vendetta').mkdir()
        (Path(env['XDG_CONFIG_HOME']) / 'vendetta/config.toml').write_text(
            f'[plugins.terminal-tmux]\nsocket = "{tmux}"\n'
            f'[plugins.app]\nlisten = "127.0.0.1:{port}"\n'
            f'public_url = "wss://example.invalid:{port}/v1"\n'
            f'[plugins.app.voice]\nprovider = "fake-voice"\nbrain = "fake-brain"\n'
            f'[plugins.fake-voice]\ncommand = ["{sys.executable}", "{provider}", "{said}"]\n'
            f'[plugins.fake-brain]\ncommand = ["{sys.executable}", "{brain}", "{thought}"]\n')
        command = [str(BINARY), '--socket', str(tmux), 'notify']
        log = (root / 'worker.log').open('w')
        worker = subprocess.Popen(command + ['run'], env=env, stdin=subprocess.DEVNULL,
                                  stdout=log, stderr=subprocess.STDOUT)
        try:
            wait_for(lambda: all(f'{name}=running' in subprocess.run(
                command + ['status'], env=env, capture_output=True, text=True, timeout=20).stdout
                for name in ('app', 'fake-voice', 'fake-brain')), 'the plugins running', timeout=60)
            logged(said, 'ready')
            logged(thought, 'ready')
            pairing = subprocess.run([str(BINARY.parent / 'vendetta-app'), 'pair'], env=env,
                                     capture_output=True, text=True, timeout=20, check=True).stdout
            code = re.search(r'Pairing code: ([A-Z0-9-]+)', pairing).group(1)
            device = Device(port, code=code)
            device.until(lambda f: f['type'] == 'features' and f['features'].get('voice_conversation'),
                         'voice offered', timeout=30)
            print('PASS the admin\'s device is offered voice calls')

            started = device.start('v1')
            session = started['session']
            assert re.fullmatch('[0-9a-f]{32}', session), started
            assert started['transport'] == {'kind': KIND, 'url': 'wss://example.invalid/voice'}, started
            assert started['expires_ms'] > time.time() * 1000, started
            logged(said, 'call start app')
            logged(thought, 'open fake-voice null')
            # The device hears the call's state from voice_started on: the provider
            # may have gone live and thinking before then.
            first = device.until(lambda f: f['type'] == 'voice', 'the first voice event')
            assert first['session'] == session and first['phase'] in ('connecting', 'live', 'thinking'), first
            assert 'topic' not in first and 'agent' not in first, first
            print('PASS a call starts on both sides, then the device hears its phase')

            logged(thought, 'turn 1 owner "how is it going"')
            logged(said, 'said 1 False Fine.')
            logged(said, 'said 1 True  Thanks.')
            if first['phase'] != 'live':
                device.voice(session, 'live')
            nudge = device.until(lambda f: f['type'] == 'voice_provider', 'the nudge')
            assert nudge == {'type': 'voice_provider', 'session': session,
                             'event': {'kind': 'nudge', 'nonce': NONCE}}, nudge
            device.send({'type': 'voice_provider', 'session': session, 'event': {'kind': 'nudged', 'nonce': NONCE}})
            logged(said, f'client {json.dumps({"kind": "nudged", "nonce": NONCE}, sort_keys=True)}')
            logged(thought, 'turn 2 floor ""')
            logged(said, 'said 2 True  Thanks.')
            print('PASS an owner turn and a nudged floor turn go provider → brain → say')

            assert any(line.startswith('brain live') and 'refused' in line for line in lines(thought)), \
                lines(thought)
            print('PASS the brain is refused the provider\'s method')

            device.send({'type': 'voice_focus', 'session': session})
            device.voice(session, 'live')
            logged(thought, 'focus null')
            print('PASS voice_focus reaches the brain and is answered')

            device.send({'type': 'voice_stop', 'session': session})
            device.voice(session, 'ended', reason='stopped')
            logged(said, 'stop stopped')
            logged(thought, 'close')
            print('PASS voice_stop ends the call on both sides')

            second = device.start('v2')['session']
            device.voice(second, 'live')
            pid = pid_of(provider)
            assert pid, 'the provider plugin'
            os.kill(pid, signal.SIGKILL)
            device.voice(second, 'ended', reason='provider')
            logged(thought, 'close', count=2)
            print('PASS the provider plugin\'s end ends its call')

            logged(said, 'ready', count=2, timeout=60)
            third = None
            deadline = time.monotonic() + 30
            while third is None:
                device.send({'type': 'voice_start', 'request': 'v3', 'transports': [KIND]})
                reply = device.until(lambda f: f['type'] == 'voice_started' and f['request'] == 'v3', 'v3')
                if reply['ok']:
                    third = reply['session']
                else:
                    assert time.monotonic() < deadline, reply
                    time.sleep(.5)
            device.voice(third, 'live')
            device.client.close()
            logged(said, 'stop connection')
            logged(thought, 'close', count=3)
            print('PASS a dropped device ends its call on both sides')
        except BaseException:
            log.flush()
            print((root / 'worker.log').read_text()[-4000:])
            for path in (said, thought):
                print(path.name, lines(path)[-30:])
            raise
        finally:
            subprocess.run(command + ['stop'], env=env, capture_output=True, timeout=30)
            try:
                worker.wait(timeout=30)
            except subprocess.TimeoutExpired:
                worker.kill()
            log.close()
    print('voice calls passed')


if __name__ == '__main__':
    try:
        main()
    except AssertionError as error:
        print(f'FAIL {error}', file=sys.stderr)
        sys.exit(1)
