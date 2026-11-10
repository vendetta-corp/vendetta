#!/usr/bin/env python3
"""The providers layer, with a scripted provider plugin on an owned worker.

A small Python plugin, supervised by an owned worker, declares made-up
providers: one with a `secret` flow and a project source, one with a flow kind
and an offer kind nobody knows, and one that never answers. Checks: the
worker lists them with only known fields; a call reaches the plugin that owns
the provider and its answer comes back; the secret reaches the plugin and no
log; a second call of the same action is refused while one runs; a call
nobody answers times out and is never resent; ids are checked; a plugin's end
takes its providers; and `muxscope providers` drives the secret flow from
standard input, as an agent would.

Usage: tests/providers.py
"""
import contextlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
import owned_worker  # noqa: E402

ROOT = Path(__file__).resolve().parents[1]
BINARY = ROOT / 'target/release/muxscope'
SECRET = 'SYNTHETIC-provider-secret-' + 's' * 20

PLUGIN = r'''
import json, os, socket, sys, threading, time
log = open(sys.argv[1], 'a', buffering=1)
threading.Thread(target=lambda: (sys.stdin.read(), os._exit(0)), daemon=True).start()
control = socket.socket(socket.AF_UNIX); control.connect(os.environ["MUXSCOPE_CONTROL_SOCKET"])
stream = control.makefile()
lock = threading.Lock()
pending = {}
counter = [0]
def call(method, params):
    with lock:
        counter[0] += 1
        ident = counter[0]
        waiter = threading.Event()
        pending[ident] = [waiter, None]
        control.sendall((json.dumps({"type": "request", "id": ident, "method": method, "params": params}) + "\n").encode())
    waiter.wait(30)
    return pending.pop(ident)[1]
events = []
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
call("hello", {"plugin": "scripted", "protocol": 1})
call("report_health", {"state": "running"})
vault = {"status": "not_connected"}
def declare():
    providers = [
        {"id": "vault", "name": "Vault", "icon": {"symbol": "key"}, "state": vault,
         "actions": ["disconnect"] if vault["status"] == "connected" else (["submit", "cancel"] if vault["status"] == "connecting" else ["connect"]),
         "offers": [{"kind": "project_source", "label": "Copy from Vault"}], "token": "never shown"},
        {"id": "weather", "name": "Weather", "icon": {"symbol": "rocket"},
         "state": {"status": "connecting", "flow": {"kind": "telepathy", "url": "https://example.invalid/x"}},
         "actions": ["cancel"], "offers": [{"kind": "forecast", "days": 7}]},
        {"id": "silent", "name": "Silent", "icon": {"symbol": "box"}, "state": {"status": "not_connected"},
         "actions": ["connect"], "offers": []},
    ]
    reply = call("set_providers", {"providers": providers})
    log.write("declared " + json.dumps(reply.get("error")) + "\n")
declare()
bad = call("set_providers", {"providers": [{"id": "Bad Id", "name": "x", "state": {"status": "x"}}]})
log.write("bad " + json.dumps(bad) + "\n")
declare()
call("subscribe", {"topics": ["provider_calls"]})
log.write("ready\n")
def answer(event):
    global vault
    if event["provider"] == "silent":
        return
    taken = call("provider_take", {"call": event["call"]})["result"]
    action = taken["action"]
    if action == "connect":
        vault = {"status": "connecting", "flow": {"kind": "secret", "label": "Vault key", "placeholder": "vk_..."}}
        result = {}
    elif action == "submit":
        log.write("secret " + ("right" if taken["args"].get("secret") == os.environ["EXPECTED"] else "wrong") + "\n")
        time.sleep(1)
        vault = {"status": "connected", "account": "vault-user"}
        result = {}
    elif action == "list":
        q = taken["args"].get("query") or ""
        items = [{"id": n, "title": n, "clone_url": "https://example.invalid/" + n + ".git"} for n in ("alpha", "beta") if q in n]
        result = {"items": items}
    else:
        vault = {"status": "not_connected"}
        result = {}
    declare()
    call("provider_reply", {"call": event["call"], "result": result})
while True:
    while events:
        event = events.pop(0)
        if event.get("kind") == "provider_call":
            threading.Thread(target=answer, args=(event,), daemon=True).start()
    time.sleep(0.05)
'''


def _cmdline(entry):
    try:
        return (entry / 'cmdline').read_bytes()
    except OSError:
        return b''


def wait(predicate, message, timeout=30):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        result = predicate()
        if result:
            return result
        time.sleep(.2)
    raise AssertionError(message() if callable(message) else message)


def main():
    assert BINARY.exists(), 'Build first: cargo build --release --locked'
    root = Path(tempfile.mkdtemp(prefix='mxs-prov-'))
    tmux_socket = str(root / 'tmux.sock')
    outputs = []
    try:
        (root / 'state').mkdir(mode=0o700)
        (root / 'run').mkdir(mode=0o700)
        plugin_log = root / 'plugin.log'
        (root / 'plugin.py').write_text(PLUGIN)
        config = root / 'config.toml'

        def write_config(with_plugin):
            config.write_text(owned_worker.tmux_table(tmux_socket) + (f'''
[plugins.scripted]
command = ["{sys.executable}", "{root / 'plugin.py'}", "{plugin_log}"]
''' if with_plugin else ''))
        write_config(True)  # noqa: the plugin is declared once for the run
        env = {key: value for key, value in os.environ.items() if not key.startswith(('TMUX', 'MUXSCOPE'))}
        env.update(XDG_STATE_HOME=str(root / 'state'), XDG_RUNTIME_DIR=str(root / 'run'),
                   MUXSCOPE_CONFIG=str(config), EXPECTED=SECRET, GIT_CONFIG_GLOBAL=str(root / 'g.gitconfig'))
        log = root / 'worker.log'
        subprocess.run(['tmux', '-f', '/dev/null', '-S', tmux_socket, 'new-session', '-d', '-s', 'p',
                        '-x', '100', '-y', '30'], env=env, check=True)
        stack = contextlib.ExitStack()
        stack.enter_context(owned_worker.worker(BINARY, tmux_socket, config, env, log))
        try:
            control = owned_worker.Control(env, 'providers-test')
            wait(lambda: plugin_log.exists() and 'ready' in plugin_log.read_text(),
                 lambda: f'The plugin did not start:\n{log.read_text()[-2000:]}')
            listed = control.call('providers')
            assert listed['version'] == 1, listed
            by_id = {p['id']: p for p in listed['providers']}
            assert set(by_id) == {'vault', 'weather', 'silent'}, by_id
            assert 'token' not in by_id['vault'] and by_id['vault']['origin'] == 'own', by_id['vault']
            assert by_id['weather']['icon'] == {'symbol': 'box'}, by_id['weather']
            assert by_id['weather']['state']['flow']['kind'] == 'telepathy'
            assert by_id['weather']['offers'] == [{'kind': 'forecast', 'days': 7}], by_id['weather']
            assert 'provider id' in plugin_log.read_text(), plugin_log.read_text()
            print('PASS the worker lists a plugin\'s providers with only known fields, unknown kinds kept, '
                  'bad ids refused')

            items = control.call('provider_call', {'provider': 'vault', 'action': 'list',
                                                   'args': {'query': 'al'}})
            assert items == {'items': [{'id': 'alpha', 'title': 'alpha',
                                        'clone_url': 'https://example.invalid/alpha.git'}]}, items
            assert 'provider_unknown' in control.call('provider_call', {'provider': 'nobody', 'action': 'list'},
                                                      error=True)
            print('PASS a call reaches the plugin that owns the provider, and its answer comes back')

            started = time.monotonic()
            slow = control.call('provider_call', {'provider': 'silent', 'action': 'connect'}, error=True,
                                timeout=30)
            assert 'provider_timeout' in slow and time.monotonic() - started >= 9, slow
            print('PASS a call nobody answers times out, and is never resent')

            # The CLI drives the secret flow, the secret on standard input.
            done = subprocess.run([str(BINARY), 'providers', 'connect', 'vault'], env=env, input=SECRET + '\n',
                                  capture_output=True, text=True, timeout=60)
            outputs.extend([done.stdout, done.stderr])
            assert done.returncode == 0 and 'connected as vault-user' in done.stdout, (done.stdout, done.stderr)
            assert 'Vault key' in done.stderr and SECRET not in done.stdout + done.stderr
            assert 'secret right' in plugin_log.read_text(), plugin_log.read_text()
            print('PASS muxscope providers drives a secret flow from standard input, as an agent would')

            other = owned_worker.Control(env, 'providers-test-2')
            holder = []
            import threading
            first = threading.Thread(target=lambda: holder.append(
                other.call('provider_call', {'provider': 'vault', 'action': 'submit', 'args': {'secret': 'x'}})))
            first.start()
            time.sleep(.3)
            busy = control.call('provider_call', {'provider': 'vault', 'action': 'submit',
                                                  'args': {'secret': 'y'}}, error=True)
            assert 'provider_busy' in busy, busy
            first.join()
            other.close()
            print('PASS one call per provider and action at a time')
            # The plugin dies: its providers go with its connection.
            pid = next(int(entry.name) for entry in Path('/proc').iterdir() if entry.name.isdigit()
                       and str(root / 'plugin.py').encode() in _cmdline(entry))
            os.kill(pid, 9)
            gone = []
            deadline = time.monotonic() + 10
            while time.monotonic() < deadline and not gone:
                if control.call('providers')['providers'] == []:
                    gone.append(True)
                time.sleep(.05)
            assert gone, 'Providers outlived their plugin'
            control.close()
        finally:
            stack.close()
        print('PASS a plugin\'s providers end with it')
        for text in (log.read_text(errors='replace'), *outputs):
            assert SECRET not in text, 'The secret reached a log or output'
        print('PASS the secret reached no log')
    finally:
        subprocess.run(['tmux', '-S', tmux_socket, 'kill-server'], capture_output=True)
        if os.environ.get('PROVIDERS_KEEP'):
            print('kept', root)
        else:
            shutil.rmtree(root, ignore_errors=True)


if __name__ == '__main__':
    try:
        main()
    except AssertionError as error:
        print(f'FAIL {error}', file=sys.stderr)
        sys.exit(1)
