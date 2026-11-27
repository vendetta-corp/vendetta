#!/usr/bin/env python3
"""Services plugins serve, with scripted plugins on an owned worker.

One Python plugin, `echo`, serves a service of the same name: methods for any
caller, for plugins only, for the worker only, one that takes a 16 MiB
recording as base64, and one that never answers. It also serves `tasks`, so it raises `tasks`, and keeps
schedules of its own. A second plugin, `caller`, calls it as a plugin. Checks:
the worker lists the service; a call reaches the plugin with who called, and
its answer comes back; methods refuse callers they do not name; 16 MiB of
audio goes through and more is refused; a call nobody answers times out, the
plugin hears it cancelled and its late answer is refused, never resent; a
caller that goes cancels its call; `raise_event` reaches subscribers and only
for the plugin that declared it; a plugin's schedules take its prefix alone,
are listed, cannot be changed by others, and go when it removes them; and a
plugin's end fails its calls in flight and takes its services.

Usage: tests/services.py
"""
import base64
import contextlib
import hashlib
import json
import os
from pathlib import Path
import select
import shutil
import socket as sockets
import subprocess
import sys
import tempfile
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
import owned_worker  # noqa: E402
from fixtures import build, waiting  # noqa: E402

ROOT = Path(__file__).resolve().parents[1]
BINARY = build.BIN / 'vendetta'
AUDIO = 16 * 1024 * 1024

COMMON = r'''
import base64, hashlib, json, os, socket, sys, threading, time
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
    waiter.wait(60)
    return pending.pop(ident)[1]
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
'''

ECHO = COMMON + r'''
call("hello", {"plugin": "echo", "protocol": 1})
call("report_health", {"state": "running"})
service = {"name": "echo", "methods": [
    {"name": "echo", "callers": ["plugin", "any"]},
    {"name": "plugins_only", "callers": ["plugin"]},
    {"name": "worker_only"},
    {"name": "audio", "callers": ["any"], "max_args": 23 * 1024 * 1024, "deadline_ms": 60000},
    {"name": "silent", "callers": ["any"], "deadline_ms": 1500},
    {"name": "raise", "callers": ["any"]},
    {"name": "schedules", "callers": ["any"]},
]}
# Only the tasks service raises tasks.
tasks = {"name": "tasks", "events": ["tasks"], "methods": [{"name": "projection"}]}
say("declared", json.dumps(call("set_services", {"services": [service, tasks]}).get("error")))
bad = call("set_services", {"services": [{"name": "Bad", "methods": [{"name": "x"}]}]})
say("bad", json.dumps(bad.get("error")))
call("set_services", {"services": [service, tasks]})
call("subscribe", {"topics": ["service_calls"]})
say("ready")
silent = {}
def schedule(id, at="2033-05-18T05:00:00Z"):
    return {"id": id, "at": at, "enabled": True, "provider": "omp", "session_id": None,
            "session_file": None, "cwd": "/tmp", "tmux_session": "p", "prompt": "Fixture, never run"}
def answer(event):
    taken = call("service_take", {"call": event["call"]})["result"]
    method, args, caller = taken["method"], taken["args"], taken["caller"]
    if method == "silent":
        silent[event["call"]] = True
        say("silent taken", event["call"])
        return
    if method == "audio":
        data = base64.b64decode(args["audio"])
        result = {"bytes": len(data), "sha256": hashlib.sha256(data).hexdigest()}
    elif method == "raise":
        result = call("raise_event", {"kind": "tasks"})
    elif method == "schedules":
        result = {
            "ours": call("schedule_upsert", {"schedule": schedule("echo-reminder")}),
            "theirs": call("schedule_upsert", {"schedule": schedule("other-reminder")}),
            "bare": call("schedule_upsert", {"schedule": schedule("echo-")}),
        }
        if args.get("remove"):
            result = call("schedule_remove", {"id": "echo-reminder"})
    else:
        result = {"args": args, "caller": caller}
    reply = call("service_reply", {"call": event["call"], "result": result})
    say("replied", method, json.dumps(reply.get("error")))
while True:
    while events:
        event = events.pop(0)
        if event.get("kind") == "service_call":
            threading.Thread(target=answer, args=(event,), daemon=True).start()
        elif event.get("kind") == "service_cancelled":
            say("cancelled", event["call"])
            if silent.pop(event["call"], None):
                late = call("service_reply", {"call": event["call"], "result": {}})
                say("late", json.dumps(late.get("error")))
    time.sleep(0.02)
'''

CALLER = COMMON + r'''
call("hello", {"plugin": "caller", "protocol": 1})
call("report_health", {"state": "running"})
say("ready")
while True:
    request = sys.argv[2]
    if os.path.exists(request):
        os.unlink(request)
        reply = call("service_call", {"service": "echo", "method": "plugins_only", "args": {"from": "caller"}})
        say("plugins_only", json.dumps(reply))
        reply = call("service_call", {"service": "echo", "method": "worker_only", "args": {}})
        say("worker_only", json.dumps(reply.get("error")))
        reply = call("raise_event", {"kind": "tasks"})
        say("raise", json.dumps(reply.get("error")))
    time.sleep(0.05)
'''


def wait(predicate, message, timeout=30):
    return waiting.wait(predicate, message, timeout, every=.1)


def own_services(control):
    """The services this test's plugins serve: the worker also runs the shipped
    harness plugins beside its binary, which serve their own."""
    return [service for service in control.call('services')['services']
            if service['plugin'] in ('echo', 'caller')]


def plugin_pid(script):
    for entry in Path('/proc').iterdir():
        if entry.name.isdigit():
            try:
                if str(script).encode() in (entry / 'cmdline').read_bytes():
                    return int(entry.name)
            except OSError:
                pass
    return None


def events_of(env, topics, until, timeout=15):
    """Subscribes on its own connection, runs `until()`, and returns the event
    kinds that arrived within `timeout`."""
    connection = sockets.socket(sockets.AF_UNIX)
    connection.connect(str(owned_worker.control_socket(env)))
    for ident, (method, params) in enumerate((('hello', {'plugin': 'events', 'protocol': 1}),
                                              ('subscribe', {'topics': topics})), 1):
        connection.sendall(json.dumps({'type': 'request', 'id': ident, 'method': method,
                                       'params': params}).encode() + b'\n')
    buffer, kinds = b'', []
    deadline = time.monotonic() + timeout
    started = False
    try:
        while time.monotonic() < deadline:
            if select.select([connection], [], [], .1)[0]:
                chunk = connection.recv(1 << 16)
                if not chunk:
                    break
                buffer += chunk
            while b'\n' in buffer:
                line, buffer = buffer.split(b'\n', 1)
                frame = json.loads(line)
                if frame.get('type') == 'response' and frame.get('id') == 2 and not started:
                    started = True
                    until()
                elif frame.get('type') == 'event':
                    kinds.append(frame['event']['kind'])
            if 'tasks' in kinds:
                break
    finally:
        connection.close()
    return kinds


def main():
    assert BINARY.exists(), 'Build first: cargo build --profile itest --locked'
    root = Path(tempfile.mkdtemp(prefix='mxs-svc-'))
    tmux_socket = str(root / 'tmux.sock')
    try:
        (root / 'state').mkdir(mode=0o700)
        (root / 'run').mkdir(mode=0o700)
        echo_log, caller_log = root / 'echo.log', root / 'caller.log'
        request = root / 'caller.request'
        (root / 'echo.py').write_text(ECHO)
        (root / 'caller.py').write_text(CALLER)
        config = root / 'config.toml'
        config.write_text(owned_worker.tmux_table(tmux_socket) + f'''
[plugins.echo]
command = ["{sys.executable}", "{root / 'echo.py'}", "{echo_log}"]

[plugins.caller]
command = ["{sys.executable}", "{root / 'caller.py'}", "{caller_log}", "{request}"]
''')
        env = {key: value for key, value in os.environ.items() if not key.startswith(('TMUX', 'VENDETTA'))}
        env.update(XDG_STATE_HOME=str(root / 'state'), XDG_RUNTIME_DIR=str(root / 'run'),
                   VENDETTA_CONFIG=str(config))
        log = root / 'worker.log'
        subprocess.run(['tmux', '-f', '/dev/null', '-S', tmux_socket, 'new-session', '-d', '-s', 'p',
                        '-x', '100', '-y', '30'], env=env, check=True)
        stack = contextlib.ExitStack()
        stack.enter_context(owned_worker.worker(BINARY, tmux_socket, config, env, log))
        try:
            control = owned_worker.Control(env, 'services-test')
            for plugin_log in (echo_log, caller_log):
                wait(lambda: plugin_log.exists() and 'ready' in plugin_log.read_text(),
                     lambda: f'A plugin did not start:\n{log.read_text()[-2000:]}')
            listed = own_services(control)
            assert [service['name'] for service in listed] == ['echo', 'tasks'], listed
            echo = listed[0]
            assert echo['plugin'] == 'echo' and echo['events'] == [], echo
            assert listed[1]['plugin'] == 'echo' and listed[1]['events'] == ['tasks'], listed
            methods = {method['name']: method for method in echo['methods']}
            assert methods['worker_only']['callers'] == [], methods
            assert methods['echo']['callers'] == ['plugin', 'any'], methods
            assert methods['silent']['deadline_ms'] == 1500, methods
            assert 'service' in echo_log.read_text().split('bad', 1)[1], echo_log.read_text()
            print('PASS the worker lists a plugin\'s service, its methods and callers, and refuses a bad one')

            answered = control.call('service_call', {'service': 'echo', 'method': 'echo', 'args': {'n': 1}})
            assert answered == {'args': {'n': 1}, 'caller': {'kind': 'any'}}, answered
            for method in ('plugins_only', 'worker_only'):
                refused = control.call('service_call', {'service': 'echo', 'method': method}, error=True)
                assert 'service_refused' in refused, refused
            assert 'service_unknown' in control.call('service_call', {'service': 'nobody', 'method': 'x'},
                                                     error=True)
            request.write_text('go')
            wait(lambda: 'raise' in caller_log.read_text(), lambda: caller_log.read_text())
            text = caller_log.read_text()
            line = next(line for line in text.splitlines() if line.startswith('plugins_only'))
            reply = json.loads(line.split(' ', 1)[1])
            assert reply['result']['caller'] == {'kind': 'plugin', 'plugin': 'caller'}, reply
            assert 'service_refused' in next(line for line in text.splitlines()
                                             if line.startswith('worker_only')), text
            print('PASS a call reaches its plugin with who called, and methods refuse callers they do not name')

            audio = os.urandom(AUDIO)
            heard = control.call('service_call', {'service': 'echo', 'method': 'audio',
                                                  'args': {'audio': base64.b64encode(audio).decode()}},
                                 timeout=90)
            assert heard == {'bytes': AUDIO, 'sha256': hashlib.sha256(audio).hexdigest()}, heard
            too_large = control.call('service_call', {'service': 'echo', 'method': 'echo',
                                                      'args': {'x': 'y' * (70 * 1024)}}, error=True)
            assert 'service_too_large' in too_large, too_large
            print('PASS 16 MiB of audio goes through as base64, and args over a method\'s bound are refused')

            started = time.monotonic()
            late = control.call('service_call', {'service': 'echo', 'method': 'silent'}, error=True)
            assert 'service_timeout' in late and 1.4 <= time.monotonic() - started < 10, late
            wait(lambda: 'late' in echo_log.read_text(), lambda: echo_log.read_text())
            text = echo_log.read_text()
            assert 'cancelled' in text and 'service_call_unknown' in text.split('late', 1)[1], text
            assert text.count('silent taken') == 1, text
            shorter = control.call('service_call', {'service': 'echo', 'method': 'silent',
                                                    'deadline_ms': 300}, error=True)
            assert 'service_timeout' in shorter, shorter
            print('PASS a call nobody answers times out within the shorter deadline, the plugin hears it '
                  'cancelled, its late answer is refused, and nothing is resent')

            leaving = owned_worker.Control(env, 'services-leaving')
            before = echo_log.read_text().count('cancelled')
            leaving.send('service_call', {'service': 'echo', 'method': 'silent', 'deadline_ms': 60000})
            wait(lambda: echo_log.read_text().count('silent taken') == 3, lambda: echo_log.read_text())
            leaving.close()
            wait(lambda: echo_log.read_text().count('cancelled') > before, 'A caller that went left its call',
                 timeout=5)
            print('PASS a caller that goes cancels its call')

            kinds = events_of(env, ['tasks'], lambda: control.call(
                'service_call', {'service': 'echo', 'method': 'raise'}))
            assert 'tasks' in kinds, kinds
            assert 'raises' in next(line for line in caller_log.read_text().splitlines()
                                    if line.startswith('raise')), caller_log.read_text()
            assert 'only available to supervised plugins' in control.call(
                'raise_event', {'kind': 'tasks'}, error=True)
            print('PASS raise_event reaches subscribers, only from the plugin that declared it')

            made = control.call('service_call', {'service': 'echo', 'method': 'schedules'})
            assert made['ours'].get('error') is None, made
            assert made['ours']['result']['schedule']['plugin'] == 'echo', made
            assert 'begins with echo-' in made['theirs']['error'], made
            assert made['bare'].get('error'), made
            schedules = control.call('list_schedules')['schedules']
            ours = [record for record in schedules if record['schedule']['id'] == 'echo-reminder']
            assert ours and ours[0]['schedule']['plugin'] == 'echo', schedules
            changed = control.call('update_schedule', {'id': 'echo-reminder', 'at': '2034-01-01T00:00:00Z',
                                                       'provider': 'omp', 'new': True, 'cwd': '/tmp',
                                                       'tmux_session': 'p', 'prompt': 'Changed'}, error=True)
            assert 'read_only' in changed, changed
            assert 'only available to supervised plugins' in control.call(
                'schedule_upsert', {'schedule': {'id': 'echo-x'}}, error=True)
            removed = control.call('service_call', {'service': 'echo', 'method': 'schedules',
                                                    'args': {'remove': True}})
            assert removed['result'] == {'removed': True}, removed
            assert not [record for record in control.call('list_schedules')['schedules']
                        if record['schedule']['id'] == 'echo-reminder']
            print('PASS a plugin keeps schedules under its own prefix alone, read-only to others, '
                  'and removes them')

            waiting = owned_worker.Control(env, 'services-waiting')
            pending = waiting.send('service_call', {'service': 'echo', 'method': 'silent',
                                                    'deadline_ms': 60000})
            wait(lambda: echo_log.read_text().count('silent taken') == 4, lambda: echo_log.read_text())
            os.kill(plugin_pid(root / 'echo.py'), 9)
            failed = waiting.receive(pending, timeout=15)
            assert 'service_gone' in (failed.get('error') or ''), failed
            wait(lambda: own_services(control) == [], 'Services outlived their plugin',
                 timeout=10)
            waiting.close()
            control.close()
            print('PASS a plugin\'s end fails its calls in flight and takes its services')
        finally:
            stack.close()
    finally:
        subprocess.run(['tmux', '-S', tmux_socket, 'kill-server'], capture_output=True)
        if os.environ.get('SERVICES_KEEP'):
            print('kept', root)
        else:
            shutil.rmtree(root, ignore_errors=True)


if __name__ == '__main__':
    try:
        main()
    except AssertionError as error:
        print(f'FAIL {error}', file=sys.stderr)
        sys.exit(1)
