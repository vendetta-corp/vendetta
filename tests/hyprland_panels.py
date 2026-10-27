#!/usr/bin/env python3
"""Hyprland panel smoke: the real panel plugins under an owned worker.

The worker supervises `muxscope-hud-hyprland` and `muxscope-todo-hyprland` on
an owned state and runtime directory, tmux server, harmless fixture agents, and
a scripted Personal Hub. The panels appear on the current Hyprland desktop
without taking the keyboard; the test reads their layer geometry from Hyprland
and never changes focus. Layers already on the desktop, such as the user's own
panels, are told apart by address. Each panel also saves a picture of its card,
kept with --snapshots.

Run: python3 tests/hyprland_panels.py [--binary target/release/muxscope] [--snapshots DIR]
"""
import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import time

import owned_worker

ROOT = Path(__file__).resolve().parents[1]
HUD = 'muxscope-hud'
TODO = 'muxscope-todo'

# A harmless idle "codex" whose status record says idle.
AGENT = r'''
import ctypes, json, os, pathlib, signal, sys, time
hooks = sys.argv[1]
ctypes.CDLL(None).prctl(15, b'codex', 0, 0, 0)
pid = os.getpid()
start = pathlib.Path(f'/proc/{pid}/stat').read_text().rsplit(')', 1)[1].split()[19]
record = dict(provider='codex', pid=pid, process_start=start, session_id=f'panels-{pid}',
              state='idle', detail='Fixture ready', updated_ms=int(time.time() * 1000))
path = pathlib.Path(hooks) / f'{pid}.json'
path.with_suffix('.tmp').write_text(json.dumps(record))
path.with_suffix('.tmp').replace(path)
while True:
    signal.pause()
'''

# The hub's snapshot operation, answered from a tasks file.
HUB = r'''#!/usr/bin/env python3
import json, sys
sys.stdin.read()
if sys.argv[-1] != 'snapshot':
    print(json.dumps({'error': 'unsupported in this fixture'}))
    sys.exit(0)
tasks = json.loads(open(sys.argv[0] + '.tasks.json').read())
print(json.dumps({'complete': True, 'timezone': 'UTC', 'pending': [],
                  'project_names': {'muxscope': 'Muxscope'}, 'tasks': tasks}))
'''

TASKS = [
    {'id': '1', 'hash': 'a', 'title': 'Send the invoice', 'status': 'open', 'priority': 'urgent',
     'deadline': {'date': '2020-01-02', 'zone': 'UTC'}, 'project_ids': []},
    {'id': '2', 'hash': 'b', 'title': 'Review the Hyprland panels', 'status': 'in_progress',
     'project_ids': ['muxscope']},
    {'id': '3', 'hash': 'c', 'title': 'Archived', 'status': 'done', 'project_ids': []},
]


def wait_for(predicate, message, timeout=20):
    deadline = time.time() + timeout
    while time.time() < deadline:
        value = predicate()
        if value:
            return value
        time.sleep(0.1)
    raise AssertionError(message() if callable(message) else message)


def hyprctl(*arguments):
    return json.loads(subprocess.run(['hyprctl', '-j', *arguments], check=True,
                                     capture_output=True, text=True).stdout)


def layers(namespace):
    """Every layer named `namespace`, by address, with its monitor."""
    return {layer['address']: {**layer, 'monitor': monitor}
            for monitor, value in hyprctl('layers').items()
            for level in value['levels'].values()
            for layer in level if layer['namespace'] == namespace}


def mine(namespace, before):
    """The one new layer named `namespace`; a remap briefly shows two."""
    found = {address: layer for address, layer in layers(namespace).items() if address not in before}
    return next(iter(found.values())) if len(found) == 1 else None


def settled(namespace, before):
    """The layer once its place and size held still for half a second."""
    first = mine(namespace, before)
    time.sleep(0.5)
    second = mine(namespace, before)
    keys = ('monitor', 'x', 'y', 'w', 'h')
    return second if first and second and all(first[k] == second[k] for k in keys) else None


class Owned:
    def __init__(self, root, owned_runtime):
        self.root = root
        runtime = os.environ.get('XDG_RUNTIME_DIR', f'/run/user/{os.getuid()}')
        display = os.environ.get('WAYLAND_DISPLAY', '')
        assert display and Path(runtime, display).exists(), 'Run inside a Hyprland session'
        for name in ('state/muxscope', 'config/muxscope', 'cache', 'vault', 'snapshots'):
            (root / name).mkdir(parents=True, mode=0o700)
        # The desktop's sockets, reached from an owned runtime directory that
        # keeps the worker's control socket and the panels' state apart. Its
        # path stays short: Hyprland's socket paths must fit in 108 bytes.
        (owned_runtime / 'hypr').symlink_to(Path(runtime, 'hypr'))
        self.socket = str(root / 'tmux.sock')
        hub = root / 'hub.py'
        hub.write_text(HUB)
        hub.chmod(0o700)
        Path(f'{hub}.tasks.json').write_text(json.dumps(TASKS))
        self.config = root / 'config/muxscope/config.toml'
        self.config.write_text(f'''
icons = "text"
[master]
socket = {json.dumps(self.socket)}
project = "panels-master"

[personal_hub]
enabled = true
executable = {json.dumps(str(hub))}
vault = {json.dumps(str(root / 'vault'))}

[plugins.hud-hyprland]
[plugins.todo-hyprland]
''')
        (root / 'agent.py').write_text(AGENT)
        self.env = {**os.environ, 'XDG_STATE_HOME': str(root / 'state'),
                    'XDG_CONFIG_HOME': str(root / 'config'), 'XDG_CACHE_HOME': str(root / 'cache'),
                    'XDG_RUNTIME_DIR': str(owned_runtime),
                    'WAYLAND_DISPLAY': str(Path(runtime, display)),
                    'MUXSCOPE_PANEL_SNAPSHOTS': str(root / 'snapshots')}
        for key in ('MUXSCOPE_CONFIG', 'MUXSCOPE_CONTROL_SOCKET', 'TMUX', 'TMUX_PANE'):
            self.env.pop(key, None)
        self.tmux = ['tmux', '-S', self.socket]

    def agent(self, session):
        subprocess.run(self.tmux + ['new-session', '-d', '-s', session, sys.executable,
                                    str(self.root / 'agent.py'), str(self.root / 'state/muxscope')],
                       env=self.env, check=True)

    def agents(self, binary):
        """The projects of the agents the owned worker lists, through `muxscope mcp`."""
        requests = [
            {'jsonrpc': '2.0', 'id': 1, 'method': 'initialize', 'params': {
                'protocolVersion': '2025-11-25', 'capabilities': {},
                'clientInfo': {'name': 'muxscope-panels-test', 'version': '1'}}},
            {'jsonrpc': '2.0', 'method': 'notifications/initialized'},
            {'jsonrpc': '2.0', 'id': 2, 'method': 'tools/call',
             'params': {'name': 'list_agents', 'arguments': {}}},
        ]
        result = subprocess.run([str(binary), '--socket', self.socket, '--config', str(self.config), 'mcp'],
                                input=''.join(json.dumps(request) + '\n' for request in requests),
                                env=self.env, capture_output=True, text=True, timeout=20)
        for line in result.stdout.splitlines():
            message = json.loads(line)
            if message.get('id') == 2:
                return {agent['project'] for agent in message['result']['structuredContent']['agents']}
        raise AssertionError(f'list_agents did not answer: {result.stderr[-2000:]}')


def smoke(owned, binary):
    before = {HUD: set(layers(HUD)), TODO: set(layers(TODO))}
    # Another HUD on the desktop, such as the user's, can also hold the to-do panel down.
    alone = not before[HUD]
    hud_cli = binary.with_name('muxscope-hud-hyprland')
    owned.agent('first')
    with owned_worker.worker(binary, owned.socket, owned.config, owned.env, owned.root / 'worker.log'):
        report = lambda message: lambda: f'{message}\n{(owned.root / "worker.log").read_text()[-3000:]}'
        hud = wait_for(lambda: settled(HUD, before[HUD]), report('The HUD did not map a layer'))
        monitor = next(m for m in hyprctl('monitors') if m['name'] == hud['monitor'])
        right = monitor['x'] + monitor['width'] / monitor['scale']
        assert 0 <= right - (hud['x'] + hud['w']) <= 24, (hud, monitor)
        usable = monitor['y'] + monitor['reserved'][1]
        assert 0 <= hud['y'] - usable <= 24, (hud, monitor)
        print('PASS the HUD maps a top-right layer below any bar')

        wait_for(lambda: owned.agents(binary) == {'first'}, 'The worker did not list the fixture agent')
        one = wait_for(lambda: settled(HUD, before[HUD]), report('The HUD did not settle'))
        owned.agent('second')
        wait_for(lambda: owned.agents(binary) == {'first', 'second'}, 'The worker did not list the second agent')
        two = wait_for(lambda: (layer := settled(HUD, before[HUD])) and layer['h'] > one['h'] and layer,
                       report(f'The HUD did not grow for a second agent from {one}'))
        print('PASS the HUD lists the worker\'s agents and follows changes')

        todo = wait_for(lambda: (layer := settled(TODO, before[TODO]))
                        and layer['monitor'] == two['monitor'] and layer['y'] > two['y'] and layer,
                        report('The to-do panel did not map below the HUD'))
        assert abs((todo['x'] + todo['w']) - (two['x'] + two['w'])) <= 2, (todo, two)
        # The cards' transparent shadow room may overlap; the cards themselves do not.
        bottom = two['y'] + two['h']
        assert bottom - 40 <= todo['y'] <= bottom + 24 or not alone, (todo, two)
        assert todo['h'] > 100, 'The to-do panel shows no tasks'
        assert two['w'] == todo['w'], (two, todo)
        print('PASS the to-do panel lists the hub\'s tasks under the HUD, right-aligned')

        # A long title ellipsizes instead of widening the panel.
        subprocess.run(owned.tmux + ['select-pane', '-t', 'first', '-T', 'A very long agent title ' * 8],
                       env=owned.env, check=True)
        time.sleep(1.5)
        wide = wait_for(lambda: settled(HUD, before[HUD]), 'The HUD did not settle after the title changed')
        assert wide['w'] == two['w'], (wide, two)
        print('PASS long titles keep the configured width')

        subprocess.run([str(hud_cli), 'minimize'], env=owned.env, check=True)
        small = wait_for(lambda: (layer := settled(HUD, before[HUD])) and layer['h'] < one['h'] and layer,
                         'Minimizing did not shrink the HUD to its header')
        assert small['w'] < two['w'], 'A minimized HUD kept its full width'
        if alone:
            wait_for(lambda: (layer := settled(TODO, before[TODO])) and layer['y'] < todo['y'],
                     'The to-do panel did not move up under the minimized HUD')
        subprocess.run([str(hud_cli), 'toggle'], env=owned.env, check=True)
        wait_for(lambda: (layer := settled(HUD, before[HUD])) and layer['h'] == two['h'],
                 'Restoring did not bring the agents back')
        if alone:
            wait_for(lambda: (layer := settled(TODO, before[TODO])) and layer['y'] == todo['y'],
                     'The to-do panel did not move back down')
        print('PASS minimize, restore, and toggle from a command, with the to-do panel following')

        pictures = [owned.root / 'snapshots' / f'{name}.png' for name in (HUD, TODO)]
        wait_for(lambda: all(picture.exists() and picture.stat().st_size > 1000 for picture in pictures),
                 'The panels did not save pictures of their cards')
        time.sleep(1)
    for namespace in (HUD, TODO):
        wait_for(lambda: mine(namespace, before[namespace]) is None, f'{namespace} stayed after the worker stopped')
    print('PASS the panels close with the worker')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--binary', type=Path, default=ROOT / 'target/release/muxscope')
    parser.add_argument('--snapshots', type=Path, help='Keep the panels\' pictures here')
    args = parser.parse_args()
    binary = args.binary.resolve()
    for plugin in ('muxscope-hud-hyprland', 'muxscope-todo-hyprland'):
        assert binary.with_name(plugin).exists(), f'Build {plugin} first'
    with tempfile.TemporaryDirectory(prefix='muxscope-panels-') as directory, \
            tempfile.TemporaryDirectory(prefix='mxp-', dir='/tmp') as runtime:
        owned = Owned(Path(directory), Path(runtime))
        try:
            smoke(owned, binary)
            if args.snapshots:
                args.snapshots.mkdir(parents=True, exist_ok=True)
                for picture in (owned.root / 'snapshots').glob('*.png'):
                    shutil.copy(picture, args.snapshots / picture.name)
        finally:
            # Before the directory, and the server's socket, are removed.
            subprocess.run(owned.tmux + ['kill-server'], capture_output=True)
    print('hyprland panel smoke passed')


if __name__ == '__main__':
    sys.exit(main())
