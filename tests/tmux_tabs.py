#!/usr/bin/env python3
"""Live tab labels on isolated tmux servers, including the rendered status bar."""
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile
import time

BINARY = Path(__file__).resolve().parents[1] / 'target/release/muxscope'
PLUGIN = BINARY.with_name('muxscope-tabs')
SERVER = f'muxscope-tabs-{os.getpid()}'
OUTER = SERVER + '-capture'
ENV = {**os.environ, 'TERM': 'xterm-256color'}
for key in ('TMUX', 'TMUX_PANE', 'NO_COLOR', 'WAYLAND_DISPLAY', 'HYPRLAND_INSTANCE_SIGNATURE'):
    ENV.pop(key, None)


def tmux(*args, server=SERVER):
    return subprocess.check_output(['tmux', '-L', server, *args], env=ENV, text=True, timeout=5).rstrip('\n')


def wait_for(fn, message):
    deadline = time.monotonic() + 10
    while time.monotonic() < deadline:
        if value := fn():
            return value
        time.sleep(.08)
    raise AssertionError(message)


def title_colors(ansi, title):
    foreground = background = None
    for part in re.split(r'(\x1b\[[0-9;:]*m)', ansi):
        if part.startswith('\x1b['):
            codes = [int(code or 0) for code in part[2:-1].replace(':', ';').split(';')]
            index = 0
            while index < len(codes):
                code = codes[index]
                if code == 0:
                    foreground = background = None
                elif code in (38, 48) and codes[index + 1:index + 2] == [2]:
                    color = tuple(codes[index + 2:index + 5])
                    if code == 38:
                        foreground = color
                    else:
                        background = color
                    index += 4
                elif code == 39:
                    foreground = None
                elif code == 49:
                    background = None
                index += 1
        elif title in part:
            return foreground, background
    raise AssertionError(f'Title missing from ANSI capture: {title}')


with tempfile.TemporaryDirectory(prefix='muxscope-tabs-') as temporary:
    temp = Path(temporary)
    ENV.update(XDG_STATE_HOME=str(temp / 'state'), XDG_RUNTIME_DIR=str(temp / 'runtime'))
    config = temp / 'config.toml'

    def write_config(icons='text', width=100):
        config.write_text(f'icons = "{icons}"\n[master]\nsocket = "{socket}"\n[plugins.tabs]\ntitle_width = {width}\n')
    fixture = temp / 'agent.py'
    fixture.write_text('''import ctypes, pathlib, sys, time
ctypes.CDLL(None).prctl(15, sys.argv[1].encode(), 0, 0, 0)
print("\\x1b]2;" + sys.argv[2] + "\\x07", flush=True)
last = sys.argv[2]
while True:
    if len(sys.argv) > 3 and pathlib.Path(sys.argv[3]).exists():
        title = pathlib.Path(sys.argv[3]).read_text()
        if title != last:
            print("\\x1b]2;" + title + "\\x07", flush=True)
            last = title
    time.sleep(.05)
''')
    command = worker = notify = None
    try:
        first = tmux('-f', '/dev/null', 'new-session', '-d', '-s', 'alpha', '-x', '200', '-y', '35',
                     '-n', 'Original', '-P', '-F', '#{pane_id}', 'python3', str(fixture), 'codex', 'First task', str(temp / 'title.txt'))
        second = tmux('new-window', '-d', '-t', 'alpha:', '-n', 'Second', '-P', '-F', '#{pane_id}',
                      'python3', str(fixture), 'omp', 'π Second task')
        ordinary = tmux('new-window', '-d', '-t', 'alpha:', '-n', 'Shell tab', '-P', '-F', '#{pane_id}', 'sleep', '300')
        tmux('new-session', '-d', '-s', 'linked', '-n', 'Linked shell', 'sleep', '300')
        tmux('link-window', '-s', first, '-t', 'linked:5')
        hook_dir = temp / 'state/muxscope'
        hook_dir.mkdir(parents=True)

        def record(pane, state, provider):
            pid = int(tmux('display-message', '-p', '-t', pane, '#{pane_pid}'))
            start = Path(f'/proc/{pid}/stat').read_text().rsplit(')', 1)[1].split()[19]
            entry = dict(provider=provider, pid=pid, process_start=start, session_id=f'fixture-{pid}',
                         state=state, detail='', updated_ms=int(time.time() * 1000))
            path = hook_dir / f'{pid}.json'
            scratch = path.with_suffix('.tmp')
            scratch.write_text(json.dumps(entry))
            scratch.replace(path)

        record(first, 'running', 'codex')
        record(second, 'input', 'omp')
        wait_for(lambda: tmux('display-message', '-p', '-t', first, '#{pane_title}') == 'First task', 'OSC title missing')
        fmt = '#I #{?@muxscope-tab-label,#{@muxscope-tab-label},#W}'
        tmux('set-option', '-g', 'window-status-format', fmt)
        tmux('set-option', '-g', 'window-status-current-format', fmt)
        tmux('set-option', '-g', 'status-left', '')
        tmux('set-option', '-g', 'status-right', '')
        tmux('set-option', '-g', 'status-interval', '60')
        capture = tmux('-f', '/dev/null', 'new-session', '-d', '-x', '200', '-y', '35', '-P', '-F', '#{pane_id}',
                       'tmux', '-L', SERVER, 'attach-session', '-t', 'alpha', server=OUTER)

        def screen(ansi=False):
            return tmux('capture-pane', '-ep' if ansi else '-p', '-t', capture, server=OUTER)

        def label(target):
            return tmux('display-message', '-p', '-t', target, '#{@muxscope-tab-label}')

        socket = tmux('display-message', '-p', '#{socket_path}')
        write_config()
        command = [str(BINARY), '--socket', socket, '--config', str(config), 'tabs']
        notify = [str(BINARY), '--socket', socket, '--config', str(config), 'notify']
        with (temp / 'worker.log').open('w') as log:
            worker = subprocess.Popen([*notify, 'run'], env=ENV, stdout=log, stderr=log)
        wait_for(lambda: 'plugins: tabs=running' in subprocess.run([*notify, 'status'], env=ENV, capture_output=True, text=True).stdout, 'tabs plugin did not start')
        wait_for(lambda: 'Original' in screen() and 'Shell tab' in screen(), 'status bar did not attach')
        before = tmux('list-windows', '-a', '-F', '#{window_id}:#{window_name}:#{automatic-rename}:#{window_layout}')
        subprocess.check_call([*command, 'start'], env=ENV)
        wait_for(lambda: 'Codex ▶ First task' in screen() and 'pi ? Second task' in screen(), 'agent labels did not render')
        assert 'Shell tab' in screen() and label(ordinary) == ''
        assert '166;227;161' in screen(True) or '166:227:161' in screen(True), screen(True)
        assert before == tmux('list-windows', '-a', '-F', '#{window_id}:#{window_name}:#{automatic-rename}:#{window_layout}')
        assert label('linked:5') == label(first)
        assert label(first).count('First task') == 1
        subprocess.check_call([*command, 'start'], env=ENV)
        print('PASS Codex/pi titles, colors, ordinary fallback, linked windows, names/layouts, no desktop dependency')

        # A theme changes the foreground between the tab number and its text.
        # fg=default can restore the dark number color, especially on inactive tabs.
        styled = '#[fg=#11111b,bg=#9399b2]#I#[fg=#cdd6f4,bg=#313244] #{?@muxscope-tab-label,#{@muxscope-tab-label},#W}'
        current = styled.replace('#313244', '#45475a')
        tmux('set-option', '-g', 'window-status-format', styled)
        tmux('set-option', '-g', 'window-status-current-format', current)
        for selected in (first, second, ordinary):
            tmux('select-window', '-t', selected)
            wait_for(lambda: title_colors(screen(True), 'First task')[1] ==
                     ((69, 71, 90) if selected == first else (49, 50, 68)), 'theme did not redraw')
            for target, name in ((first, 'First task'), (second, 'Second task')):
                colors = title_colors(screen(True), name)
                expected = ((205, 214, 244), (69, 71, 90) if selected == target else (49, 50, 68))
                assert colors == expected, (name, selected, colors, expected)
        tmux('select-window', '-t', first)
        tmux('set-option', '-g', 'window-status-format', fmt)
        tmux('set-option', '-g', 'window-status-current-format', fmt)
        print('PASS light active/inactive titles with distinct theme backgrounds after tab switching')

        record(first, 'approval', 'codex')
        tmux('select-pane', '-t', first, '-T', 'Renamed task')
        wait_for(lambda: 'Codex ! Renamed task' in screen(), 'status/title did not refresh without waiting for status-interval')
        assert '243;139;168' in screen(True) or '243:139:168' in screen(True)
        dangerous = 'Literal #[fg=red] #{session_name} #(touch ' + str(temp / 'injected') + ')'
        (temp / 'title.txt').write_text(dangerous)
        wait_for(lambda: 'Literal #[fg=red] #{session_name}' in screen(), 'title was interpreted as tmux formatting')
        assert not (temp / 'injected').exists()
        print('PASS live status/title changes and literal tmux metacharacters')

        extra = tmux('split-window', '-d', '-t', second, '-P', '-F', '#{pane_id}',
                     'python3', str(fixture), 'codex', 'Another task')
        record(extra, 'running', 'codex')
        wait_for(lambda: 'Second task' in label(second) and 'Another task' in label(second), 'split-pane agent missing')
        assert label(second).index('Second task') < label(second).index('Another task')
        tmux('kill-pane', '-t', extra)
        wait_for(lambda: 'Another task' not in label(second), 'closed pane left stale agent')
        tmux('respawn-pane', '-k', '-t', second, 'sleep', '300')
        wait_for(lambda: label(second) == '', 'exited agent did not restore ordinary label')
        write_config('nerd', 8)
        wait_for(lambda: '\uec81' in label(first) and 'Literal…' in label(first), 'config width/icons did not reload')
        print('PASS multiple agents, pane closure/respawn, configurable truncation and Nerd Font icons')

        subprocess.check_call([*command, 'stop'], env=ENV)
        wait_for(lambda: label(first) == '' and 'Original' in screen(), 'stop did not clear labels')
        assert tmux('show-options', '-gqv', 'window-status-format') == fmt
        subprocess.check_call([*command, 'start'], env=ENV)
        wait_for(lambda: '\uec81' in label(first), 'restart failed')
        subprocess.check_call([*command, 'stop'], env=ENV)
        wait_for(lambda: label(first) == '', 'restarted monitor did not stop')
        subprocess.check_call([*command, 'start'], env=ENV)
        wait_for(lambda: '\uec81' in label(first), 'restart before worker stop failed')
        subprocess.check_call([*notify, 'stop'], env=ENV, timeout=45)
        worker.wait(timeout=10)
        wait_for(lambda: label(first) == '', 'worker stop did not clear labels')
        print('PASS repeated start, stop cleanup, restart, worker-stop cleanup, preserved status formats')
    except Exception:
        print('Rendered status:', screen().splitlines()[-1])
        print('Published label:', label(first))
        raise
    finally:
        if command:
            subprocess.run([*command, 'stop'], env=ENV, capture_output=True, timeout=5)
        if worker:
            subprocess.run([*notify, 'stop'], env=ENV, capture_output=True, timeout=45)
            worker.wait(timeout=10)
        subprocess.run(['tmux', '-L', SERVER, 'detach-client', '-a'], env=ENV, capture_output=True, timeout=5)
        for server in (OUTER, SERVER):
            subprocess.run(['tmux', '-L', server, 'kill-server'], env=ENV, capture_output=True, timeout=5)
