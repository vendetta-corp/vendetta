#!/usr/bin/env python3
"""The overview in the chooser on an owned tmux server: the real dashboard
plugin's page drawn by the chooser's plugin page renderer, with fixture
agents in its lanes; search and the filter narrow them; Enter on a card
opens its pane; a scripted plugin's `nav` page sits beside it as a tab, and
its button's action reaches the plugin through `ui_call`, its notice shown;
narrow, the lanes are tabs that Left and Right switch.

Usage, after cargo build --profile itest --locked: tests/tmux_pages.py
"""
import contextlib
import fcntl
import json
import os
from pathlib import Path
import pty
import select
import struct
import subprocess
import sys
import tempfile
import termios
import time

import owned_worker
from fixtures import build  # noqa: E402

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
        if event.get("kind") != "ui_call":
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


def tmux(*args):
    return subprocess.check_output(['tmux', '-L', SERVER, *args], env=ENV, text=True).strip()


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
    time.sleep(0.16)  # Separate Escape from following characters (Alt encoding).
    drain()


def text(value):
    tmux('send-keys', '-t', chooser, '-l', '--', value)
    time.sleep(0.16)


def stat_start(pid):
    return Path(f'/proc/{pid}/stat').read_text().rsplit(')', 1)[1].split()[19]


for name in ('vendetta', 'vendetta-tui', 'vendetta-dashboard'):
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
    try:
        def live(word):
            return f"printf 'pages-live-{word}\\n'; exec sleep 300"

        tmux('-f', '/dev/null', 'new-session', '-d', '-s', 'alpha', '-n', 'agents', '-x', '200', '-y', '50', live('first'))
        first = tmux('display-message', '-p', '-t', 'alpha:agents', '#{pane_id}')
        second = tmux('split-window', '-h', '-t', first, '-P', '-F', '#{pane_id}', live('second'))
        tmux('new-session', '-d', '-s', 'beta', '-n', 'agents', live('beta'))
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
        worker_config.write_text(owned_worker.tmux_table(socket) + '[plugins.dashboard]\n'
                                 f'[plugins.notes]\ncommand = {json.dumps([sys.executable, str(notes)])}\n')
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
            key('Down')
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
        wait_for(lambda: 'Needs you 1' in screen(), 'w did not open the overview')
        key('Tab')
        wait_for(lambda: 'Notes page' in screen() and 'Ping the plugin' in screen(), 'Tab did not open the Notes page')
        key('Down')
        key('Enter')
        wait_for(lambda: 'Pinged with {"n": 1}' in screen(), 'the button\'s action did not reach the plugin')
        key('BTab')
        wait_for(lambda: 'Needs you 1' in screen(), 'Shift+Tab did not go back to the overview')
        print('PASS another plugin\'s nav page sits beside the overview, and its action reaches the plugin')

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
        shots = os.environ.get('VENDETTA_TEST_SHOTS')

        def shot(name):
            if shots:
                Path(shots).mkdir(parents=True, exist_ok=True)
                (Path(shots) / f'{name}.txt').write_text(screen() + '\n')
                (Path(shots) / f'{name}.ansi').write_text(tmux('capture-pane', '-p', '-e', '-t', chooser) + '\n')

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
            key('Right')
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
