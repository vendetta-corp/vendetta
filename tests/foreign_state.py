#!/usr/bin/env python3
"""Agents whose environment names another state directory, as an owned test's
fixtures do, stay off this worker wherever they run: in a Kitty started for that
state, in a pane of this worker's own tmux server, or in a terminal of no host.
No agent of theirs is listed and no project is filed for their folders.

The owned "real" worker finds Kitty from /proc as the owner's does; the foreign
Kitty is hidden and owned. Nothing touches the owner's terminals.
"""
import contextlib
import json
import os
from pathlib import Path
import shutil
import signal
import subprocess
import tempfile

import owned_worker
from plain_terminal_control import BINARY, wait_for
from kitty_terminal import FIXTURE, TERMINAL_PLUGIN, Terminal, Kitty, terminal_socket


def fixture_pids(state):
    """The fixtures reporting to `state`, by the records they wrote."""
    return {int(path.stem) for path in (state / 'vendetta').glob('*.json') if path.stem.isdigit()}


def main():
    assert BINARY.is_file() and TERMINAL_PLUGIN.is_file(), 'Build the test binaries first'
    if not shutil.which('kitty'):
        print('SKIP Kitty is not installed')
        return
    env = {**os.environ}
    for key in ('TMUX', 'TMUX_PANE', 'KITTY_WINDOW_ID', 'KITTY_LISTEN_ON', 'KITTY_CONFIG_DIRECTORY', 'KITTY_PID'):
        env.pop(key, None)
    runtime = Path(os.environ['XDG_RUNTIME_DIR'])
    with tempfile.TemporaryDirectory(prefix='mxf', dir=runtime) as short, \
            tempfile.TemporaryDirectory(prefix='vt-foreign-') as temporary:
        temp = Path(temporary)
        own_state, foreign_state = temp / 'state', temp / 'foreign-state'
        for state in (own_state, foreign_state):
            (state / 'vendetta').mkdir(parents=True, mode=0o700)
        env['XDG_STATE_HOME'] = str(own_state)
        env['XDG_CONFIG_HOME'] = str(temp / 'config')
        (temp / 'config/kitty').mkdir(parents=True)
        (temp / 'config/kitty/kitty.conf').write_text('')
        env['CLAUDE_CONFIG_DIR'] = str(temp / 'claude-config')
        env['FIXTURE_LOG'] = str(temp / 'fixture.log')
        fake_bin = temp / 'bin'
        fake_bin.mkdir()
        fixture = fake_bin / 'codex'
        fixture.write_text(FIXTURE)
        fixture.chmod(0o755)
        env['PATH'] = f"{fake_bin}{os.pathsep}{env['PATH']}"
        foreign = {**env, 'XDG_STATE_HOME': str(foreign_state)}
        own_repo = owned_worker.git_repo(temp / 'own')
        kitty_repo = owned_worker.git_repo(temp / 'foreign-kitty')
        bare_repo = owned_worker.git_repo(temp / 'foreign-bare')
        # No repository: this worker's own tmux session files its folder, as any of its sessions.
        pane_folder = temp / 'foreign-pane'
        pane_folder.mkdir()
        socket = str(Path(short) / 'tmux.sock')
        tmux = ['tmux', '-S', socket]
        config = temp / 'config.toml'
        config.write_text(
            f'[plugins.terminal-tmux]\nsocket = {json.dumps(socket)}\n'
            # No `sockets`: Kitty is found from /proc, as on the owner's machine.
            f'[plugins.terminal-kitty]\ncommand = [{json.dumps(str(TERMINAL_PLUGIN))}]\n')
        kitties = []
        bare = None
        try:
            with owned_worker.worker(BINARY, socket, config, env, temp / 'worker.log'):
                rpc = owned_worker.Control(env)
                # Another state's agents: in this worker's own tmux server,
                subprocess.run([*tmux, 'new-session', '-d', '-s', 'foreign', '-c', str(pane_folder),
                                '-e', f"XDG_STATE_HOME={foreign_state}", '-e', f"FIXTURE_LOG={env['FIXTURE_LOG']}",
                                str(fixture)], env=env, check=True)
                # in a Kitty of that state, as tests/kitty_terminal.py's,
                (Path(short) / 'foreign').mkdir()
                kitties.append(Kitty(Path(short) / 'foreign', foreign))
                kitties[-1].tab(foreign, str(fixture), cwd=str(kitty_repo), title='foreign')
                # and in a terminal of no host, detached from this test's own terminal.
                main_fd, terminal = os.openpty()
                subprocess.run(['setsid', '-f', str(fixture)], cwd=bare_repo, env=foreign,
                               stdin=terminal, stdout=terminal, stderr=terminal, check=True)
                os.close(terminal)
                bare = main_fd
                foreign_pids = wait_for(lambda: len(pids := fixture_pids(foreign_state)) == 3 and pids,
                                        'The foreign fixtures did not all start')
                # This worker's own agent, in a Kitty of its state started after the
                # foreign one: once it is listed, the Kitty host has read both.
                (Path(short) / 'own').mkdir()
                kitties.append(Kitty(Path(short) / 'own', env))
                kitties[-1].tab(env, str(fixture), cwd=str(own_repo), title='own')
                own_pid = wait_for(lambda: next(iter(fixture_pids(own_state)), None), 'The own fixture did not start')

                def agents():
                    return rpc.call('list_agents')['agents']
                wait_for(lambda: any(agent['pid'] == own_pid and agent['server_key'].startswith('kitty:')
                                     for agent in agents()), f'The own agent was never listed in its Kitty: {agents()}')
                listed = {agent['pid'] for agent in agents()}
                assert not listed & foreign_pids, f'Another state\'s agents listed: {listed & foreign_pids}'
                panes = json.dumps(Terminal(terminal_socket(env)).call('panes'))
                assert str(kitty_repo) not in panes and str(kitties[0].pid) not in panes, panes
                print('PASS no agent of another state directory is listed, in a pane, a Kitty, or no host')

                def paths():
                    return [checkout['path'] for project in rpc.call('list_projects')['projects']
                            for checkout in project['checkouts']]
                wait_for(lambda: str(own_repo) in paths(), f'The own project was never filed: {paths()}')
                foreign_folders = (str(kitty_repo), str(bare_repo))
                assert not [path for path in paths() if path.startswith(foreign_folders)], paths()
                print('PASS no project is filed for another state directory\'s folders')
        except BaseException:
            with contextlib.suppress(OSError):
                print((temp / 'worker.log').read_text(errors='replace')[-3000:])
            raise
        finally:
            for pid in fixture_pids(foreign_state) | fixture_pids(own_state):
                with contextlib.suppress(ProcessLookupError):
                    os.kill(pid, signal.SIGTERM)
            if bare is not None:
                os.close(bare)
            with contextlib.suppress(Exception):
                subprocess.run([*tmux, 'kill-server'], capture_output=True, timeout=10)
            for kitty in kitties:
                kitty.close()


if __name__ == '__main__':
    main()
