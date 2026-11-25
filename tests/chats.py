#!/usr/bin/env python3
"""Chats against an owned worker: the Master starts in Chats, in its folder,
and is marked master; `vendetta agent create` with no --project or --cwd
starts a chat there, in a folder of its own under XDG_DATA_HOME, not marked
master; list_tmux_sessions lists Chats first."""
import json
import os
import re
from pathlib import Path
import subprocess
import sys
import tempfile

import owned_worker
import teams
import tmux_control

BINARY = tmux_control.BINARY


def main():
    assert BINARY.is_file(), f'Build the test binary first: {BINARY}'
    with tempfile.TemporaryDirectory(prefix='vt-chats-') as temporary:
        temp = Path(temporary)
        socket = str(temp / 'tmux.sock')
        state = temp / 'state'
        hooks = state / 'vendetta'
        (hooks / 'history').mkdir(parents=True)
        hooks.chmod(0o700)
        bin_dir = temp / 'bin'
        bin_dir.mkdir()
        fake = bin_dir / 'omp'
        fake.write_text(teams.FAKE.format(python=sys.executable, temp=str(temp), hooks=str(hooks)))
        fake.chmod(0o755)
        work = temp / 'work'
        work.mkdir()
        env = {key: value for key, value in os.environ.items() if not key.startswith(('TMUX', 'VENDETTA'))}
        env.update({'TERM': 'xterm-256color', 'XDG_STATE_HOME': str(state),
                    'XDG_CONFIG_HOME': str(temp / 'config'), 'XDG_DATA_HOME': str(temp / 'data'),
                    'CLAUDE_CONFIG_DIR': str(temp / 'claude'), 'PI_CODING_AGENT_DIR': str(temp / 'omp'),
                    'PATH': str(bin_dir) + os.pathsep + os.environ['PATH']})
        master_folder = owned_worker.master_directory(env)
        chats_folder = owned_worker.chats_directory(env)
        config = temp / 'config.toml'
        config.write_text(owned_worker.tmux_table(socket) + owned_worker.master_start([fake]))
        env['VENDETTA_CONFIG'] = str(config)
        tmux = ['tmux', '-S', socket]
        # Sessions made before Chats, whose names sort ahead of it.
        subprocess.run([*tmux, '-f', '/dev/null', 'new-session', '-d', '-s', 'Alpha', '-c', str(work),
                        'sleep 900'], env=env, check=True)
        subprocess.run([*tmux, 'new-session', '-d', '-s', 'Beta', '-c', str(work), 'sleep 900'],
                       env=env, check=True)
        log = temp / 'worker.log'
        with owned_worker.worker(BINARY, socket, config, env, log):
            rpc = owned_worker.Control(env, 'chats-test')

            def agents():
                return {agent['pane']: agent for agent in rpc.call('list_agents')['agents']}

            started = rpc.call('start_master', timeout=90)
            assert master_folder.is_dir(), 'The worker did not make the Master\'s folder'
            master = teams.wait_for(lambda: agents().get(started['pane']), 'The Master was not listed')
            assert master['project'] == owned_worker.CHATS and master.get('master') is True, master
            assert Path(master['cwd']) == master_folder, (master['cwd'], master_folder)
            assert master['title'] == 'Master', master
            print('PASS the Master starts in Chats, in its folder under XDG_DATA_HOME, marked master')

            created = subprocess.run([str(BINARY), 'agent', 'create', '--provider', 'omp'],
                                     env=env, capture_output=True, text=True, timeout=90)
            assert created.returncode == 0, (created.stdout, created.stderr)
            receipt = json.loads(created.stdout)
            chat = teams.wait_for(lambda: agents().get(receipt['pane']), 'The chat was not listed')
            assert chat['project'] == owned_worker.CHATS, chat
            assert not chat.get('master'), chat
            folder = Path(chat['cwd'])
            assert folder.parent == chats_folder and folder.is_dir(), (folder, chats_folder)
            # Unnamed: the day and four random letters or digits.
            assert re.fullmatch(r'\d{4}-\d{2}-\d{2}-[a-z0-9]{4}', folder.name), folder
            listed = agents()
            assert [pane for pane, agent in listed.items() if agent.get('master')] == [started['pane']], listed
            print('PASS agent create with no project or cwd starts a chat in Chats, in a new folder '
                  'under XDG_DATA_HOME/vendetta/chats, not marked master; the Master stays marked')

            sessions = [session['tmux_session_name'] for session in rpc.call('list_tmux_sessions')['sessions']]
            assert sessions[0] == owned_worker.CHATS and {'Alpha', 'Beta'} <= set(sessions), sessions
            print('PASS list_tmux_sessions lists Chats first')
            rpc.close()
        subprocess.run([*tmux, 'kill-server'], env=env, capture_output=True)
    return 0


if __name__ == '__main__':
    sys.exit(main())
