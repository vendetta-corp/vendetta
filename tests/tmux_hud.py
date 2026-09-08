#!/usr/bin/env python3
"""Persistent agent status summary on an isolated server with real process/hook fixtures."""
import fcntl
import json
import os
from pathlib import Path
import pty
import select
import struct
import subprocess
import tempfile
import termios
import time

BINARY = Path(__file__).resolve().parents[1] / 'target/release/muxscope'
SERVER = f'codex-tui-muxscope-hud-{os.getpid()}'
ENV = {**os.environ, 'TERM': 'xterm-256color'}
ENV.pop('TMUX', None)
ENV.pop('TMUX_PANE', None)
master, slave = pty.openpty()
fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack('HHHH', 40, 160, 0, 0))
client = worker = None


def tmux(*args):
    return subprocess.check_output(['tmux', '-L', SERVER, *args], env=ENV, text=True, timeout=5).strip()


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
    raise AssertionError(message)


def summary():
    return tmux('display-message', '-p', '-c', client_name, '#{E:@muxscope-hud-line}')


with tempfile.TemporaryDirectory(prefix='muxscope-hud-') as temporary:
    temp = Path(temporary)
    ENV['XDG_STATE_HOME'] = str(temp / 'state')
    ENV['XDG_RUNTIME_DIR'] = str(temp / 'runtime')
    config = temp / 'config.toml'
    config.write_text('icons = "text"\n[hud]\nrefresh_ms = 250\n')
    fixture = temp / 'agent.py'
    fixture.write_text('''import ctypes, select, sys, time
ctypes.CDLL(None).prctl(15, b"codex", 0, 0, 0)
print("\\x1b]2;" + sys.argv[1] + "\\x07", flush=True)
count = 0
while True:
    if select.select([sys.stdin], [], [], 0.25)[0]:
        print("ECHO " + sys.stdin.readline().strip(), flush=True)
    count += 1
    print("FRAME " + str(count), flush=True)
''')
    try:
        first = tmux('-f', '/dev/null', 'new-session', '-d', '-s', 'alpha', '-x', '160', '-y', '40', '-P', '-F', '#{pane_id}', 'python3', str(fixture), 'Older running')
        second = tmux('new-window', '-d', '-t', 'alpha:', '-n', 'second', '-P', '-F', '#{pane_id}', 'python3', str(fixture), 'Newest waiting')
        third = tmux('new-window', '-d', '-t', 'alpha:', '-n', 'third', '-P', '-F', '#{pane_id}', 'python3', str(fixture), 'Recent running')
        extra = tmux('split-window', '-d', '-t', first, '-P', '-F', '#{pane_id}', 'sleep', '300')
        for target in (first, second, third):
            wait_for(lambda: 'running' in tmux('display-message', '-p', '-t', target, '#{pane_title}').lower() or 'waiting' in tmux('display-message', '-p', '-t', target, '#{pane_title}').lower(), 'fixture did not initialize')
        hook_dir = temp / 'state/muxscope'
        hook_dir.mkdir(parents=True)
        now = int(time.time() * 1000)
        records = []
        for target, state, timestamp in [(first, 'running', now - 2000), (second, 'input', now), (third, 'running', now - 1000)]:
            pid = int(tmux('display-message', '-p', '-t', target, '#{pane_pid}'))
            start = Path(f'/proc/{pid}/stat').read_text().rsplit(')', 1)[1].split()[19]
            record = dict(provider='codex', pid=pid, process_start=start, session_id=f'fixture-{pid}', state=state, detail='', updated_ms=timestamp)
            records.append(record)
            (hook_dir / f'{pid}.json').write_text(json.dumps(record))

        def controlling_terminal():
            os.setsid()
            fcntl.ioctl(slave, termios.TIOCSCTTY, 0)

        client = subprocess.Popen(['tmux', '-L', SERVER, 'attach-session', '-t', 'alpha'], env=ENV,
            stdin=slave, stdout=slave, stderr=slave, preexec_fn=controlling_terminal)
        client_name = wait_for(lambda: tmux('list-clients', '-F', '#{client_name}'), 'no client')
        socket = tmux('display-message', '-p', '#{socket_path}')
        command = [str(BINARY), '--socket', socket, '--config', str(config), 'hud']
        tmux('set-option', '-g', 'status-right', 'KEEP ')
        tmux('set-option', '-g', 'status-right-length', '100')
        tmux('set-option', '-g', 'status-position', 'bottom')
        before = tmux('display-message', '-p', '-t', first, '#{pane_width}x#{pane_height}:#{pane_active}')
        tmux('set-option', '-g', '@muxscope-hud-enabled', '1')
        with (temp / 'worker.log').open('w') as log:
            worker = subprocess.Popen([*command, 'run'], env=ENV, stdout=log, stderr=log)
        wait_for(lambda: 'Newest waiting' in summary(), 'summary missing')
        text = summary()
        assert text.index('Recent running') < text.index('Older running') < text.index('Newest waiting'), text
        assert text.count('Codex') == 3 and '#a6e3a1' in text
        assert tmux('show-options', '-gqv', 'status-position') == 'top'
        assert tmux('show-options', '-gqv', 'status-right').startswith('KEEP ')
        assert before == tmux('display-message', '-p', '-t', first, '#{pane_width}x#{pane_height}:#{pane_active}')
        os.write(master, b'KEYBOARD STILL WORKS\r')
        wait_for(lambda: 'ECHO KEYBOARD STILL WORKS' in tmux('capture-pane', '-p', '-t', first), 'summary intercepted keyboard input')
        subprocess.check_call([*command, 'start'], env=ENV)
        time.sleep(0.4)
        assert tmux('show-options', '-gqv', 'status-right').count('#{E:@muxscope-hud-line}') == 1
        assert len(tmux('list-panes', '-a', '-F', '#{pane_id}').splitlines()) == 4
        print('PASS running-first recency, count, colored icons, top bar, preserved plugins/dimensions/typing, singleton, no extra panes')

        records[0].update(state='approval', updated_ms=now + 1000)
        (hook_dir / f'{records[0]["pid"]}.json').write_text(json.dumps(records[0]))
        wait_for(lambda: '#f38ba8]!' in summary(), 'hook status did not refresh')
        text = summary()
        assert text.index('Recent running') < text.index('Older running') < text.index('Newest waiting')
        config.write_text('icons = "text"\n[hud]\nmax_agents = 2\nentry_width = 40\nrefresh_ms = 250\n')
        wait_for(lambda: summary().count('Codex') == 2, 'config did not reload')
        tmux('switch-client', '-c', client_name, '-t', second)
        wait_for(lambda: 'Recent running' in summary(), 'summary did not follow window')
        fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack('HHHH', 23, 53, 0, 0))
        os.kill(client.pid, __import__('signal').SIGWINCH)
        wait_for(lambda: summary() == '', 'summary did not hide on phone')
        fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack('HHHH', 40, 160, 0, 0))
        os.kill(client.pid, __import__('signal').SIGWINCH)
        wait_for(lambda: summary().count('Codex') == 2, 'summary did not return after resize')
        print('PASS live hook updates, config reload, count/width changes, window following, phone resizing')

        tmux('switch-client', '-c', client_name, '-t', first)
        tmux('resize-pane', '-Z', '-t', first)
        config.write_text('icons = "text"\n[hud]\nmax_agents = 3\nentry_width = 32\nrefresh_ms = 250\n')
        wait_for(lambda: summary().count('Codex') == 3, 'summary did not update during zoom')
        assert tmux('display-message', '-p', '-t', first, '#{window_zoomed_flag}:#{pane_width}x#{pane_height}') == '1:160x39'
        subprocess.check_call([*command, 'stop'], env=ENV)
        worker.wait(timeout=5)
        assert worker.returncode == 0, (temp / 'worker.log').read_text()
        assert tmux('show-options', '-gqv', 'status-right') == 'KEEP'
        assert tmux('show-options', '-gqv', 'status-position') == 'bottom'
        assert tmux('show-options', '-gqv', 'status-right-length') == '100'
        assert tmux('display-message', '-p', '-t', first, '#{window_zoomed_flag}') == '1'
        tmux('resize-pane', '-Z', '-t', first)
        assert before == tmux('display-message', '-p', '-t', first, '#{pane_width}x#{pane_height}:#{pane_active}')
        print('PASS zoom preservation, status option restoration, and clean shutdown')
    except Exception:
        print('Worker exit:', worker.poll() if worker else None)
        print('Enabled:', tmux('show-options', '-gqv', '@muxscope-hud-enabled'))
        print('Clients:', tmux('list-clients', '-F', '#{session_id}:#{window_id}:#{window_width}:#{window_height}:#{client_width}:#{client_height}:#{window_zoomed_flag}:#{client_control_mode}'))
        print('Fixture snapshot:', subprocess.check_output([str(BINARY), '--socket', socket, 'snapshot'], env=ENV, text=True))
        print('Worker log:', (temp / 'worker.log').read_text() if (temp / 'worker.log').exists() else '')
        print('Status capture:', summary())
        print('Fixture panes:', tmux('list-panes', '-a', '-F', '#{pane_id}:#{pane_pid}:#{pane_current_command}:#{pane_title}:#{@muxscope-hud}'))
        raise
    finally:
        subprocess.run(['tmux', '-L', SERVER, 'set-option', '-g', '@muxscope-hud-enabled', '0'], env=ENV, capture_output=True)
        subprocess.run(['tmux', '-L', SERVER, 'kill-server'], env=ENV, capture_output=True)
        if worker:
            worker.wait(timeout=5)
        if client:
            client.wait(timeout=5)
        os.close(master)
        os.close(slave)
