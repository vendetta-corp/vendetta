#!/usr/bin/env python3
"""Plugin UI end to end: an owned worker running the real messaging and
dashboard plugins, a scripted `notes` plugin, and a paired device.

Checks: the device gets the `ui` frame with the
dashboard's nav entry and the notes plugin's chat menu item; opening the
Overview gives the page, and a fixture agent's card appears in Ready, linked
to its chat, then moves to Needs you by patch, under the same key, when the
agent waits for an approval, with the nav badge following; snoozed, the chat leaves the
Overview, the badge and its project's counts until its time; a chat menu action
reaches the notes plugin with the arguments it published (never the
device's) and the chat's conversation; a chat the device doesn't have is
refused; a closed page gets no more patches; and a plugin's end takes its
contributions and pages, open ones closing on the device. The worker's
registry (`cargo test -p vendetta-plugins ui::`) and the dashboard's lanes
(`cargo test -p vendetta-dashboard`) are checked in process too.

Usage, after cargo build --profile itest --locked: tests/plugin_ui.py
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
import owned_worker  # noqa: E402
from app_transport import LAUNCHER, Client, wait_for  # noqa: E402
from fixtures.waiting import free_port  # noqa: E402

ROOT = Path(__file__).resolve().parents[1]
BINARY = build.BIN / 'vendetta'

NOTES = r'''
import json, os, socket, sys, threading, time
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
call("hello", {"plugin": "notes", "protocol": 1})
call("subscribe", {"topics": ["ui_calls"]})
# Restarted after the test killed it: publishes nothing.
if os.path.exists(sys.argv[1]):
    call("report_health", {"state": "running"})
    while True:
        time.sleep(1)
assert "error" not in call("ui_set_contributions", {"contributions": [
    {"id": "note", "slot": "chat_menu", "label": "Add note", "icon": {"symbol": "list"},
     "on": {"action": "note", "args": {"kind": "menu"}}}]}), "contributions"
assert "error" not in call("ui_set_page", {"page": "board", "title": "Notes", "root": "top", "nodes": {
    "top": {"kind": "stack", "children": ["hello"]},
    "hello": {"kind": "text", "text": "No notes yet"}}}), "page"
call("report_health", {"state": "running"})
while True:
    while events:
        event = events.pop(0)
        if event.get("kind") != "ui_call":
            continue
        taken = call("ui_take", {"call": event["call"]})["result"]
        notice = "Noted " + json.dumps({"args": taken["args"], "context": taken["context"], "node": taken["node"]}, sort_keys=True)
        call("ui_reply", {"call": event["call"], "result": {"notice": notice, "on": {"page": "board"}}})
    time.sleep(.05)
'''


def pid_of(script):
    for entry in Path('/proc').iterdir():
        if entry.name.isdigit():
            try:
                if str(script).encode() in (entry / 'cmdline').read_bytes():
                    return int(entry.name)
            except OSError:
                pass
    return None


def main():
    assert BINARY.exists(), 'Build first: cargo build --profile itest --locked'
    for name in ('app', 'dashboard'):
        assert (BINARY.parent / f'vendetta-{name}').is_file(), f'Build vendetta-{name} beside vendetta'
    with tempfile.TemporaryDirectory(prefix='vt-pu-', dir='/tmp') as temporary:
        root = Path(temporary)
        env = {key: value for key, value in os.environ.items() if (not key.startswith(('TMUX', 'VENDETTA')) or key == 'VENDETTA_TEST_HARNESS_HOME')}
        for variable in ('XDG_STATE_HOME', 'XDG_CONFIG_HOME', 'XDG_CACHE_HOME', 'XDG_DATA_HOME', 'XDG_RUNTIME_DIR'):
            directory = root / variable.lower()
            directory.mkdir(mode=0o700)
            env[variable] = str(directory)
        port = free_port()
        tmux = root / 'tmux.sock'
        notes = root / 'notes.py'
        notes.write_text(NOTES)
        (Path(env['XDG_CONFIG_HOME']) / 'vendetta').mkdir()
        (Path(env['XDG_CONFIG_HOME']) / 'vendetta/config.toml').write_text(
            f'[plugins.terminal-tmux]\nsocket = "{tmux}"\n'
            f'[plugins.app]\nlisten = "127.0.0.1:{port}"\n'
            f'public_url = "wss://example.invalid:{port}/v1"\n'
            f'[plugins.dashboard]\n'
            f'[plugins.notes]\ncommand = ["{sys.executable}", "{notes}", "{root / "notes-killed"}"]\n')
        command = [str(BINARY), '--socket', str(tmux), 'notify']
        log = (root / 'worker.log').open('w')
        worker = subprocess.Popen(command + ['run'], env=env, stdin=subprocess.DEVNULL,
                                  stdout=log, stderr=subprocess.STDOUT)
        fixture = None
        try:
            wait_for(lambda: all(f'{name}=running' in subprocess.run(
                command + ['status'], env=env, capture_output=True, text=True, timeout=20).stdout
                for name in ('app', 'dashboard', 'notes')), 'the plugins running')
            control = owned_worker.Control(env, 'plugin-ui-test')

            pairing = subprocess.run([str(BINARY.parent / 'vendetta-app'), 'pair'], env=env,
                                     capture_output=True, text=True, timeout=20, check=True).stdout
            code = re.search(r'Pairing code: ([A-Z0-9-]+)', pairing).group(1)
            device = Client(port)
            device.send({'type': 'pair', 'code': code, 'device_name': 'UI test'})
            device.until(lambda f: f['type'] == 'paired', 'paired')
            device.until(lambda f: f['type'] == 'snapshot', 'snapshot')
            ui = device.until(lambda f: f['type'] == 'ui', 'the ui frame')
            slots = {(c['plugin'], c['slot']) for c in ui['contributions']}
            assert {('dashboard', 'nav'), ('notes', 'chat_menu')} <= slots, ui
            print('PASS a device gets both plugins\' contributions')

            # A fixture agent, idle, then asking.
            project = root / 'ui-project'
            (project / '.git').mkdir(parents=True)
            hooks = Path(env['XDG_STATE_HOME']) / 'vendetta'
            hooks.mkdir(mode=0o700, exist_ok=True)
            ready = root / 'fixture-ready'
            launcher = root / 'launcher.py'
            launcher.write_text(LAUNCHER)
            subprocess.run([sys.executable, str(launcher), str(hooks), str(ready)], cwd=project, env=env,
                           check=True, timeout=10)
            fixture = int(wait_for(lambda: ready.exists() and ready.read_text(), 'the fixture agent did not start'))

            device.send({'type': 'ui_open', 'request': 'open-1', 'plugin': 'dashboard', 'page': 'overview'})
            page = device.until(lambda f: f['type'] == 'ui_page' and f.get('request') == 'open-1', 'the page')
            assert not page.get('gone'), page
            nodes = dict(page['nodes'])
            rev = page['rev']
            uis = []

            def follow(predicate, description, timeout=30):
                nonlocal rev
                deadline = time.monotonic() + timeout
                while not predicate(nodes):
                    left = deadline - time.monotonic()
                    assert left > 0, description
                    frame = device.until(lambda f: (f['type'] == 'ui' and uis.append(f))
                                         or (f['type'] in ('ui_patch', 'ui_page')
                                             and f.get('plugin') == 'dashboard'), description, timeout=left)
                    if frame['type'] == 'ui_page':
                        nodes.clear()
                        nodes.update(frame['nodes'])
                    else:
                        assert frame['rev'] == rev + 1, ('a gap in patches', rev, frame['rev'])
                        for key, node in frame['set'].items():
                            if node is None:
                                nodes.pop(key, None)
                            else:
                                nodes[key] = node
                    rev = frame['rev']

            def card(nodes):
                return next((key for key, node in nodes.items() if node.get('kind') == 'agent'
                             and f'app-delete-{fixture}' in node['agent'].get('conversation_key', '')), None)

            follow(lambda n: card(n) and card(n) in n['lane:ready']['children']
                   and n[card(n)]['agent'].get('topic'), 'the fixture card in Ready, with its chat')
            key = card(nodes)
            chat = nodes[key]['agent']['topic']
            assert nodes[key]['agent']['state'] == 'idle' and nodes[key]['facets']['project'] == ['ui-project'], nodes[key]
            print('PASS the Overview shows the fixture agent in Ready, linked to its chat')

            record = hooks / f'{fixture}.json'
            hook = json.loads(record.read_text())
            hook.update(state='approval', detail='cargo publish', updated_ms=int(time.time() * 1000))
            record.with_suffix('.tmp').write_text(json.dumps(hook))
            record.with_suffix('.tmp').replace(record)
            try:
                follow(lambda n: key in n['lane:needs']['children'] and key not in n['lane:ready']['children'],
                       'the card moving to Needs you')
            except AssertionError:
                agents = control.call('list_agents')
                print('agents', json.dumps(agents)[:3000])
                print('page needs/ready', nodes['lane:needs'], nodes['lane:ready'], nodes.get(key))
                raise
            assert nodes[key]['answers'] is True and nodes[key]['agent']['state'] == 'approval', nodes[key]
            badged = lambda f: f['type'] == 'ui' and any(c['id'] == 'overview' and c.get('badge') == 1
                                                         for c in f['contributions'])
            if not any(badged(f) for f in uis):
                device.until(badged, 'the nav badge')
            print('PASS the card moves to Needs you by patch, under the same key, and the badge follows')

            # Snoozed, the chat leaves the Overview as it leaves the list, and is back at its time.
            shown = lambda n: (n['head']['subtitle'], n['away:line'].get('put_away'), n[key].get('only'))
            assert not any(facet['id'] == 'away' for facet in nodes['filters']['facets']), nodes['filters']
            until = int(time.time() * 1000) + 5000
            device.send({'type': 'agents', 'request': 'snooze-1', 'action': 'snooze', 'args': {'topic': chat, 'until_ms': until}})
            follow(lambda n: shown(n) == ('All quiet', {'snoozed': [key], 'settled': []}, {'away': ['show']}), 'the snoozed card put away')
            assert 'only' not in nodes['away:line'], nodes['away:line']
            assert any(facet['id'] == 'away' for facet in nodes['filters']['facets']), nodes['filters']
            assert not any(set(node) & {'awake', 'lane'} for node in nodes.values()), nodes
            follow(lambda n: shown(n)[0] == '1 needs you' and shown(n)[2] is None, 'the card back when its snooze ends')
            assert time.time() * 1000 >= until, 'the card came back early'
            badges = [c.get('badge') for f in uis for c in f['contributions'] if c['id'] == 'overview']
            assert 0 in badges, badges
            if badges[-1] != 1:
                device.until(badged, 'the nav badge back')
            assert not any('badge_chats' in c for f in uis for c in f['contributions']), uis[-1]
            assert not any(facet['id'] == 'away' for facet in nodes['filters']['facets']), nodes['filters']
            print('PASS a snoozed chat leaves the Overview, its counts and the badge, and is back when the snooze ends')

            device.send({'type': 'ui_action', 'request': 'act-1', 'plugin': 'notes', 'node': 'note',
                         'context': {'topic': chat}, 'args': {'kind': 'forged'}})
            done = device.until(lambda f: f['type'] == 'ui_action_result' and f['request'] == 'act-1', 'the action')
            assert done['ok'], done
            told = json.loads(done['notice'].removeprefix('Noted '))
            assert told['args'] == {'kind': 'menu'} and told['node'] == 'note', told
            assert told['context']['topic'] == chat and f'app-delete-{fixture}' in told['context']['conversation_key'], told
            assert done['on'] == {'page': 'board'}, done
            device.send({'type': 'ui_action', 'request': 'act-2', 'plugin': 'notes', 'node': 'note',
                         'context': {'topic': 'no-such-chat'}})
            refused = device.until(lambda f: f['type'] == 'ui_action_result' and f['request'] == 'act-2', 'refusal')
            assert not refused['ok'], refused
            print('PASS a chat menu action carries the published arguments and the chat; an unknown chat is refused')

            device.send({'type': 'ui_close', 'plugin': 'dashboard', 'page': 'overview'})
            # Its project's row on the Projects page says so too.
            device.send({'type': 'agents', 'request': 'snooze-2', 'action': 'snooze',
                         'args': {'topic': chat, 'until_ms': int(time.time() * 1000) + 3_600_000}})
            device.send({'type': 'ui_open', 'request': 'open-3', 'plugin': 'dashboard', 'page': 'projects'})
            says = lambda node: (node or {}).get('title') == 'ui-project' and any(
                span['text'] == '1 snoozed chat' for span in node['spans'])
            device.until(lambda f: f['type'] in ('ui_page', 'ui_patch') and f.get('page') == 'projects'
                         and any(says(node) for node in (f.get('nodes') or f.get('set') or {}).values()),
                         "the project's row without the snoozed chat")
            device.send({'type': 'ui_close', 'plugin': 'dashboard', 'page': 'projects'})
            print('PASS the project of a snoozed chat counts it as snoozed')
            device.send({'type': 'ui_open', 'request': 'open-2', 'plugin': 'notes', 'page': 'board'})
            board = device.until(lambda f: f['type'] == 'ui_page' and f.get('request') == 'open-2', 'the notes page')
            assert board['nodes']['hello']['text'] == 'No notes yet', board
            hook.update(state='idle', detail='Done', updated_ms=int(time.time() * 1000))
            record.with_suffix('.tmp').write_text(json.dumps(hook))
            record.with_suffix('.tmp').replace(record)
            (root / 'notes-killed').write_text('')
            os.kill(pid_of(notes), signal.SIGKILL)
            # Either comes first.
            frames = []
            gone = lambda f: f['type'] == 'ui' and not any(c['plugin'] == 'notes' for c in f['contributions'])
            device.until(lambda f: frames.append(f) or (f['type'] == 'ui_page' and f.get('plugin') == 'notes'
                                                        and f.get('gone')), 'the notes page closing')
            if not any(gone(f) for f in frames):
                device.until(lambda f: frames.append(f) or gone(f), 'the notes contributions going')
            time.sleep(3)  # sleep-ok: a window in which a closed page must get no patch
            device.sock.settimeout(.5)
            try:
                while True:
                    frames.append(device.receive())
            except (TimeoutError, OSError):
                pass
            assert not any(f['type'] == 'ui_patch' and f.get('plugin') == 'dashboard' for f in frames), \
                'a closed page got a patch'
            print('PASS a plugin\'s end closes its open pages and takes its contributions; a closed page gets no patch')
            device.close()
            control.close()
        except BaseException:
            log.flush()
            print((root / 'worker.log').read_text()[-4000:])
            raise
        finally:
            if fixture:
                try:
                    os.kill(fixture, signal.SIGTERM)
                except ProcessLookupError:
                    pass
            subprocess.run(command + ['stop'], env=env, capture_output=True, timeout=30)
            try:
                worker.wait(timeout=30)
            except subprocess.TimeoutExpired:
                worker.kill()
            log.close()
    print('plugin UI passed')


if __name__ == '__main__':
    try:
        main()
    except AssertionError as error:
        print(f'FAIL {error}', file=sys.stderr)
        sys.exit(1)
