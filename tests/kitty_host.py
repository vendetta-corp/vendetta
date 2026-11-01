#!/usr/bin/env python3
"""Kitty as a host, alone and with tmux, on an owned hidden Kitty and tmux server.

The Kitty runs with --start-as=hidden: it has no window on the desktop and never
takes focus, but answers remote control as usual. Nothing touches the owner's
terminals. A popup panel needs the desktop, so only its overlay fallback runs here.
"""
import contextlib
import json
import os
from pathlib import Path
import shutil
import signal
import socket as sockets
import struct
import subprocess
import tempfile
import time

import owned_worker
from hostless_mcp import BINARY, Rpc, wait_for

ROOT = Path(__file__).resolve().parents[1]
HOST_PLUGIN = ROOT / 'target/release/muxscope-host-kitty'

FIXTURE = r'''#!/usr/bin/env python3
import ctypes, json, os, pathlib, sys, time
ctypes.CDLL(None).prctl(15, b"codex", 0, 0, 0)
state = pathlib.Path(os.environ["XDG_STATE_HOME"]) / "muxscope"
log = pathlib.Path(os.environ["FIXTURE_LOG"])
me = os.getpid()
start = pathlib.Path(f"/proc/{me}/stat").read_text().rsplit(")", 1)[1].split()[19]
record = dict(provider="codex", pid=me, process_start=start, session_id=f"fixture-{me}",
              state="idle", detail="Fixture ready", updated_ms=int(time.time() * 1000))
path = state / f"{me}.json"
path.with_suffix(".tmp").write_text(json.dumps(record))
path.with_suffix(".tmp").replace(path)
print(f"FIXTURE READY {me}", flush=True)
with open(log, "ab", buffering=0) as output:
    while True:
        data = os.read(0, 4096)
        if not data:
            break
        output.write(data)
'''


class Kitty:
    def __init__(self, directory, env, name='k', config='NONE', layouts='stack,tall'):
        self.socket = str(directory / f'{name}.sock')
        self.log = open(directory / f'{name}.log', 'wb')
        # Detached, so this test's own agent is no ancestor of its fixture agents.
        subprocess.run(
            ['kitty', '--detach', '--config', str(config), '--start-as=hidden', '--listen-on', f'unix:{self.socket}',
             '-o', 'allow_remote_control=socket-only', '-o', 'confirm_os_window_close=0',
             '-o', f'enabled_layouts={layouts}', '-o', 'remember_window_size=no',
             '-o', 'initial_window_width=170c', '-o', 'initial_window_height=45c', 'sleep', '3600'],
            env=env, stdout=self.log, stderr=self.log, check=True, timeout=15)
        def peer():
            # The socket's file appears a moment before Kitty listens on it.
            with sockets.socket(sockets.AF_UNIX) as stream, contextlib.suppress(OSError):
                stream.connect(self.socket)
                return struct.unpack('3i', stream.getsockopt(sockets.SOL_SOCKET, sockets.SO_PEERCRED, 12))[0]
        self.pid = wait_for(peer, 'Kitty did not listen')

    def run(self, *args, check=True):
        result = subprocess.run(['kitten', '@', '--to', f'unix:{self.socket}', *args],
                                capture_output=True, text=True, timeout=20)
        if check:
            assert result.returncode == 0, (args, result.stderr)
        return result.stdout.strip()

    def windows(self):
        return [window for os_window in json.loads(self.run('ls')) for tab in os_window['tabs']
                for window in tab['windows']]

    def tabs(self):
        return [tab for os_window in json.loads(self.run('ls')) for tab in os_window['tabs']]

    def focused(self):
        return next(window['id'] for os_window in json.loads(self.run('ls')) for tab in os_window['tabs']
                    if tab['is_active'] for window in tab['windows'] if window['is_active'])

    def text(self, window):
        return self.run('get-text', '--match', f'id:{window}')

    def active_tab(self):
        return next(tab['id'] for tab in self.tabs() if tab['is_active'])

    def tab(self, env, *command, cwd='/tmp', title='owned'):
        passed = [f'--env={name}={env[name]}' for name in ('XDG_STATE_HOME', 'FIXTURE_LOG', 'PATH') if name in env]
        return int(self.run('launch', '--type=tab', '--keep-focus', f'--tab-title={title}', f'--cwd={cwd}',
                            *passed, *command))

    def close(self):
        with contextlib.suppress(ProcessLookupError):
            os.kill(self.pid, signal.SIGTERM)
        self.log.close()


class Host:
    """The Kitty plugin's own socket, as any Muxscope process reaches it."""

    def __init__(self, path):
        self.path = str(path)

    def call(self, method, params=None):
        with sockets.socket(sockets.AF_UNIX) as stream:
            stream.settimeout(15)
            stream.connect(self.path)
            request = {'method': method}
            if params is not None:
                request['params'] = params
            stream.sendall(json.dumps(request).encode() + b'\n')
            reply = stream.makefile().readline()
        answer = json.loads(reply)
        if 'error' in answer:
            raise RuntimeError(answer['error'])
        return answer['ok']


def host_socket(env):
    control = owned_worker.control_socket(env)
    return control.parent.parent / 'hosts' / f'{control.stem}-kitty.sock'


def muxscope(env, socket, config, *args, check=True):
    result = subprocess.run([str(BINARY), '--socket', socket, '--config', str(config), *args],
                            env=env, capture_output=True, text=True, timeout=30)
    if check:
        assert result.returncode == 0, (args, result.stdout, result.stderr)
    return result


def snapshot(env, socket, config):
    return json.loads(muxscope(env, socket, config, 'snapshot').stdout)


def kitty_only(kitty, host, env, socket, config, temp, project):
    rpc = Rpc(socket, env, config)
    rpc.request('initialize', {'protocolVersion': '2025-06-18', 'capabilities': {},
                               'clientInfo': {'name': 'kitty-host-test', 'version': '1'}})
    rpc.notify('notifications/initialized')
    created = rpc.call('create_agent', {'provider': 'codex', 'project': 'site', 'cwd': str(project), 'host': 'kitty'})
    assert created['placement'] == 'managed' and created['pane'].startswith('%k'), created
    assert created['server_key'].startswith('kitty:'), created
    def agent_list():
        return rpc.call('list_agents')['agents']
    first = wait_for(lambda: next((a for a in agent_list() if a['pane'] == created['pane']), None), 'Agent not listed')
    assert first['project'] == 'site' and first['provider'] == 'codex', first
    second = rpc.call('create_agent', {'provider': 'codex', 'project': 'site', 'cwd': str(project), 'host': 'kitty'})
    agents_tabs = [tab for tab in kitty.tabs()
                   if any(window['user_vars'].get('muxscope_project') == 'site' for window in tab['windows'])]
    assert len(agents_tabs) == 1 and len(agents_tabs[0]['windows']) == 2, agents_tabs
    assert all(window['user_vars'].get('muxscope_project') == 'site' for window in agents_tabs[0]['windows'])
    print('PASS launches share one owned Agents tab of the project')

    wait_for(lambda: any('codex' in tab['title'] for tab in kitty.tabs()), 'The Agents tab got no label')
    print('PASS tab_labels titles a tab after the agents in it')

    window = int(first['pane'].split('_')[1])
    wait_for(lambda: 'FIXTURE READY' in kitty.text(window), 'Fixture never drew')
    read = rpc.call('read_agent', {'id': first['id']})
    assert 'FIXTURE READY' in json.dumps(read), read
    log = Path(env['FIXTURE_LOG'])
    sent = rpc.call('send_message', {'id': first['id'], 'text': 'typed-through-kitty'})
    wait_for(lambda: log.exists() and b'typed-through-kitty' in log.read_bytes(), f'Prompt not typed: {sent}')
    print('PASS an agent is read and prompted through its Kitty window')

    kitten = temp / 'state/muxscope/kitty/muxscope_kitten.py'
    before = log.read_bytes()
    pid = next(item['pid'] for item in kitty.windows() if item['id'] == window)
    refused = kitty.run('kitten', f'--match=id:{window}', str(kitten), 'typed', str(pid), '1', 'paste', 'WRONG-START')
    assert 'closed or restarted' in refused, refused
    refused = kitty.run('kitten', f'--match=id:{window}', str(kitten), 'typed', '1', '1', 'paste', 'WRONG-PID')
    assert 'closed or restarted' in refused, refused
    time.sleep(.2)
    assert log.read_bytes() == before, 'Guarded input reached a window it was not pinned to'
    print('PASS typed input is refused for any process but the pinned one')

    plain = kitty.tab(env, 'sleep', '600', cwd=str(project), title='plain')
    viewport = f'kitty:{kitty.socket}:{plain}'
    kitty.run('focus-window', '--match', f'id:{plain}')
    muxscope(env, socket, config, '--client', viewport, 'agent-focus', first['pane'])
    wait_for(lambda: kitty.focused() == window, 'agent-focus did not focus its window')
    kitty.run('focus-window', '--match', f'id:{plain}')
    muxscope(env, socket, config, '--client', viewport, 'agents-focus')
    agents = {item['id'] for item in agents_tabs[0]['windows']}
    wait_for(lambda: kitty.focused() in agents, 'agents-focus did not reach the Agents tab')
    print('PASS agent-focus and agents-focus move Kitty to the exact window')

    # The chooser drawn in an ordinary Kitty tab, driven by its keys.
    chooser = kitty.tab(env, str(BINARY), '--socket', socket, '--config', str(config),
                        '--client', viewport, cwd=str(project), title='chooser')
    wait_for(lambda: 'site' in kitty.text(chooser), f'Chooser never listed the project')
    # Its preview shows the agent's Kitty window; typing there reaches that window.
    def agent_previewed():
        kitty.run('send-key', '--match', f'id:{chooser}', 'down')
        time.sleep(.2)
        return 'FIXTURE READY' in kitty.text(chooser)
    try:
        wait_for(agent_previewed, 'The chooser never previewed a Kitty agent')
    except AssertionError:
        print(kitty.text(chooser))
        raise
    before = log.read_bytes()
    # What the kitty.conf map sends for Shift+Enter; send-key skips maps.
    kitty.run('send-text', '--match', f'id:{chooser}', r'\x1b[13;2u')
    time.sleep(.3)
    kitty.run('send-text', '--match', f'id:{chooser}', 'through-the-preview\r')
    wait_for(lambda: b'through-the-preview' in log.read_bytes()[len(before):], 'Preview typing did not reach the agent')
    kitty.run('send-text', '--match', f'id:{chooser}', r'\x1bq')
    time.sleep(.3)
    # Close asks first, listing what goes, then closes that exact Kitty window.
    second_window = int(second['pane'].split('_')[1])
    def previewing_second():
        # A pane's row, not its tab's, which shows the same preview and closes more.
        selected = next((line for line in kitty.text(chooser).splitlines() if '›' in line), '')
        if f"Preview · {second['pane']}" in kitty.text(chooser) and '└' in selected:
            return True
        kitty.run('send-key', '--match', f'id:{chooser}', 'down')
        time.sleep(.2)
        return False
    second_pid = next(item['pid'] for item in kitty.windows() if item['id'] == second_window)
    wait_for(previewing_second, 'The chooser never reached the second agent')
    kitty.run('send-text', '--match', f'id:{chooser}', 'x')
    wait_for(lambda: 'Close' in kitty.text(chooser), 'No close confirmation')
    kitty.run('send-text', '--match', f'id:{chooser}', r'\r')
    wait_for(lambda: all(item['id'] != second_window for item in kitty.windows()), 'x did not close the Kitty window')
    assert any(item['id'] == window for item in kitty.windows()), 'x closed another agent'
    print('PASS the chooser closes exactly the confirmed Kitty window')
    kitty.run('send-text', '--match', f'id:{chooser}', 'q')
    wait_for(lambda: all(item['id'] != chooser for item in kitty.windows()), 'Chooser did not quit on its key')
    print('PASS the chooser lists Kitty agents and quits on its key')

    rpc.close()

    # The host contract itself.
    panes = host.call('panes')
    pane = next(item for item in panes if item['id'].endswith(f'_{plain}'))
    location = {'server': pane['server'], 'target': f"{pane['session']}:{pane['window']}.{pane['id']}"}
    host.call('rename', {'scope': 'pane', 'location': location, 'name': 'renamed-pane'})
    wait_for(lambda: any(item['id'] == plain and item['title'] == 'renamed-pane' for item in kitty.windows()),
             'Pane title not renamed')
    tab_location = {'server': pane['server'], 'target': f"{pane['session']}:{pane['window']}"}
    host.call('rename', {'scope': 'window', 'location': tab_location, 'name': 'renamed-tab'})
    wait_for(lambda: any(tab['title'] == 'renamed-tab' for tab in kitty.tabs()), 'Tab not renamed')
    session = host.call('create_session', {'name': 'fresh', 'cwd': '/tmp'})
    assert any(item['session_name'] == 'fresh' for item in host.call('panes')), 'New session not listed'
    assert session['target'].startswith('$k')
    try:
        host.call('create_session', {'name': 'fresh', 'cwd': '/tmp'})
    except RuntimeError as error:
        assert 'already exists' in str(error)
    else:
        raise AssertionError('A session name was reused')
    host.call('close', {'scope': 'session', 'location': session})
    wait_for(lambda: not any(item['session_name'] == 'fresh' for item in host.call('panes')), 'Session not closed')
    host.call('close', {'scope': 'pane', 'location': location})
    wait_for(lambda: all(item['id'] != plain for item in kitty.windows()), 'Pane not closed')
    print('PASS rename, new session, and close act on exact Kitty targets')


def key_routing(kitty, env, socket, config, temp):
    kitten = temp / 'state/muxscope/kitty/muxscope_kitten.py'
    program = [str(BINARY), '--socket', socket, '--config', str(config)]
    # Whatever the owner's in front of over a connection keeps the key.
    fake_ssh = temp / 'ssh'
    shutil.copy('/bin/cat', fake_ssh)
    received = temp / 'ssh.received'
    remote = kitty.tab(env, 'sh', '-c', f'stty raw -echo; exec {fake_ssh} > {received}')
    wait_for(lambda: 'ssh' in Path('/proc').joinpath(str(subprocess.run(
        ['pgrep', '-f', str(fake_ssh)], capture_output=True, text=True).stdout.split()[0]), 'comm').read_text()
        if subprocess.run(['pgrep', '-f', str(fake_ssh)], capture_output=True, text=True).stdout else False,
        'Stand-in ssh did not start')
    answer = json.loads(kitty.run('kitten', f'--match=id:{remote}', str(kitten), 'route', 'alt+s', 'chooser',
                                  'overlay', *program))
    assert answer == {'forwarded': 'ssh'}, answer
    wait_for(lambda: received.exists() and received.read_bytes() == b'\x1bs', 'The remote did not get the key')
    # A shell gets the chooser, here its overlay; panels need the desktop.
    shell = kitty.tab(env, 'sleep', '600')
    answer = json.loads(kitty.run('kitten', f'--match=id:{shell}', str(kitten), 'route', 'alt+s', 'chooser',
                                  'overlay', *program))
    assert answer == {'popup': 'overlay'}, answer
    overlay = wait_for(lambda: next((w['id'] for w in kitty.windows()
                                     if w['user_vars'].get('muxscope_chooser')), None), 'No overlay opened')
    wait_for(lambda: len(kitty.text(overlay).strip()) > 40, 'The overlay chooser drew nothing')
    assert not any(pane['id'].endswith(f'_{overlay}') for pane in snapshot(env, socket, config)), \
        'The overlay chooser was listed as a pane'
    # With the chooser in front, the key is the chooser's.
    answer = json.loads(kitty.run('kitten', f'--match=id:{overlay}', str(kitten), 'route', 'alt+s', 'chooser',
                                  'overlay', *program))
    assert answer == {'forwarded': 'muxscope'}, answer
    kitty.run('send-text', '--match', f'id:{overlay}', 'q')
    wait_for(lambda: all(w['id'] != overlay for w in kitty.windows()), 'Overlay chooser did not close')
    print('PASS keys route to the remote, the overlay chooser, and an open chooser')


def bindings(env, socket, config):
    table = muxscope(env, socket, config, 'keys', 'kitty').stdout
    for action in ('chooser', 'history', 'overview', 'master', 'previous', 'agents'):
        assert f' {action} auto ' in table, table
    assert 'map --allow-fallback=shifted,ascii alt+shift+a kitten ' in table, table
    assert 'allow_remote_control socket-only' in table, table
    # Kitty itself reads every line as what it says.
    conf = Path(config).with_name('generated-kitty.conf')
    conf.write_text(table)
    reader = ('import sys; from kitty.config import load_config; options = load_config(sys.argv[-1]); '
              'print(options.allow_remote_control, options.listen_on); '
              'print(*[d.definition for ds in options.keyboard_modes[""].keymap.values() for d in ds], sep="\\n")')
    parsed = subprocess.run(['kitty', '+runpy', reader, str(conf)], env=env, capture_output=True, text=True, timeout=30)
    assert parsed.returncode == 0 and 'socket-only' in parsed.stdout, (parsed.stdout[-1000:], parsed.stderr)
    for action in ('chooser', 'history', 'overview', 'master', 'previous', 'agents'):
        assert f' route ' in parsed.stdout and f' {action} auto ' in parsed.stdout, (parsed.stdout[-1500:], parsed.stderr)
    assert 'Ignoring invalid' not in parsed.stderr, parsed.stderr
    table = muxscope(env, socket, config, 'keys', 'tmux').stdout
    for binding in ('-n M-s ', '-n M-d ', '-n M-w ', '-n M-A ', '-n M-D ', '-n M-a '):
        assert binding in table, table
    print('PASS one table gives both terminals every shortcut')


def with_tmux(kitty, env, socket, config, temp):
    tmux = ['tmux', '-S', socket, '-f', '/dev/null']
    tmux_env = {**env}
    subprocess.run([*tmux, 'new-session', '-d', '-s', 'both', '-x', '120', '-y', '40', 'sleep', '600'],
                   env=tmux_env, check=True)
    subprocess.run([*tmux, 'new-window', '-t', 'both', 'sleep', '600'], env=tmux_env, check=True)
    first = subprocess.run([*tmux, 'list-panes', '-a', '-F', '#{pane_id}'], env=tmux_env,
                           capture_output=True, text=True, check=True).stdout.split()
    client_window = kitty.tab(env, *tmux, 'attach', '-t', 'both', title='with tmux')
    wait_for(lambda: subprocess.run([*tmux, 'list-clients', '-F', '#{client_name}'], env=tmux_env,
                                    capture_output=True, text=True).stdout.strip(), 'tmux client did not attach')
    # The Kitty window holding the client is that client, not a pane of its own.
    def listed():
        panes = snapshot(env, socket, config)
        return {pane['id'] for pane in panes}
    wait_for(lambda: f'%k{kitty.pid}_{client_window}' not in listed(), 'The tmux client window was listed')
    assert set(first) <= listed(), listed()
    print('PASS both hosts list together, and a window showing a client is not a pane')

    other = kitty.tab(env, 'sleep', '600', title='other')
    kitty.run('focus-window', '--match', f'id:{other}')
    target = first[0]
    # The chooser key in the window showing tmux opens over it, on Kitty's side.
    kitten = temp / 'state/muxscope/kitty/muxscope_kitten.py'
    answer = json.loads(kitty.run('kitten', f'--match=id:{client_window}', str(kitten), 'route', 'alt+s', 'chooser',
                                  'overlay', str(BINARY), '--socket', socket, '--config', str(config)))
    assert answer == {'popup': 'overlay'}, answer
    overlay = wait_for(lambda: next((w['id'] for w in kitty.windows()
                                     if w['user_vars'].get('muxscope_chooser')), None), 'No overlay opened')
    # With agents listed, a project with none shows only once Esc asks for every project.
    wait_for(lambda: 'MUXSCOPE' in kitty.text(overlay), 'The chooser over tmux drew nothing')
    kitty.run('send-key', '--match', f'id:{overlay}', 'escape')
    wait_for(lambda: 'both' in kitty.text(overlay), 'The chooser over tmux does not list its project')
    kitty.run('send-text', '--match', f'id:{overlay}', 'q')
    wait_for(lambda: all(w['id'] != overlay for w in kitty.windows()), 'Chooser over tmux did not close')
    # From a Kitty window beside it: the client switches and its window comes forward.
    subprocess.run([*tmux, 'select-window', '-t', first[1]], env=tmux_env, check=True)
    fixture_agent(socket, tmux_env, tmux, target)
    viewport = f'kitty:{kitty.socket}:{other}'
    attempt = {}
    def focused_across():
        attempt['last'] = muxscope(env, socket, config, '--client', viewport, 'agent-focus', target, check=False)
        return attempt['last'].returncode == 0
    try:
        wait_for(focused_across, 'agent-focus across hosts failed')
    except AssertionError:
        print('stderr', attempt['last'].stderr)
        raise
    active = lambda: subprocess.run([*tmux, 'list-clients', '-F', '#{pane_id}'], env=tmux_env,
                                    capture_output=True, text=True).stdout.strip()
    wait_for(lambda: active() == target, 'The tmux client did not switch')
    wait_for(lambda: kitty.focused() == client_window, 'Its Kitty window did not come forward')
    # From the very window showing tmux: only the client moves.
    subprocess.run([*tmux, 'select-window', '-t', first[1]], env=tmux_env, check=True)
    viewport = f'kitty:{kitty.socket}:{client_window}'
    muxscope(env, socket, config, '--client', viewport, 'agent-focus', target)
    wait_for(lambda: active() == target, 'The tmux client did not switch from its own window')
    assert kitty.focused() == client_window
    print('PASS a Kitty viewport opens a tmux agent through its client, with no extra tab')

    # Agents of both hosts together: each names its own, and a schedule still dispatches.
    rpc = Rpc(socket, env, config)
    rpc.request('initialize', {'protocolVersion': '2025-06-18', 'capabilities': {},
                               'clientInfo': {'name': 'kitty-host-test', 'version': '1'}})
    rpc.notify('notifications/initialized')
    agents = wait_for(lambda: (found := rpc.call('list_agents')['agents']) and
                      any(a['pane'] == target for a in found) and any(a['pane'].startswith('%k') for a in found) and found,
                      'Agents of both hosts were not listed')
    for agent in agents:
        kind = 'kitty:' if agent['pane'].startswith('%k') else '/'
        assert agent['server_key'].startswith(kind), agent
    in_tmux = next(a for a in agents if a['pane'] == target)
    schedule = [str(BINARY), '--socket', socket, '--config', str(config), 'schedule']
    subprocess.run([*schedule, 'add', '--id', 'across-hosts', '--cron', '0 0 1 1 *', '--provider', 'codex',
                    '--session-id', in_tmux['session_id'], '--cwd', '/tmp', '--tmux-session', 'both',
                    '--prompt', 'scheduled-across-hosts'], env=env, check=True, capture_output=True, timeout=30)
    ran = subprocess.run([*schedule, 'run-now', '--id', 'across-hosts'], env=env, capture_output=True, text=True, timeout=60)
    assert ran.returncode == 0, (ran.stdout, ran.stderr)
    log = Path(env['FIXTURE_LOG'])
    wait_for(lambda: b'scheduled-across-hosts' in log.read_bytes(), f'The schedule did not arrive: {ran.stdout}')
    print('PASS agents of both hosts name their own, and a schedule dispatches past them')


# Presses keys through Kitty's own key table, as its window system does, in a Kitty
# with no window to type in. A key nothing takes reaches the window, as a typed one.
PRESS = '''
from kittens.tui.handler import result_handler
from kitty.fast_data_types import KeyEvent
from kitty.options.utils import parse_shortcut

def main(args):
    pass

@result_handler(no_ui=True)
def handle_result(args, answer, target_window_id, boss):
    for key in args[1:]:
        parsed = parse_shortcut(key)
        if not boss.dispatch_possible_special_key(KeyEvent(key=parsed.key, mods=parsed.mods, action=1)):
            boss.active_window.send_key(key)
'''


def terminal_keys(env, socket, config, short, temp):
    press_kitten = temp / 'press.py'
    press_kitten.write_text(PRESS)
    conf = temp / 'owner-kitty.conf'
    conf.write_text(muxscope(env, socket, config, 'keys', 'kitty').stdout)
    kitty = Kitty(short, env, name='t', config=conf, layouts='tall,splits,stack')
    try:
        wait_for(lambda: kitty.windows(), 'The keyed Kitty listed nothing')
        def press(*keys):
            # One call a key: Kitty's event loop runs between keys, as between real presses.
            for key in keys:
                kitty.run('kitten', str(press_kitten), key)
        first_tab = kitty.active_tab()
        first_window = kitty.focused()
        typed = temp / 'typed'
        # Kitty alone: a tab with an Agents window has Alt+A, so Alt+1 is the first beside it.
        agents = int(kitty.run('launch', '--type=tab', '--keep-focus', '--var=muxscope_project=site', 'sleep', '600'))
        catcher = int(kitty.run('launch', '--type=tab', '--keep-focus', 'sh', '-c', f'stty raw -echo; exec cat > {typed}'))
        wait_for(typed.exists, 'The typing window did not start')
        wait_for(lambda: subprocess.run(['pgrep', '-f', f'cat$'], capture_output=True).returncode == 0, 'cat did not start')
        catcher_tab = next(tab['id'] for tab in kitty.tabs() if any(w['id'] == catcher for w in tab['windows']))
        press('alt+2')
        wait_for(lambda: kitty.active_tab() == catcher_tab, 'Alt+2 did not count beside the Agents tab')
        press('alt+1')
        wait_for(lambda: kitty.active_tab() == first_tab, 'Alt+1 did not reach the first tab')
        press('alt+9')
        assert kitty.active_tab() == first_tab, 'A missing tab number moved'
        press('alt+l')
        wait_for(lambda: kitty.active_tab() != first_tab, 'Alt+L did not go to the next tab')
        press('alt+h')
        wait_for(lambda: kitty.active_tab() == first_tab, 'Alt+H did not go back')
        print('PASS Kitty alone: Alt+number, Alt+H, and Alt+L move between tabs')

        # The prefix table: splits, panes, repeats, and a tab in this folder.
        before = len(kitty.windows())
        press('ctrl+a', 'minus')
        wait_for(lambda: len(kitty.windows()) == before + 1, 'Prefix - did not split')
        tab = next(tab for tab in kitty.tabs() if tab['id'] == first_tab)
        assert tab['layout'] == 'splits', tab['layout']
        lower = kitty.focused()
        assert lower != first_window
        press('alt+shift+k')
        wait_for(lambda: kitty.focused() == first_window, 'Alt+Shift+K did not go up')
        press('ctrl+a', 'j')
        wait_for(lambda: kitty.focused() == lower, 'Prefix j did not go down')
        # Within tmux's repeat time, the same key needs no prefix.
        press('k')
        wait_for(lambda: kitty.focused() == first_window, 'A repeated k did not go up')
        press('ctrl+a', 'backslash')
        wait_for(lambda: len(kitty.windows()) == before + 2, 'Prefix backslash did not split')
        press('ctrl+a', 'x')
        wait_for(lambda: len(kitty.windows()) == before + 1, 'Prefix x did not close the pane')
        tabs = len(kitty.tabs())
        press('ctrl+a', 'n')
        wait_for(lambda: len(kitty.tabs()) == tabs + 1, 'Prefix n did not open a tab')
        press('ctrl+a', 'w')
        wait_for(lambda: len(kitty.tabs()) == tabs, 'Prefix w did not close the tab')
        print('PASS Kitty alone: the prefix table splits, moves, repeats, opens, and closes')

        # An unbound key after the prefix goes nowhere; the prefix twice sends it.
        kitty.run('focus-window', '--match', f'id:{catcher}')
        wait_for(lambda: kitty.focused() == catcher, 'The typing window did not come forward')
        press('ctrl+a', 'y', 'ctrl+a', 'ctrl+a', 'b')
        wait_for(lambda: typed.read_bytes() == b'\x01b', f'Prefix typing wrong: {typed.read_bytes()!r}')
        # Past the repeat time, the key is just typed.
        press('ctrl+a', '1')
        wait_for(lambda: kitty.active_tab() == first_tab, 'Prefix 1 did not reach the first tab')
        kitty.run('focus-window', '--match', f'id:{catcher}')
        time.sleep(2.2)
        press('k')
        wait_for(lambda: typed.read_bytes() == b'\x01bk', f'A late repeat key: {typed.read_bytes()!r}')
        print('PASS Kitty alone: unbound keys, the prefix itself, and the repeat time act as tmux does')

        # Sessions: named by Alt+T, and Alt+Shift+S goes back and forth.
        kitty.run('focus-window', '--match', f'id:{first_window}')
        wait_for(lambda: kitty.focused() == first_window, 'The first window did not come forward')
        known = {window['id'] for window in kitty.windows()}
        press('alt+t')
        prompt = wait_for(lambda: next((window['id'] for window in kitty.windows() if window['id'] not in known), None),
                          'Alt+T did not ask for a name')
        wait_for(lambda: 'New session name' in kitty.text(prompt), 'The prompt did not draw')
        kitty.run('send-text', '--match', f'id:{prompt}', 'notes')
        wait_for(lambda: 'notes' in kitty.text(prompt), 'The prompt did not take the name')
        kitty.run('send-key', '--match', f'id:{prompt}', 'enter')
        session_tab = wait_for(lambda: next((tab['id'] for tab in kitty.tabs() if tab['id'] not in
                                             {first_tab} and any(w['id'] not in known | {prompt} for w in tab['windows'])), None),
                               'Alt+T opened no tab')
        wait_for(lambda: kitty.active_tab() == session_tab, 'The new session did not come forward')
        press('alt+shift+s')
        wait_for(lambda: kitty.active_tab() == first_tab, 'Alt+Shift+S did not leave the session')
        press('alt+shift+s')
        wait_for(lambda: kitty.active_tab() == session_tab, 'Alt+Shift+S did not go back')
        print('PASS Kitty alone: Alt+T names a session, and Alt+Shift+S goes back and forth')

        # Over a connection, every key is the other machine's, the prefix at once.
        fake_ssh = temp / 'ssh'
        received = temp / 'ssh.keys'
        remote = kitty.tab(env, 'sh', '-c', f'stty raw -echo; exec {fake_ssh} > {received}')
        kitty.run('focus-window', '--match', f'id:{remote}')
        wait_for(lambda: kitty.focused() == remote, 'The stand-in ssh did not come forward')
        wait_for(lambda: received.exists() and subprocess.run(['pgrep', '-f', str(fake_ssh)], capture_output=True).returncode == 0,
                 'The stand-in ssh did not start')
        press('alt+h', 'alt+shift+l', 'alt+3', 'alt+t', 'ctrl+a', 'n', 'alt+s', 'alt+shift+a', 'alt+shift+d')
        expected = b'\x1bh\x1bL\x1b3\x1bt\x01n\x1bs\x1bA\x1bD'
        wait_for(lambda: received.read_bytes() == expected, f'Over ssh: {received.read_bytes()!r}')
        assert kitty.focused() == remote
        print('PASS over ssh: terminal keys and the prefix reach the other machine')

        # With tmux in front, tabs and panes are tmux's own, on the owner's prefix.
        server = str(short / 'keys.sock')
        tmux = ['tmux', '-S', server, '-f', '/dev/null']
        subprocess.run([*tmux, 'new-session', '-d', '-s', 'keys', '-x', '120', '-y', '40', 'sleep', '600'], env=env, check=True)
        subprocess.run([*tmux, 'new-window', '-t', 'keys', 'sleep', '600'], env=env, check=True)
        subprocess.run([*tmux, 'set', '-g', 'prefix', 'C-a'], env=env, check=True)
        for key, command in (('M-h', 'previous-window'), ('M-l', 'next-window')):
            subprocess.run([*tmux, 'bind-key', '-n', key, command], env=env, check=True)
        client = kitty.tab(env, *tmux, 'attach', '-t', 'keys')
        kitty.run('focus-window', '--match', f'id:{client}')
        wait_for(lambda: subprocess.run([*tmux, 'list-clients', '-F', '#{client_name}'], env=env,
                                        capture_output=True, text=True).stdout.strip(), 'tmux client did not attach')
        wait_for(lambda: kitty.focused() == client, 'The tmux window did not come forward')
        window_index = lambda: subprocess.run([*tmux, 'display', '-p', '-t', 'keys', '#{window_index}'], env=env,
                                              capture_output=True, text=True).stdout.strip()
        windows = lambda: subprocess.run([*tmux, 'list-windows', '-t', 'keys'], env=env,
                                         capture_output=True, text=True).stdout.count('\n')
        tabs = len(kitty.tabs())
        start = window_index()
        press('alt+h')
        wait_for(lambda: window_index() != start, 'Alt+H did not reach tmux')
        press('alt+l')
        wait_for(lambda: window_index() == start, 'Alt+L did not reach tmux')
        press('ctrl+a', 'c')
        wait_for(lambda: windows() == 3, 'The prefix did not reach tmux')
        assert len(kitty.tabs()) == tabs and kitty.focused() == client, 'Kitty acted on a key tmux owns'
        subprocess.run([*tmux, 'kill-server'], env=env, capture_output=True, timeout=10)
        print('PASS with tmux in front: tabs, panes, and the prefix are tmux\'s')
    finally:
        kitty.close()


def fixture_agent(socket, env, tmux, pane):
    subprocess.run([*tmux, 'respawn-pane', '-k', '-t', pane, '-e', f"XDG_STATE_HOME={env['XDG_STATE_HOME']}",
                    '-e', f"FIXTURE_LOG={env['FIXTURE_LOG']}", env['FIXTURE']], env=env, check=True)


def main():
    assert BINARY.is_file() and HOST_PLUGIN.is_file(), 'Build the release binaries first'
    if not shutil.which('kitty'):
        print('SKIP Kitty is not installed')
        return
    env = {**os.environ}
    for key in ('TMUX', 'TMUX_PANE', 'KITTY_WINDOW_ID', 'KITTY_LISTEN_ON'):
        env.pop(key, None)
    runtime = Path(os.environ['XDG_RUNTIME_DIR'])
    with tempfile.TemporaryDirectory(prefix='mxk', dir=runtime) as short, \
            tempfile.TemporaryDirectory(prefix='muxscope-kitty-') as temporary:
        temp = Path(temporary)
        state = temp / 'state'
        (state / 'muxscope').mkdir(parents=True, mode=0o700)
        env['XDG_STATE_HOME'] = str(state)
        env['CLAUDE_CONFIG_DIR'] = str(temp / 'claude-config')
        env['FIXTURE_LOG'] = str(temp / 'fixture.log')
        fake_bin = temp / 'bin'
        fake_bin.mkdir()
        fixture = fake_bin / 'codex'
        fixture.write_text(FIXTURE)
        fixture.chmod(0o755)
        env['FIXTURE'] = str(fixture)
        env['PATH'] = f"{fake_bin}{os.pathsep}{env['PATH']}"
        project = temp / 'site'
        (project / '.git').mkdir(parents=True)
        socket = str(Path(short) / 'tmux.sock')
        kitty = Kitty(Path(short), env)
        config = temp / 'config.toml'
        config.write_text(
            'icons = "text"\nfocus = "tree"\n[harnesses]\ndefault = "codex"\n'
            f'[master]\nsocket = {json.dumps(socket)}\n'
            '[launch]\nhost = "kitty"\n'
            f'[plugins.host-kitty]\ncommand = [{json.dumps(str(HOST_PLUGIN))}]\n'
            f'sockets = ["unix:{kitty.socket}"]\ntab_labels = true\n')
        try:
            with owned_worker.worker(BINARY, socket, config, env, temp / 'worker.log'):
                path = host_socket(env)
                wait_for(lambda: path.exists(), 'The Kitty host never served its socket', timeout=20)
                host = Host(path)
                assert host.call('hello')['kind'] == 'kitty'
                wait_for(lambda: host.call('panes'), 'The host listed nothing')
                bindings(env, socket, config)
                kitty_only(kitty, host, env, socket, config, temp, project)
                key_routing(kitty, env, socket, config, temp)
                with_tmux(kitty, env, socket, config, temp)
                terminal_keys(env, socket, config, Path(short), temp)
        except BaseException:
            for name in ('worker.log',):
                with contextlib.suppress(OSError):
                    print((temp / name).read_text(errors='replace')[-3000:])
            raise
        finally:
            with contextlib.suppress(Exception):
                subprocess.run(['tmux', '-S', socket, 'kill-server'], capture_output=True, timeout=10)
            kitty.close()
            # The worker ended its plugin; this state directory's socket is gone with the test.
            with contextlib.suppress(OSError):
                host_socket(env).unlink()


if __name__ == '__main__':
    main()
