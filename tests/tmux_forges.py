#!/usr/bin/env python3
"""The fake forge's Issues page in the chooser on an owned tmux server: the
real `vendetta-forges` plugin (`fake = true`) beside the dashboard's
overview as a tab; Enter on an item opens its page on request; Copy link
puts its URL on the clipboard through OSC 52 (tmux's buffer, with
`set-clipboard on`) and says so; Send to agent picks a live agent and opens
the message with the item's draft; New agent opens the launch dialog in the
item's project, the draft its first message. On the list, a row's actions
menu (`a`) copies its link without opening it.

Usage, after cargo build --profile itest --locked: tests/tmux_forges.py
"""
import contextlib
import fcntl
import json
import os
import re
from pathlib import Path
import pty
import select
import struct
import subprocess
import sys
import tempfile
import termios
import time

import owned_worker
from fixtures import pane_input  # noqa: E402
from fixtures import build  # noqa: E402

BOOT = Path('/proc/sys/kernel/random/boot_id').read_text().strip()
ROOT = Path(__file__).resolve().parents[1]
BINARY = build.BIN / 'vendetta'
TUI = BINARY.with_name('vendetta-tui')
SERVER = f'codex-tui-vendetta-forges-{os.getpid()}'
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


def wait_for(fn, description, timeout=20):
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
    pane_input.read_by(tmux, chooser)
    drain()


def text(value):
    tmux('send-keys', '-t', chooser, '-l', '--', value)
    pane_input.read_by(tmux, chooser)


def stat_start(pid):
    return Path(f'/proc/{pid}/stat').read_text().rsplit(')', 1)[1].split()[19]



def selected():
    """The focused line: the one with the selection bar."""
    return next((line for line in screen().splitlines() if '▌' in line), '')


def focused(label):
    """Whether `label` is selected: on the selection bar's line, or drawn
    reversed, as a focused button is."""
    if label in selected():
        return True
    reverse = False
    for params, run in re.findall(r'\x1b\[([0-9;]*)m([^\x1b]*)',
                                  tmux('capture-pane', '-p', '-e', '-t', chooser)):
        codes = params.split(';')
        if codes == [''] or '0' in codes or '27' in codes:
            reverse = False
        if '7' in codes:
            reverse = True
        if reverse and label in run:
            return True
    return False


def focus(label, description, limit=40, step='Down'):
    """Selects `label`, moving by `step`: Down along rows; along a row of
    buttons, from its first, Right."""
    if step == 'Right':
        for _ in range(6):
            key('Left')
    back = {'Down': 'Up', 'Right': 'Left'}[step]
    for move in (step, back):
        for _ in range(limit):
            if focused(label):
                return
            key(move)
    raise AssertionError(f'{description}\n{screen()}')


for name in ('vendetta', 'vendetta-tui', 'vendetta-dashboard', 'vendetta-forges'):
    assert BINARY.with_name(name).is_file(), f'Build {name} first: cargo build --profile itest --locked'
master, slave = pty.openpty()
fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack('HHHH', 50, 200, 0, 0))
client = None
client_name = None
chooser = None
stack = contextlib.ExitStack()
captures = Path(os.environ.get('VENDETTA_FORGES_CAPTURES', '')) if os.environ.get('VENDETTA_FORGES_CAPTURES') else None


def capture(name):
    if captures:
        captures.mkdir(parents=True, exist_ok=True)
        (captures / f'{name}.txt').write_text(screen() + '\n')


with tempfile.TemporaryDirectory(prefix='vendetta-forges-') as temp:
    state = Path(temp) / 'state'
    ENV['XDG_STATE_HOME'] = str(state)
    config = Path(temp) / 'config.toml'
    try:
        tmux('-f', '/dev/null', 'new-session', '-d', '-s', 'alpha', '-n', 'agents', '-x', '200', '-y', '50',
             '-c', temp, "printf 'forges-live\\n'; exec sleep 300")
        first = tmux('display-message', '-p', '-t', 'alpha:agents', '#{pane_id}')
        tmux('new-session', '-d', '-s', 'chooser-home', '-n', 'home', 'sleep 300')
        # OSC 52 from a pane sets tmux's buffer.
        tmux('set-option', '-s', 'set-clipboard', 'on')
        socket = tmux('display-message', '-p', '#{socket_path}')

        def controlling_terminal():
            os.setsid()
            fcntl.ioctl(slave, termios.TIOCSCTTY, 0)

        client = subprocess.Popen(['tmux', '-L', SERVER, 'attach-session', '-t', 'chooser-home'],
                                  stdin=slave, stdout=slave, stderr=slave, env=ENV,
                                  preexec_fn=controlling_terminal)
        client_name = wait_for(lambda: tmux('list-clients', '-F', '#{client_name}'), 'no test client')

        vendetta_state = state / 'vendetta'
        vendetta_state.mkdir(parents=True)
        vendetta_state.chmod(0o700)
        worker_config = Path(temp) / 'worker.toml'
        worker_config.write_text(owned_worker.tmux_table(socket) + '[plugins.dashboard]\n'
                                 '[plugins.forges]\nfake = true\n')
        worker_log = Path(temp) / 'worker.log'
        stack.enter_context(owned_worker.worker(BINARY, socket, worker_config, ENV, worker_log))
        server = tmux('display-message', '-p', '#{socket_path},#{pid}')
        server += ',' + stat_start(server.rsplit(',', 1)[1]) + ',' + BOOT
        pid = int(tmux('display-message', '-p', '-t', first, '#{pane_pid}'))
        tmux('select-pane', '-t', first, '-T', 'Forges helper')
        record = dict(boot=BOOT, server=server, pane=first,
                      tmux_session=tmux('display-message', '-p', '-t', first, '#{session_id}'),
                      provider='codex', pid=pid, process_start=stat_start(pid),
                      session_id='forges-helper', state='idle', detail='',
                      updated_ms=int(time.time() * 1000), title='Forges helper', project='alpha',
                      tab='agents', cwd=temp, session_file='')
        (vendetta_state / f'{pid}.json').write_text(json.dumps(record))

        config.write_text('tui.view = "all"\nicons = "text"\ntui.refresh_ms = 250\n'
                          '[tui.compact]\nmode = "never"\n' + owned_worker.TREE_LAYOUT)
        command = ['env', f'XDG_STATE_HOME={state}', str(TUI), '--socket', socket,
                   '--client', client_name, '--config', str(config), '--overview']
        chooser = tmux('new-window', '-P', '-F', '#{pane_id}', '-t', 'chooser-home:', '-n', 'chooser', *command)
        tmux('switch-client', '-c', client_name, '-t', chooser)
        tmux('resize-window', '-t', chooser, '-x', '160', '-y', '45')

        # The Issues tab beside the overview, its badge the owner's open items.
        wait_for(lambda: 'Overview' in screen() and 'Issues' in screen(),
                 'the Issues tab did not show beside the overview', timeout=40)
        key('Tab')
        page = wait_for(lambda: s if all(word in (s := screen()) for word in
                        ('Issues and pull requests', 'Crash when the config is empty',
                         'Retry uploads on a dropped link', 'Closed in the last 30 days', 'Typo in the README'))
                        else None, 'Tab did not draw the fake forge\'s Issues page', timeout=40)
        # The fake makes a repo per project (me/alpha, me/chooser-home), or me/app before the
        # plugin has read them: the item opened below names its own.
        assert re.search(r'me/[a-z0-9-]+ #1 ', page), page
        capture('issues')
        print('PASS the Issues page draws the fake forge\'s open and closed items as a nav tab')

        # A row's actions menu: its three actions; Copy link copies without opening the item.
        focus('Retry uploads on a dropped link', 'no row reached the item to copy')
        assert 'actions' in screen(), screen()
        key('a')
        wait_for(lambda: all(word in screen() for word in ('New agent', 'Send to agent', 'Copy link')),
                 'a did not open the row\'s actions menu')
        capture('row-menu')
        key('Down', 'Down', 'Enter')
        copied = wait_for(lambda: re.search(r'Copied (https://git\.example\.dev/me/[a-z0-9-]+/(?:issues|pulls)/\d+)',
                                            screen()), 'the row\'s Copy link did not say it copied').group(1)
        wait_for(lambda: copied in tmux('show-buffer'), 'the row\'s URL never reached the clipboard')
        assert 'Issues and pull requests' in screen() and not copied.endswith('/issues/1'), screen()
        print('PASS a row\'s actions menu copies its link without opening the item')

        # Enter on an item opens its page, built on request.
        focus('Crash when the config is empty', 'no row reached the first item')
        key('Enter')
        opened = wait_for(lambda: s if re.search(r'Issue #1 in me/[a-z0-9-]+ ', s := screen())
                          and 'Copy link' in s and 'Send to agent' in s else None,
                          'Enter did not open the item\'s page')
        repo = re.search(r'Issue #1 in (me/[a-z0-9-]+) ', opened).group(1)
        capture('item')
        print('PASS Enter on an item opens its page with its buttons')

        # Copy link: OSC 52 reaches tmux's buffer, and the status says so.
        url = f'https://git.example.dev/{repo}/issues/1'
        focus('Copy link', 'Copy link was never selected', limit=6, step='Right')
        key('Enter')
        wait_for(lambda: f'Copied {url}' in screen(), 'Copy link did not say it copied')
        wait_for(lambda: url in tmux('show-buffer'), 'the URL never reached the clipboard')
        capture('copied')
        print('PASS Copy link puts the URL on the clipboard through OSC 52 and says so')

        # Send to agent: the live agents, then the message with the draft.
        focus('Send to agent', 'Send to agent was never selected', limit=6, step='Right')
        key('Enter')
        wait_for(lambda: 'Forges helper' in screen() and 'write the message' in screen(),
                 'Send to agent did not list the live agents')
        capture('forward-picker')
        key('Enter')
        wait_for(lambda: 'Message Forges helper' in screen()
                 and f'Issue #1 in {repo}: Crash when the config is empty' in screen(),
                 'picking the agent did not open the message with the draft')
        capture('forward-message')
        key('Escape')
        wait_for(lambda: 'Message Forges helper' not in screen(), 'Esc did not close the message')
        print('PASS Send to agent picks a live agent and opens the message with the item\'s draft')

        # New agent: the launch dialog in the item's project, the draft its first message.
        focus('New agent', 'New agent was never selected', limit=6, step='Right')
        key('Enter')
        dialog = wait_for(lambda: s if 'First message' in (s := screen()) else None,
                          'New agent did not open the launch dialog with the draft')
        assert f'Issue #1 in {repo}' in dialog, dialog
        capture('new-agent')
        key('Escape')
        print('PASS New agent opens the launch dialog in the item\'s project (when mapped) with its draft')
    except BaseException:
        if 'worker_log' in dir() and worker_log.exists():
            sys.stderr.write(worker_log.read_text(errors='replace')[-4000:])
        raise
    finally:
        stack.close()
        # Detach the owned client before terminating only this unique test server.
        if client and client.poll() is None and client_name:
            subprocess.run(['tmux', '-L', SERVER, 'detach-client', '-t', client_name],
                           env=ENV, capture_output=True)
        subprocess.run(['tmux', '-L', SERVER, 'kill-server'], env=ENV, capture_output=True)
        if client:
            try:
                client.wait(timeout=20)
            except subprocess.TimeoutExpired:
                client.kill()
                client.wait(timeout=5)
        os.close(master)
        os.close(slave)
