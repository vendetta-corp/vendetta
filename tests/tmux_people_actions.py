#!/usr/bin/env python3
"""The chooser's People actions, on an owned worker and tmux only.

The admin (the test's login name) runs an owned worker on an owned tmux server
whose chooser runs in an owned client. People's actions go through that worker
as the apps' do: `people add` runs for real with only `systemctl` and
`tailscale` stood in (tests/people.py), so the person gets a worker of their own.

Checks: a adds a person, follows the setup to the Connect card with its QR
code, and they come online; a renames them; Sharing turns Git
off in the admin's sharing store, and on again is refused (this host has no Git
to share), the switch flipping back with the worker's sentence; Connect shows
an address and code; Remove asks for the name, then removes them. Nothing of the user's is touched.

Usage: tests/tmux_people_actions.py [--binary target/itest/vendetta] [--keep]
"""
import argparse
import fcntl
import os
from pathlib import Path
import pty
import re
import select
import shutil
import struct
import subprocess
import sys
import tempfile
import termios
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
import owned_worker  # noqa: E402
from fixtures import pane_input  # noqa: E402
from people import People, free_port, short_runtime  # noqa: E402
from fixtures import build  # noqa: E402


def wait(predicate, what, timeout=60, every=.1):
    deadline = time.monotonic() + timeout
    while True:
        value = predicate()
        if value:
            return value
        assert time.monotonic() < deadline, f'Timed out: {what}'
        time.sleep(every)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--binary', type=Path, default=build.BIN / 'vendetta')
    parser.add_argument('--keep', action='store_true', help='keep the scratch folder')
    options = parser.parse_args()
    binary = options.binary.resolve()
    assert binary.is_file(), f'Build the test binaries first: {binary}'
    scratch = Path(tempfile.mkdtemp(prefix='vt-tpa-', dir=os.environ.get('VENDETTA_TEST_TMP')))
    runtime_dir = short_runtime('mxa-')
    env = dict(os.environ, TERM='xterm-256color')
    for variable in ('TMUX', 'TMUX_PANE', 'VENDETTA_CONTROL_SOCKET', 'VENDETTA_CONFIG', 'NO_COLOR'):
        env.pop(variable, None)
    env.update(XDG_STATE_HOME=str(scratch / 'state'), XDG_CONFIG_HOME=str(scratch / 'config'),
               XDG_RUNTIME_DIR=str(runtime_dir))
    (scratch / 'state/vendetta').mkdir(parents=True, mode=0o700)
    (scratch / 'state').chmod(0o700)
    tmux_socket = runtime_dir / 'tmux.sock'
    config = scratch / 'config.toml'
    port = free_port()
    # The app endpoint's address is the host new people's addresses use.
    config.write_text(owned_worker.tmux_table(tmux_socket)
                      + f'[plugins.app]\nlisten = "127.0.0.1:{port}"\n'
                      f'public_url = "wss://test.ts.net:{port}/v1"\n')
    chooser_config = scratch / 'chooser.toml'
    chooser_config.write_text('tui.view = "all"\nicons = "text"\ntui.refresh_ms = 250\n' + owned_worker.TREE_LAYOUT)
    people = People(scratch, binary, env, config)
    client = None
    master, slave = pty.openpty()
    fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack('HHHH', 45, 160, 0, 0))
    state = {'chooser': None}

    def tmux(*args, check=True):
        result = subprocess.run(['tmux', '-S', str(tmux_socket), *args], env=env, capture_output=True,
                                text=True)
        if check:
            assert result.returncode == 0, (args, result.stderr)
        return result.stdout.strip()

    def drain():
        while select.select([master], [], [], 0)[0]:
            try:
                os.read(master, 65536)
            except OSError:
                break

    def screen():
        drain()
        return tmux('capture-pane', '-p', '-t', state['chooser'], check=False).replace('\xa0', ' ')

    def shown(predicate, what, timeout=30):
        try:
            return wait(lambda: predicate(screen()), what, timeout=timeout)
        except AssertionError:
            raise AssertionError(f'{what}\n{screen()}\nworker log:\n'
                                 + (scratch / 'worker.log').read_text(errors='replace')[-3000:])

    def press(*keys):
        tmux('send-keys', '-t', state['chooser'], *keys)
        pane_input.read_by(tmux, state['chooser'])
        drain()

    def typed(text):
        tmux('send-keys', '-t', state['chooser'], '-l', text)
        pane_input.read_by(tmux, state['chooser'])

    def selected(s, text):
        return any(line.startswith('│ ›') and text in line for line in s.splitlines())

    def select_person(text):
        for _ in range(6):
            if selected(screen(), text):
                return
            press('Down')
            try:
                wait(lambda: selected(screen(), text), f'{text} selected', timeout=2)
                return
            except AssertionError:
                pass
        raise AssertionError(f'{text} never selected\n{screen()}')

    def stored(predicate, what):
        try:
            wait(predicate, what, timeout=30)
        except AssertionError:
            raise AssertionError(f'{what}\n{people.store()}\n{screen()}\nworker log:\n'
                                 + (scratch / 'worker.log').read_text(errors='replace')[-3000:])

    def sharing_of(name):
        return {entry['what'] for entry in people.store()['entries'] if entry['to'] == f'person:{name}'}

    try:
        tmux('-f', '/dev/null', 'new-session', '-d', '-s', 'home', '-n', 'home', '-x', '160', '-y', '45',
             'sleep 3600')

        def controlling_terminal():
            os.setsid()
            fcntl.ioctl(slave, termios.TIOCSCTTY, 0)

        client = subprocess.Popen(['tmux', '-S', str(tmux_socket), 'attach-session', '-t', 'home'],
                                  stdin=slave, stdout=slave, stderr=slave, env=env,
                                  preexec_fn=controlling_terminal)
        client_name = wait(lambda: tmux('list-clients', '-F', '#{client_name}'), 'the test client')

        with owned_worker.worker(binary, tmux_socket, config, env, scratch / 'worker.log'):
            control = owned_worker.Control(env)
            wait(lambda: control.call('app_address')['url'] == f'wss://test.ts.net:{port}/v1',
                 'the app address from the messaging endpoint')
            command = ['env', f'XDG_STATE_HOME={env["XDG_STATE_HOME"]}', f'XDG_RUNTIME_DIR={runtime_dir}',
                       str(binary.with_name('vendetta-tui')), '--socket', str(tmux_socket),
                       '--client', client_name, '--config', str(chooser_config)]
            state['chooser'] = tmux('new-window', '-P', '-F', '#{pane_id}', '-t', 'home:', '-n', 'chooser',
                                    *command)
            tmux('switch-client', '-c', client_name, '-t', state['chooser'])
            shown(lambda s: 'VENDETTA' in s, 'the chooser to open')
            press('U')
            shown(lambda s: 'Everyone' in s and 'actions' in s, 'U to open People')

            # Add: a, n, their name; the worker runs `people add`.
            press('a')
            shown(lambda s: 'Add person' in s, 'a to list Add person')
            press('n')
            shown(lambda s: 'Their name, as you call them' in s, 'the Add prompt')
            typed('Ana')
            press('Enter')
            shown(lambda s: 'Setting up Ana' in s, 'the Add notice')
            wait(lambda: any(p['name'] == 'ana' for p in control.call('people_overview')['people']),
                 'the worker to list ana', timeout=180)
            people.wait_running('ana', timeout=120)
            # Done, the add's Connect card opens on its own, with a QR code.
            shown(lambda s: 'Connect Ana' in s and 'Code' in s and '▀' in s and 'c copy address' in s,
                  'the Connect card at the end of the add', timeout=120)
            press('Escape')
            shown(lambda s: 'Code' not in s, 'Esc to close the Connect card')
            shown(lambda s: 'Ana' in s and '●' in s, 'Ana online in People', timeout=60)
            assert sharing_of('ana') >= {'claude', 'git', 'voice'}, people.store()
            print('PASS a, n adds a person through the worker, follows the setup to the Connect card and its QR code; '
                  'they come online with Claude, Git, and Voice')

            # Rename.
            select_person('Ana')
            press('a')
            shown(lambda s: 'Rename…' in s and 'Remove Ana…' in s, "Ana's actions")
            press('r')
            shown(lambda s: 'Rename Ana' in s, 'the Rename prompt')
            press('C-u')
            typed('Ana B')
            press('Enter')
            shown(lambda s: 'Ana is now Ana B' in s, 'the Rename notice')
            wait(lambda: control.call('people_overview')['people'][0]['display_name'] == 'Ana B',
                 'the worker to keep the new name')
            print('PASS a, r renames them through the worker')

            # Sharing: Git off; on again is refused, as this host has no Git
            # to share, and the switch flips back with the worker's sentence.
            def git_line(s):
                found = re.search(r'\bg ([●○]) Git\b', s)
                return f'{found.group(1)} Git' if found else ''
            select_person('Ana B')
            press('a')
            shown(lambda s: 'Sharing…' in s, "Ana B's actions")
            press('e')
            shown(lambda s: 'Sharing · Ana B' in s and '● Git' in git_line(s), "Ana B's Sharing menu, Git on")
            press('g')
            stored(lambda: 'git' not in sharing_of('ana'), 'Git off in the sharing store')
            shown(lambda s: 'Sharing · Ana B' in s and '● Git' not in git_line(s), 'Git off in the menu')
            press('g')
            shown(lambda s: 'Git is not yours to share now' in s and 'sharing_unknown' not in s,
                  "the worker's refusal, as a sentence")
            shown(lambda s: '● Git' not in git_line(s), 'Git back off in the menu')
            assert 'git' not in sharing_of('ana'), people.store()
            press('Escape')
            shown(lambda s: 'Sharing · Ana B' not in s and 'Everyone' in s, 'Esc to close Sharing')
            print("PASS Sharing turns Git off in the admin's store; a refused switch flips back and says why")

            # Connect.
            select_person('Ana B')
            press('a')
            shown(lambda s: 'Connect a device' in s, "Ana B's actions")
            press('c')
            shown(lambda s: 'Code' in s and 'Address' in s and 'test.ts.net' in s and '▀' in s,
                  'the Connect card', timeout=60)
            press('Escape')
            shown(lambda s: 'Code' not in s, 'Esc to close the Connect card')
            print('PASS a, c shows an address and a code to connect a device')

            # Remove: the plan, a wrong name refused, then their name.
            root = people.root('ana')
            select_person('Ana B')
            press('a')
            shown(lambda s: 'Remove Ana B…' in s, "Ana B's actions")
            press('x')
            shown(lambda s: 'Remove Ana B?' in s and 'Type Ana B to remove them.' in s, 'the Remove plan',
                  timeout=60)
            typed('Bob')
            press('Enter')
            shown(lambda s: 'Type Ana B to remove them.' in s, 'a wrong name refused')
            assert root.exists(), 'removed on a wrong name'
            press('C-u')
            typed('Ana B')
            press('Enter')
            shown(lambda s: 'Removing Ana B' in s or 'Working…' in s, 'the Remove notice')
            wait(lambda: not control.call('people_overview')['people'], 'the worker to remove ana', timeout=120)
            wait(lambda: not root.exists(), "ana's folder to go", timeout=60)
            shown(lambda s: '● Ana B' not in s and 'PEOPLE' not in s, 'People without Ana B')
            print('PASS a, x shows the plan, refuses a wrong name, and removes them with theirs')
            press('C-c')
            control.close()
    finally:
        if client:
            client.terminate()
        people.stop()
        subprocess.run(['tmux', '-S', str(tmux_socket), 'kill-server'], env=env, capture_output=True)
        shutil.rmtree(runtime_dir, ignore_errors=True)
        if not options.keep:
            shutil.rmtree(scratch, ignore_errors=True)


if __name__ == '__main__':
    main()
