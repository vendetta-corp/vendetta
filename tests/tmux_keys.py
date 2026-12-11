#!/usr/bin/env python3
"""The tmux host binds nothing and leaves the server alone with no keys table, and keeps
[plugins.terminal-tmux.keys] bound in its server: from the start,
after the table changes, and after the server restarts, on an owned server. Alt+Z
toggles a project's Agents window between one agent and all of them, there with
fixture agents."""
import fcntl
import os
from pathlib import Path
import pty
import re
import select
import struct
import subprocess
import sys
import tempfile
import termios
import time

import owned_worker
from fixtures import build  # noqa: E402

ROOT = Path(__file__).resolve().parents[1]
BINARY = build.BIN / 'vendetta'


def wait_for(predicate, description, timeout=15):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if value := predicate():
            return value
        time.sleep(0.1)
    raise AssertionError(description() if callable(description) else description)


def desktop_key(tmux, env, config):
    """A desktop-wide key in a terminal that runs tmux, with no host of its own,
    opens tmux's popup on that terminal's client."""
    master, slave = pty.openpty()
    fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack('HHHH', 40, 140, 0, 0))

    def terminal():
        os.setsid()
        fcntl.ioctl(0, termios.TIOCSCTTY, 0)

    client = subprocess.Popen([*tmux, 'attach-session', '-t', 'keys'], stdin=slave, stdout=slave,
                              stderr=slave, env=env, preexec_fn=terminal)
    pressed = None
    wire = bytearray()

    def drawn():
        while select.select([master], [], [], 0.1)[0]:
            try:
                wire.extend(os.read(master, 65536))
            except OSError:
                break
        return b'VENDETTA' in wire

    try:
        wait_for(lambda: subprocess.run([*tmux, 'list-clients'], env=env, capture_output=True,
                                        text=True).stdout.strip(), 'The client did not attach')
        # This process stands for the terminal's desktop window. tmux's popup
        # returns once it closes.
        pressed = subprocess.Popen([str(BINARY), '--config', str(config), 'shortcut', 'chooser',
                                    '--key', 'alt+s', '--window', str(os.getpid())], env=env)
        wait_for(drawn, 'The desktop key did not open the chooser in the tmux client')
        os.write(master, b'q')
        assert pressed.wait(timeout=15) == 0
        print('PASS a desktop-wide key in a terminal running tmux opens its popup there')
    finally:
        if pressed and pressed.poll() is None:
            pressed.kill()
        subprocess.run([*tmux, 'detach-client', '-a'], env=env, capture_output=True)
        subprocess.run([*tmux, 'detach-client'], env=env, capture_output=True)
        client.wait(timeout=10)
        os.close(master)
        os.close(slave)


# A harmless stand-in for Codex: it notes its pane and waits to be ended.
FAKE = """#!{python}
import ctypes, os, pathlib, signal
ctypes.CDLL(None).prctl(15, b'codex', 0, 0, 0)
pathlib.Path({marks!r}, 'pid-' + os.environ['TMUX_PANE']).write_text(str(os.getpid()))
while True:
    signal.pause()
"""


def layout_key(tmux, env, temp, config):
    """Alt+Z in a client: in the Agents window, zoomed lays every agent out with
    focus staying put, and laid out zooms the pane in focus, the one moved to. From
    another window it shows the Agents laid out; with no Agents, nothing moves."""
    work = temp / 'work'
    work.mkdir()
    rpc = owned_worker.Control(env, 'tmux-keys-layout')
    try:
        agents = [rpc.call('create_agent', {'provider': 'codex', 'cwd': str(work), 'project': 'keys'},
                           timeout=90)['pane'] for _ in range(3)]
    finally:
        rpc.close()
    for pane in agents:
        wait_for(lambda: (temp / 'marks' / f'pid-{pane}').exists(), f'The fixture in {pane} did not start')
    window = subprocess.check_output([*tmux, 'display-message', '-p', '-t', agents[0], '#{window_id}'],
                                     env=env, text=True).strip()
    master, slave = pty.openpty()
    fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack('HHHH', 40, 140, 0, 0))

    def terminal():
        os.setsid()
        fcntl.ioctl(0, termios.TIOCSCTTY, 0)

    client = subprocess.Popen([*tmux, 'attach-session', '-t', 'keys'], stdin=slave, stdout=slave,
                              stderr=slave, env=env, preexec_fn=terminal)
    name = os.ttyname(slave)
    wire = bytearray()

    def drain():
        while select.select([master], [], [], 0)[0]:
            try:
                wire.extend(os.read(master, 65536))
            except OSError:
                break

    def shown():
        drain()
        return subprocess.run([*tmux, 'display-message', '-p', '-c', name,
                               '#{session_name} #{window_id} #{window_zoomed_flag} #{pane_id}'],
                              env=env, capture_output=True, text=True).stdout.split()

    def press(expected, description):
        os.write(master, b'\x1bz')
        wait_for(lambda: shown() == expected, lambda: f'{description}: {shown()}')

    try:
        wait_for(lambda: name in subprocess.run([*tmux, 'list-clients', '-F', '#{client_name}'], env=env,
                                                capture_output=True, text=True).stdout.split(),
                 'The client did not attach')
        # The owner opened the first agent, zoomed, as the chooser does.
        subprocess.check_call([*tmux, 'select-pane', '-Z', '-t', agents[0], ';', 'if-shell', '-F', '-t',
                               agents[0], '#{!=:#{window_zoomed_flag},1}', f'resize-pane -Z -t {agents[0]}',
                               ';', 'switch-client', '-c', name, '-t', agents[0]], env=env)
        wait_for(lambda: shown() == ['keys', window, '1', agents[0]], 'The first agent was not zoomed')
        press(['keys', window, '0', agents[0]], 'Alt+Z did not lay the agents out on the same agent')
        # The owner moves to another agent in tmux; Alt+Z zooms that one.
        subprocess.check_call([*tmux, 'select-pane', '-t', agents[1]], env=env)
        press(['keys', window, '1', agents[1]], 'Alt+Z did not zoom the agent moved to')
        # A desktop-wide key in this terminal, as the shortcuts plugin runs it.
        subprocess.run([str(BINARY), '--config', str(config), 'shortcut', 'layout', '--key', 'alt+z',
                        '--window', str(os.getpid())], env=env, check=True, timeout=30)
        wait_for(lambda: shown() == ['keys', window, '0', agents[1]],
                 lambda: f'vendetta:layout did not lay the agents out again: {shown()}')
        press(['keys', window, '1', agents[1]], 'Alt+Z did not zoom the same agent again')
        print('PASS Alt+Z and vendetta:layout toggle the Agents window between the agent in focus and all of them')
        # The zoomed agent exits: tmux lays out the rest itself, and Alt+Z zooms the one in focus.
        os.kill(int((temp / 'marks' / f'pid-{agents[1]}').read_text()), 15)
        wait_for(lambda: shown()[:3] == ['keys', window, '0'] and shown()[3] in (agents[0], agents[2]),
                 lambda: f'tmux did not lay out the rest when the zoomed agent exited: {shown()}')
        moved = shown()[3]
        press(['keys', window, '1', moved], 'Alt+Z did not zoom the agent tmux moved to')
        print('PASS when the zoomed agent exits, tmux lays out the rest, and Alt+Z zooms the one in focus')
        # From another window of the project, the Agents window shows laid out.
        other = subprocess.check_output([*tmux, 'new-window', '-t', 'keys:', '-P', '-F', '#{window_id}',
                                         'sleep', '600'], env=env, text=True).strip()
        subprocess.check_call([*tmux, 'switch-client', '-c', name, '-t', other], env=env)
        wait_for(lambda: shown()[1] == other, 'The client did not switch to the other window')
        press(['keys', window, '0', moved], 'Alt+Z did not show the Agents laid out from another window')
        # A project without Agents keeps its window and says so.
        subprocess.check_call([*tmux, 'new-session', '-d', '-s', 'plain', 'sleep', '600'], env=env)
        subprocess.check_call([*tmux, 'switch-client', '-c', name, '-t', '=plain'], env=env)
        wait_for(lambda: shown()[0] == 'plain', 'The client did not switch to the plain project')
        before = shown()
        wire.clear()
        os.write(master, b'\x1bz')
        wait_for(lambda: drain() or b'has no Agents yet' in wire,
                 lambda: 'No message said the project has no Agents: ' + subprocess.run(
                     [*tmux, 'display-message', '-p', '-t', '=plain:', '#{pane_mode}'], env=env,
                     capture_output=True, text=True).stdout + repr(bytes(wire[-3000:])))
        assert shown() == before, shown()
        assert b'returned 1' not in wire, bytes(wire)
        os.write(master, b'q')
        wait_for(lambda: subprocess.run([*tmux, 'display-message', '-p', '-t', '=plain:', '#{pane_in_mode}'],
                                        env=env, capture_output=True, text=True).stdout.strip() == '0',
                 'The message did not close')
        print('PASS Alt+Z shows the Agents laid out from another window, and moves nothing without them')
    finally:
        subprocess.run([*tmux, 'detach-client', '-t', name], env=env, capture_output=True)
        client.wait(timeout=10)
        os.close(master)
        os.close(slave)
        subprocess.run([*tmux, 'kill-session', '-t', '=plain'], env=env, capture_output=True)


def main():
    assert BINARY.is_file(), f'Build the test binaries first: {BINARY}'
    with tempfile.TemporaryDirectory(prefix='vt-tk-') as temporary:
        temp = Path(temporary)
        env = {key: value for key, value in os.environ.items() if key not in ('TMUX', 'TMUX_PANE')}
        env['XDG_STATE_HOME'] = str(temp / 'state')
        # The popup's chooser reads the default config path; never the owner's.
        env['XDG_CONFIG_HOME'] = str(temp / 'config')
        # Agents launched here run the stand-in, never a real provider.
        fake_bin = temp / 'bin'
        fake_bin.mkdir()
        (temp / 'marks').mkdir()
        fake = fake_bin / 'codex'
        fake.write_text(FAKE.format(python=sys.executable, marks=str(temp / 'marks')))
        fake.chmod(0o755)
        env['PATH'] = f'{fake_bin}{os.pathsep}{env["PATH"]}'
        socket = str(temp / 'tmux.sock')
        tmux = ['tmux', '-S', socket]

        def start():
            # A server just killed may still be exiting; the new one starts once it has.
            wait_for(lambda: subprocess.run(
                [*tmux, '-f', '/dev/null', 'new-session', '-d', '-s', 'keys', 'sleep', '600'],
                env=env, capture_output=True).returncode == 0
                or subprocess.run([*tmux, 'has-session', '-t', '=keys'], env=env,
                                  capture_output=True).returncode == 0,
                'The owned tmux server did not start')

        def bound(key):
            return subprocess.run([*tmux, 'list-keys', '-T', 'root', key], env=env,
                                  capture_output=True, text=True).stdout

        start()
        config = temp / 'config.toml'
        config.write_text(owned_worker.tmux_table(socket))
        keys = ('[plugins.terminal-tmux.keys]\nchooser = "alt+x"\nmaster = "alt+shift+a"\n'
                'previous = "alt+shift+d"\nagents = "alt+a"\nlayout = "alt+z"\n')
        # Program status's own hooks, which pipe new panes, go with the host;
        # the keys leave everything else as it was.
        server = lambda: '\n'.join(line for line in (
            subprocess.run([*tmux, 'show-options', '-s'], env=env, capture_output=True,
                           text=True).stdout + subprocess.run(
                [*tmux, 'show-hooks', '-g'], env=env, capture_output=True, text=True).stdout
        ).splitlines() if not re.fullmatch(r'after-(new-session|new-window|split-window)(\[112\] pipe-pane .*)?', line))
        untouched = server()
        try:
            with owned_worker.worker(BINARY, socket, config, env, temp / 'worker.log'):
                generated = Path(env['XDG_STATE_HOME']) / 'vendetta/tmux/vendetta.conf'
                wait_for(generated.exists, 'The host wrote no bindings file')
                # sleep-ok: an empty table leaves no trace to wait on; the host loads the file just after writing it.
                time.sleep(.5)
                assert 'bind-key' not in generated.read_text(), generated.read_text()
                assert not bound('M-s') and not bound('M-a'), bound('M-s') + bound('M-a')
                assert server() == untouched, f'{untouched}\n---\n{server()}'
                print('PASS with no keys table the host binds nothing and leaves the server alone')
                config.write_text(owned_worker.tmux_table(socket) + keys)
                wait_for(lambda: 'display-popup' in bound('M-x'), 'The chooser key was not bound')
                assert not bound('M-s'), bound('M-s')
                assert str(BINARY) in bound('M-x') and str(config) in bound('M-x'), bound('M-x')
                assert 'last-agent' in bound('M-D') and 'master-focus' in bound('M-A')
                assert subprocess.run([*tmux, 'show-options', '-sv', 'extended-keys'], env=env,
                                      capture_output=True, text=True).stdout.strip() == 'on'
                assert 'bind-key -n M-x ' in generated.read_text()
                print('PASS the tmux host binds its keys table in its server')
                desktop_key(tmux, env, config)
                assert 'agents-layout' in bound('M-z'), bound('M-z')
                layout_key(tmux, env, temp, config)
                config.write_text(owned_worker.tmux_table(socket)
                                  + keys.replace('alt+x', 'alt+y').replace('agents = "alt+a"', 'agents = ""'))
                wait_for(lambda: 'display-popup' in bound('M-y'), 'The changed key was not bound')
                wait_for(lambda: not bound('M-x') and not bound('M-a'), 'Keys no longer in the table stayed bound')
                print('PASS a changed or emptied key reaches tmux without a restart, and the old one is gone')
                # A table that does not parse keeps what tmux has.
                log = temp / 'worker.log'
                refused = lambda: log.read_text(errors='replace').count('vendetta-terminal-tmux: shortcuts:')
                before = refused()
                config.write_text(owned_worker.tmux_table(socket) + '[plugins.terminal-tmux.keys]\nchooser = 1\n')
                wait_for(lambda: refused() > before, 'The host did not read the bad table')
                assert 'display-popup' in bound('M-y'), bound('M-y')
                config.write_text(owned_worker.tmux_table(socket) + keys.replace('alt+x', 'alt+y'))
                subprocess.run([*tmux, 'kill-server'], env=env, capture_output=True)
                start()
                wait_for(lambda: 'display-popup' in bound('M-y') and 'select-window' in bound('M-a'),
                         'A restarted server did not get the keys again')
                print('PASS a bad table keeps the keys, and a restarted server gets them again')
        finally:
            subprocess.run([*tmux, 'kill-server'], env=env, capture_output=True)


if __name__ == '__main__':
    main()
