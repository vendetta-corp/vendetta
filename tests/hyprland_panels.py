#!/usr/bin/env python3
"""Hyprland HUD smoke: the real plugin under an owned worker.

The worker supervises `vendetta-hud`, with the agents, to-do, and a
command section, on an owned state and runtime directory, tmux server, harmless
fixture agents, a scripted Personal Hub, a scripted section program, and a
scripted plugin that reports a dictation. The HUD appears on the current
Hyprland desktop without taking the keyboard; the test reads its layer geometry
from Hyprland and never changes focus. A HUD already on the desktop, such as
the user's, is told apart by address. The column's dragged place is checked
through the file a drop saves, without moving the pointer. The HUD also saves
a picture of each card, kept with --snapshots.

Run: python3 tests/hyprland_panels.py [--binary target/itest/vendetta] [--snapshots DIR]

--memory MINUTES [--renderers cairo,ngl,...] measures instead of testing: for each GSK
renderer, the HUD's memory (PSS) a minute after it settles and after MINUTES, while its
cards update.
"""
import argparse
import json
import os
from pathlib import Path
import shutil
import signal
import subprocess
import sys
import tempfile
import time

import owned_worker
from fixtures import build  # noqa: E402

ROOT = Path(__file__).resolve().parents[1]
HUD = 'vendetta-hud'

# A harmless idle "codex" whose status record says idle.
AGENT = r'''
import ctypes, json, os, pathlib, signal, sys, time
hooks = sys.argv[1]
ctypes.CDLL(None).prctl(15, b'codex', 0, 0, 0)
pid = os.getpid()
start = pathlib.Path(f'/proc/{pid}/stat').read_text().rsplit(')', 1)[1].split()[19]
path = pathlib.Path(hooks) / f'{pid}.json'
def report(state, detail):
    record = dict(provider='codex', pid=pid, process_start=start, session_id=f'panels-{pid}',
                  state=state, detail=detail, updated_ms=int(time.time() * 1000))
    path.with_suffix('.tmp').write_text(json.dumps(record))
    path.with_suffix('.tmp').replace(path)
report('idle', 'Fixture ready')
# SIGUSR1 asks for an approval, which the worker alerts about.
signal.signal(signal.SIGUSR1, lambda *_: report('approval', 'Permission: exec_command'))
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
                  'project_names': {'vendetta': 'Vendetta'}, 'tasks': tasks}))
'''

# A command section: as many rows as its state file says.
SECTION = r'''
import json, os, pathlib, sys
state = pathlib.Path(sys.argv[1])
(state / 'name').write_text(os.environ['VENDETTA_HUD_SECTION'])
rows = int((state / 'rows').read_text())
print(json.dumps({'icon': '◆', 'summary': [{'text': f'{rows} jobs', 'color': 'primary'}],
                  'rows': [{'icons': [{'text': '●', 'color': '#a6e3a1'}], 'text': f'job {n}',
                            'detail': 'passed', 'command': ['true']} for n in range(rows)]}), flush=True)
'''

# A supervised plugin that reports the dictation its state file names, as the
# dictation plugin does, with a moving level while it listens.
DICTATION = r'''
import json, os, pathlib, select, socket, sys
state = pathlib.Path(sys.argv[1])
connection = socket.socket(socket.AF_UNIX)
connection.connect(os.environ['VENDETTA_CONTROL_SOCKET'])
stream = connection.makefile('rw')
calls = 0
def call(method, params):
    global calls
    calls += 1
    stream.write(json.dumps({'type': 'request', 'id': calls, 'method': method, 'params': params}) + '\n')
    stream.flush()
    frame = json.loads(stream.readline())
    assert frame.get('error') is None, frame
call('hello', {'plugin': 'dictation', 'protocol': 1})
reported, recording = None, 0
# The worker's pipe on stdin ends with the worker.
while not select.select([sys.stdin], [], [], 0.1)[0] or sys.stdin.read(1):
    phase = state.read_text().strip() if state.exists() else ''
    if phase == 'listening':
        recording += 100
        call('report_dictation', {'state': {'phase': 'listening', 'recording_ms': recording,
                                            'input_level': (recording // 100 * 137) % 900,
                                            'message': None}})
    elif phase and phase != reported:
        # A phase alone, or a whole state as JSON.
        call('report_dictation', {'state': json.loads(phase) if phase.startswith('{') else {'phase': phase}})
        # The worker took it, and offers it to the HUD.
        (state.parent / 'reported').write_text(phase)
    reported = phase
'''

TASKS = [
    {'id': '1', 'hash': 'a', 'title': 'Send the invoice', 'status': 'open', 'priority': 'urgent',
     'deadline': {'date': '2020-01-02', 'zone': 'UTC'}, 'project_ids': []},
    {'id': '2', 'hash': 'b', 'title': 'Review the Hyprland panels', 'status': 'in_progress',
     'project_ids': ['vendetta']},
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
    """Every live layer named `namespace`, by address, with its monitor. A
    closed layer stays listed, without a client, until its fade-out ends,
    which never happens while the monitors sleep."""
    return {layer['address']: {**layer, 'monitor': monitor}
            for monitor, value in hyprctl('layers').items()
            for level in value['levels'].values()
            for layer in level if layer['namespace'] == namespace and layer['pid'] > 0}


def fullscreen(monitor):
    """Whether a window is fullscreen on what `monitor` shows now, its open special
    workspace included, by name: newer Hyprlands give only numbered workspaces an id.
    A maximized window (mode 1) leaves the HUD's layer drawn."""
    shown = {monitor[key]['name'] for key in ('activeWorkspace', 'specialWorkspace')} - {''}
    return any(client['workspace']['name'] in shown and client['fullscreen'] >= 2
               for client in hyprctl('clients'))


NAMES = ('agents', 'todo', 'builds')


def settled(before, count=len(NAMES)):
    """The HUD's cards by layer address, once all `count` held their place
    and size for half a second; a remap briefly shows more."""
    def now():
        return {address: layer for address, layer in layers(HUD).items() if address not in before}
    first = now()
    time.sleep(0.5)  # sleep-ok: the cards hold their place for half a second
    second = now()
    keys = ('monitor', 'x', 'y', 'w', 'h')
    if len(second) == count and first.keys() == second.keys() and all(
            first[address][key] == second[address][key] for address in second for key in keys):
        return second
    return None


class Owned:
    def __init__(self, root, owned_runtime):
        self.root = root
        runtime = os.environ.get('XDG_RUNTIME_DIR', f'/run/user/{os.getuid()}')
        display = os.environ.get('WAYLAND_DISPLAY', '')
        assert display and Path(runtime, display).exists(), 'Run inside a Hyprland session'
        for name in ('state/vendetta', 'config/vendetta', 'cache', 'vault', 'snapshots', 'section',
                     'dictation'):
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
        (root / 'section.py').write_text(SECTION)
        (root / 'section/rows').write_text('1')
        (root / 'dictation.py').write_text(DICTATION)
        self.config = root / 'config/vendetta/config.toml'
        self.config.write_text(f'''
icons = "text"
[plugins.terminal-tmux]
socket = {json.dumps(self.socket)}

[plugins.personal-hub]
executable = {json.dumps(str(hub))}
vault = {json.dumps(str(root / 'vault'))}

[[plugins.hud.sections]]
type = "agents"
[[plugins.hud.sections]]
type = "todo"
[[plugins.hud.sections]]
type = "command"
name = "builds"
command = ["python3", {json.dumps(str(root / 'section.py'))}, {json.dumps(str(root / 'section'))}]
interval_seconds = 1

[plugins.fake-dictation]
command = ["python3", {json.dumps(str(root / 'dictation.py'))}, {json.dumps(str(root / 'dictation/phase'))}]
''')
        (root / 'agent.py').write_text(AGENT)
        self.env = {**os.environ, 'XDG_STATE_HOME': str(root / 'state'),
                    'XDG_CONFIG_HOME': str(root / 'config'), 'XDG_CACHE_HOME': str(root / 'cache'),
                    'XDG_RUNTIME_DIR': str(owned_runtime),
                    'VENDETTA_PANEL_SNAPSHOTS': str(root / 'snapshots')}
        # Like a worker started with the session, before the desktop: the HUD
        # finds the live desktop's display itself.
        for key in ('VENDETTA_CONFIG', 'VENDETTA_CONTROL_SOCKET', 'TMUX', 'TMUX_PANE',
                    'WAYLAND_DISPLAY', 'HYPRLAND_INSTANCE_SIGNATURE'):
            self.env.pop(key, None)
        self.tmux = ['tmux', '-S', self.socket]

    def agent(self, session):
        subprocess.run(self.tmux + ['new-session', '-d', '-s', session, sys.executable,
                                    str(self.root / 'agent.py'), str(self.root / 'state/vendetta')],
                       env=self.env, check=True)

    def agents(self, binary):
        """The projects of the agents the owned worker lists, through `vendetta agent list`."""
        result = subprocess.run([str(binary), 'agent', 'list'], env=self.env, capture_output=True,
                                text=True, timeout=20)
        assert result.returncode == 0, f'vendetta agent list failed: {result.stderr[-2000:]}'
        return {agent['project'] for agent in json.loads(result.stdout)['agents']}


def smoke(owned, binary):
    before = set(layers(HUD))
    hud_cli = binary.with_name('vendetta-hud')
    run = lambda *arguments: subprocess.run([str(hud_cli), *arguments], env=owned.env, check=True)
    owned.agent('first')
    with owned_worker.worker(binary, owned.socket, owned.config, owned.env, owned.root / 'worker.log'):
        report = lambda message: lambda: f'{message}\n{(owned.root / "worker.log").read_text()[-3000:]}'
        found = wait_for(lambda: settled(before), report('The HUD did not map a layer per section'))
        # Stacked in the configured order, so each layer's address names its card.
        address = dict(zip(NAMES, sorted(found, key=lambda address: found[address]['y'])))

        def cards(check=lambda cards: True):
            """Each card's layer by name, once settled and `check` holds."""
            now = settled(before)
            named = now and {name: now[address[name]] for name in NAMES}
            return named and check(named) and named

        stacked = cards()
        monitor = next(m for m in hyprctl('monitors') if m['name'] == stacked['agents']['monitor'])
        right = monitor['x'] + monitor['width'] / monitor['scale']
        usable = monitor['y'] + monitor['reserved'][1]
        for card in stacked.values():
            assert 0 <= right - (card['x'] + card['w']) <= 24, (card, monitor)
        assert 0 <= stacked['agents']['y'] - usable <= 24, (stacked, monitor)
        for upper, lower in zip(NAMES, NAMES[1:]):
            # Each layer's transparent room for its shadow overlaps the next.
            bottom = stacked[upper]['y'] + stacked[upper]['h']
            assert bottom - 48 <= stacked[lower]['y'] <= bottom, stacked
        print('PASS the HUD maps a top-right stack of cards below any bar')

        wait_for(lambda: owned.agents(binary) == {'first'}, 'The worker did not list the fixture agent')
        one = wait_for(cards, report('The HUD did not settle'))
        owned.agent('second')
        wait_for(lambda: owned.agents(binary) == {'first', 'second'}, 'The worker did not list the second agent')
        two = wait_for(lambda: cards(lambda now: now['agents']['h'] > one['agents']['h']
                                     and now['todo']['y'] > one['todo']['y']),
                       report(f'The agents card did not grow, and push the others down, from {one}'))
        assert two['todo']['h'] > 80, two
        print('PASS the agents and to-do cards follow the worker and keep stacked')

        def listed():
            result = subprocess.run([str(binary), 'agent', 'list'], env=owned.env, capture_output=True,
                                    text=True, timeout=20)
            return {agent['project']: agent for agent in json.loads(result.stdout)['agents']}

        # A long title ellipsizes instead of widening the card. The HUD rereads
        # the worker's agents within 200 ms of a change, inside settling's half second.
        subprocess.run(owned.tmux + ['select-pane', '-t', 'first', '-T', 'A very long agent title ' * 8],
                       env=owned.env, check=True)
        wait_for(lambda: 'A very long agent title' in listed()['first']['title'],
                 'The worker did not list the new title')
        wide = wait_for(cards, 'The HUD did not settle after the title changed')
        assert (wide['agents']['w'], wide['agents']['h']) == (two['agents']['w'], two['agents']['h']), (wide, two)
        print('PASS long titles keep the configured width')

        # A team: the manager's name leads with [Manager], and the member's row names
        # its manager after its own, the longest a tag gets, still in the same width.
        keys = {project: agent['conversation_key'] for project, agent in listed().items()}
        # The manager is told by a prompt the fixture ignores; the team holds either way.
        subprocess.run([str(binary), 'agent', 'assign', keys['first'], keys['second']], env=owned.env,
                       capture_output=True, timeout=30)
        wait_for(lambda: listed()['second'].get('managers') == [keys['first']],
                 'The worker did not put the second agent in the first one\'s team')
        teamed = wait_for(cards, 'The HUD did not settle after the team formed')
        assert teamed['agents']['w'] == two['agents']['w'], (teamed, two)
        print('PASS a team\'s tags keep the configured width')

        name = owned.root / 'section/name'
        wait_for(lambda: name.exists() and name.read_text() == 'builds',
                 report('The command section did not run with its name'))
        (owned.root / 'section/rows').write_text('4')
        full = wait_for(lambda: cards(lambda now: now['builds']['h'] > wide['builds']['h']),
                        report('The command section did not show what its program printed next'))
        assert full['builds']['w'] == wide['builds']['w'], (full, wide)
        print('PASS a command section shows what its program prints and runs it again')

        run('minimize', 'agents')
        agents_small = wait_for(lambda: cards(lambda now: now['agents']['h'] < full['agents']['h']
                                              and now['todo']['y'] < full['todo']['y']),
                                'Minimizing the agents did not shrink their card and lift the rest')
        assert agents_small['todo']['w'] == full['todo']['w'], 'The to-do card lost its width'
        run('toggle')
        wait_for(lambda: cards(lambda now: all(now[name]['w'] < full[name]['w'] for name in NAMES)),
                 'Toggling did not minimize every section')
        run('toggle')
        wait_for(lambda: cards(lambda now: all((now[name]['w'], now[name]['h']) == (full[name]['w'], full[name]['h'])
                                               for name in NAMES)),
                 lambda: 'Toggling again did not restore every section: now '
                 + str({name: (card['w'], card['h']) for name, card in (cards() or {}).items()})
                 + ', expected ' + str({name: (full[name]['w'], full[name]['h']) for name in NAMES}))
        refused = subprocess.run([str(hud_cli), 'minimize', 'weather'], env=owned.env,
                                 capture_output=True, text=True)
        assert refused.returncode != 0 and 'agents, todo, builds' in refused.stderr, refused.stderr
        print('PASS each section minimizes, and toggle flips them all')

        # A drop saves the column's place, whichever header dragged it; a saved
        # place is what a drag leaves, and every card moves with it.
        places = owned.root / 'state/vendetta/panels'
        places.mkdir(mode=0o700, exist_ok=True)
        place = places / f'{HUD}.stack.position.json'
        place.write_text(json.dumps({'right': 300, 'top': 400}))
        moved = wait_for(lambda: cards(lambda now: all(abs(right - (now[name]['x'] + now[name]['w']) - 300) <= 1
                                                       for name in NAMES)
                                       and abs(now['agents']['y'] - usable - 400) <= 1),
                         'The column did not move to its saved place')
        for upper, lower in zip(NAMES, NAMES[1:]):
            bottom = moved[upper]['y'] + moved[upper]['h']
            assert bottom - 48 <= moved[lower]['y'] <= bottom, moved
        place.write_text(json.dumps({'right': 100000, 'top': 100000}))
        wait_for(lambda: cards(lambda now: now['agents']['x'] >= monitor['x'] - 1
                               and now['agents']['y'] + now['agents']['h'] <= monitor['y'] + monitor['height'] / monitor['scale'] + 1),
                 'A saved place off the screen did not keep the column on it')
        run('reset')
        assert not place.exists()
        wait_for(lambda: cards(lambda now: all((now[name]['x'], now[name]['y']) == (full[name]['x'], full[name]['y'])
                                               for name in NAMES)),
                 'Reset did not return the column to the corner')
        print('PASS the column keeps its saved place on screen as one, and reset returns it to the corner')

        # A dictation shows first, above the others, only while it runs.
        phase = owned.root / 'dictation/phase'
        phase.write_text('listening')
        shown = wait_for(lambda: settled(before, len(NAMES) + 1),
                         report('The dictation card did not appear'))
        top = min(shown.values(), key=lambda layer: layer['y'])
        assert top['address'] not in address.values(), (top, address)
        assert 0 <= top['y'] - usable <= 24, (top, monitor)
        assert 0 <= right - (top['x'] + top['w']) <= 24, (top, monitor)
        assert shown[address['agents']]['y'] >= top['y'] + top['h'] - 48, (shown, top)
        assert shown[address['agents']]['y'] > full['agents']['y'], 'The dictation did not push the cards down'
        picture = owned.root / 'snapshots' / f'{HUD}.dictation.png'
        wait_for(lambda: picture.exists() and picture.stat().st_size > 1000,
                 'The HUD did not save a picture of the dictation card')
        reported = owned.root / 'dictation/reported'

        def say(state):
            phase.write_text(state)
            wait_for(lambda: reported.exists() and reported.read_text() == state,
                     report(f'The worker did not take the dictation {state}'))
        say('transcribing')
        transcribing = settled(before, len(NAMES) + 1)
        assert transcribing, 'The dictation card left while transcribing'
        say(json.dumps({'phase': 'sending', 'agent': 'Fix the build'}))
        assert settled(before, len(NAMES) + 1), 'The dictation card left while sending'
        # A long ending wraps to be read whole.
        phase.write_text(json.dumps({'phase': 'completed', 'title': 'Queued',
                                     'message': 'Queued the transcript for Fix the build and copied it; '
                                                'it reads it once its current step ends'}))
        wait_for(lambda: (now := settled(before, len(NAMES) + 1)) and now[top['address']]['h']
                 > transcribing[top['address']]['h'],
                 report('A long dictation ending did not wrap'))
        phase.write_text('canceled')
        back = wait_for(lambda: cards(lambda now: now['agents']['y'] == full['agents']['y']),
                        report('The dictation card stayed after the dictation ended'))
        assert top['address'] not in layers(HUD), 'The dictation layer stayed mapped'
        print('PASS a running dictation shows above the cards, and leaves when it ends')

        for card in NAMES:
            picture = owned.root / 'snapshots' / f'{HUD}.{card}.png'
            wait_for(lambda: picture.exists() and picture.stat().st_size > 1000,
                     f'The HUD did not save a picture of its {card} card')
    wait_for(lambda: not {address for address in layers(HUD) if address not in before},
             'The HUD stayed after the worker stopped')
    print('PASS the HUD closes with the worker')

    # With collapse = "hover", cards show only their headers until kept open;
    # the pointer is never moved, so hovering itself is not exercised here.
    owned.config.write_text(owned.config.read_text().replace(
        '[[plugins.hud.sections]]', '[plugins.hud]\ncollapse = "hover"\n\n[[plugins.hud.sections]]', 1))
    before = set(layers(HUD))
    with owned_worker.worker(binary, owned.socket, owned.config, owned.env, owned.root / 'worker.log'):
        found = wait_for(lambda: settled(before), 'The HUD did not map its cards with collapse = "hover"')
        address = dict(zip(NAMES, sorted(found, key=lambda address: found[address]['y'])))
        wait_for(lambda: cards(lambda now: all(now[name]['w'] < full[name]['w'] for name in NAMES)),
                 'Cards that open on hover did not start as their headers')
        run('restore', 'agents')
        wait_for(lambda: cards(lambda now: now['agents']['w'] == full['agents']['w']
                               and now['todo']['w'] < full['todo']['w']),
                 'Keeping the agents open did not show their rows')
        run('toggle', 'agents')
        wait_for(lambda: cards(lambda now: now['agents']['w'] < full['agents']['w']),
                 'Toggling the agents did not fold them to their header again')
    wait_for(lambda: not {address for address in layers(HUD) if address not in before},
             'The HUD stayed after the worker stopped')
    print('PASS with collapse = "hover", cards start as headers, and keep open shows their rows')

    # The worker's alerts go to the notifications card at the bottom: each
    # shows while folded until it times out, and keeping it open shows them all.
    config = owned.config.read_text()
    head = config[:config.index('[plugins.hud]')]
    owned.config.write_text(head + '[[plugins.hud.sections]]\ntype = "agents"\n'
                            '[[plugins.hud.sections]]\ntype = "notifications"\nseconds = 3\n'
                            'font_size = 20\n')
    before = set(layers(HUD))
    with owned_worker.worker(binary, owned.socket, owned.config, owned.env, owned.root / 'worker.log'):
        found = wait_for(lambda: settled(before, 2), 'The HUD did not map the agents and notifications cards')
        top, bottom = sorted(found, key=lambda address: found[address]['y'])
        quiet = found[bottom]
        owned.agent('alerting')
        pid = int(subprocess.run(owned.tmux + ['display-message', '-p', '-t', 'alerting', '#{pane_pid}'],
                                 env=owned.env, capture_output=True, text=True, check=True).stdout)
        wait_for(lambda: any(agent['project'] == 'alerting' and agent['state'] == 'idle'
                             for agent in json.loads(subprocess.run(
                                 [str(binary), 'agent', 'list'], env=owned.env, capture_output=True,
                                 text=True, timeout=20).stdout)['agents']),
                 'The worker did not list the alerting agent idle')
        os.kill(pid, signal.SIGUSR1)
        card = lambda: (settled(before, 2) or {}).get(bottom)
        fresh = wait_for(lambda: (now := card()) and now['h'] > quiet['h'] and now,
                         'The alert did not show in the notifications card', timeout=30)
        assert fresh['w'] >= quiet['w'], (fresh, quiet)
        wait_for(lambda: (now := card()) and now['h'] == quiet['h'],
                 'The alert did not time out of the folded card', timeout=30)
        run('restore', 'notifications')
        wait_for(lambda: (now := card()) and now['h'] > quiet['h'],
                 'Keeping the notifications open did not show their history')
    print('PASS an alert shows in the notifications card, times out, and stays in its history')


def pss(pid):
    """A process's proportional set size in MB."""
    for line in Path(f'/proc/{pid}/smaps_rollup').read_text().splitlines():
        if line.startswith('Pss:'):
            return int(line.split()[1]) / 1024
    return 0.0


def memory(owned, binary, minutes, renderers):
    """The HUD's PSS per GSK renderer, a minute after it settles and after `minutes`."""
    owned.agent('first')
    owned.agent('second')
    for renderer in renderers:
        env = dict(owned.env, GSK_RENDERER=renderer) if renderer != 'default' else owned.env
        before = set(layers(HUD))
        with owned_worker.worker(binary, owned.socket, owned.config, env, owned.root / 'worker.log') as worker:
            wait_for(lambda: settled(before), f'The HUD did not map its cards with GSK_RENDERER={renderer}')
            hud = wait_for(lambda: [kid for children in Path(f'/proc/{worker.pid}/task').glob('*/children')
                                    for kid in children.read_text().split()
                                    if Path(f'/proc/{kid}/comm').read_text().strip() == HUD],
                           'No HUD process under the worker')[0]
            samples = []
            for at in (1, minutes):
                # sleep-ok: memory is sampled at set minutes of the HUD's life.
                time.sleep(60 * at - (60 * samples[-1][0] if samples else 0))
                samples.append((at, pss(hud)))
            print(f'HUD PSS GSK_RENDERER={renderer}: '
                  + '  '.join(f'{at} min {value:.1f} MB' for at, value in samples))
        wait_for(lambda: not {address for address in layers(HUD) if address not in before},
                 'The HUD stayed after the worker stopped')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--memory', type=int, metavar='MINUTES',
                        help='Measure the HUD\'s memory per renderer instead of testing')
    parser.add_argument('--renderers', default='default,cairo,ngl',
                        help='GSK renderers for --memory, comma-separated; default is GTK\'s own choice')
    parser.add_argument('--binary', type=Path, default=build.BIN / 'vendetta')
    parser.add_argument('--snapshots', type=Path, help='Keep the pictures of the HUD\'s cards here')
    args = parser.parse_args()
    binary = args.binary.resolve()
    assert binary.with_name('vendetta-hud').exists(), 'Build vendetta-hud first'
    # Without a lit monitor Hyprland sends no frame callbacks, so GTK shows its
    # first frame and never another: an unattended run cannot check the HUD.
    monitors = hyprctl('monitors')
    if not any(monitor['dpmsStatus'] for monitor in monitors):
        print('SKIP every monitor is asleep, so the HUD cannot redraw; it runs with a monitor on')
        return 77
    # Nor does Hyprland draw the HUD's layer under a fullscreen window. The HUD
    # goes to the focused monitor.
    focused = next(monitor for monitor in monitors if monitor['focused'])
    if fullscreen(focused):
        print(f'SKIP a window is fullscreen on {focused["name"]}, the HUD\'s monitor, so the HUD cannot redraw; '
              'it runs without one')
        return 77
    with tempfile.TemporaryDirectory(prefix='vendetta-panels-') as directory, \
            tempfile.TemporaryDirectory(prefix='mxp-', dir='/tmp') as runtime:
        owned = Owned(Path(directory), Path(runtime))
        try:
            if args.memory:
                memory(owned, binary, args.memory, args.renderers.split(','))
            else:
                smoke(owned, binary)
        finally:
            # Kept on failure too, to see what went wrong.
            if args.snapshots:
                args.snapshots.mkdir(parents=True, exist_ok=True)
                for picture in (owned.root / 'snapshots').glob('*.png'):
                    shutil.copy(picture, args.snapshots / picture.name)
            # Before the directory, and the server's socket, are removed.
            subprocess.run(owned.tmux + ['kill-server'], capture_output=True)
    print('hyprland HUD smoke passed')


if __name__ == '__main__':
    sys.exit(main())
