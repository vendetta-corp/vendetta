#!/usr/bin/env python3
"""The overview's canvas on an owned tmux server: fixture agents' frames in a
tree under the Master, windows with their live terminals, a keyboard move the
owned worker saves, undo, the compact list, a window's actions menu from its
key and a right-click, and a project's color picker from its key and a
right-click on its frame's header."""
import contextlib
import fcntl
import json
import os
from pathlib import Path
import pty
import re
import select
import socket as sockets
import struct
import subprocess
import sys
import tempfile
import termios
import time

import owned_worker

# A plugin the owned worker supervises, so it may read the worker's board: it
# passes each request the test sends to its socket on to the worker.
RELAY = r'''
import json, os, select, socket, sys
worker = socket.socket(socket.AF_UNIX)
worker.connect(os.environ['MUXSCOPE_CONTROL_SOCKET'])
stream = worker.makefile('rw')
calls = 0
def call(method, params):
    global calls
    calls += 1
    stream.write(json.dumps({'type': 'request', 'id': calls, 'method': method, 'params': params}) + '\n')
    stream.flush()
    while True:
        frame = json.loads(stream.readline())
        if frame.get('type') == 'response' and frame.get('id') == calls:
            return frame
hello = call('hello', {'plugin': 'canvas-relay', 'protocol': 1})
if hello.get('error') is not None:
    sys.exit(f'hello failed: {hello}')
path = sys.argv[1]
if os.path.exists(path):
    os.unlink(path)
server = socket.socket(socket.AF_UNIX)
server.bind(path)
server.listen()
# The worker's pipe on stdin ends with the worker.
while True:
    ready = select.select([server, sys.stdin], [], [])[0]
    if sys.stdin in ready and not os.read(sys.stdin.fileno(), 1):
        break
    if server in ready:
        client, _ = server.accept()
        with client, client.makefile('rw') as lines:
            request = json.loads(lines.readline())
            lines.write(json.dumps(call(request['method'], request['params'])) + '\n')
            lines.flush()
'''

# The `omp` a schedule launches: it records itself as an idle OMP agent in its
# own pane, then becomes a fixture process, as the other fixture agents are.
FIXTURE_OMP = r'''#!{python}
import json, os, subprocess, time
pid = os.getpid()
def start(pid):
    return open(f'/proc/{{pid}}/stat').read().rsplit(')', 1)[1].split()[19]
def tmux(*args):
    return subprocess.check_output(['tmux', *args], text=True).strip()
boot = open('/proc/sys/kernel/random/boot_id').read().strip()
pane = os.environ['TMUX_PANE']
server = tmux('display-message', '-p', '#{{socket_path}},#{{pid}}')
server += ',' + start(server.rsplit(',', 1)[1]) + ',' + boot
record = dict(boot=boot, server=server, pane=pane,
              tmux_session=tmux('display-message', '-p', '-t', pane, '#{{session_id}}'),
              provider='omp', pid=pid, process_start=start(pid), session_id='canvas-scheduled',
              state='idle', detail='', updated_ms=int(time.time() * 1000), title='Canvas scheduled',
              project=tmux('display-message', '-p', '-t', pane, '#{{session_name}}'), tab='Agents',
              cwd=os.getcwd(), session_file='')
with open({records!r} + f'/{{pid}}.json', 'w') as file:
    file.write(json.dumps(record))
os.execvp('sleep', ['sleep', '300'])
'''

BOOT = Path('/proc/sys/kernel/random/boot_id').read_text().strip()
ROOT = Path(__file__).resolve().parents[1]
BINARY = ROOT / 'target/release/muxscope'
TUI = BINARY.with_name('muxscope-tui')
SERVER = f'codex-tui-muxscope-canvas-{os.getpid()}'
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


def wait_for(fn, description, timeout=10):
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


master, slave = pty.openpty()
fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack('HHHH', 50, 220, 0, 0))
client = None
client_name = None
chooser = None
stack = contextlib.ExitStack()
with tempfile.TemporaryDirectory(prefix='muxscope-canvas-') as temp:
    state = Path(temp) / 'state'
    ENV['XDG_STATE_HOME'] = str(state)
    config = Path(temp) / 'config.toml'
    # The owned tmux server, the worker, and schedule runs find the fixture omp first.
    fixture_bin = Path(temp) / 'bin'
    fixture_bin.mkdir()
    (fixture_bin / 'omp').write_text(FIXTURE_OMP.format(python=sys.executable,
                                                        records=str(state / 'muxscope')))
    (fixture_bin / 'omp').chmod(0o755)
    ENV['PATH'] = f'{fixture_bin}{os.pathsep}{ENV["PATH"]}'
    scheduled = None
    try:
        # Each fixture pane prints a line, then becomes the agent's process.
        def live(word):
            return f"printf 'canvas-live-{word}\\n'; exec sleep 300"

        tmux('-f', '/dev/null', 'new-session', '-d', '-s', 'alpha', '-n', 'agents', '-x', '200', '-y', '50', live('first'))
        first = tmux('display-message', '-p', '-t', 'alpha:agents', '#{pane_id}')
        second = tmux('split-window', '-h', '-t', first, '-P', '-F', '#{pane_id}', live('second'))
        tmux('new-session', '-d', '-s', 'beta', '-n', 'agents', live('beta'))
        beta = tmux('display-message', '-p', '-t', 'beta:agents', '#{pane_id}')
        tmux('new-session', '-d', '-s', 'mission', '-n', 'agents', live('master'))
        mission = tmux('display-message', '-p', '-t', 'mission:agents', '#{pane_id}')
        tmux('new-session', '-d', '-s', 'chooser-home', '-n', 'home', 'sleep 300')
        socket = tmux('display-message', '-p', '#{socket_path}')

        def controlling_terminal():
            os.setsid()
            fcntl.ioctl(slave, termios.TIOCSCTTY, 0)

        client = subprocess.Popen(['tmux', '-L', SERVER, 'attach-session', '-t', 'chooser-home'],
                                  stdin=slave, stdout=slave, stderr=slave, env=ENV,
                                  preexec_fn=controlling_terminal)
        client_name = wait_for(lambda: tmux('list-clients', '-F', '#{client_name}'), 'no test client')

        muxscope_state = state / 'muxscope'
        muxscope_state.mkdir(parents=True)
        muxscope_state.chmod(0o700)
        worker_config = Path(temp) / 'worker.toml'
        relay = Path(temp) / 'relay.sock'
        (Path(temp) / 'relay.py').write_text(RELAY)
        worker_config.write_text(f'[plugins.host-tmux]\nsocket = {json.dumps(socket)}\n[master]\nproject = "mission"\n\n'
                                 '[plugins.canvas-relay]\ncommand = '
                                 f'{json.dumps([sys.executable, str(Path(temp) / "relay.py"), str(relay)])}\n')
        worker_log = Path(temp) / 'worker.log'
        stack.enter_context(owned_worker.worker(BINARY, socket, worker_config, ENV, worker_log))

        def worker_call(method, params=None):
            """A worker method's result, through the relay plugin."""
            deadline = time.monotonic() + 15
            while True:
                connection = sockets.socket(sockets.AF_UNIX)
                try:
                    connection.connect(str(relay))
                    break
                except (FileNotFoundError, ConnectionRefusedError):
                    connection.close()
                    if time.monotonic() > deadline:
                        raise AssertionError('the relay plugin did not start\n'
                                             + worker_log.read_text(errors='replace')[-4000:])
                    time.sleep(0.1)
            with connection, connection.makefile('rw') as lines:
                lines.write(json.dumps({'method': method, 'params': params or {}}) + '\n')
                lines.flush()
                frame = json.loads(lines.readline())
            assert frame.get('error') is None, frame
            return frame['result']
        server = tmux('display-message', '-p', '#{socket_path},#{pid}')
        server += ',' + stat_start(server.rsplit(',', 1)[1]) + ',' + BOOT
        now = int(time.time() * 1000)
        for target, state_name, title, project, when in [
            (first, 'input', 'Canvas first', 'alpha', now),
            (second, 'running', 'Canvas second', 'alpha', now - 1000),
            (beta, 'idle', 'Canvas beta', 'beta', now - 2000),
            (mission, 'running', 'Canvas master', 'mission', now - 3000),
        ]:
            pid = int(tmux('display-message', '-p', '-t', target, '#{pane_pid}'))
            tmux('select-pane', '-t', target, '-T', title)
            record = dict(boot=BOOT, server=server, pane=target,
                          tmux_session=tmux('display-message', '-p', '-t', target, '#{session_id}'),
                          provider='codex', pid=pid, process_start=stat_start(pid),
                          session_id=f'canvas-{target.lstrip("%")}', state=state_name, detail='',
                          updated_ms=when, title=title, project=project, tab='agents',
                          cwd=temp, session_file='')
            (muxscope_state / f'{pid}.json').write_text(json.dumps(record))

        def open_chooser(width=220, height=50, compact='never'):
            global chooser
            config.write_text(f'tui.view = "all"\nicons = "text"\ntui.refresh_ms = 250\n[tui.compact]\nmode = "{compact}"\n'
                              '[tui.keys]\npreview_enter = ["F4"]\n' + owned_worker.TREE_LAYOUT)
            command = ['env', f'XDG_STATE_HOME={state}', str(TUI), '--socket', socket,
                       '--client', client_name, '--config', str(config)]
            chooser = tmux('new-window', '-P', '-F', '#{pane_id}', '-t', 'chooser-home:', '-n', 'chooser', *command)
            tmux('switch-client', '-c', client_name, '-t', chooser)
            tmux('resize-window', '-t', chooser, '-x', str(width), '-y', str(height))
            wait_for(lambda: 'MUXSCOPE' in screen() or 'Sessions' in screen(), 'the chooser did not start')

        def layout():
            """Each window's place on the worker's board, by key."""
            return {window['key']: (window['x'], window['y']) for window in worker_call('canvas')['windows']}

        open_chooser()
        key('w')
        # Fitted, every frame and window shows, the panel beside the board.
        board = wait_for(lambda: s if all(word in (s := screen()) for word in
                         ('● alpha', '● beta', '● mission', 'Canvas first', 'Canvas second', 'Canvas beta',
                          'Master', 'Needs you'))
                         else None, 'the overview did not draw the canvas with its frames and windows')
        assert 'Coming up' in board and 'Recently ended' in board, board
        placed = wait_for(lambda: (lambda now: now if len(now) == 4 else None)(layout()),
                          'the worker did not place four windows')
        # Each project has a color of its own, and hangs under the Master's.
        frames = {frame['project']: frame for frame in worker_call('canvas')['frames']}
        assert set(frames) == {'mission', 'alpha', 'beta'}, frames
        assert all(frame['color'] in range(12) for frame in frames.values()), frames
        assert len({frame['color'] for frame in frames.values()}) == 3, frames
        assert 'parent' not in frames['mission'], frames
        assert frames['alpha']['parent'] == frames['beta']['parent'] == 'mission', frames
        top = frames['mission']['y'] + frames['mission']['h']
        assert frames['alpha']['y'] > top and frames['beta']['y'] > top, frames
        # The line from the Master's frame joins its bottom edge.
        assert '┬' in board, board
        # Opened, the board fits every window.
        fitted = re.search(r'(\d+)%', board).group(0)
        assert fitted != '100%', board
        # Below 100%, each window reads as text: its terminal's newest lines.
        key('-')
        wait_for(lambda: '50%' in screen() and all(f'canvas-live-{word}' in screen()
                                                   for word in ('first', 'second', 'beta')),
                 'the windows did not show their terminals as text at 50%')

        def hint(title):
            found = re.search(r'(\w+) \S (?:\w+ )?' + re.escape(title), screen())
            return found and found.group(1)

        def place(title):
            return [row.find(title) for row in screen().splitlines() if title in row]

        # Typing a window's hint selects it and leaves the view; i messages it.
        for title in ('Canvas second', 'Canvas first'):
            label = wait_for(lambda: hint(title), f'{title} has no hint')
            before = place('Canvas beta')
            key(label)
            time.sleep(0.4)
            assert place('Canvas beta') == before and '50%' in screen(), screen()
            key('i')
            wait_for(lambda: f'Message {title}' in screen(), f'the hint did not select {title}')
            key('Escape')
            wait_for(lambda: f'Message {title}' not in screen(), 'Esc did not close the message box')
        key('z')
        wait_for(lambda: fitted in screen(), 'z did not fit the board')
        print('PASS smaller windows read as text, and a hint selects a window without moving the view')
        # z shows the selected window, the one with a question, at 100%: its live terminal.
        key('z')
        wait_for(lambda: '100%' in screen() and 'canvas-live-first' in screen(),
                 "the selected window did not show its pane's live terminal at 100%")
        print('PASS the overview draws frames, windows, live terminals, and the side panel')

        # m moves the selected window: three steps left, away from its neighbor
        # (the worker moves a window dropped too close to another), two down,
        # then Enter saves it.
        key('m')
        wait_for(lambda: 'drop' in screen() and 'put back' in screen(), 'm did not start moving the window')
        for arrow in ('Left', 'Left', 'Left', 'Down', 'Down'):
            key(arrow)
        key('Enter')
        moved = wait_for(lambda: (lambda now: now if now != placed else None)(layout()),
                         'the worker did not save the move')
        changed = {key: place for key, place in moved.items() if placed.get(key) != place}
        assert len(changed) == 1, (placed, moved)
        (window, place), = changed.items()
        assert place == (placed[window][0] - 6, placed[window][1] + 2), (placed[window], place)
        # The board keeps it there across the worker's rereads.
        time.sleep(1.5)
        assert layout()[window] == place
        # Undo puts it back, through the worker too.
        key('u')
        wait_for(lambda: layout().get(window) == placed[window], 'undo did not restore the window')
        # Esc puts back a move that was not dropped.
        key('m')
        key('Left')
        key('Escape')
        wait_for(lambda: 'put back' not in screen(), 'Esc did not end the move')
        time.sleep(0.5)
        assert layout().get(window) == placed[window], 'a cancelled move was saved'
        print('PASS a keyboard move is saved by the worker, undone, and cancelled with Esc')

        # A message box takes text without running the keys typed into it.
        key('i')
        wait_for(lambda: 'Message Canvas first' in screen(), 'i did not open the message box')
        text('xS')
        wait_for(lambda: 'xS█' in screen(), 'typed text did not stay in the message box')
        assert 'Stop this agent?' not in screen()
        key('Escape')
        wait_for(lambda: 'Message Canvas first' not in screen(), 'Esc did not close the message box')
        # Its terminal takes typing, pinned to its own pane.
        key('F4')
        wait_for(lambda: '· typing' in screen(), 'the preview key did not type into the window')
        text('canvas-typed')
        wait_for(lambda: 'canvas-typed' in tmux('capture-pane', '-p', '-t', first),
                 "typing did not reach the window's own pane")
        key('C-u')
        key('F4')
        wait_for(lambda: '· typing' not in screen(), 'the preview key did not stop typing')
        key('Escape')
        wait_for(lambda: 'Needs you' not in screen(), 'Esc did not leave the overview')
        key('q')
        print('PASS the message box keeps its text, and typing reaches the exact pane')

        # A compact terminal lists everything instead.
        open_chooser(width=90, height=30, compact='always')
        key('w')
        listing = wait_for(lambda: s if 'Working' in (s := screen()) else None, 'the compact overview did not list agents')
        assert '● alpha' not in listing and 'Canvas second' in listing, listing
        key('Escape')
        key('q')
        print('PASS a compact overview lists every agent instead of the board')

        def right_click(title):
            """An SGR right-click on the board's line that shows `title`, sent
            into the owned chooser pane."""
            lines = screen().split('\n')
            row, column = next(((row, line.find(title)) for row, line in enumerate(lines)
                                if title in line), (None, None))
            assert row is not None, f'{title} is not on the board\n' + '\n'.join(lines)
            sequence = f'\x1b[<2;{column + 1};{row + 1}'
            tmux('send-keys', '-t', chooser, '-l', sequence + 'M')
            tmux('send-keys', '-t', chooser, '-l', sequence + 'm')
            time.sleep(0.16)

        def menu_open():
            return 'Open its pane' in screen()

        # a opens the selected window's actions menu, with each item's key,
        # and Esc closes it, staying on the overview.
        open_chooser()
        key('w')
        wait_for(lambda: all(word in screen() for word in ('Canvas second', 'Canvas beta', 'Needs you')),
                 'the overview did not reopen')
        key('a')
        menu = wait_for(lambda: s if menu_open() and 'Close its terminal' in (s := screen()) else None,
                        'a did not open the actions menu')
        for item in ('Interrupt', 'Message', 'Type into its terminal', 'Rename', 'Schedule', 'Stop'):
            assert item in menu, (item, menu)
        # Each item shows its configured key, as this config's F4 to type.
        assert 'Type into its terminal      F4' in menu and 'Enter choose' in menu, menu
        key('Escape')
        wait_for(lambda: not menu_open(), 'Esc did not close the actions menu')
        assert 'Needs you' in screen(), 'Esc in the menu left the overview'
        # Shift+F10 opens it too; Down and Enter run Message, as i does.
        key('S-F10')
        wait_for(menu_open, 'Shift+F10 did not open the actions menu')
        key('Down')
        key('Enter')
        wait_for(lambda: 'Message Canvas first' in screen() and not menu_open(),
                 "the menu's Message did not open the message box")
        key('Escape')
        wait_for(lambda: 'Message Canvas first' not in screen(), 'Esc did not close the message box')
        print('PASS a and Shift+F10 open the actions menu, Esc closes it, and Message runs from it')

        # A right-click on a window selects it and opens its menu, whose
        # item keys act on that window.
        right_click('Canvas beta')
        wait_for(menu_open, 'a right-click did not open the actions menu')
        key('i')
        wait_for(lambda: 'Message Canvas beta' in screen(), "the right-clicked window's menu did not message it")
        key('Escape')
        wait_for(lambda: 'Message Canvas beta' not in screen(), 'Esc did not close the message box')
        # Rename asks for the agent's name over the overview; Esc keeps it.
        right_click('Canvas beta')
        wait_for(menu_open, 'a right-click did not reopen the actions menu')
        key('R')
        wait_for(lambda: 'Rename agent' in screen() and 'Canvas beta█' in screen(),
                 "the menu's Rename did not ask for the agent's name")
        key('Escape')
        wait_for(lambda: 'Rename agent' not in screen() and 'Needs you' in screen(),
                 'Esc did not return from the rename to the overview')
        # Interrupt goes through the worker: the running fixture takes Ctrl+C
        # in its own pane, ending it.
        right_click('Canvas second')
        wait_for(menu_open, 'a right-click did not open the running agent\'s menu')
        key('Up')
        key('Enter')
        wait_for(lambda: 'Interrupted Canvas second.' in screen(), 'Interrupt did not reach the running agent')
        wait_for(lambda: second not in tmux('list-panes', '-a', '-F', '#{pane_id}').split(),
                 "the interrupted fixture's pane is still running")
        # Open, picked when the menu opens, opens the window's own pane.
        right_click('Canvas beta')
        wait_for(menu_open, 'a right-click did not open the actions menu again')
        key('Enter')
        wait_for(lambda: tmux('display-message', '-p', '-c', client_name, '#{pane_id}') == beta,
                 "the menu's Open did not open the window's pane")
        print('PASS a right-click opens a window\'s menu; Interrupt and Open reach its exact agent')

        def colors():
            """Each project's color on the worker's board."""
            return {frame['project']: frame['color'] for frame in worker_call('canvas')['frames']}

        def picker_open(project):
            return f'Color of {project}' in screen()

        # c opens the selected window's project color picker. Esc changes
        # nothing; Enter applies the color the arrows chose, through the worker.
        open_chooser()
        key('w')
        wait_for(lambda: all(word in screen() for word in ('● alpha', '● beta', 'Needs you')),
                 'the overview did not reopen')
        before = colors()
        key('c')
        wait_for(lambda: picker_open('alpha'), 'c did not open the color picker')
        key('Right')
        key('Down')
        key('Escape')
        wait_for(lambda: not picker_open('alpha'), 'Esc did not close the color picker')
        assert 'Needs you' in screen(), 'Esc in the picker left the overview'
        time.sleep(0.5)
        assert colors() == before, (before, colors())
        key('c')
        wait_for(lambda: picker_open('alpha'), 'c did not reopen the color picker')
        key('Right')
        key('Enter')
        wanted = (before['alpha'] + 1) % 12
        wait_for(lambda: colors().get('alpha') == wanted, 'Enter did not give the project its new color')
        wait_for(lambda: not picker_open('alpha'), 'Enter did not close the color picker')
        assert {project: color for project, color in colors().items() if project != 'alpha'} \
            == {project: color for project, color in before.items() if project != 'alpha'}, colors()
        print('PASS c opens the project color picker, Esc changes nothing, and Enter applies a color')

        # A right-click on a frame's header opens its picker, and a click on
        # a swatch applies that color.
        right_click('● beta')
        wait_for(lambda: picker_open('beta'), "a right-click on beta's header did not open its color picker")
        lines = screen().split('\n')
        top = next(row for row, line in enumerate(lines) if 'Color of beta' in line)
        left = lines[top].rfind('╭', 0, lines[top].find('Color of beta'))
        right = lines[top].find('╮', left)
        row = next(row for row in range(top + 1, len(lines)) if '█' in lines[row][left:right])
        swatches = [match.start() + left
                    for match in re.finditer('[█●]+', lines[row][left:right])]
        assert len(swatches) == 6, lines[row]
        current = colors()['beta']
        target = next(color for color in range(6) if color != current)
        sequence = f'\x1b[<0;{swatches[target] + 2};{row + 1}'
        tmux('send-keys', '-t', chooser, '-l', sequence + 'M')
        tmux('send-keys', '-t', chooser, '-l', sequence + 'm')
        wait_for(lambda: colors().get('beta') == target, 'a click on a swatch did not apply its color')
        wait_for(lambda: not picker_open('beta'), 'a click on a swatch did not close the color picker')
        print("PASS a right-click on a frame's header opens its color picker, and a click applies a color")

        # A schedule that launches an agent is a note above it, with a line
        # to it, and the note opens the schedule.
        # The test's own config, never the owner's.
        schedule_cli = [str(BINARY), '--socket', socket, '--config', str(worker_config), 'schedule']

        def schedule(*arguments):
            return json.loads(subprocess.check_output(schedule_cli + list(arguments), env=ENV,
                                                      text=True, timeout=60))

        (Path(temp) / 'gamma').mkdir()
        schedule('add', '--id', 'canvas-daily', '--provider', 'omp', '--cwd', str(Path(temp) / 'gamma'),
                 '--tmux-session', 'gamma', '--prompt', 'Write the canvas report',
                 '--cron', '0 0 1 1 *', '--new')
        # The run waits for its agent to take the prompt, which the fixture never does.
        scheduled = subprocess.Popen(schedule_cli + ['run-now', '--id', 'canvas-daily'], env=ENV,
                                     stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)

        def schedule_note():
            board = worker_call('canvas')
            note = next((note for note in board.get('notes', []) if note['id'] == 'canvas-daily'), None)
            started = [window for window in board['windows']
                       if note and window.get('parent') == note['key']]
            return (note, started) if started else None
        note, started = wait_for(schedule_note, 'the schedule run put no note above its agent', timeout=40)
        assert note['key'] == 'schedule:canvas-daily:gamma', note
        assert note['detail'] == 'Write the canvas report' and note['project'] == 'gamma', note
        assert [(window['provider'], window['project']) for window in started] == [('omp', 'gamma')], started
        # Fitted again (z alternates fit and 100%), the board shows the new frame.
        # Each press waits for its redraw: one that lands before the chooser
        # has the new frame leaves the board where the next press undoes it.
        for _ in range(6):
            if '◷ canvas-daily' in screen():
                break
            key('z')
            with contextlib.suppress(AssertionError):
                wait_for(lambda: '◷ canvas-daily' in screen(), 'the schedule note', timeout=2)
        wait_for(lambda: '◷ canvas-daily' in screen(), 'the board did not draw the schedule note')
        # Tab reaches each frame's first window, the note in its frame; a
        # message key on a note says what it is and opens nothing.
        for _ in range(8):
            key('Tab')
            key('i')
            if wait_for(lambda: ('A schedule started' in (s := screen()) and 'note')
                        or ('Message ' in s and 'agent'), 'i neither messaged nor named a note') == 'note':
                break
            key('Escape')
            wait_for(lambda: 'Message ' not in screen(), 'Esc did not close the message box')
        else:
            raise AssertionError('Tab never reached the note\n' + screen())
        key('Enter')
        wait_for(lambda: 'Schedules ·' in screen() and 'canvas-daily' in screen(),
                 "Enter on the note did not open its schedule")
        key('Escape')
        wait_for(lambda: 'Schedules ·' not in screen() and '◷ canvas-daily' in screen(),
                 'Esc did not return from the schedule to the board')
        print('PASS a schedule run is a note above its agent, and the note opens the schedule')

        # e shows every recently ended agent too, dimmed and marked, as the
        # worker's canvas {exited} does, and the choice is remembered.
        choices = state / 'muxscope' / 'chooser.json'
        ended = [window for window in worker_call('canvas', {'exited': True})['windows']
                 if window.get('exited')]
        assert ended, 'no ended fixture agent to show'
        assert not any(window.get('exited') for window in worker_call('canvas')['windows'])
        assert '· ended' not in screen()
        key('e')
        wait_for(lambda: '· ended' in screen(), 'e did not show the ended agents')
        assert json.loads(choices.read_text())['canvas_exited'] is True
        key('e')
        wait_for(lambda: '· ended' not in screen(), 'e again did not hide the ended agents')
        assert json.loads(choices.read_text())['canvas_exited'] is False
        print('PASS e shows every recently ended agent on the board and remembers it')
    finally:
        if scheduled and scheduled.poll() is None:
            scheduled.terminate()
            scheduled.wait(timeout=10)
        stack.close()
        # Detach the owned client before terminating only this unique test server.
        if client and client.poll() is None and client_name:
            subprocess.run(['tmux', '-L', SERVER, 'detach-client', '-t', client_name],
                           env=ENV, capture_output=True)
        subprocess.run(['tmux', '-L', SERVER, 'kill-server'], env=ENV, capture_output=True)
        # The client ends with its server; a loaded machine can take a while, and
        # this test's own client is stopped rather than left behind.
        if client:
            try:
                client.wait(timeout=20)
            except subprocess.TimeoutExpired:
                client.kill()
                client.wait(timeout=5)
        os.close(master)
        os.close(slave)
