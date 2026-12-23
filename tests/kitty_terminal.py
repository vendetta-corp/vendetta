#!/usr/bin/env python3
"""Kitty as a host, alone and with tmux, on an owned hidden Kitty and tmux server.

The Kitty runs with --start-as=hidden: it has no window on the desktop and never
takes focus, but answers remote control as usual. Nothing touches the owner's
terminals. A popup panel needs the desktop, so only its overlay fallback runs here.
"""
import contextlib
import json
import os
import sys
from pathlib import Path
import shutil
import signal
import socket as sockets
import struct
import subprocess
import tempfile
import time
from fixtures import build  # noqa: E402
from fixtures.waiting import soon  # noqa: E402
from fixtures import git_env  # noqa: E402

import owned_worker
from owner_check import PROBE
from plain_terminal_control import BINARY, wait_for

TUI = BINARY.with_name('vendetta-tui')

ROOT = Path(__file__).resolve().parents[1]
TERMINAL_PLUGIN = build.BIN / 'vendetta-terminal-kitty'

FIXTURE = r'''#!/usr/bin/env python3
import ctypes, json, os, pathlib, sys, time
sys.path.append(FIXTURES)
from codex_screen import Box
ctypes.CDLL(None).prctl(15, b"codex", 0, 0, 0)
state = pathlib.Path(os.environ["XDG_STATE_HOME"]) / "vendetta"
log = pathlib.Path(os.environ["FIXTURE_LOG"])
me = os.getpid()
start = pathlib.Path(f"/proc/{me}/stat").read_text().rsplit(")", 1)[1].split()[19]
record = dict(provider="codex", pid=me, process_start=start, session_id=f"fixture-{me}",
              state="idle", detail="Fixture ready", updated_ms=int(time.time() * 1000))
path = state / f"{me}.json"
path.with_suffix(".tmp").write_text(json.dumps(record))
path.with_suffix(".tmp").replace(path)
print("FIXTURE HISTORY\n" * 60 + f"\x1b[48;5;24m{'w' * 600}\x1b[m\nFIXTURE READY {me}", flush=True)
with open(log, "ab", buffering=0) as output:
    Box().serve(output)
'''.replace('FIXTURES', repr(str(ROOT / 'tests/fixtures')))


class Kitty:
    def __init__(self, directory, env, config='NONE'):
        self.socket = str(directory / 'k.sock')
        self.log = open(directory / 'kitty.log', 'wb')
        # Detached, so this test's own agent is no ancestor of its fixture agents.
        subprocess.run(
            ['kitty', '--detach', '--config', str(config), '--start-as=hidden', '--listen-on', f'unix:{self.socket}',
             '-o', 'allow_remote_control=socket-only', '-o', 'confirm_os_window_close=0',
             '-o', 'enabled_layouts=stack,tall', '-o', 'remember_window_size=no',
             '-o', 'initial_window_width=170c', '-o', 'initial_window_height=45c', 'sleep', '3600'],
            env=env, stdout=self.log, stderr=self.log, check=True, timeout=15)
        def peer():
            # The socket's file appears a moment before Kitty listens on it.
            with sockets.socket(sockets.AF_UNIX) as stream, contextlib.suppress(OSError):
                stream.connect(self.socket)
                return struct.unpack('3i', stream.getsockopt(sockets.SOL_SOCKET, sockets.SO_PEERCRED, 12))[0]
        log = directory / 'kitty.log'
        self.pid = wait_for(peer, lambda: f'Kitty did not listen: {log.read_text(errors="replace")[-2000:]}')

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

    def tab(self, env, *command, cwd='/tmp', title='owned', front=False):
        passed = [f'--env={name}={env[name]}' for name in ('XDG_STATE_HOME', 'FIXTURE_LOG', 'PATH') if name in env]
        return int(self.run('launch', '--type=tab', *([] if front else ['--keep-focus']), f'--tab-title={title}',
                            f'--cwd={cwd}', *passed, *command))

    def close(self):
        with contextlib.suppress(ProcessLookupError):
            os.kill(self.pid, signal.SIGTERM)
        self.log.close()


class Terminal:
    """The Kitty plugin's own socket, as any Vendetta process reaches it."""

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


def terminal_socket(env):
    control = owned_worker.control_socket(env)
    return control.parent.parent / 'terminals' / f'{control.stem}-kitty.sock'


def vendetta(env, socket, config, *args, check=True):
    result = subprocess.run([str(BINARY), '--socket', socket, '--config', str(config), *args],
                            env=env, capture_output=True, text=True, timeout=30)
    if check:
        assert result.returncode == 0, (args, result.stdout, result.stderr)
    return result


def snapshot(env, socket, config):
    return json.loads(vendetta(env, socket, config, 'snapshot').stdout)


def kitty_only(kitty, host, env, socket, config, temp, project):
    rpc = owned_worker.Control(env)
    created = rpc.call('create_agent', {'provider': 'codex', 'project': 'site', 'cwd': str(project), 'terminal': 'kitty'})
    assert created['placement'] == 'managed' and created['pane'].startswith('%k'), created
    assert created['server_key'].startswith('kitty:'), created
    def agent_list():
        return rpc.call('list_agents')['agents']
    first = wait_for(lambda: next((a for a in agent_list() if a['pane'] == created['pane']), None), 'Agent not listed')
    assert first['project'] == 'site' and first['provider'] == 'codex', first
    second = rpc.call('create_agent', {'provider': 'codex', 'project': 'site', 'cwd': str(project), 'terminal': 'kitty'})
    agents_tabs = [tab for tab in kitty.tabs()
                   if any(window['user_vars'].get('vendetta_project') == 'site' for window in tab['windows'])]
    assert len(agents_tabs) == 1 and len(agents_tabs[0]['windows']) == 2, agents_tabs
    assert all(window['user_vars'].get('vendetta_project') == 'site' for window in agents_tabs[0]['windows'])
    print('PASS launches share one owned Agents tab of the project')

    wait_for(lambda: any('codex' in tab['title'] for tab in kitty.tabs()), 'The Agents tab got no label')
    print('PASS tab_labels titles a tab after the agents in it')

    window = int(first['pane'].split('_')[1])
    wait_for(lambda: 'FIXTURE READY' in kitty.text(window), 'Fixture never drew')
    read = rpc.call('read_agent', {'id': first['id']})
    assert 'FIXTURE READY' in json.dumps(read), read
    # A line that wraps is as many rows here as Kitty shows.
    drawn = rpc.call('screen', {'id': first['id']})
    rows = [''.join(run['t'] for run in row) for row in drawn['lines']]
    wide = [len(row) for row in rows if row.startswith('ww')]
    assert len(wide) > 1 and set(wide[:-1]) == {drawn['cols']} and sum(wide) == 600, (wide, drawn['cols'])
    # What it shows is the live screen, its colours and cursor too, whatever the owner scrolled to.
    pane = next(item for item in host.call('panes') if item['id'].endswith(f'_{window}'))
    place = {'server': pane['server'], 'target': f"{pane['session']}:{pane['window']}.{pane['id']}"}
    def live():
        return host.call('screen', {'pane': place, 'viewer_tty': None})
    shown = live()
    lines = shown['text'].splitlines()
    ready = next(at for at, line in enumerate(lines) if 'FIXTURE READY' in line)
    assert '48:5:24' in shown['text'].replace(';', ':'), shown
    assert shown['title'] == pane['title'], (shown['title'], pane)
    assert (shown['cursor_x'], shown['cursor_y'], shown['cursor_visible']) == (2, ready + 2, True), shown
    kitty.run('scroll-window', '--match', f'id:{window}', 'start')
    wait_for(lambda: 'FIXTURE READY' not in kitty.text(window), 'The window did not scroll back')
    assert live() == shown, live()
    # The owner's name for it hides the title its program set, which its screen still tells.
    kitty.run('set-window-title', '--match', f'id:{window}', 'named by the owner')
    named = wait_for(lambda: next((item for item in host.call('panes') if item['id'] == pane['id']
                                   and item.get('title_fixed')), None), 'The window was not renamed')
    assert named['title'] == 'named by the owner', named
    assert live() == shown, live()
    kitty.run('set-window-title', '--match', f'id:{window}')
    kitty.run('scroll-window', '--match', f'id:{window}', 'end')
    log = Path(env['FIXTURE_LOG'])
    sent = rpc.call('send_message', {'id': first['id'], 'text': 'typed-through-kitty'})
    wait_for(lambda: log.exists() and b'typed-through-kitty' in log.read_bytes(), f'Prompt not typed: {sent}')
    print('PASS an agent is read and prompted through its Kitty window')

    kitten = temp / 'state/vendetta/kitty/vendetta_kitten.py'
    before = log.read_bytes()
    pid = next(item['pid'] for item in kitty.windows() if item['id'] == window)
    refused = kitty.run('kitten', f'--match=id:{window}', str(kitten), 'typed', str(pid), '1', 'paste', 'WRONG-START')
    assert 'closed or restarted' in refused, refused
    refused = kitty.run('kitten', f'--match=id:{window}', str(kitten), 'typed', '1', '1', 'paste', 'WRONG-PID')
    assert 'closed or restarted' in refused, refused
    time.sleep(.2)  # sleep-ok: a window in which refused input must not reach the window
    assert log.read_bytes() == before, 'Guarded input reached a window it was not pinned to'
    print('PASS typed input is refused for any process but the pinned one')

    plain = kitty.tab(env, 'sleep', '600', cwd=str(project), title='plain')
    viewport = f'kitty:{kitty.socket}:{plain}'
    kitty.run('focus-window', '--match', f'id:{plain}')
    vendetta(env, socket, config, '--client', viewport, 'agent-focus', first['pane'])
    wait_for(lambda: kitty.focused() == window, 'agent-focus did not focus its window')
    kitty.run('focus-window', '--match', f'id:{plain}')
    vendetta(env, socket, config, '--client', viewport, 'agents-focus')
    agents = {item['id'] for item in agents_tabs[0]['windows']}
    wait_for(lambda: kitty.focused() in agents, 'agents-focus did not reach the Agents tab')
    print('PASS agent-focus and agents-focus move Kitty to the exact window')

    # Alt+Z: the stacked Agents tab lays out with focus staying put, and stacks again
    # on the window moved to. The tab started stacked, so it takes its other layout.
    def layout():
        return next(tab['layout'] for tab in kitty.tabs() if tab['id'] == agents_tabs[0]['id'])
    shown = kitty.focused()
    assert layout() == 'stack', layout()
    vendetta(env, socket, config, '--client', f'kitty:{kitty.socket}:{shown}', 'agents-layout')
    wait_for(lambda: layout() == 'tall' and kitty.focused() == shown, f'agents-layout did not lay out: {layout()}')
    moved = next(item for item in agents if item != shown)
    kitty.run('focus-window', '--match', f'id:{moved}')
    # Pressed in Kitty: its mapping routes the key.
    answer = json.loads(kitty.run('kitten', f'--match=id:{moved}', str(kitten), 'route', 'alt+z', 'layout',
                                  'overlay', str(BINARY), '--socket', socket, '--config', str(config)))
    assert answer == {'navigate': 'layout'}, answer
    wait_for(lambda: layout() == 'stack' and kitty.focused() == moved, f'agents-layout did not stack: {layout()}')
    # From another tab of the project, the Agents tab shows laid out.
    kitty.run('focus-window', '--match', f'id:{plain}')
    vendetta(env, socket, config, '--client', viewport, 'agents-layout')
    wait_for(lambda: layout() == 'tall' and kitty.focused() == moved, f'agents-layout from a tab beside: {layout()}')
    print('PASS agents-layout toggles the Kitty Agents tab between stack and its layout')

    # The chooser drawn in an ordinary Kitty tab, driven by its keys, in front:
    # the worker takes only a chooser the owner sees as the owner's.
    chooser = kitty.tab(env, str(TUI), '--socket', socket, '--config', str(config),
                        '--client', viewport, cwd=str(project), title='chooser', front=True)
    wait_for(lambda: 'site' in kitty.text(chooser), f'Chooser never listed the project')
    # Its preview shows the agent's Kitty window; typing there reaches that window.
    def agent_previewed():
        kitty.run('send-key', '--match', f'id:{chooser}', 'down')
        return soon(lambda: 'FIXTURE READY' in kitty.text(chooser), .2)
    try:
        wait_for(agent_previewed, 'The chooser never previewed a Kitty agent')
    except AssertionError:
        print(kitty.text(chooser))
        raise
    before = log.read_bytes()
    # What the kitty.conf map sends for Shift+Enter; send-key skips maps.
    kitty.run('send-text', '--match', f'id:{chooser}', r'\x1b[13;2u')
    time.sleep(.3)  # sleep-ok: Escape paced apart from the next keys, not read as Alt
    kitty.run('send-text', '--match', f'id:{chooser}', 'through-the-preview\r')
    wait_for(lambda: b'through-the-preview' in log.read_bytes()[len(before):], 'Preview typing did not reach the agent')
    kitty.run('send-text', '--match', f'id:{chooser}', r'\x1bq')
    time.sleep(.3)  # sleep-ok: Escape paced apart from the next keys, not read as Alt
    # Close asks first, listing what goes, then closes that exact Kitty window.
    second_window = int(second['pane'].split('_')[1])
    def previewing_second():
        # A pane's row, not its tab's, which shows the same preview and closes more.
        selected = next((line for line in kitty.text(chooser).splitlines() if '›' in line), '')
        if f"Preview · {second['pane']}" in kitty.text(chooser) and '└' in selected:
            return True
        kitty.run('send-key', '--match', f'id:{chooser}', 'down')
        time.sleep(.2)  # sleep-ok: paces the chooser's down key, checked each step
        return False
    second_pid = next(item['pid'] for item in kitty.windows() if item['id'] == second_window)
    wait_for(previewing_second, 'The chooser never reached the second agent')
    kitty.run('send-text', '--match', f'id:{chooser}', 'x')
    wait_for(lambda: 'Close' in kitty.text(chooser), 'No close confirmation')
    kitty.run('send-text', '--match', f'id:{chooser}', r'\r')
    # On failure: Kitty's windows, and the chooser's screen, where a close the worker
    # refused shows its error; main() prints the worker's log after.
    wait_for(lambda: all(item['id'] != second_window for item in kitty.windows()),
             lambda: f'x did not close the Kitty window {second_window}. Kitty windows: '
                     f'{[(item["id"], item.get("title")) for item in kitty.windows()]}\n'
                     f'The chooser:\n{kitty.text(chooser)}')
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

    # A program reporting OSC 7501: Kitty keeps the record, the host carries it.
    reporter = ('import ctypes, os, sys, time\n'
                'ctypes.CDLL(None).prctl(15, b"demo-tool", 0, 0, 0)\n'
                'sys.stdout.write("\\x1b]7501;state=working:app=demo\\x1b\\\\"); sys.stdout.flush()\n'
                'time.sleep(300)\n')
    window = kitty.tab(env, sys.executable, '-c', reporter, title='reporter')

    def reported():
        pane = next((item for item in host.call('panes') if item['id'].endswith(f'_{window}')), None)
        return pane and pane.get('program')
    program = wait_for(reported, 'Kitty did not carry the OSC 7501 record')
    assert program['state'] == 'working' and program['app'] == 'demo', program
    rpc = owned_worker.Control(env)
    listed = wait_for(lambda: next((a for a in rpc.call('list_agents')['agents']
                                    if a['pid'] == program['pid']), None), 'The reporting program is not listed')
    assert listed['provider'] == 'program' and listed['state'] == 'running' and listed['title'] == 'demo', listed
    rpc.close()
    kitty.run('close-window', '--match', f'id:{window}')
    print('PASS a program reporting OSC 7501 in Kitty is listed with its state')


def key_routing(kitty, env, socket, config, temp):
    kitten = temp / 'state/vendetta/kitty/vendetta_kitten.py'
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
                                  'overlay', *program, 'tui'))
    assert answer == {'forwarded': 'ssh'}, answer
    wait_for(lambda: received.exists() and received.read_bytes() == b'\x1bs', 'The remote did not get the key')
    # Alt+Shift+letter arrives as ESC and the capital, not Kitty's CSI u.
    for key, action in (('alt+shift+a', 'master'), ('alt+shift+d', 'previous')):
        kitty.run('kitten', f'--match=id:{remote}', str(kitten), 'route', key, action, 'overlay', *program)
    wait_for(lambda: received.read_bytes() == b'\x1bs\x1bA\x1bD', f'Over ssh: {received.read_bytes()!r}')
    # A shell gets the chooser, here its overlay; panels need the desktop.
    shell = kitty.tab(env, 'sleep', '600')
    answer = json.loads(kitty.run('kitten', f'--match=id:{shell}', str(kitten), 'route', 'alt+s', 'chooser',
                                  'overlay', *program, 'tui'))
    assert answer == {'popup': 'overlay'}, answer
    overlay = wait_for(lambda: next((w['id'] for w in kitty.windows()
                                     if w['user_vars'].get('vendetta_chooser')), None), 'No overlay opened')
    wait_for(lambda: len(kitty.text(overlay).strip()) > 40, 'The overlay chooser drew nothing')
    assert not any(pane['id'].endswith(f'_{overlay}') for pane in snapshot(env, socket, config)), \
        'The overlay chooser was listed as a pane'
    # With the chooser in front, the key is the chooser's.
    answer = json.loads(kitty.run('kitten', f'--match=id:{overlay}', str(kitten), 'route', 'alt+s', 'chooser',
                                  'overlay', *program, 'tui'))
    assert answer == {'forwarded': 'vendetta-tui'}, answer
    kitty.run('send-text', '--match', f'id:{overlay}', 'q')
    wait_for(lambda: all(w['id'] != overlay for w in kitty.windows()), 'Overlay chooser did not close')
    print('PASS keys route to the remote, the overlay chooser, and an open chooser')


# Kitty's mappings as the running Kitty has them.
MAPPINGS = '''
import json
from kittens.tui.handler import result_handler
from kitty.fast_data_types import get_options


def main(args):
    pass


@result_handler(no_ui=True)
def handle_result(args, answer, target_window_id, boss):
    keymap = get_options().keyboard_modes[''].keymap
    return json.dumps([d.definition for ds in keymap.values() for d in ds])
'''


# No host binds a key its table does not name.
TABLE = ('chooser = "alt+s"\nhistory = "alt+d"\noverview = "alt+w"\nmaster = "alt+shift+a"\n'
         'previous = "alt+shift+d"\nagents = "alt+a"\nlayout = "alt+z"\n')
KEYS = f'[plugins.terminal-kitty.keys]\n{TABLE}[plugins.terminal-tmux.keys]\n{TABLE}'


def shortcuts(kitty, env, socket, config, temp):
    """Each host's keys table reaches its terminal, and a change reaches it again."""
    probe = temp / 'mappings.py'
    probe.write_text(MAPPINGS)
    mappings = lambda: '\n'.join(json.loads(kitty.run('kitten', str(probe)).strip() or '[]'))
    keys = Path(env['XDG_STATE_HOME']) / 'vendetta/kitty/vendetta.conf'
    kitty_conf = Path(env['XDG_CONFIG_HOME']) / 'kitty/kitty.conf'
    wait_for(lambda: f'include {keys}' in kitty_conf.read_text(), 'kitty.conf does not include the shortcuts')
    for action in ('chooser', 'history', 'overview', 'master', 'previous', 'agents'):
        wait_for(lambda: f' {action} overlay ' in mappings(), f'Kitty does not map {action}')
    assert 'route alt+s chooser overlay ' in mappings() and 'allow_remote_control socket-only' in keys.read_text()
    tmux = ['tmux', '-S', socket]
    bound = lambda key: subprocess.run([*tmux, 'list-keys', '-T', 'root', key], env=env,
                                       capture_output=True, text=True).stdout
    generated = Path(env['XDG_STATE_HOME']) / 'vendetta/tmux/vendetta.conf'
    for key in ('M-s', 'M-d', 'M-w', 'M-A', 'M-D', 'M-a'):
        wait_for(lambda: 'vendetta' in bound(key) or 'select-window' in bound(key),
                 f'tmux does not bind {key}: '
                 + subprocess.run([*tmux, 'list-keys', '-T', 'root'], env=env, capture_output=True, text=True).stdout[-800:]
                 + (generated.read_text()[:300] if generated.exists() else 'no generated file'))
    print('PASS each host binds its keys table in its terminal')
    text = Path(config).read_text()
    assert KEYS in text
    Path(config).write_text(text.replace(KEYS, '[plugins.terminal-kitty.keys]\nchooser = "alt+x"\n'
                                               '[plugins.terminal-tmux.keys]\nchooser = "alt+x"\n'))
    wait_for(lambda: 'route alt+x chooser overlay ' in mappings(), 'Kitty did not take the new key')
    assert 'route alt+s chooser' not in mappings() and ' agents ' not in mappings(), mappings()
    wait_for(lambda: 'vendetta' in bound('M-x'), 'tmux did not take the new key')
    assert not bound('M-s'), bound('M-s')
    assert kitty_conf.read_text().count('include ') == 1, kitty_conf.read_text()
    print('PASS a changed key reaches Kitty and tmux without a restart, and the old one is gone')


def desktop_key(kitty, env, socket, config):
    """A desktop-wide key in a focused Kitty acts as Kitty's own mapping there."""
    before = {w['id'] for w in kitty.windows()}
    vendetta(env, socket, config, 'shortcut', 'chooser', '--key', 'alt+s', '--window', str(kitty.pid))
    overlay = wait_for(lambda: next((w['id'] for w in kitty.windows() if w['id'] not in before
                                     and w['user_vars'].get('vendetta_chooser')), None),
                       'The desktop key did not open the chooser in Kitty')
    wait_for(lambda: len(kitty.text(overlay).strip()) > 40, 'The chooser drew nothing')
    kitty.run('send-text', '--match', f'id:{overlay}', 'q')
    wait_for(lambda: all(w['id'] != overlay for w in kitty.windows()), 'The chooser did not close')
    print('PASS a desktop-wide key in a Kitty window opens the chooser there, as its own key would')

    # The worker offers Vendetta's actions, and the Kitty host its own, by name.
    control = owned_worker.Control(env, 'kitty-host-test')
    offered = wait_for(lambda: {action['name']: action for action in control.call('actions')['actions']}
                       if any(action['name'] == 'kitty:chooser' for action in control.call('actions')['actions'])
                       else None, 'The Kitty host offered no actions')
    control.close()
    assert offered['vendetta:chooser']['plugin'] == 'vendetta', offered
    assert offered['kitty:agents']['plugin'] == 'terminal-kitty', offered
    run = [word.replace('{key}', 'alt+s') for word in offered['kitty:chooser']['run']]
    assert run[-2:] == ['--terminal', 'kitty'], run
    before = {w['id'] for w in kitty.windows()}
    subprocess.run([*run, '--window', str(kitty.pid)], env=env, check=True, timeout=30)
    overlay = wait_for(lambda: next((w['id'] for w in kitty.windows() if w['id'] not in before
                                     and w['user_vars'].get('vendetta_chooser')), None),
                       'kitty:chooser did not open the chooser in Kitty')
    kitty.run('send-text', '--match', f'id:{overlay}', 'q')
    wait_for(lambda: all(w['id'] != overlay for w in kitty.windows()), 'The chooser did not close')
    print('PASS the worker and the Kitty host offer their actions, and kitty:chooser opens in Kitty')


def with_tmux(kitty, env, socket, config, temp):
    tmux = ['tmux', '-S', socket, '-f', '/dev/null']
    tmux_env = {**env}
    # Its panes' own repository names their project; a tmux session never does.
    project = temp / 'both'
    project.mkdir()
    subprocess.run(['git', 'init', '-q', str(project)], check=True, env=git_env.clean())
    subprocess.run([*tmux, 'new-session', '-d', '-s', 'both', '-c', str(project), '-x', '120', '-y', '40',
                    'sleep', '600'], env=tmux_env, check=True)
    subprocess.run([*tmux, 'new-window', '-t', 'both', '-c', str(project), 'sleep', '600'], env=tmux_env, check=True)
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
    client_shows_with_its_tab(kitty, env, tmux, tmux_env, client_window, temp)

    other = kitty.tab(env, 'sleep', '600', title='other')
    kitty.run('focus-window', '--match', f'id:{other}')
    target = first[0]
    # The chooser key in the window showing tmux opens over it, on Kitty's side.
    kitten = temp / 'state/vendetta/kitty/vendetta_kitten.py'
    answer = json.loads(kitty.run('kitten', f'--match=id:{client_window}', str(kitten), 'route', 'alt+s', 'chooser',
                                  'overlay', str(BINARY), '--socket', socket, '--config', str(config), 'tui'))
    assert answer == {'popup': 'overlay'}, answer
    overlay = wait_for(lambda: next((w['id'] for w in kitty.windows()
                                     if w['user_vars'].get('vendetta_chooser')), None), 'No overlay opened')
    # With agents listed, a project with none shows only once Esc asks for every project.
    wait_for(lambda: 'VENDETTA' in kitty.text(overlay), 'The chooser over tmux drew nothing')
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
        attempt['last'] = vendetta(env, socket, config, '--client', viewport, 'agent-focus', target, check=False)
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
    vendetta(env, socket, config, '--client', viewport, 'agent-focus', target)
    wait_for(lambda: active() == target, 'The tmux client did not switch from its own window')
    assert kitty.focused() == client_window
    print('PASS a Kitty viewport opens a tmux agent through its client, with no extra tab')

    # Alt+Z in the window showing tmux acts on that tmux client.
    refused = vendetta(env, socket, config, '--client', viewport, 'agents-layout', check=False)
    assert refused.returncode == 1 and 'both has no Agents yet' in refused.stderr, refused
    rpc = owned_worker.Control(env)
    managed = [rpc.call('create_agent', {'provider': 'codex', 'project': 'both', 'cwd': '/tmp', 'terminal': 'tmux'},
                        timeout=90)['pane'] for _ in range(2)]
    rpc.close()
    agents_window = subprocess.run([*tmux, 'display-message', '-p', '-t', managed[0], '#{window_id}'],
                                   env=tmux_env, capture_output=True, text=True, check=True).stdout.strip()
    def client():
        return subprocess.run([*tmux, 'list-clients', '-F', '#{window_id} #{window_zoomed_flag} #{pane_id}'],
                              env=tmux_env, capture_output=True, text=True).stdout.split()
    assert client()[0] != agents_window, client()
    layouts = {tab['id']: tab['layout'] for tab in kitty.tabs()}
    vendetta(env, socket, config, '--client', viewport, 'agents-layout')
    wait_for(lambda: client()[:2] == [agents_window, '0'], f'The tmux client did not show its Agents: {client()}')
    focus = client()[2]
    vendetta(env, socket, config, '--client', viewport, 'agents-layout')
    wait_for(lambda: client() == [agents_window, '1', focus], f'The tmux client did not zoom: {client()}')
    assert kitty.focused() == client_window, kitty.focused()
    assert {tab['id']: tab['layout'] for tab in kitty.tabs()} == layouts, kitty.tabs()
    print('PASS agents-layout in a Kitty window showing tmux acts on that tmux client')

    # Agents of both hosts together: each names its own, and a schedule still dispatches.
    rpc = owned_worker.Control(env)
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


def client_shows_with_its_tab(kitty, env, tmux, tmux_env, client_window, temp):
    """Who the owner is in the window a tmux client shows, as Kitty hides and shows its own window."""
    results = temp / 'probe'
    results.mkdir()
    (temp / 'probe.py').write_text(PROBE)
    front = kitty.focused()
    assert front != client_window, 'The client\'s tab is in front already'

    names = (f'probe{count}' for count in range(1, 100))

    def in_tmux(*command):
        subprocess.run([*tmux, 'new-window', '-t', 'both:', '-n', 'probe', *command], env=tmux_env, check=True)

    def in_overlay(*command):
        kitty.run('launch', '--type=overlay', f'--match=id:{client_window}', '--var=vendetta_chooser=1', *command)

    def ask(where):
        """A new process's owner call: a connection once granted stays so."""
        name = next(names)
        (results / f'{name}.in').write_text(
            'trust_project {"project_id": "local:host:0000000000000000", "trusted": false}\n')
        where(sys.executable, str(temp / 'probe.py'), str(owned_worker.control_socket(env)), str(results), name)
        answer = results / f'{name}.1.json'
        return json.loads(wait_for(lambda: answer.exists() and answer.read_text(), 'The probe did not answer'))

    plugin = Terminal(terminal_socket(env))
    viewport = f'kitty:{kitty.socket}:{client_window}'

    def listed(hidden):
        """Waits until the plugin lists the client's window so: the worker judges by that listing."""
        wait_for(lambda: any(found['id'] == viewport and found.get('hidden', False) == hidden
                             for found in plugin.call('viewports')),
                 f'The plugin did not list the client\'s window with hidden {hidden}')

    def refused():
        listed(True)
        answer = ask(in_tmux)
        assert 'pane no client of yours shows' in (answer.get('error') or ''), answer

    def accepted(where=in_tmux):
        listed(False)
        answer = ask(where)
        assert 'result' in answer, answer

    refused()
    kitty.run('focus-window', '--match', f'id:{client_window}')
    accepted()
    print('PASS a tmux client in a Kitty tab shows its window only while that tab shows')

    # Its tab stacks its windows: one opened in front of the client's hides it.
    layout = next(tab['layout'] for tab in kitty.tabs() if any(w['id'] == client_window for w in tab['windows']))
    assert layout == 'stack', layout
    before = kitty.run('launch', '--type=window', f'--match=id:{client_window}', 'sleep', '600')
    refused()
    kitty.run('close-window', f'--match=id:{before}')
    accepted()
    # The chooser's overlay over the client leaves it shown, and is the owner's itself.
    accepted(in_overlay)
    accepted()
    overlay = next(w['id'] for w in kitty.windows() if w['user_vars'].get('vendetta_chooser'))
    kitty.run('close-window', f'--match=id:{overlay}')
    print('PASS a window in front in a stacked tab hides the client behind it, and the chooser over it does not')
    kitty.run('focus-window', '--match', f'id:{front}')
    windows = subprocess.run([*tmux, 'list-windows', '-t', 'both', '-F', '#{window_id} #{window_name}'], env=tmux_env,
                             capture_output=True, text=True, check=True).stdout.splitlines()
    for window in windows:
        if window.endswith(' probe'):
            subprocess.run([*tmux, 'kill-window', '-t', window.split()[0]], env=tmux_env, check=True)


def fixture_agent(socket, env, tmux, pane):
    subprocess.run([*tmux, 'respawn-pane', '-k', '-t', pane, '-e', f"XDG_STATE_HOME={env['XDG_STATE_HOME']}",
                    '-e', f"FIXTURE_LOG={env['FIXTURE_LOG']}", env['FIXTURE']], env=env, check=True)


def main():
    assert BINARY.is_file() and TERMINAL_PLUGIN.is_file(), 'Build the test binaries first'
    if not shutil.which('kitty'):
        print('SKIP Kitty is not installed')
        return
    env = {**os.environ}
    for key in ('TMUX', 'TMUX_PANE', 'KITTY_WINDOW_ID', 'KITTY_LISTEN_ON', 'KITTY_CONFIG_DIRECTORY'):
        env.pop(key, None)
    runtime = Path(os.environ['XDG_RUNTIME_DIR'])
    with tempfile.TemporaryDirectory(prefix='mxk', dir=runtime) as short, \
            tempfile.TemporaryDirectory(prefix='vendetta-kitty-') as temporary:
        temp = Path(temporary)
        state = temp / 'state'
        (state / 'vendetta').mkdir(parents=True, mode=0o700)
        env['XDG_STATE_HOME'] = str(state)
        # The Kitty host adds its include to this kitty.conf, never the owner's.
        env['XDG_CONFIG_HOME'] = str(temp / 'config')
        kitty_conf = temp / 'config/kitty/kitty.conf'
        kitty_conf.parent.mkdir(parents=True)
        kitty_conf.write_text('')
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
        kitty = Kitty(Path(short), env, config=kitty_conf)
        config = temp / 'config.toml'
        config.write_text(
            'icons = "text"\ntui.focus = "tree"\n[harnesses]\ndefault = "codex"\n'
            f'[plugins.terminal-tmux]\nsocket = {json.dumps(socket)}\n'
            '[launch]\nterminal = "kitty"\n'
            f'[plugins.terminal-kitty]\ncommand = [{json.dumps(str(TERMINAL_PLUGIN))}]\n'
            # A panel would take the owner's focus; the overlay stays in the owned Kitty.
            f'sockets = ["unix:{kitty.socket}"]\ntab_labels = true\npopup = "overlay"\n'
            + owned_worker.TREE_LAYOUT + KEYS)
        try:
            with owned_worker.worker(BINARY, socket, config, env, temp / 'worker.log'):
                path = terminal_socket(env)
                wait_for(lambda: path.exists(), 'The Kitty host never served its socket', timeout=20)
                host = Terminal(path)
                assert host.call('hello')['kind'] == 'kitty'
                wait_for(lambda: host.call('panes'), 'The host listed nothing')
                kitty_only(kitty, host, env, socket, config, temp, project)
                key_routing(kitty, env, socket, config, temp)
                desktop_key(kitty, env, socket, config)
                with_tmux(kitty, env, socket, config, temp)
                shortcuts(kitty, env, socket, config, temp)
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
                terminal_socket(env).unlink()


if __name__ == '__main__':
    main()
