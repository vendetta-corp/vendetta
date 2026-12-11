#!/usr/bin/env python3
"""Providers on plugin UI, with a scripted provider plugin on an owned worker.

A small Python plugin, supervised by an owned worker, declares a git host
with `set_providers` and puts made-up providers into the `connections` slot:
one with a `secret` flow and a `new_project` source, one that never answers.
Checks: the declaration keeps only what the worker uses and refuses the rest;
the provider nodes and source are listed; a call reaches the plugin with the
caller's typed context and its answer comes back; a call nobody answers times
out and is never resent; one call per node and action at a time; the secret
reaches the plugin and no log; a plugin's end takes its UI; the worker puts
no provider of its own there; and
`vendetta providers` drives the secret flow from standard input and lists a
source's items, as an agent would.

Usage: tests/providers.py
"""
import contextlib
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import threading
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
import owned_worker  # noqa: E402
from fixtures.waiting import wait  # noqa: E402
from fixtures import build  # noqa: E402

ROOT = Path(__file__).resolve().parents[1]
BINARY = build.BIN / 'vendetta'
SECRET = 'SYNTHETIC-provider-secret-' + 's' * 20

PLUGIN = r'''
import json, os, socket, sys, threading, time
log = open(sys.argv[1], 'a', buffering=1)
threading.Thread(target=lambda: (sys.stdin.read(), os._exit(0)), daemon=True).start()
control = socket.socket(socket.AF_UNIX); control.connect(os.environ["VENDETTA_CONTROL_SOCKET"])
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
def action(name):
    return {"id": name, "on": {"action": name}}
def publish():
    actions = [action("disconnect")] if vault["status"] == "connected" else (
        [action("submit"), action("cancel")] if vault["status"] == "connecting" else [action("connect")])
    call("ui_set_page", {"page": "vault", "title": "Vault", "root": "provider", "nodes": {"provider": {
        "kind": "provider", "name": "Vault", "icon": {"symbol": "key"}, "origin": "own", "state": vault,
        "actions": actions}}})
    call("ui_set_page", {"page": "silent", "title": "Silent", "root": "provider", "nodes": {"provider": {
        "kind": "provider", "name": "Silent", "icon": {"symbol": "box"}, "origin": "own",
        "state": {"status": "not_connected"}, "actions": [action("connect")]}}})
    call("ui_set_contributions", {"contributions": [
        {"id": "vault", "slot": "connections", "label": "Vault", "on": {"page": "vault"}},
        {"id": "silent", "slot": "connections", "label": "Silent", "on": {"page": "silent"}},
        {"id": "vault-source", "slot": "new_project", "label": "Copy from Vault", "on": {"action": "list"}},
    ]})
for declared in ([{"id": "Bad Id"}], [{"id": "vault", "offers": [{"kind": "project_source"}]}],
                 [{"id": "vault", "name": "Vault", "token": "never kept",
                   "offers": [{"kind": "git_host", "hosts": ["vault.example"]}]}]):
    log.write("declared " + json.dumps(call("set_providers", {"providers": declared}).get("error")) + "\n")
publish()
call("subscribe", {"topics": ["ui_calls"]})
log.write("ready\n")
def answer(event):
    global vault
    taken = call("ui_take", {"call": event["call"]})["result"]
    if taken["page"] == "silent":
        return
    name = taken["action"]
    if name == "connect":
        vault = {"status": "connecting", "flow": {"kind": "secret", "label": "Vault key", "placeholder": "vk_..."}}
        result = {}
    elif name == "submit":
        log.write("secret " + ("right" if taken["context"].get("secret") == os.environ["EXPECTED"] else "wrong") + "\n")
        time.sleep(1)
        vault = {"status": "connected", "account": "vault-user"}
        result = {}
    elif name == "list":
        q = taken["context"].get("query") or ""
        items = [{"id": n, "title": n, "clone_url": "https://example.invalid/" + n + ".git"} for n in ("alpha", "beta") if q in n]
        result = {"items": items}
    else:
        vault = {"status": "not_connected"}
        result = {}
    publish()
    call("ui_reply", {"call": event["call"], "result": result})
while True:
    while events:
        event = events.pop(0)
        if event.get("kind") == "ui_call" and event.get("plugin") == "scripted":
            threading.Thread(target=answer, args=(event,), daemon=True).start()
    time.sleep(0.05)
'''


def _cmdline(entry):
    try:
        return (entry / 'cmdline').read_bytes()
    except OSError:
        return b''


def main():
    assert BINARY.exists(), 'Build first: cargo build --profile itest --locked'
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
        env = {key: value for key, value in os.environ.items() if not key.startswith(('TMUX', 'VENDETTA'))}
        env.update(XDG_STATE_HOME=str(root / 'state'), XDG_RUNTIME_DIR=str(root / 'run'),
                   VENDETTA_CONFIG=str(config), EXPECTED=SECRET, GIT_CONFIG_GLOBAL=str(root / 'g.gitconfig'))
        log = root / 'worker.log'
        subprocess.run(['tmux', '-f', '/dev/null', '-S', tmux_socket, 'new-session', '-d', '-s', 'p',
                        '-x', '100', '-y', '30'], env=env, check=True)
        stack = contextlib.ExitStack()
        stack.enter_context(owned_worker.worker(BINARY, tmux_socket, config, env, log))
        try:
            control = owned_worker.Control(env, 'providers-test')
            wait(lambda: plugin_log.exists() and 'ready' in plugin_log.read_text(),
                 lambda: f'The plugin did not start:\n{log.read_text()[-2000:]}')
            declared = [line for line in plugin_log.read_text().splitlines() if line.startswith('declared')]
            assert 'provider id' in declared[0] and 'only git_host' in declared[1], declared
            assert declared[2] == 'declared null', declared
            listed = control.call('ui_contributions')['contributions']
            mine = {(c['slot'], c['id']) for c in listed if c['plugin'] == 'scripted'}
            assert mine == {('connections', 'vault'), ('connections', 'silent'),
                            ('new_project', 'vault-source')}, listed
            page = control.call('ui_page', {'plugin': 'scripted', 'page': 'vault'})
            assert page['nodes']['provider']['state']['status'] == 'not_connected', page
            # What the admin gives people is People's, never a provider of the worker's own.
            worker_own = [c for c in listed if c['plugin'] == 'vendetta' and c['slot'] in ('connections', 'people')]
            assert worker_own == [], worker_own
            print('PASS a plugin declares a git host alone and puts its providers into the connections slot; '
                  'the worker gives none of its own')

            items = control.call('ui_call', {'plugin': 'scripted', 'node': 'vault-source',
                                             'context': {'query': 'al'}})
            assert items == {'items': [{'id': 'alpha', 'title': 'alpha',
                                        'clone_url': 'https://example.invalid/alpha.git'}]}, items
            assert 'ui_unknown' in control.call('ui_call', {'plugin': 'nobody', 'node': 'x'}, error=True)
            print('PASS a call reaches the plugin with its typed context, and its answer comes back')

            other = owned_worker.Control(env, 'providers-test-2')
            silent = {'plugin': 'scripted', 'page': 'silent', 'node': 'provider', 'item': 0}
            slow = []
            started = time.monotonic()
            first = threading.Thread(target=lambda: slow.append(other.call('ui_call', silent, error=True,
                                                                           timeout=30)))
            first.start()
            time.sleep(.3)  # sleep-ok: the first call is in flight before the second
            busy = control.call('ui_call', silent, error=True)
            assert 'ui_busy' in busy, busy
            first.join()
            other.close()
            print('PASS one call per node and action at a time')
            assert slow and 'ui_timeout' in slow[0] and time.monotonic() - started >= 9, slow
            print('PASS a call nobody answers times out, and is never resent')

            # The CLI drives the secret flow, the secret on standard input.
            done = subprocess.run([str(BINARY), 'providers', 'connect', 'vault'], env=env, input=SECRET + '\n',
                                  capture_output=True, text=True, timeout=60)
            outputs.extend([done.stdout, done.stderr])
            assert done.returncode == 0 and 'connected as vault-user' in done.stdout, (done.stdout, done.stderr)
            assert 'Vault key' in done.stderr and SECRET not in done.stdout + done.stderr
            assert 'secret right' in plugin_log.read_text(), plugin_log.read_text()
            found = subprocess.run([str(BINARY), 'providers', 'items', 'vault', '--query', 'be'], env=env,
                                   capture_output=True, text=True, timeout=60)
            assert found.returncode == 0 and found.stdout.split() == ['beta', 'https://example.invalid/beta.git'], \
                (found.stdout, found.stderr)
            print('PASS vendetta providers drives a secret flow from standard input and lists a source, '
                  'as an agent would')

            # The plugin dies: its providers go with its connection.
            pid = next(int(entry.name) for entry in Path('/proc').iterdir() if entry.name.isdigit()
                       and str(root / 'plugin.py').encode() in _cmdline(entry))
            os.kill(pid, 9)
            gone = []
            deadline = time.monotonic() + 10
            while time.monotonic() < deadline and not gone:
                if not any(c['plugin'] == 'scripted' for c in control.call('ui_contributions')['contributions']):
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
