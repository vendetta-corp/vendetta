#!/usr/bin/env python3
"""The tmux host keeps [plugins.host-tmux.keys] bound in its server: from the start,
after the table changes, and after the server restarts, on an owned server."""
import fcntl
import os
from pathlib import Path
import pty
import select
import struct
import subprocess
import tempfile
import termios
import time

import owned_worker

ROOT = Path(__file__).resolve().parents[1]
BINARY = ROOT / 'target/release/muxscope'


def wait_for(predicate, description, timeout=15):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if value := predicate():
            return value
        time.sleep(0.1)
    raise AssertionError(description)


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
        return b'MUXSCOPE' in wire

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


def main():
    assert BINARY.is_file(), f'Build the release binaries first: {BINARY}'
    with tempfile.TemporaryDirectory(prefix='muxscope-tmux-keys-') as temporary:
        temp = Path(temporary)
        env = {key: value for key, value in os.environ.items() if key not in ('TMUX', 'TMUX_PANE')}
        env['XDG_STATE_HOME'] = str(temp / 'state')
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
        config.write_text(owned_worker.tmux_table(socket) + '[plugins.host-tmux.keys]\nchooser = "alt+x"\n')
        try:
            with owned_worker.worker(BINARY, socket, config, env, temp / 'worker.log'):
                wait_for(lambda: 'display-popup' in bound('M-x'), 'The chooser key was not bound')
                assert not bound('M-s'), bound('M-s')
                assert str(BINARY) in bound('M-x') and str(config) in bound('M-x'), bound('M-x')
                assert 'last-agent' in bound('M-D') and 'master-focus' in bound('M-A')
                assert subprocess.run([*tmux, 'show-options', '-sv', 'extended-keys'], env=env,
                                      capture_output=True, text=True).stdout.strip() == 'on'
                generated = Path(env['XDG_STATE_HOME']) / 'muxscope/tmux/muxscope.conf'
                assert 'bind-key -n M-x ' in generated.read_text()
                print('PASS the tmux host binds its keys table in its server')
                desktop_key(tmux, env, config)
                config.write_text(owned_worker.tmux_table(socket)
                                  + '[plugins.host-tmux.keys]\nchooser = "alt+y"\nagents = ""\n')
                wait_for(lambda: 'display-popup' in bound('M-y'), 'The changed key was not bound')
                wait_for(lambda: not bound('M-x') and not bound('M-a'), 'Keys no longer in the table stayed bound')
                print('PASS a changed or emptied key reaches tmux without a restart, and the old one is gone')
                # A table that does not parse keeps what tmux has.
                config.write_text(owned_worker.tmux_table(socket) + '[plugins.host-tmux.keys]\nchooser = 1\n')
                time.sleep(2.5)
                assert 'display-popup' in bound('M-y'), bound('M-y')
                config.write_text(owned_worker.tmux_table(socket) + '[plugins.host-tmux.keys]\nchooser = "alt+y"\n')
                subprocess.run([*tmux, 'kill-server'], env=env, capture_output=True)
                start()
                wait_for(lambda: 'display-popup' in bound('M-y') and 'select-window' in bound('M-a'),
                         'A restarted server did not get the keys again')
                print('PASS a bad table keeps the keys, and a restarted server gets them again')
        finally:
            subprocess.run([*tmux, 'kill-server'], env=env, capture_output=True)


if __name__ == '__main__':
    main()
