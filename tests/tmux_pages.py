#!/usr/bin/env python3
"""The overview in the chooser on an owned tmux server: the real dashboard
plugin's page drawn by the chooser's plugin page renderer, with fixture
agents in its lanes; search and the filter narrow them; Enter on a card
opens its pane; a scripted plugin's `nav` page sits beside it as a tab, and
its button's action reaches the plugin through `ui_call`, its notice shown;
narrow, the lanes are tabs that Left and Right switch. The apps plugin's Apps
page: the app in use and the tiles as a list with their text, its page's link on
Enter and its agent on o, search, an app's page with folded notes, Preview, Send
to an agent, and Add source's typed fields and a source's Remove asking first; a
source served on loopback added with Add source's review switch flipped by Space, its
app Waiting for you until Allow, a change waiting as Review update, and Stop
reviewing and Review each app from its row's actions.

Usage, after cargo build --profile itest --locked: tests/tmux_pages.py
"""
import contextlib
import fcntl
import functools
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import pty
import select
import shutil
import struct
import subprocess
import sys
import tempfile
import termios
import threading
import time

import owned_worker
from fixtures import pane_input  # noqa: E402
from fixtures import build  # noqa: E402
from fixtures import git_env  # noqa: E402

# A plugin with a page of its own beside the overview: a button whose action
# it answers with a notice.
NOTES = r'''
import json, os, socket, sys, threading, time
threading.Thread(target=lambda: (sys.stdin.read(), os._exit(0)), daemon=True).start()
control = socket.socket(socket.AF_UNIX); control.connect(os.environ["VENDETTA_CONTROL_SOCKET"])
stream = control.makefile()
lock = threading.Lock()
pending, events, counter = {}, [], [0]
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
assert "error" not in call("ui_set_contributions", {"contributions": [
    {"id": "notes", "slot": "nav", "label": "Notes", "icon": {"symbol": "list"}, "order": 5,
     "on": {"page": "board"}}]}), "contributions"
assert "error" not in call("ui_set_page", {"page": "board", "title": "Notes", "root": "top", "nodes": {
    "top": {"kind": "stack", "children": ["title", "ping"]},
    "title": {"kind": "text", "text": "Notes page", "style": "title"},
    "ping": {"kind": "button", "label": "Ping the plugin", "on": {"action": "ping", "args": {"n": 1}}}}}), "page"
call("report_health", {"state": "running"})
while True:
    while events:
        event = events.pop(0)
        if event.get("kind") != "ui_call" or event.get("plugin", "notes") != "notes":
            continue
        taken = call("ui_take", {"call": event["call"]})["result"]
        call("ui_reply", {"call": event["call"], "result": {"notice": "Pinged with " + json.dumps(taken["args"])}})
    time.sleep(.05)
'''

BOOT = Path('/proc/sys/kernel/random/boot_id').read_text().strip()
ROOT = Path(__file__).resolve().parents[1]
BINARY = build.BIN / 'vendetta'
TUI = BINARY.with_name('vendetta-tui')
SERVER = f'codex-tui-vendetta-pages-{os.getpid()}'
ENV = {**os.environ, 'TERM': 'xterm-256color'}
ENV.pop('TMUX', None)
ENV.pop('NO_COLOR', None)
# No desktop: a page the chooser opens is said with its link, never opened in a browser.
for variable in ('DISPLAY', 'WAYLAND_DISPLAY'):
    ENV.pop(variable, None)


# Sessions start outside every repository unless a test gives one: a tmux
# session never names its project.
TMUX_CWD = None


def tmux(*args):
    return subprocess.check_output(['tmux', '-L', SERVER, *args], env=ENV, text=True, cwd=TMUX_CWD).strip()


def drain():
    while select.select([master], [], [], 0)[0]:
        try:
            os.read(master, 65536)
        except OSError:
            break


def screen():
    return tmux('capture-pane', '-p', '-t', chooser).replace(' ', ' ')


def wait_for(fn, description, timeout=20):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        drain()
        result = fn()
        if result:
            return result
        time.sleep(0.06)
    raise AssertionError(f'{description}\n{screen()}')


def key(*keys):
    tmux('send-keys', '-t', chooser, *keys)
    pane_input.read_by(tmux, chooser)
    drain()


def text(value):
    tmux('send-keys', '-t', chooser, '-l', '--', value)
    pane_input.read_by(tmux, chooser)


def step(move):
    """Press `move` and wait for the screen to show it moved: a page still loading can
    take a moment, and the next look must see where this one landed."""
    before = screen()
    key(move)
    wait_for(lambda: screen() != before, f'{move} changed nothing')


def stat_start(pid):
    return Path(f'/proc/{pid}/stat').read_text().rsplit(')', 1)[1].split()[19]


for name in ('vendetta', 'vendetta-tui', 'vendetta-dashboard', 'vendetta-apps'):
    assert BINARY.with_name(name).is_file(), f'Build {name} first: cargo build --profile itest --locked'
master, slave = pty.openpty()
fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack('HHHH', 50, 200, 0, 0))
client = None
client_name = None
chooser = None
stack = contextlib.ExitStack()
with tempfile.TemporaryDirectory(prefix='vendetta-pages-') as temp:
    state = Path(temp) / 'state'
    ENV['XDG_STATE_HOME'] = str(state)
    config = Path(temp) / 'config.toml'
    TMUX_CWD = temp
    # Each project its own repository.
    repos = {}
    for name in ('alpha', 'beta'):
        repos[name] = Path(temp) / name
        repos[name].mkdir()
        subprocess.run(['git', 'init', '-q', str(repos[name])], check=True, env=git_env.clean())
    try:
        def live(word):
            return f"printf 'pages-live-{word}\\n'; exec sleep 300"

        tmux('-f', '/dev/null', 'new-session', '-d', '-s', 'alpha', '-c', str(repos['alpha']), '-n', 'agents', '-x', '200', '-y', '50', live('first'))
        first = tmux('display-message', '-p', '-t', 'alpha:agents', '#{pane_id}')
        second = tmux('split-window', '-h', '-t', first, '-c', str(repos['alpha']), '-P', '-F', '#{pane_id}', live('second'))
        tmux('new-session', '-d', '-s', 'beta', '-c', str(repos['beta']), '-n', 'agents', live('beta'))
        beta = tmux('display-message', '-p', '-t', 'beta:agents', '#{pane_id}')
        tmux('new-session', '-d', '-s', 'chooser-home', '-n', 'home', 'sleep 300')
        socket = tmux('display-message', '-p', '#{socket_path}')

        def controlling_terminal():
            os.setsid()
            fcntl.ioctl(slave, termios.TIOCSCTTY, 0)

        client = subprocess.Popen(['tmux', '-L', SERVER, 'attach-session', '-t', 'chooser-home'],
                                  stdin=slave, stdout=slave, stderr=slave, env=ENV,
                                  preexec_fn=controlling_terminal)
        client_name = wait_for(lambda: tmux('list-clients', '-F', '#{client_name}'), 'no test client')

        vendetta_state = state / 'vendetta'
        vendetta_state.mkdir(parents=True)
        vendetta_state.chmod(0o700)
        notes = Path(temp) / 'notes.py'
        notes.write_text(NOTES)
        worker_config = Path(temp) / 'worker.toml'
        # The apps plugin over the repository's marketplace, its data in the test's own folder.
        data = Path(temp) / 'data'
        shutil.copytree(ROOT / 'marketplace', data / 'vendetta/marketplace/vendetta')
        ENV['XDG_DATA_HOME'] = str(data)
        worker_config.write_text(owned_worker.tmux_table(socket) + '[plugins.dashboard]\n[plugins.apps]\n'
                                 f'[plugins.notes]\ncommand = {json.dumps([sys.executable, str(notes)])}\n')
        # The gym log in use by the first agent's chat, as `vendetta apps use` leaves it.
        conversation = f'vendetta:conversation:v1/5:codex/{len("pages-" + first.lstrip("%"))}:pages-{first.lstrip("%")}'
        apps_state = vendetta_state / 'plugins/apps'
        apps_state.mkdir(parents=True)
        (apps_state / 'instances.json').write_text(json.dumps({'list': [{
            'page': 'gym-log-3f9a1c', 'app': 'vendetta/gym-log', 'version': '1.1.0', 'digest': '',
            'title': 'Push day', 'chat': conversation, 'created_ms': int(time.time() * 1000),
            'used_ms': int(time.time() * 1000), 'closed': False}]}))
        (vendetta_state / 'pages').mkdir()
        (vendetta_state / 'pages/gym-log-3f9a1c.html').write_text('<!doctype html><title>Push day</title>')
        worker_log = Path(temp) / 'worker.log'
        stack.enter_context(owned_worker.worker(BINARY, socket, worker_config, ENV, worker_log))
        server = tmux('display-message', '-p', '#{socket_path},#{pid}')
        server += ',' + stat_start(server.rsplit(',', 1)[1]) + ',' + BOOT
        now = int(time.time() * 1000)
        for target, state_name, title, project, when in [
            (first, 'input', 'Pages first', 'alpha', now),
            (second, 'running', 'Pages second', 'alpha', now - 1000),
            (beta, 'idle', 'Pages beta', 'beta', now - 2000),
        ]:
            pid = int(tmux('display-message', '-p', '-t', target, '#{pane_pid}'))
            tmux('select-pane', '-t', target, '-T', title)
            record = dict(boot=BOOT, server=server, pane=target,
                          tmux_session=tmux('display-message', '-p', '-t', target, '#{session_id}'),
                          provider='codex', pid=pid, process_start=stat_start(pid),
                          session_id=f'pages-{target.lstrip("%")}', state=state_name, detail='',
                          updated_ms=when, title=title, project=project, tab='agents',
                          cwd=temp, session_file='')
            (vendetta_state / f'{pid}.json').write_text(json.dumps(record))

        def open_chooser(*extra, width=200, height=50):
            global chooser
            config.write_text('tui.view = "all"\nicons = "text"\ntui.refresh_ms = 250\n'
                              '[tui.compact]\nmode = "never"\n' + owned_worker.TREE_LAYOUT)
            command = ['env', f'XDG_STATE_HOME={state}', str(TUI), '--socket', socket,
                       '--client', client_name, '--config', str(config), *extra]
            chooser = tmux('new-window', '-P', '-F', '#{pane_id}', '-t', 'chooser-home:', '-n', 'chooser', *command)
            tmux('switch-client', '-c', client_name, '-t', chooser)
            tmux('resize-window', '-t', chooser, '-x', str(width), '-y', str(height))

        # Opened as the hosts' key opens it: the dashboard's page alone.
        open_chooser('--overview')
        page = wait_for(lambda: s if all(word in (s := screen()) for word in
                        ('Overview', 'Needs you 1', 'Working 1', 'Ready 1', 'Pages first',
                         'Pages second', 'Pages beta', 'Notes'))
                        else None, 'the overview did not draw the dashboard page with its lanes', timeout=40)
        assert 'Project: all' in page and 'New agent' in page, page
        print('PASS the overview draws the dashboard plugin\'s page, its lanes holding the fixture agents')

        # Search narrows the lanes; Esc clears it.
        key('/')
        text('beta')
        key('Enter')
        wait_for(lambda: 'Pages beta' in screen() and 'Pages first' not in screen()
                 and 'Working 0' in screen(), 'search did not narrow the lanes')
        key('Escape')
        wait_for(lambda: 'Pages first' in screen(), 'Esc did not clear the search')
        # The filter's options narrow them by project.
        key('f')
        wait_for(lambda: '[ ] alpha' in screen() or '[ ] beta' in screen(), 'f did not open the filter')
        # The level switch's option comes first; move to beta.
        for _ in range(8):
            if any('▌[ ] beta' in line for line in screen().splitlines()):
                break
            step('Down')
        key('Enter')
        wait_for(lambda: '[x] beta' in screen(), 'Enter did not pick the option')
        key('Escape')
        wait_for(lambda: 'Project: beta' in screen() and 'Pages first' not in screen()
                 and 'Pages beta' in screen(), 'the filter did not narrow the lanes')
        key('f')
        key('C-u')
        key('Escape')
        wait_for(lambda: 'Project: all' in screen() and 'Pages first' in screen(), 'Ctrl+u did not clear the filter')
        print('PASS search and the filter narrow the lanes, and their counts follow')

        # Enter on a card opens its agent's pane, and the popup closes.
        key('Down')
        key('Right')
        wait_for(lambda: any('▌' in line and 'Pages second' in line for line in screen().splitlines()),
                 'Right did not select the Working card')
        key('Enter')
        wait_for(lambda: tmux('display-message', '-p', '-c', client_name, '#{pane_id}') == second,
                 'Enter did not show the card\'s pane')
        print('PASS Enter on a card shows its agent\'s pane')

        # From the tree, w opens it; Tab the plugin's page beside it, whose
        # button calls the plugin.
        open_chooser()
        wait_for(lambda: 'Pages first' in screen() and 'Sessions' in screen() or 'alpha' in screen(),
                 'the chooser did not start')
        key('w')
        # The Apps page comes first among the nav pages, once the apps plugin offers it; Notes after it.
        wait_for(lambda: 'Needs you 1' in screen() and 'Apps' in screen().splitlines()[0],
                 'w did not open the overview with the Apps page beside it')
        key('Tab')
        wait_for(lambda: 'in the marketplace' in screen(), 'Tab did not open the Apps page')
        key('Tab')
        wait_for(lambda: 'Notes page' in screen() and 'Ping the plugin' in screen(), 'Tab did not open the Notes page')
        key('Down')
        key('Enter')
        wait_for(lambda: 'Pinged with {"n": 1}' in screen(), 'the button\'s action did not reach the plugin')
        key('BTab')
        key('BTab')
        wait_for(lambda: 'Needs you 1' in screen(), 'Shift+Tab did not go back to the overview')
        print('PASS another plugin\'s nav page sits beside the overview, and its action reaches the plugin')

        shots = os.environ.get('VENDETTA_TEST_SHOTS')

        def shot(name):
            if shots:
                Path(shots).mkdir(parents=True, exist_ok=True)
                (Path(shots) / f'{name}.txt').write_text(screen() + '\n')
                (Path(shots) / f'{name}.ansi').write_text(tmux('capture-pane', '-p', '-e', '-t', chooser) + '\n')

        # The Apps page, a tab after the overview: the app in use, the tiles a list.
        key('Tab')
        wait_for(lambda: '1 in use · 14 in the marketplace' in screen(), 'Tab did not open the Apps page')
        apps = screen()
        lines = apps.splitlines()

        def line_of(words, shown=None):
            return next(i for i, line in enumerate((shown or screen()).splitlines()) if words in line)

        assert 'Push day · Pages first · alpha' in apps, apps
        assert line_of('Push day', apps) == line_of('Update available Gym log', apps) + 1, apps
        assert line_of('Log a session set by set', apps) == line_of('Gym log 1.2.0', apps) + 1, apps
        # One tile after another, each name with its text, no gap where a preview was.
        assert line_of('Checklist 1.1.0', apps) == line_of('Board 1.1.0', apps) + 2, apps
        assert 'preview' not in apps.lower(), apps
        shot('tui-apps')
        print('PASS the Apps page lists the app in use and every tile with its text beneath')

        # Enter on the app in use: the page's link, said, with the key to its chat.
        key('Home')
        wait_for(lambda: any('▌' in line and 'Gym log' in line for line in screen().splitlines()),
                 'Home did not select the app in use')
        key('Enter')
        wait_for(lambda: 'Open Gym log in a browser: file://' in screen()
                 and 'gym-log-3f9a1c.html; o opens its chat' in screen(),
                 'Enter on the app in use did not give its page\'s link')
        print('PASS Enter on an app in use gives its page\'s link, and o for its chat')

        # Search narrows the tiles; an app's page: its text, folded notes, and buttons.
        key('/')
        text('meal')
        key('Enter')
        wait_for(lambda: 'Meal log 1.1.1' in screen() and 'Board 1.1.0' not in screen(),
                 'search did not narrow the tiles')
        for _ in range(4):
            if any('▌' in line and 'Meal log' in line for line in screen().splitlines()):
                break
            step('Down')
        key('Enter')
        wait_for(lambda: 'vendetta/meal-log' in screen() and '▸ Notes for the agent' in screen(),
                 'Enter did not open the app\'s page')
        for _ in range(8):
            if '▌▸ Notes for the agent' in screen():
                break
            step('Down')
        key('Space')
        wait_for(lambda: '▾ Notes for the agent' in screen() and '## The state' not in screen()
                 and 'vendetta apps use' in screen(), 'Space did not open the notes')
        shot('tui-app-page')
        print('PASS search narrows the tiles; an app\'s page opens, its folded notes open with Space')

        # Preview: its link; Send to an agent: the picker, then the draft to finish.
        for _ in range(8):
            if 'Enter press' in screen():
                break
            step('Up')
        key('Right')
        key('Right')
        key('Enter')
        wait_for(lambda: 'Open the preview in a browser: file://' in screen()
                 and 'preview-vendetta-meal-log.html' in screen(), 'Preview did not give the preview\'s link')
        key('Left')
        key('Left')
        key('Enter')
        wait_for(lambda: 'Send to agent' in screen() and 'Pages first' in screen(), 'Send did not list the agents')
        key('Enter')
        wait_for(lambda: 'vendetta apps use vendetta/meal-log' in screen(), 'the draft did not reach the message')
        key('Escape')
        key('Escape')
        wait_for(lambda: '14 in the marketplace' in screen(), 'Esc did not go back to the Apps page')
        # The search kept on the way back; Esc clears it.
        key('Escape')
        wait_for(lambda: 'Board 1.1.0' in screen(), 'Esc did not clear the search')
        print('PASS Preview gives its link; Send to an agent puts the draft in the chosen agent\'s message')

        # Add source: its fields typed, sent with the choice; Remove asks first.
        key('End')
        key('Enter')
        wait_for(lambda: 'Index URL' in screen(), 'Add source did not ask for its fields')
        text('lee')
        key('Tab')
        text('https://localhost:9/apps/index.json')
        key('Enter')  # on to the review switch, left off
        key('Enter')  # on to the choices
        key('Enter')
        wait_for(lambda: 'Added lee' in screen(), 'the source was not added from the typed fields', timeout=30)
        wait_for(lambda: 'apps lee https://localhost:9/apps/index.json' in screen(), 'the source\'s row did not come')
        key('End')
        for _ in range(4):
            if any('▌' in line and ' lee ' in line for line in screen().splitlines()):
                break
            step('Up')
        key('a')
        wait_for(lambda: 'Remove' in screen() and 'Refresh' in screen(), 'a did not open the source\'s actions')
        for _ in range(3):
            if any('▌' in line and 'Remove' in line for line in screen().splitlines()):
                break
            step('Down')
        key('Enter')
        wait_for(lambda: 'Remove lee?' in screen(), 'Remove did not ask first')
        key('1')
        wait_for(lambda: 'Removed' in screen() and 'localhost:9' not in screen(),
                 'the source was not removed')
        print('PASS Add source sends its typed fields; a source\'s Remove asks first')

        # A source on loopback, added with its review switch on: its app waits for Allow.
        served = Path(temp) / 'served'
        served.mkdir()
        apps_cli = BINARY.with_name('vendetta-apps')
        subprocess.run([str(apps_cli), 'cli', 'new', str(served / 'tracker')], check=True, capture_output=True)
        script = served / 'tracker/app.js'
        first_script = script.read_text()

        def publish():
            subprocess.run([str(apps_cli), 'cli', 'index', str(served), '--name', 'Ana'], check=True,
                           capture_output=True)
        publish()

        class Quiet(SimpleHTTPRequestHandler):
            def log_message(self, *args):
                pass
        http = ThreadingHTTPServer(('127.0.0.1', 0), functools.partial(Quiet, directory=str(served)))
        threading.Thread(target=http.serve_forever, daemon=True).start()
        stack.callback(http.shutdown)
        source_url = f'http://127.0.0.1:{http.server_address[1]}/index.json'

        def pick(words, move='Down', tries=40):
            for _ in range(tries):
                if any('▌' in line and words in line for line in screen().splitlines()):
                    return
                step(move)
            raise AssertionError(f'{words} was never selected\n{screen()}')

        def row_action(row, label):
            key('End')
            pick(row, 'Up')
            key('a')
            wait_for(lambda: label in screen(), f'a did not list {label}')
            pick(label)
            key('Enter')

        key('End')
        key('Enter')
        wait_for(lambda: 'Review each app before agents use it' in screen(), 'Add source did not show its switch')
        assert '○ Off Review each app before agents use it' in screen(), screen()
        text('ana')
        key('Tab')
        text(source_url)
        key('Tab')
        key('Space')
        wait_for(lambda: '● On  Review each app before agents use it' in screen(), 'Space did not flip the switch')
        shot('tui-add-source-review')
        key('Enter')
        key('Enter')
        wait_for(lambda: f'ana {source_url} Reviews each app' in screen(),
                 'the reviewed source was not added, its row saying it reviews each app', timeout=30)
        wait_for(lambda: any('Tracker 0.1.0' in line and 'Waiting for you' in line for line in screen().splitlines()),
                 'the app\'s tile did not say it waits')
        print('PASS Add source\'s review switch flips with Space; the source reviews each app, its app waiting for you')

        key('Home')
        pick('Tracker 0.1.0')
        key('Enter')
        wait_for(lambda: 'ana/tracker' in screen() and 'Waiting for you' in screen(), 'the app\'s page did not open')
        # The buttons' row, focused from the top on its first: Allow.
        for _ in range(8):
            if 'Enter press' in screen():
                break
            step('Up')
        key('Enter')
        wait_for(lambda: 'Let agents use Tracker 0.1.0 from ana' in screen(), 'Allow did not ask first')
        key('Enter')
        wait_for(lambda: 'Allowed Tracker 0.1.0' in screen(), 'Allow was not done', timeout=30)
        wait_for(lambda: 'Version 0.1.0 from ana.' in screen() and 'Waiting for you' not in screen()
                 and 'Send to an agent' in screen(), 'the page did not show the app allowed')
        shot('tui-app-allowed')
        print('PASS Allow on the app\'s page asks, then allows it; the page offers Send to an agent')

        # The publisher changes it: after Refresh, it waits as Review update.
        script.write_text(first_script + '\n// second version\n')
        publish()
        key('Escape')
        wait_for(lambda: '14 in the marketplace' not in screen() and 'Sources' in screen(),
                 'Esc did not go back to the Apps page')
        row_action(f'ana {source_url}', 'Refresh')
        wait_for(lambda: 'ana read again' in screen(), 'Refresh did not read the source again', timeout=30)
        key('Home')
        pick('Tracker 0.1.0')
        key('Enter')
        wait_for(lambda: 'Update to review' in screen() and 'Review update' in screen(),
                 'the changed app did not wait as Review update')
        # Send to an agent, New agent with it, then Review update.
        for _ in range(8):
            if 'Enter press' in screen():
                break
            step('Up')
        key('Right')
        key('Right')
        key('Enter')
        wait_for(lambda: 'Let agents use Tracker 0.1.0 from ana' in screen(), 'Review update did not ask first')
        key('Enter')
        wait_for(lambda: 'Allowed Tracker 0.1.0' in screen() and 'Update to review' not in screen(),
                 'Review update was not done', timeout=30)
        print('PASS a changed app waits as Review update, which allows the new version')

        # The row's actions: Stop reviewing, then Review each app, each asking first.
        key('Escape')
        wait_for(lambda: 'Sources' in screen(), 'Esc did not go back to the Apps page')
        row_action(f'ana {source_url}', 'Stop reviewing')
        wait_for(lambda: 'Stop reviewing ana?' in screen(), 'Stop reviewing did not ask first')
        key('1')
        wait_for(lambda: 'Agents can use every app of it' in screen() and 'Reviews each app' not in screen(),
                 'review was not turned off')
        row_action(f'ana {source_url}', 'Review each app')
        wait_for(lambda: 'Review ana\'s apps?' in screen(), 'Review each app did not ask first')
        key('1')
        wait_for(lambda: 'Each app now waits for your Allow' in screen() and 'Reviews each app' in screen(),
                 'review was not turned on')
        print('PASS Stop reviewing and Review each app work from the source\'s actions, each asking first')
        row_action(f'ana {source_url}', 'Remove')
        wait_for(lambda: 'Remove ana?' in screen(), 'Remove did not ask first')
        key('1')
        wait_for(lambda: 'Removed' in screen() and source_url not in screen(), 'the source was not removed')

        # Phone-sized, each tile's text wraps beneath its name.
        tmux('resize-window', '-t', chooser, '-x', '60', '-y', '40')
        wait_for(lambda: all(len(line.rstrip()) <= 60 for line in screen().splitlines())
                 and 'Log a session set by set; rest timers and the session' in screen()
                 and 'sent to your trainer.' in screen(), 'narrow, the tiles\' text did not wrap')
        narrow = screen()
        assert line_of('sent to your trainer.', narrow) == line_of('Log a session', narrow) + 1, narrow
        shot('tui-apps-narrow')
        tmux('resize-window', '-t', chooser, '-x', '200', '-y', '50')
        print('PASS phone-sized, the tiles\' text wraps beneath their names')

        # o on the app in use opens its agent's pane.
        key('Home')
        key('o')
        wait_for(lambda: tmux('display-message', '-p', '-c', client_name, '#{pane_id}') == first,
                 'o did not show the app\'s agent\'s pane')
        print('PASS o on an app in use shows its agent\'s pane')
        open_chooser()
        wait_for(lambda: 'alpha' in screen(), 'the chooser did not start again')
        key('w')
        wait_for(lambda: 'Needs you 1' in screen(), 'w did not open the overview again')

        # Narrow, one lane shows at a time under tabs; Right switches it.
        tmux('resize-window', '-t', chooser, '-x', '80', '-y', '40')
        wait_for(lambda: 'Pages first' not in screen() or 'Pages second' not in screen(),
                 'narrow, the overview still shows every lane')
        narrow = screen()
        assert 'Needs you 1' in narrow and 'Working 1' in narrow, narrow
        key('Down')
        shown = screen()
        key('Right')
        wait_for(lambda: screen() != shown, 'Right did not switch the lane')
        key('Escape')
        wait_for(lambda: 'Needs you 1' not in screen(), 'Esc did not leave the overview for the tree')
        print('PASS narrow, the lanes are tabs and Left and Right switch them')

        # A team: beta, idle, manages second, which runs. All agents lists both;
        # Top level only beta, Team working in Working, its team a tree that
        # Space opens beneath it.
        control = owned_worker.Control(ENV, 'pages-test', drain)
        listed = {agent['pid']: agent for agent in control.call('list_agents')['agents']}
        key_of = {pane: listed[int(tmux('display-message', '-p', '-t', pane, '#{pane_pid}'))]['conversation_key']
                  for pane in (second, beta)}
        control.call('assign_agents', {'manager': key_of[beta], 'members': [key_of[second]]})
        tmux('resize-window', '-t', chooser, '-x', '200', '-y', '50')
        key('w')
        wait_for(lambda: 'Working 2' in screen() and 'Ready 0' in screen(),
                 'the idle manager whose member works did not move to Working')

        def card(title):
            """The line of the card titled `title`, not a member's line naming it its manager."""
            return next((line for line in screen().splitlines()
                         if title in line and f'↳ {title}' not in line), '')

        assert '⚑ [Manager] Pages beta' in card('Pages beta'), screen()
        shot('tui-overview-all')
        print('PASS an idle manager whose member works shows Team working in Working')
        key('t')
        wait_for(lambda: 'Working 1' in screen() and 'Pages second' not in screen()
                 and '▸ 1 member · 1 working' in screen(),
                 't did not switch to Top level with the manager\'s team closed')
        # Lanes sit side by side: the manager's card is the one in Working.
        for _ in range(4):
            if '▌⚑ [Manager] Pages beta' in screen():
                break
            step('Right')
        assert '▌⚑ [Manager] Pages beta' in screen(), screen()
        key('Space')
        wait_for(lambda: '▾ 1 member · 1 working' in screen() and 'Pages second' in screen(),
                 'Space did not open the manager\'s team')
        lines = screen().splitlines()
        lead = next(line for line in lines if 'Pages beta' in line)
        member = next(line for line in lines if 'Pages second' in line)
        assert member.index('▶ Pages second') == lead.index('⚑ [Manager] Pages beta') + 2, screen()
        # Beneath its manager, the member's tag no longer names it.
        assert '↳ Pages beta' not in member, member
        shot('tui-overview-top-level-tree')
        key('Down')
        wait_for(lambda: '▌▶ Pages second' in screen(), 'Down did not reach the tree\'s card')
        print('PASS t shows Top level, Space opens the team beneath its manager, the arrows reach it')
        key('t')
        wait_for(lambda: 'Working 2' in screen() and '1 member' not in screen(),
                 't did not switch back to all agents')
        key('Escape')
        wait_for(lambda: 'Needs you' not in screen(), 'Esc did not leave the overview')
        wait_for(lambda: '⚑' in card('Pages beta'), 'the tree did not show the manager Team working')
        shot('tui-agents-team-working')
        print('PASS the tree shows the manager Team working')
    except BaseException:
        if 'worker_log' in dir() and worker_log.exists():
            sys.stderr.write(worker_log.read_text(errors='replace')[-4000:])
        raise
    finally:
        stack.close()
        # Detach the owned client before terminating only this unique test server.
        if client and client.poll() is None and client_name:
            subprocess.run(['tmux', '-L', SERVER, 'detach-client', '-t', client_name],
                           env=ENV, capture_output=True)
        subprocess.run(['tmux', '-L', SERVER, 'kill-server'], env=ENV, capture_output=True)
        if client:
            try:
                client.wait(timeout=20)
            except subprocess.TimeoutExpired:
                client.kill()
                client.wait(timeout=5)
        os.close(master)
        os.close(slave)
