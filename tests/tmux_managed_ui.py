#!/usr/bin/env python3
"""Isolated rendered new-agent flow; only disposable synthetic providers execute.

Run after integration: python3 tests/tmux_managed_ui.py --binary PATH.
"""
import argparse
import contextlib
import fcntl
import json
import os
from pathlib import Path
import re
import pty
import struct
import subprocess
import sys
import tempfile
import time
import termios

import owned_worker
from fixtures import pane_input  # noqa: E402
from fixtures import build  # noqa: E402
from fixtures import git_env  # noqa: E402


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--binary', type=Path, default=build.BIN / 'vendetta')
    binary = parser.parse_args().binary.resolve()
    with tempfile.TemporaryDirectory(prefix='vt-mu-') as temporary:
        root = Path(temporary)
        fake_bin = root / 'bin'
        fake_bin.mkdir()
        launches = root / 'launches.jsonl'
        received = root / 'input.bin'
        cwd = root / "literal ' cwd #{pane_id}"
        cwd.mkdir()
        # A repository: its agents are one project, whichever session shows them.
        subprocess.run(['git', 'init', '-q', str(cwd)], check=True, env=git_env.clean())
        env = dict(os.environ, TERM='xterm-256color', PATH=str(fake_bin) + os.pathsep + os.environ['PATH'],
                   XDG_STATE_HOME=str(root / 'state'), XDG_CONFIG_HOME=str(root / 'config'),
                   XDG_DATA_HOME=str(root / 'data'), XDG_CACHE_HOME=str(root / 'cache'),
                   CLAUDE_CONFIG_DIR=str(root / 'claude-config'))
        for name in ('TMUX', 'TMUX_PANE', 'VENDETTA_SESSION_PROFILE'):
            env.pop(name, None)
        for provider in ('codex', 'omp', 'claude', 'opencode'):
            executable = fake_bin / provider
            executable.write_text(f'#!{sys.executable}\n'
                'import ctypes, json, os, sys, tty\n'
                f'ctypes.CDLL(None).prctl(15, {provider.encode()!r}, 0, 0, 0)\n'
                f'with open({str(launches)!r}, "a") as log:\n'
                f'    log.write(json.dumps(dict(provider={provider!r}, argv=sys.argv[1:], cwd=os.getcwd(), pane=os.environ["TMUX_PANE"], tmux=os.environ["TMUX"], pid=os.getpid(), profile=os.environ.get("VENDETTA_SESSION_PROFILE"))) + "\\n")\n'
                'tty.setraw(0)\nos.write(1, b"MANAGED UI FIXTURE READY")\n'
                f'with open({str(received)!r}, "ab", buffering=0) as log:\n'
                '    while True:\n        data = os.read(0, 4096)\n        if not data: break\n        log.write(data)\n')
            executable.chmod(0o755)
        socket = str(root / 'tmux.sock')
        config = root / 'chooser.toml'
        config.write_text('tui.view = "all"\nicons = "text"\ntui.expand = "panes"\ntui.sort = "name"\n'
                          'tui.refresh_ms = 250\ntui.confirm_jumps = true\n[tui.history]\nenabled = false\n'
                          '[tui.preview]\nenabled = true\nmin_width = 60\n[tui.compact]\nmode = "never"\n'
                          '[tui.keys]\npreview_enter = ["F8"]\n'
                          + owned_worker.TREE_LAYOUT +
                          f'[plugins.terminal-tmux]\nsocket = {socket!r}\n'
                          '[harnesses]\ndefault = "claude"\n'
                          '[harnesses.omp]\nmodels = ["fixture-model"]\n'
                          '[[master.sessions.profiles]]\nname = "limited"\nprovider = "omp"\ntools = []\nskills = []\n')

        def tmux(*args):
            return subprocess.check_output(['tmux', '-S', socket, *args], env=env, text=True).strip()

        def screen():
            return tmux('capture-pane', '-p', '-t', chooser).replace('\u00a0', ' ')

        def wait(check, description):
            deadline = time.monotonic() + 12
            while time.monotonic() < deadline:
                if check():
                    return
                time.sleep(.08)
            raise AssertionError(description + '\n' + screen())

        def key(*args):
            tmux('send-keys', '-t', chooser, *args)
            pane_input.read_by(tmux, chooser)

        def text(value):
            tmux('send-keys', '-t', chooser, '-l', '--', value)
            pane_input.read_by(tmux, chooser)

        def replace(old, new):
            if old:
                key(*(['BSpace'] * len(old)))
            text(new)

        def past_provider():
            # The Login row follows the provider where it runs on any login.
            key('Tab')
            wait(lambda: re.search(r'▌\s*(Login|Project)', screen()), 'focus did not leave the provider')
            if re.search(r'▌\s*Login', screen()):
                key('Tab')

        def records():
            return [json.loads(line) for line in launches.read_text().splitlines()] if launches.exists() else []

        def native(record, *args):
            assert record['tmux'].split(',')[0] == socket
            return tmux(*args)

        def alive(record):
            return native(record, 'display-message', '-p', '-t', record['pane'], '#{pane_pid}') == str(record['pid'])

        def client_location(name):
            rows = tmux('list-clients', '-F', '#{client_name}\t#{session_name}\t#{window_id}\t#{pane_id}')
            return dict(row.split('\t', 1) for row in rows.splitlines())[name].split('\t')

        clients = []

        def attach(project):
            master_fd, slave_fd = pty.openpty()
            fcntl.ioctl(slave_fd, termios.TIOCSWINSZ, struct.pack('HHHH', 32, 120, 0, 0))
            def controlling_terminal():
                os.setsid()
                fcntl.ioctl(0, termios.TIOCSCTTY, 0)
            process = subprocess.Popen(['tmux', '-S', socket, 'attach-session', '-t', '=' + project],
                                       env=env, stdin=slave_fd, stdout=slave_fd, stderr=slave_fd,
                                       preexec_fn=controlling_terminal)
            name = os.ttyname(slave_fd)
            clients.append((process, master_fd, slave_fd, name))
            wait(lambda: name in tmux('list-clients', '-F', '#{client_name}').splitlines(), 'owned client did not attach')
            return name

        stack = contextlib.ExitStack()
        try:
            tmux('-f', '/dev/null', 'new-session', '-d', '-s', 'alpha', '-c', str(root), '-x', '120', '-y', '32', '/bin/sh', '-i')
            tmux('set-option', '-g', 'remain-on-exit', 'on')
            stack.enter_context(owned_worker.worker(binary, socket, config, env, root / 'worker.log'))
            project_tabs = tmux('list-windows', '-t', '=alpha', '-F', '#{window_id}')
            ordinary_pane, ordinary_pid = tmux(
                'display-message', '-p', '-t', '=alpha:', '#{pane_id}\t#{pane_pid}').split('\t')
            chooser = tmux('new-session', '-d', '-P', '-F', '#{pane_id}', '-s', 'chooser', '-x', '120', '-y', '32',
                           str(binary.with_name("vendetta-tui")), '--socket', socket, '--config', str(config))
            wait(lambda: 'alpha' in screen(), 'project not rendered')
            key('Home', 'n')
            wait(lambda: 'New agent' in screen() and re.search(r'Project\s+alpha', screen()), 'new agent did not seed project')
            key('Escape')
            pane_input.quiet()
            assert not records(), 'cancel launched a provider'
            key('n')
            wait(lambda: re.search(r'Provider\s+‹ Claude ›', screen()), 'configured default provider not preselected')
            # Providers cycle in the order the worker lists harnesses, which grows
            # while its harness plugins start: press until OMP shows.
            deadline = time.monotonic() + 12
            while not re.search(r'Provider\s+‹ OMP ›', screen()) and time.monotonic() < deadline:
                key('Right')
                time.sleep(.15)
            wait(lambda: re.search(r'Provider\s+‹ OMP ›', screen()), 'provider selection failed')
            past_provider()
            key('Tab')
            # A project with places asks for one before the folder.
            if re.search(r'▌\s*Place', screen()):
                key('Tab')
            replace(str(root), str(cwd))
            key('Tab', 'Right')
            wait(lambda: re.search(r'Profile\s+‹ limited ›', screen()), 'configured profile not selectable')
            key('Tab')
            text('fixture-model')
            # It stands on medium.
            key('Tab', 'Left')
            wait(lambda: re.search(r'Model\s+fixture-model', screen()) and re.search(r'Effort\s+‹ low ›', screen()),
                 'model and effort not selectable')
            key('Enter')
            wait(lambda: 'Launch this agent?' in screen(), 'launch confirmation missing')
            assert not records(), 'review dispatched before confirmation'
            key('Enter')
            wait(lambda: len(records()) == 1 and 'New agent' not in screen(), 'launch receipt did not return to tree')
            first = records()[0]
            assert first['provider'] == 'omp' and first['cwd'] == str(cwd), first
            assert '--no-tools' in first['argv'] and '--no-skills' in first['argv'] and first['profile'], first
            assert '--model=fixture-model' in first['argv'] and '--thinking=low' in first['argv'], first
            assert set(project_tabs.splitlines()) < set(tmux('list-windows', '-t', '=alpha', '-F', '#{window_id}').splitlines())
            project_tabs = tmux('list-windows', '-t', '=alpha', '-F', '#{window_id}')
            metadata = json.loads(native(first, 'show-options', '-p', '-v', '-t', first['pane'], '@vendetta_launch'))
            assert metadata['project'] == 'alpha', metadata
            assert first['tmux'].split(',')[0] == socket
            assert str(first['pid']) in tmux('list-panes', '-a', '-F', '#{pane_pid}').splitlines()
            assert native(first, 'display-message', '-p', '-t', first['pane'], '#{session_name}:#{window_index}') == 'alpha:0'
            wait(lambda: 'MANAGED UI FIXTURE READY' in screen(), 'new exact target was not selected for preview')
            # The preview fits the agent's pane in its unseen Agents window;
            # typing into it changes nothing more.
            time.sleep(1)  # sleep-ok: the preview's fit of the pane has no event to wait on
            original_size = native(first, 'display-message', '-p', '-t', first['pane'], '#{pane_width}x#{pane_height}')
            key('F8')
            text('preview-only-input')
            wait(lambda: received.exists() and b'preview-only-input' in received.read_bytes(), 'preview input missed exact agent')
            assert native(first, 'display-message', '-p', '-t', first['pane'], '#{pane_width}x#{pane_height}') == original_size
            ordinary_now = tmux('display-message', '-p', '-t', ordinary_pane, '#{pane_pid}')
            assert ordinary_now == ordinary_pid, (ordinary_pane, ordinary_pid, ordinary_now,
                tmux('list-panes', '-a', '-F', '#{session_name} #{pane_id} #{pane_pid} #{pane_start_command}'))
            assert 'preview-only-input' not in tmux('capture-pane', '-p', '-t', ordinary_pane)
            key('F8')
            key('n')
            past_provider()
            key('C-u')
            text('beta')
            key('Enter')
            wait(lambda: 'Launch this agent?' in screen(), 'second project review missing')
            key('Enter')
            wait(lambda: len(records()) == 2 and 'New agent' not in screen(), 'second logical project launch failed')
            second = records()[1]
            assert native(second, 'display-message', '-p', '-t', second['pane'], '#{session_name}:#{window_index}') == 'beta:0'
            # Both start in the folder's repository: one project, whatever their sessions.
            wait(lambda: "▾ literal ' cwd" in screen() and len(re.findall(r'MANAGED|python3', screen())) >= 2,
                 'the repository did not list both agents')
            assert '▾ beta' not in screen(), screen()
            assert '▾ vendetta-managed' not in screen(), screen()
            assert tmux('list-windows', '-t', '=alpha', '-F', '#{window_id}') == project_tabs
            ordinary = tmux('new-window', '-d', '-P', '-F', '#{window_id}', '-t', '=beta:', '-n', 'ordinary', '/bin/sh')
            wait(lambda: 'ordinary' in screen(), 'ordinary project window did not appear')
            assert f"Preview · {second['pane']}" in screen(), 'ordinary window creation lost managed selection'
            tmux('kill-window', '-t', ordinary)
            wait(lambda: 'ordinary' not in screen(), 'ordinary project window did not disappear')
            assert f"Preview · {second['pane']}" in screen(), 'ordinary window closure lost managed selection'
            for width, height in ((40, 12), (30, 8)):
                key('n')
                tmux('resize-window', '-t', chooser, '-x', str(width), '-y', str(height))
                wait(lambda: 'New agent' in screen() and 'cancel' in screen(), 'compact launch dialog unusable')
                past_provider()
                key('Tab')
                if re.search(r'▌\s*Place', screen()):
                    key('Tab')
                wait(lambda: re.search(r'▌\s*Folder', screen()), 'focused cwd is clipped')
                key('Enter')
                wait(lambda: 'Launch this agent?' in screen() and 'cancel' in screen(), 'compact confirmation obscured')
                key('Escape')
                pane_input.quiet()
                assert len(records()) == 2, 'compact cancel unexpectedly launched'
                # Return to full dimensions before the main tree handles n.
                tmux('resize-window', '-t', chooser, '-x', '120', '-y', '32')
            assert str(second['pid']) in tmux('list-panes', '-a', '-F', '#{pane_pid}').splitlines()
            assert set(tmux('list-sessions', '-F', '#{session_name}').splitlines()) == {'alpha', 'beta', 'chooser'}
            alpha_session = tmux('display-message', '-p', '-t', ordinary_pane, '#{session_id}')
            tmux('set-hook', '-g', 'client-session-changed[7]',
                 'set-option -g @owned-global-fired yes')
            tmux('set-hook', '-t', alpha_session, 'client-session-changed[8]',
                 'set-option -g @owned-local-fired yes')
            global_hook = tmux('show-hooks', '-g', 'client-session-changed[7]')
            local_hook = tmux('show-hooks', '-t', alpha_session, 'client-session-changed[8]')
            client_name = attach('alpha')
            other_client = attach('alpha')
            # Reopen chooser with an explicit public client so Enter is exact, as a picker, as the
            # terminal's key launches it: there Enter on an agent goes to its pane, not its chat.
            tmux('respawn-pane', '-k', '-t', chooser, str(binary.with_name("vendetta-tui")), '--socket', socket,
                 '--client', client_name, '--config', str(config), '--picker')
            wait(lambda: "▾ literal ' cwd" in screen(), 'managed projects missing after chooser reopen')
            key('/')
            text('beta')
            key('Enter', 'End', 'Enter')
            wait(lambda: client_location(client_name)[0] == 'beta',
                 'Enter did not open a real beta project tab')
            _, agents_window, selected = client_location(client_name)
            assert selected == second['pane'], 'Enter opened something other than the native pane'
            assert (tmux('display-message', '-p', '-t', selected, '#{window_zoomed_flag}') == '1'
                    or len(tmux('list-panes', '-t', agents_window, '-F', '#{pane_id}').splitlines()) == 1)
            wait(lambda: 'MANAGED UI FIXTURE READY' in tmux('capture-pane', '-p', '-t', selected),
                 'native pane did not display provider output')
            assert client_location(other_client)[0] == 'alpha'
            assert alive(first) and alive(second)
            assert tmux('list-windows', '-t', '=alpha', '-F', '#{window_id}') == project_tabs
            user_window = tmux('new-window', '-d', '-t', '=beta:', '-n', 'user-window', '-P', '-F', '#{window_id}', '/bin/sh')
            tmux('switch-client', '-c', other_client, '-t', '=beta')
            tmux('switch-client', '-c', client_name, '-t', '=alpha')
            assert agents_window in tmux('list-windows', '-t', '=beta', '-F', '#{window_id}').splitlines()
            tmux('switch-client', '-c', other_client, '-t', '=alpha')
            assert agents_window in tmux('list-windows', '-t', '=beta', '-F', '#{window_id}').splitlines(), \
                'Pinned Agents tab disappeared when the final client left'
            assert user_window in tmux('list-windows', '-t', '=beta', '-F', '#{window_id}').splitlines()
            assert alive(first) and alive(second), 'Switching projects killed a native agent'
            assert tmux('display-message', '-p', '-t', ordinary_pane, '#{pane_pid}') == ordinary_pid
            assert tmux('show-hooks', '-g', 'client-session-changed[7]') == global_hook
            assert tmux('show-hooks', '-t', alpha_session, 'client-session-changed[8]') == local_hook
            assert tmux('show-options', '-gqv', '@owned-global-fired') == 'yes'
            assert tmux('show-options', '-gqv', '@owned-local-fired') == 'yes'
            assert tmux('list-windows', '-t', '=alpha', '-F', '#{window_id}') == project_tabs
            print('PASS native Agents placement, exact preview/input, zoomed Enter, pinned tabs, multi-client preservation, user-window and PID preservation')
            print('PASS managed UI cancel/confirmation, profile, literal cwd, logical grouping, stable selection and compact controls')
        finally:
            stack.close()
            for process, master_fd, slave_fd, name in clients:
                subprocess.run(['tmux', '-S', socket, 'detach-client', '-t', name],
                               env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, check=False)
                process.wait(timeout=5)
                os.close(master_fd)
                os.close(slave_fd)
            subprocess.run(['tmux', '-S', socket, 'kill-server'], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, check=False)


if __name__ == '__main__':
    main()
