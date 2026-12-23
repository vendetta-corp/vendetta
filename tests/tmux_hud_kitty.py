#!/usr/bin/env python3
"""Kitty HUD: real tmux/agent fixtures with an isolated desktop adapter."""
import contextlib
import fcntl
import json
import os
from pathlib import Path
import pty
import re
import select
import shutil
import signal
import struct
import subprocess
import socket
import sys
import tempfile
import termios
import threading
import time

import owned_worker
from fixtures import build  # noqa: E402
from fixtures import chooser_rows  # noqa: E402
from fixtures import git_env  # noqa: E402

BINARY = build.BIN / 'vendetta'
TUI = BINARY.with_name('vendetta-tui')
PLUGIN = BINARY.with_name('vendetta-hud-kitty')
SERVER = f'codex-tui-vendetta-hud-kitty-{os.getpid()}'
ENV = {**os.environ, 'TERM': 'xterm-256color'}
ENV.pop('TMUX', None)
ENV.pop('TMUX_PANE', None)
ENV.pop('NO_COLOR', None)
# A process that says it is a chooser shown for another client, on the
# worker's control socket.
FOREIGN_CHOOSER = r'''
import json, socket, sys, time
connection = socket.socket(socket.AF_UNIX)
connection.connect(sys.argv[2])
lines = connection.makefile('rw')
def call(ident, method, params):
    lines.write(json.dumps({'type': 'request', 'id': ident, 'method': method, 'params': params}) + '\n')
    lines.flush()
    while True:
        frame = json.loads(lines.readline())
        if frame.get('type') == 'response' and frame.get('id') == ident:
            return frame
call(1, 'hello', {'plugin': 'foreign-chooser', 'protocol': 1})
if call(2, 'chooser_shown', {'client': sys.argv[1]}).get('error') is not None:
    sys.exit(1)
time.sleep(300)
'''
master, slave = pty.openpty()
fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack('HHHH', 40, 160, 0, 0))
client = worker = None
popups = []


def tmux(*args):
    return subprocess.check_output(['tmux', '-L', SERVER, *args], env=ENV, text=True, timeout=5).rstrip('\n')


def drain():
    while select.select([master], [], [], 0)[0]:
        try:
            os.read(master, 65536)
        except OSError:
            break


def wait_for(fn, message, timeout=10):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        drain()
        result = fn()
        if result:
            return result
        time.sleep(0.06)
    raise AssertionError(message() if callable(message) else message)


def reads_keys(pid):
    """Whether process `pid`'s terminal is raw, as the chooser sets it to read keys."""
    try:
        terminal = os.readlink(f'/proc/{pid}/fd/0')
    except OSError:
        return False
    mode = subprocess.run(['stty', '-F', terminal, '-a'], capture_output=True, text=True).stdout
    return '-icanon' in mode.split()


def parent(pid):
    try:
        return int(Path(f'/proc/{pid}/stat').read_text().rsplit(')', 1)[1].split()[1])
    except (OSError, ValueError, IndexError):
        return 0


def popup_chooser():
    """The chooser a popup runs: a vendetta-tui that is not the popup's launcher, under
    this test's tmux server. Other tests run the same binary at the same time: theirs
    are never this one's to signal."""
    server = int(tmux('display-message', '-p', '#{pid}'))
    for entry in Path('/proc').iterdir():
        if not entry.name.isdigit():
            continue
        try:
            argv = (entry / 'cmdline').read_bytes().split(b'\0')
        except OSError:
            continue
        if not argv or argv[0] != bytes(TUI) or b'popup' in argv:
            continue
        pid = ancestor = int(entry.name)
        while ancestor > 1 and ancestor != server:
            ancestor = parent(ancestor)
        if ancestor == server:
            return pid
    return None


def process_start(pid):
    return Path(f'/proc/{pid}/stat').read_text().rsplit(')', 1)[1].split()[19]


with tempfile.TemporaryDirectory(prefix='vt-hk-') as temporary:
    temp = Path(temporary)
    ENV.update(XDG_STATE_HOME=str(temp / 'state'), XDG_RUNTIME_DIR=str(temp / 'runtime'),
               VENDETTA_TEST_DESKTOP=str(temp), WAYLAND_DISPLAY='test-only', HYPRLAND_INSTANCE_SIGNATURE='test-only')
    desktop = temp / 'bin'
    desktop.mkdir()
    ENV['PATH'] = str(desktop) + os.pathsep + ENV['PATH']
    (desktop / 'kitten').write_text('''#!/usr/bin/env python3
import json, os, pathlib, sys, time
if '--help' in sys.argv:
    sys.exit(0)
with (pathlib.Path(os.environ['VENDETTA_TEST_DESKTOP']) / 'kitten.jsonl').open('a') as f:
    f.write(json.dumps({'pid': os.getpid(), 'args': sys.argv[1:],
                       'instance': os.environ.get('HYPRLAND_INSTANCE_SIGNATURE'),
                       'display': os.environ.get('WAYLAND_DISPLAY'),
                       'no_color': os.environ.get('NO_COLOR')}) + '\\n')
if sys.argv[1] == 'panel':
    while True:
        time.sleep(1)
''')
    for path in desktop.iterdir():
        path.chmod(0o755)
    window = dict(pid=os.getpid(), at=[50, 80], size=[1600, 900], monitor=1, hidden=False)
    (temp / 'activewindow.json').write_text(json.dumps(window))
    (temp / 'monitors.json').write_text(json.dumps([dict(id=1, name='TEST-1', x=0, y=0, width=1920, height=1080, scale=1, transform=0)]))
    # A stand-in Hyprland: its lock file names the display, and its request
    # socket answers j/WHAT from WHAT.json.
    instance = temp / 'runtime/hypr/test-only'
    instance.mkdir(parents=True)
    (instance / 'hyprland.lock').write_text(f'{os.getpid()}\ntest-only\n')
    requests_server = socket.socket(socket.AF_UNIX)
    requests_server.bind(str(instance / '.socket.sock'))
    requests_server.listen()

    def answer_requests():
        while True:
            connection = requests_server.accept()[0]
            # A client checks the desktop is live by connecting and leaving.
            with connection, contextlib.suppress(OSError):
                request = connection.recv(4096).decode()
                if not request:
                    continue
                what = request.removeprefix('j/')
                path = temp / (what + '.json')
                connection.sendall(path.read_bytes() if what != request and path.exists() else b'unknown request')
    threading.Thread(target=answer_requests, daemon=True).start()
    # Hyprland's event socket: the HUD rechecks placement when it reports a change.
    events_path = instance / '.socket2.sock'
    events_server = socket.socket(socket.AF_UNIX)
    events_server.bind(str(events_path))
    events_server.listen()
    subscribers = []
    threading.Thread(target=lambda: [subscribers.append(events_server.accept()[0]) for _ in iter(int, 1)],
                     daemon=True).start()

    def set_window():
        (temp / 'activewindow.json').write_text(json.dumps(window))
        for subscriber in list(subscribers):
            try:
                subscriber.sendall(b'activewindow>>kitty,test\n')
            except OSError:
                subscribers.remove(subscriber)
    config = temp / 'config.toml'
    config.write_text('')

    def write_config(hud=''):
        # The chooser's tree layout, whose history it reads.
        config.write_text(f'icons = "text"\n[plugins.terminal-tmux]\nsocket = "{socket}"\n'
                          '[tui.layout]\ncolumns = [{ panels = ["tree", "history"] }, { width = 40, panels = ["preview"] }]\n'
                          f'[plugins.hud-kitty]\n{hud}')
    fixture = temp / 'agent.py'
    fixture.write_text('''import ctypes, select, sys
ctypes.CDLL(None).prctl(15, b"codex", 0, 0, 0)
print("\\x1b]2;" + sys.argv[1] + "\\x07", flush=True)
count = 0
while True:
    if select.select([sys.stdin], [], [], 0.25)[0]:
        print("ECHO " + sys.stdin.readline().strip(), flush=True)
    count += 1
    print("FRAME " + str(count), flush=True)
''')

    def commands(kind):
        path = temp / 'kitten.jsonl'
        lines = path.read_text().splitlines() if path.exists() else []
        return [{**r, 'line': number} for number, line in enumerate(lines)
                if (r := json.loads(line))['args'][0] == kind]

    def placed():
        """The newest placement's settings: a panel launched there, or one moved there. A
        changed [plugins.hud-kitty] restarts the HUD, which launches its panel afresh."""
        records = commands('panel') + commands('@')
        newest = max(records, key=lambda r: r['line'], default=None)
        return [arg.removeprefix('--') for arg in newest['args']] if newest else []

    def panels():
        return [r for r in commands('panel') if Path(f'/proc/{r["pid"]}').exists()]

    def summary():
        files = list((temp / 'runtime/vendetta/hud').glob('*.display.json'))
        return json.loads(files[0].read_text())['rows'] if files else []

    def options():
        return [tmux('show-options', '-gqv', key) for key in ('status-position', 'status-right', 'status-right-length')]

    try:
        # The fixtures' own repository names their project; a tmux session never does.
        project = temp / 'alpha'
        project.mkdir()
        subprocess.run(['git', 'init', '-q', str(project)], check=True, env=git_env.clean())
        first = tmux('-f', '/dev/null', 'new-session', '-d', '-s', 'alpha', '-c', str(project), '-x', '160', '-y', '40', '-P', '-F', '#{pane_id}', 'python3', str(fixture), 'Older running')
        second = tmux('new-window', '-d', '-t', 'alpha:', '-c', str(project), '-n', 'second', '-P', '-F', '#{pane_id}', 'python3', str(fixture), 'Newest waiting')
        third = tmux('new-window', '-d', '-t', 'alpha:', '-c', str(project), '-n', 'third', '-P', '-F', '#{pane_id}', 'python3', str(fixture), 'Recent running')
        tmux('split-window', '-d', '-t', first, 'sleep', '300')
        for target in (first, second, third):
            wait_for(lambda: any(word in tmux('display-message', '-p', '-t', target, '#{pane_title}').lower() for word in ('running', 'waiting')), 'fixture did not initialize')
        hook_dir = temp / 'state/vendetta'
        hook_dir.mkdir(parents=True, mode=0o700)
        hook_dir.chmod(0o700)
        now = int(time.time() * 1000)
        records = []
        for target, state, timestamp in [(first, 'running', now - 2000), (second, 'input', now), (third, 'running', now - 1000)]:
            pid = int(tmux('display-message', '-p', '-t', target, '#{pane_pid}'))
            record = dict(provider='codex', pid=pid, process_start=process_start(pid), session_id=f'fixture-{pid}', state=state, detail='', updated_ms=timestamp)
            records.append(record)
            (hook_dir / f'{pid}.json').write_text(json.dumps(record))

        def controlling_terminal():
            os.setsid()
            fcntl.ioctl(slave, termios.TIOCSCTTY, 0)

        client = subprocess.Popen(['tmux', '-L', SERVER, 'attach-session', '-t', 'alpha'], env=ENV,
            stdin=slave, stdout=slave, stderr=slave, preexec_fn=controlling_terminal)
        client_name = wait_for(lambda: tmux('list-clients', '-F', '#{client_name}'), 'no client')
        socket = tmux('display-message', '-p', '#{socket_path}')
        command = [str(PLUGIN), '--config', str(config)]
        notify = [str(BINARY), '--socket', socket, '--config', str(config), 'notify']
        write_config()
        tmux('set-option', '-g', 'status-right', 'KEEP #{session_name} ')
        tmux('set-option', '-g', 'status-right-length', '100')
        tmux('set-option', '-g', 'status-position', 'bottom')
        original_options = options()
        before = tmux('display-message', '-p', '-t', first, '#{pane_width}x#{pane_height}:#{pane_active}')
        subprocess.check_call([*command, 'start'], env=ENV)
        worker_binary = temp / 'vendetta'
        plugin_binary = temp / 'vendetta-hud-kitty'
        shutil.copy2(BINARY, worker_binary)
        # The worker reaches tmux through the host program installed beside it.
        shutil.copy2(BINARY.with_name('vendetta-terminal-tmux'), temp / 'vendetta-terminal-tmux')
        # Its harness plugins too: the fixtures' records are Codex's.
        for harness in BINARY.parent.glob('vendetta-harness-*'):
            if harness.is_file() and os.access(harness, os.X_OK) and harness.suffix != '.d':
                shutil.copy2(harness, temp / harness.name)
        shutil.copy2(PLUGIN, plugin_binary)
        worker_command = [str(worker_binary), *notify[1:]]

        def start_worker():
            with (temp / 'worker.log').open('a') as log:
                return subprocess.Popen([*worker_command, 'run'], env={**ENV, 'NO_COLOR': '1'}, stdout=log, stderr=log)

        def stop_worker(process):
            subprocess.check_call([*notify, 'stop'], env=ENV, timeout=45)
            process.wait(timeout=10)

        def plugin_pid():
            for task in Path(f'/proc/{worker.pid}/task').glob('*/children'):
                for child in task.read_text().split():
                    # Its program by name: this test's folder has the same prefix.
                    if Path(f'/proc/{child}/cmdline').read_bytes().split(b'\0')[0].endswith(b'/vendetta-hud-kitty'):
                        return int(child)

        worker = start_worker()
        wait_for(lambda: 'hud-kitty=running' in subprocess.run([*notify, 'status'], env=ENV, capture_output=True, text=True).stdout, 'HUD plugin did not start')
        # A loaded computer's new worker can take a while to list its first agents.
        wait_for(lambda: len(summary()) == 3 and panels(),
                 lambda: f'rectangle missing: rows {summary()}, panels {commands("panel")}\n'
                         + (temp / 'worker.log').read_text()[-3000:], timeout=60)
        assert [r['label'].split(' ', 1)[1] for r in summary()] == ['Recent running', 'Older running', 'Newest waiting'], summary()
        # Each row carries its harness's declared icon.
        assert all(r['icon']['fallback'] == 'Codex' for r in summary())
        args = panels()[0]['args']
        assert panels()[0]['no_color'] is None, 'Launcher NO_COLOR disabled desktop panel colors'
        assert '--focus-policy=not-allowed' in args and '--exclusive-zone=-1' in args
        assert '--edge=none' in args and '--margin-left=998' in args and '--margin-top=92' in args, args
        assert '--lines=5' in args and '--columns=640px' in args, args
        assert '--config=NONE' not in args and 'tab_bar_style=hidden' in args, args
        assert not any(arg.startswith(('font_size=', 'font_family=')) for arg in args), args
        assert options() == original_options
        assert before == tmux('display-message', '-p', '-t', first, '#{pane_width}x#{pane_height}:#{pane_active}')
        os.write(master, b'KEYBOARD STILL WORKS\r')
        wait_for(lambda: 'ECHO KEYBOARD STILL WORKS' in tmux('capture-pane', '-p', '-t', first), 'keyboard stopped working')
        subprocess.check_call([*command, 'start'], env=ENV)
        remote = {key: value for key, value in ENV.items()
                  if key not in ('WAYLAND_DISPLAY', 'HYPRLAND_INSTANCE_SIGNATURE')}
        remote['SSH_CONNECTION'] = '192.0.2.1 12345 192.0.2.2 22'
        subprocess.check_call([*command, 'start'], env=remote)
        assert worker.poll() is None
        print('PASS repeated start from SSH preserves the running HUD without desktop prerequisites')
        stale = {**ENV, 'HYPRLAND_INSTANCE_SIGNATURE': 'old-compositor', 'WAYLAND_DISPLAY': 'old-display'}
        subprocess.check_call([*command, 'start'], env=stale)
        time.sleep(0.4)  # sleep-ok: a second start's window to open another panel, which it must not
        assert len(commands('panel')) == 1 and len(panels()) == 1
        assert len(tmux('list-panes', '-a', '-F', '#{pane_id}').splitlines()) == 4
        print('PASS running-first recency, rectangular geometry, singleton, preserved bar/panes/focus/typing')

        # Desktop keys reach the panel through the actions the plugin offers.
        control = owned_worker.Control(ENV)
        offered = {action['name']: action for action in control.call('actions')['actions']
                   if action['plugin'] == 'hud-kitty'}
        control.close()
        assert sorted(offered) == ['hud-kitty:start', 'hud-kitty:stop', 'hud-kitty:toggle'], offered
        assert offered['hud-kitty:toggle']['run'][1:] == ['toggle'], offered
        assert Path(offered['hud-kitty:toggle']['run'][0]).name == 'vendetta-hud-kitty', offered
        toggle = [offered['hud-kitty:toggle']['run'][0], '--config', str(config), 'toggle']
        subprocess.check_call(toggle, env=ENV)
        wait_for(lambda: not panels(), 'the toggle action did not close the panel')
        subprocess.check_call(toggle, env=ENV)
        wait_for(panels, 'the toggle action did not show the panel again')
        print('PASS hud-kitty actions offered for desktop keys toggle the panel')

        # A HUD click: the worker opens the agent where the owner is, by its
        # process key, or by handle in a named viewport.
        control = owned_worker.Control(ENV)
        listed = {agent['pane']: agent for agent in control.call('list_agents')['agents']}
        shown = lambda: tmux('display-message', '-p', '-c', client_name, '#{pane_id}')
        opened = control.call('focus_agent', {'process_key': listed[second]['process_key']})
        wait_for(lambda: shown() == second, 'focus_agent did not open the agent in the terminal used last')
        # No plugin says which window has focus, nor brings one forward.
        assert opened == {'viewport': client_name, 'raised': False}, opened
        control.call('focus_agent', {'id': listed[third]['id'], 'viewport': client_name})
        wait_for(lambda: shown() == third, 'focus_agent did not open the agent in the named viewport')
        refused = control.call('focus_agent', {'process_key': 'gone'}, error=True)
        assert 'refresh list_agents' in refused, refused
        unavailable = control.call('focus_window', {'pid': os.getpid()}, error=True)
        assert 'focus_unavailable' in unavailable, unavailable
        control.close()
        tmux('switch-client', '-c', client_name, '-t', first)
        wait_for(lambda: shown() == first, 'the client did not return to the first agent')
        print('PASS focus_agent opens an agent where the owner is, through the worker')

        # Replacing the installed binary must not break a long-lived worker's
        # next panel launch. Exercise the exact executable passed to Kitty.
        plugin = plugin_pid()
        replacement = temp / 'vendetta-hud-kitty.new'
        shutil.copy2(PLUGIN, replacement)
        replacement.replace(plugin_binary)
        assert os.readlink(f'/proc/{plugin}/exe').endswith(' (deleted)')
        window['pid'] = 0
        set_window()
        wait_for(lambda: not panels(), 'panel did not hide before executable replacement check')
        window['pid'] = os.getpid()
        set_window()
        wait_for(panels, 'panel did not return after executable replacement')
        panel_args = panels()[0]['args']
        renderer = panel_args[panel_args.index('view') - 1]
        assert renderer == f'/proc/{plugin}/exe', renderer
        subprocess.check_output([renderer, '--version'], env=ENV, text=True, timeout=5)
        assert worker.poll() is None
        print('PASS panel relaunch after atomic executable replacement')

        # Exercise the real renderer in an owned ordinary pane, independent of desktop availability.
        data = next((temp / 'runtime/vendetta/hud').glob('*.display.json'))
        view = tmux('new-window', '-d', '-t', 'alpha:', '-n', 'hud-render-test', '-P', '-F', '#{pane_id}',
                    renderer, 'view', str(data), str(os.getpid()), process_start(os.getpid()))
        tmux('set-window-option', '-t', view, 'remain-on-exit', 'on')
        tmux('resize-window', '-t', view, '-x', '60', '-y', '6')
        wait_for(lambda: 'Newest waiting' in tmux('capture-pane', '-p', '-t', view), 'renderer did not show all rows')
        capture = tmux('capture-pane', '-p', '-t', view)
        assert capture.splitlines()[0].startswith('╭') and '╯' in capture
        assert 'Codex ▶ alpha:2 Recent running' in capture, capture
        ansi = tmux('capture-pane', '-ep', '-t', view)
        assert '166;227;161' in ansi or '166:227:161' in ansi, repr(ansi)
        tmux('resize-window', '-t', view, '-x', '24', '-y', '4')
        wait_for(lambda: tmux('capture-pane', '-p', '-t', view).splitlines()[0] == '╭' + '─' * 22 + '╮', 'renderer did not resize')
        print('PASS real terminal rectangle, colored state/provider icons, titles, and narrow rendering')

        chooser = tmux('new-window', '-d', '-t', 'alpha:', '-n', 'chooser-test', '-P', '-F', '#{pane_id}',
                       str(TUI), '--socket', socket, '--client', client_name, '--config', str(config))
        wait_for(lambda: 'VENDETTA' in tmux('capture-pane', '-p', '-t', chooser), 'chooser did not render')

        def history_rows():
            capture = tmux('capture-pane', '-p', '-t', chooser)
            history = '\n'.join(chooser_rows.left(capture)).split('Activity history', 1)[-1]
            matches = re.findall(r'([▶?!○·])\s+\S+\s+alpha / (\d+): (.+)', history)
            return [(icon, f'alpha:{tab} {title.strip()}') for icon, tab, title in matches]

        def matches_hud():
            # History lists newest activity first whatever the state; the HUD running first.
            icons = {'running': '▶', 'input': '?', 'approval': '!', 'idle': '○', 'unknown': '·'}
            hud = [(icons[row['state']], row['label']) for row in summary()]
            newest = ['Newest waiting', 'Recent running', 'Older running']
            return (history_rows() == sorted(hud, key=lambda row: newest.index(row[1].split(' ', 1)[1])) and
                    [label.split(' ', 1)[1] for _, label in hud] == ['Recent running', 'Older running', 'Newest waiting'])

        wait_for(matches_hud, lambda: f'history is not newest first, the HUD not running first, or their states or titles disagree: {history_rows()} {summary()}')
        initial_order = [label for _, label in history_rows()]

        def fixed_history():
            icons = {'running': '▶', 'input': '?', 'approval': '!', 'idle': '○', 'unknown': '·'}
            return ([label for _, label in history_rows()] == initial_order and
                    sorted(history_rows()) == sorted((icons[row['state']], row['label']) for row in summary()))

        # Same-state activity is coalesced in the journal, but must still update
        # the HUD's order. The open chooser keeps its history rows and selection.
        tmux('send-keys', '-t', chooser, 'g', '1')
        wait_for(lambda: 'Activity history  2/3' in tmux('capture-pane', '-p', '-t', chooser), 'history hint did not select the second running agent')
        records[0].update(updated_ms=now + 500)
        (hook_dir / f'{records[0]["pid"]}.json').write_text(json.dumps(records[0]))
        wait_for(lambda: summary()[0]['label'].endswith('Older running') and fixed_history(), 'HUD did not reorder independently of history')
        wait_for(lambda: 'Activity history  2/3' in tmux('capture-pane', '-p', '-t', chooser), 'new activity moved the selected history row')
        records[0].update(state='input', updated_ms=now + 750)
        (hook_dir / f'{records[0]["pid"]}.json').write_text(json.dumps(records[0]))
        wait_for(lambda: summary()[0]['label'].endswith('Recent running') and fixed_history(), 'turn change moved history or left stale status')
        print('PASS fixed chooser history order and selection, live statuses, independently reordered HUD')

        assert panels(), 'a chooser on an inactive tab hid the panel'
        tmux('switch-client', '-c', client_name, '-t', chooser)
        wait_for(lambda: not panels(), 'visible chooser pane did not hide the panel')
        tmux('switch-client', '-c', client_name, '-t', first)
        wait_for(panels, 'leaving the chooser tab did not restore the panel')
        tmux('send-keys', '-t', chooser, 'q')

        for killed in (False, True):
            popup = subprocess.Popen([str(TUI), '--socket', socket, '--client', client_name,
                                      '--config', str(config), 'popup'], env=ENV, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            popups.append(popup)
            wait_for(lambda: not panels(), 'Alt+S chooser popup did not hide panel')
            chooser_pid = wait_for(popup_chooser, 'no chooser runs in the popup')
            if killed:
                os.kill(chooser_pid, signal.SIGKILL)
            else:
                # A key typed before the chooser reads keys is lost on a loaded host.
                wait_for(lambda: reads_keys(chooser_pid), 'the popup\'s chooser never read keys')
                os.write(master, b'q')
            wait_for(lambda: popup.poll() is not None, 'popup did not close')
            wait_for(panels, 'closing popup did not restore panel')

        # A chooser that says it shows for another client leaves this one's panel.
        foreign = subprocess.Popen([sys.executable, '-c', FOREIGN_CHOOSER, 'remote-fixture', str(owned_worker.control_socket(ENV))], env=ENV,
                                   stdin=slave, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        popups.append(foreign)
        time.sleep(1)  # sleep-ok: the HUD's window to hide the panel for another client's chooser, which it must not
        assert foreign.poll() is None, 'the foreign chooser did not announce itself'
        assert panels(), 'a popup on another client hid the local panel'
        foreign.terminate()
        foreign.wait(timeout=10)
        print('PASS chooser pane visibility, Alt+S popup hide/restore, abnormal exits, other-client isolation')

        records[0].update(state='approval', updated_ms=now + 1000)
        (hook_dir / f'{records[0]["pid"]}.json').write_text(json.dumps(records[0]))
        wait_for(lambda: any(r['state'] == 'approval' for r in summary()), 'hook status did not refresh')
        write_config('max_agents = 2\nwidth_px = 400\n')
        wait_for(lambda: len(summary()) == 2 and 'columns=400px' in placed(), 'config did not reload/reposition')
        window['at'] = [100, 100]
        set_window()
        wait_for(lambda: 'margin-left=1288' in placed(), 'rectangle did not follow terminal')
        write_config('max_agents = 2\nwidth_px = 400\nfont_size = 16\nfont_family = "DejaVu Sans Mono"\n')
        wait_for(lambda: any('font_size=16' in panel['args'] and 'font_family=DejaVu Sans Mono' in panel['args'] for panel in panels()), 'font overrides did not reload')
        write_config('max_agents = 2\nwidth_px = 400\n')
        wait_for(lambda: any(not any(arg.startswith(('font_size=', 'font_family=')) for arg in panel['args']) for panel in panels()), 'Kitty font inheritance did not return')
        # Without an event, placement is rechecked only once a second; three
        # prompt transitions in a row show that events drive it.
        wait_for(lambda: subscribers, 'HUD did not subscribe to desktop events')
        for _ in range(3):
            window['pid'] = 0
            changed = time.monotonic()
            set_window()
            wait_for(lambda: not panels(), 'rectangle remained over another app')
            assert time.monotonic() - changed < 0.5, 'desktop event did not prompt a recheck'
            window['pid'] = os.getpid()
            set_window()
            wait_for(panels, 'rectangle did not return to terminal')
            time.sleep(1.1)  # sleep-ok: past the HUD's once-a-second panel relaunch and recheck, so the next round is the event's alone
        fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack('HHHH', 23, 53, 0, 0))
        os.kill(client.pid, signal.SIGWINCH)
        wait_for(lambda: not panels(), 'rectangle did not hide on phone')
        fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack('HHHH', 40, 160, 0, 0))
        os.kill(client.pid, signal.SIGWINCH)
        wait_for(panels, 'rectangle did not return after resize')
        print('PASS hook/config updates, font inheritance/overrides, count/width changes, terminal movement, app switching, phone resizing')

        tmux('resize-pane', '-Z', '-t', first)
        wait_for(lambda: len(summary()) == 2, 'rectangle did not update during zoom')
        assert tmux('display-message', '-p', '-t', first, '#{window_zoomed_flag}:#{pane_width}x#{pane_height}') == '1:160x39'
        subprocess.check_call([*command, 'stop'], env=ENV)
        wait_for(lambda: not panels() and not data.exists(), 'stop did not close the panel and remove its data')
        assert worker.poll() is None, (temp / 'worker.log').read_text()
        wait_for(lambda: tmux('display-message', '-p', '-t', view, '#{pane_dead}') == '1', 'renderer did not exit after cache removal')
        assert options() == original_options
        assert tmux('display-message', '-p', '-t', first, '#{window_zoomed_flag}') == '1'
        tmux('resize-pane', '-Z', '-t', first)
        assert before == tmux('display-message', '-p', '-t', first, '#{pane_width}x#{pane_height}:#{pane_active}')
        print('PASS zoom preservation, unchanged status options, panel/renderer cleanup')
        # An enabled flag or leftover lock file is not a running monitor.
        stop_worker(worker)
        subprocess.check_call([*command, 'start'], env=ENV)
        stopped = subprocess.run([*command, 'start'], env=remote, capture_output=True, text=True)
        assert stopped.returncode != 0, 'stopped HUD incorrectly accepted headless startup'
        assert not panels() and not data.exists()
        worker = start_worker()
        subprocess.check_call([*command, 'start'], env=stale)
        wait_for(panels, 'stale shell environment did not start a panel')
        assert all(panel['instance'] == panel['display'] == 'test-only' for panel in panels())
        subprocess.check_call([*command, 'stop'], env=stale)
        wait_for(lambda: not panels() and not data.exists(), 'recovered panel did not stop')
        print('PASS stale compositor signature/display recovery reaches the worker and panel')
    except Exception:
        print('Worker exit:', worker.poll() if worker else None)
        print('Worker log:', (temp / 'worker.log').read_text() if (temp / 'worker.log').exists() else '')
        print('Display:', summary())
        print('Panel commands:', commands('panel'))
        raise
    finally:
        subprocess.run([str(PLUGIN), '--config', str(config), 'stop'], env=ENV, capture_output=True, timeout=5)
        if worker:
            subprocess.run([*notify, 'stop'], env=ENV, capture_output=True, timeout=45)
            worker.wait(timeout=10)
        if client:
            subprocess.run(['tmux', '-L', SERVER, 'detach-client', '-t', os.ttyname(slave)], env=ENV, capture_output=True, timeout=5)
            client.wait(timeout=5)
        subprocess.run(['tmux', '-L', SERVER, 'kill-server'], env=ENV, capture_output=True, timeout=5)
        for popup in popups:
            popup.wait(timeout=5)
        os.close(master)
        os.close(slave)
