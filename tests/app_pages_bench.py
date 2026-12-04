#!/usr/bin/env python3
"""What open plugin pages cost the app plugin, on owned state.

An owned worker runs the real app plugin and a scripted `pages` plugin that
publishes three pages shaped and sized as a busy owner's are (a forges list of
331 rows, a diff list of 302, an overview of 74 cards: about 9,000 JSON
objects, 700 KB as text), and changes a few of their nodes every 2 s, as
relative times and states do. A paired device opens all three and keeps them
open; the app plugin's RSS, PSS, and anonymous memory are read before the
device opens them and again after each window of republishes, and its CPU
over the last window.

Usage, after cargo build --profile itest --locked:
    python3 tests/app_pages_bench.py [BINARY_DIR] [--seconds S]
Run it under `tests/slot --integration`, before and after a change.
"""
import argparse
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
import owned_worker  # noqa: E402
from app_transport import Client, wait_for  # noqa: E402
from fixtures import build  # noqa: E402
from fixtures.waiting import free_port  # noqa: E402

PAGES = r'''
import json, os, socket, sys, threading, time
threading.Thread(target=lambda: (sys.stdin.read(), os._exit(0)), daemon=True).start()
control = socket.socket(socket.AF_UNIX); control.connect(os.environ["VENDETTA_CONTROL_SOCKET"])
stream = control.makefile()
counter = [0]
def call(method, params):
    counter[0] += 1
    control.sendall((json.dumps({"type": "request", "id": counter[0], "method": method, "params": params}) + "\n").encode())
    while True:
        frame = json.loads(stream.readline())
        if frame.get("type") == "response" and frame["id"] == counter[0]:
            return frame

def row(page, i, turn):
    # A forges row: a title, facets, spans, actions, each a small object.
    age = (turn + i) % 7 == 0 and turn or 0
    return {"kind": "row", "title": f"{page} item {i}: a title of usual length for a pull request",
            "kicker": {"text": f"#{1000 + i}", "tone": "muted"},
            "muted": {"text": f"opened {age} minutes ago by someone", "tone": "faint"},
            "facets": {"project": f"project-{i % 12}", "state": ["open", "draft", "merged"][i % 3]},
            "spans": [{"text": "label", "tone": "accent"}, {"text": f"review {i % 5}", "tone": "muted"},
                      {"age": {"time": 1795000000000 + i, "style": "relative"}}],
            "actions": [{"label": "Copy link", "aria": {"label": "Copy the link"}, "on": {"copy": f"https://example.invalid/{i}"}},
                        {"label": "Open", "aria": {"label": "Open it"}, "on": {"url": f"https://example.invalid/{i}"}},
                        {"label": "Send to agent", "aria": {"label": "Send"}, "on": {"action": "forward", "args": {"item": i, "draft": {"text": "x"}}}}],
            "on": {"navigate": {"new_agent": {"project": f"project-{i % 12}"}}},
            "search": f"{page} item {i} project-{i % 12}", "row": {"plus": {"symbol": "plus"}}}

def card(i, turn):
    node = {"kind": "agent", "chat_key": f"key-{i}", "title": f"agent {i}",
            "state": {"text": ["working", "ready", "waiting"][(i + turn) % 3], "tone": "accent"},
            "on": {"navigate": {"chat": {}}}}
    return node

def page(name, count, make, turn):
    nodes = {"top": {"kind": "stack", "children": [f"n{i}" for i in range(count)]}}
    for i in range(count):
        nodes[f"n{i}"] = make(name, i, turn) if make is row else make(i, turn)
    return {"page": name, "title": name, "root": "top", "nodes": nodes}

call("hello", {"plugin": "pages", "protocol": 1})
call("ui_set_contributions", {"contributions": [
    {"id": name, "slot": "nav", "label": name, "icon": {"symbol": "list"}, "on": {"page": name}}
    for name in ("forges", "changes", "overview")]})
turn = 0
while True:
    for name, count, make in (("forges", 331, row), ("changes", 302, row), ("overview", 74, card)):
        answer = call("ui_set_page", page(name, count, make, turn))
        assert "error" not in answer, answer
    if turn == 0:
        call("report_health", {"state": "running"})
    turn += 1
    time.sleep(2)
'''


def memory(pid):
    fields = {}
    for line in Path(f'/proc/{pid}/smaps_rollup').read_text().splitlines():
        parts = line.split()
        if len(parts) >= 2 and parts[0].endswith(':'):
            fields[parts[0][:-1]] = int(parts[1])
    rss = next(int(line.split()[1]) for line in Path(f'/proc/{pid}/status').read_text().splitlines()
               if line.startswith('VmRSS:'))
    return rss / 1024, fields['Pss'] / 1024, fields['Pss_Anon'] / 1024


def cpu(pid):
    fields = Path(f'/proc/{pid}/stat').read_text().rsplit(')', 1)[1].split()
    return (int(fields[11]) + int(fields[12])) / os.sysconf('SC_CLK_TCK')


def children(parent):
    """Each process whose parent is `parent`; one that exits while listed is left out."""
    for entry in Path('/proc').iterdir():
        if not entry.name.isdigit():
            continue
        try:
            if int((entry / 'stat').read_text().rsplit(')', 1)[1].split()[1]) == parent:
                yield int(entry.name)
        except (OSError, IndexError, ValueError):
            continue


def comm(pid):
    try:
        return Path(f'/proc/{pid}/comm').read_text().strip()
    except OSError:
        return None


def main():
    parser = argparse.ArgumentParser(description=__doc__.split('\n\n')[0])
    parser.add_argument('bin', type=Path, nargs='?', default=build.BIN)
    parser.add_argument('--seconds', type=int, default=30)
    args = parser.parse_args()
    binary = (args.bin / 'vendetta').resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix='vt-ap-', dir='/tmp') as temporary:
        root = Path(temporary)
        env = {key: value for key, value in os.environ.items() if not key.startswith(('TMUX', 'VENDETTA'))}
        for variable in ('XDG_STATE_HOME', 'XDG_CONFIG_HOME', 'XDG_CACHE_HOME', 'XDG_DATA_HOME', 'XDG_RUNTIME_DIR'):
            (root / variable.lower()).mkdir(mode=0o700)
            env[variable] = str(root / variable.lower())
        port = free_port()
        tmux = root / 'tmux.sock'
        script = root / 'pages.py'
        script.write_text(PAGES)
        (Path(env['XDG_CONFIG_HOME']) / 'vendetta').mkdir()
        (Path(env['XDG_CONFIG_HOME']) / 'vendetta/config.toml').write_text(
            f'[plugins.terminal-tmux]\nsocket = "{tmux}"\n'
            f'[plugins.app]\nlisten = "127.0.0.1:{port}"\npublic_url = "wss://example.invalid:{port}/v1"\n'
            f'[plugins.pages]\ncommand = ["{sys.executable}", "{script}"]\n')
        command = [str(binary), '--socket', str(tmux), 'notify']
        log = (root / 'worker.log').open('w')
        worker = subprocess.Popen(command + ['run'], env=env, stdin=subprocess.DEVNULL,
                                  stdout=log, stderr=subprocess.STDOUT)
        try:
            wait_for(lambda: all(f'{name}=running' in subprocess.run(
                command + ['status'], env=env, capture_output=True, text=True, timeout=20).stdout
                for name in ('app', 'pages')), 'the plugins running', timeout=60)
            app = next(pid for pid in children(worker.pid) if comm(pid) == 'vendetta-app')
            pairing = subprocess.run([str(binary.parent / 'vendetta-app'), 'pair'], env=env,
                                     capture_output=True, text=True, timeout=20, check=True).stdout
            code = re.search(r'Pairing code: ([A-Z0-9-]+)', pairing).group(1)
            device = Client(port)
            device.send({'type': 'pair', 'code': code, 'device_name': 'Pages bench'})
            device.until(lambda f: f['type'] == 'paired', 'paired')
            device.until(lambda f: f['type'] == 'ui', 'the ui frame')
            control = owned_worker.Control(env, 'pages-bench')

            def published():
                try:
                    return all(control.call('ui_page', {'plugin': 'pages', 'page': page}).get('nodes')
                               for page in ('forges', 'changes', 'overview'))
                except Exception:
                    return False
            wait_for(published, 'the pages published', timeout=60)
            before = memory(app)
            held = {}

            def follow(frame):
                # The page as the device holds it: opened, then patched.
                if frame.get('type') == 'ui_page' and 'nodes' in frame:
                    held[frame['page']] = {'rev': frame['rev'], 'nodes': dict(frame['nodes'])}
                elif frame.get('type') == 'ui_patch' and frame.get('page') in held:
                    page = held[frame['page']]
                    for key, node in frame['set'].items():
                        if node is None:
                            page['nodes'].pop(key, None)
                        else:
                            page['nodes'][key] = node
                    page['rev'] = frame['rev']
                return frame
            for index, page in enumerate(('forges', 'changes', 'overview')):
                device.send({'type': 'ui_open', 'request': f'open-{index}', 'plugin': 'pages', 'page': page})
                device.until(lambda f, page=page: follow(f)['type'] == 'ui_page' and f.get('page') == page
                             and 'nodes' in f, f'the {page} page', timeout=60)
            print(f'app plugin before opening: RSS {before[0]:.1f} MB, PSS {before[1]:.1f}, anon {before[2]:.1f}')
            patches = 0
            for window in (1, 2):
                started, deadline = cpu(app), time.monotonic() + args.seconds
                while time.monotonic() < deadline:
                    device.sock.settimeout(1)
                    try:
                        frame = device.receive()
                    except TimeoutError:
                        continue
                    patches += follow(frame).get('type') == 'ui_patch'
                now = memory(app)
                print(f'app plugin, 3 pages open, after {window * args.seconds} s of republishes: RSS {now[0]:.1f} MB, '
                      f'PSS {now[1]:.1f}, anon {now[2]:.1f}; CPU {100 * (cpu(app) - started) / args.seconds:.2f}% '
                      f'of a core; {patches} patches so far')
            assert patches > 0, 'no patch reached the device'
            # A device opening each page now gets what the first one holds
            # after its patches, at the same revision.
            other = Client(port)
            other.send({'type': 'pair', 'code': re.search(r'Pairing code: ([A-Z0-9-]+)', subprocess.run(
                [str(binary.parent / 'vendetta-app'), 'pair'], env=env, capture_output=True, text=True,
                timeout=20, check=True).stdout).group(1), 'device_name': 'Pages bench, second'})
            other.until(lambda f: f['type'] == 'paired', 'paired')
            for page in ('forges', 'changes', 'overview'):
                for attempt in range(5):
                    other.send({'type': 'ui_open', 'request': f'again-{page}-{attempt}', 'plugin': 'pages', 'page': page})
                    opened = other.until(lambda f, page=page: f['type'] == 'ui_page' and f.get('page') == page
                                         and 'nodes' in f, f'the {page} page again', timeout=60)
                    device.until(lambda f, page=page, rev=opened['rev']:
                                 follow(f) is not None and held[page]['rev'] >= rev, 'the first device caught up',
                                 timeout=30) if held[page]['rev'] < opened['rev'] else None
                    if held[page]['rev'] == opened['rev']:
                        assert held[page]['nodes'] == opened['nodes'], f'{page}: the devices hold different pages'
                        break
                else:
                    raise AssertionError(f'{page}: never compared at one revision')
            print('PASS a page opened anew is the page an open one holds after its patches')
            other.close()
            device.close()
        finally:
            if worker.poll() is None:
                subprocess.run(command + ['stop'], env=env, capture_output=True, timeout=60)
                try:
                    worker.wait(30)
                except subprocess.TimeoutExpired:
                    worker.kill()


if __name__ == '__main__':
    main()
