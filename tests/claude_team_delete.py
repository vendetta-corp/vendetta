#!/usr/bin/env python3
"""Members that never took a prompt leave their team when deleted: an owned worker on an
owned tmux server, real Claude Code against a synthetic loopback model with an owned
CLAUDE_CONFIG_DIR and a dummy key. Claude writes no transcript before its first prompt, so
the history never records such a conversation. Deleting a live one stops it and drops it
from its team; one whose process ended is still named by its key, and `vendetta agent
release` and `vendetta agent delete` drop it."""
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

import owned_worker
from fixtures import anthropic_model, build, waiting

BINARY = build.BIN / 'vendetta'
KEY = 'sk-ant-api03-' + 'm' * 80


def main():
    assert BINARY.is_file(), f'Build the test binary first: {BINARY}'
    if not shutil.which('claude'):
        print('SKIP Claude Code is not installed')
        return
    server = anthropic_model.serve(lambda text, request: 'Ready.')
    # Short names: the Mod's helper keeps sockets under the state folder.
    root = Path(tempfile.mkdtemp(prefix='vt-ctd-', dir='/tmp'))
    try:
        env = {key: value for key, value in os.environ.items()
               if not key.startswith(('TMUX', 'VENDETTA', 'CLAUDE', 'ANTHROPIC'))}
        for variable, name in (('XDG_STATE_HOME', 's'), ('XDG_CONFIG_HOME', 'c'),
                               ('XDG_DATA_HOME', 'd'), ('XDG_CACHE_HOME', 'k')):
            (root / name).mkdir(mode=0o700)
            env[variable] = str(root / name)
        (root / 'c/vendetta').mkdir()
        claude = root / 'claude'
        claude.mkdir()
        work = root / 'work'
        work.mkdir()
        (claude / '.claude.json').write_text(json.dumps({
            'hasCompletedOnboarding': True, 'theme': 'dark',
            'projects': {str(work): {'hasTrustDialogAccepted': True}},
            'customApiKeyResponses': {'approved': [KEY[-20:]], 'rejected': []}}))
        socket = str(root / 'tmux.sock')
        config = root / 'worker.toml'
        config.write_text(owned_worker.tmux_table(socket)
                          + f'[harnesses.claude]\nenv = {{ ANTHROPIC_BASE_URL = "{server.base_url}", '
                            f'ANTHROPIC_API_KEY = "{KEY}" }}\n')
        # Never override HOME; Claude's sessions and the Mod stay in the owned config.
        env.update(TERM='xterm-256color', VENDETTA_CONFIG=str(config), CLAUDE_CONFIG_DIR=str(claude),
                   DISABLE_AUTOUPDATER='1', CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC='1')
        subprocess.run([str(BINARY.with_name('vendetta-harness-claude')), 'install'], env=env,
                       capture_output=True, check=True)
        tmux = ['tmux', '-S', socket]
        subprocess.run([*tmux, '-f', '/dev/null', 'new-session', '-d', '-s', 'work', '-c', str(work),
                        'sleep 900'], env=env, check=True)

        def cli(*arguments):
            done = subprocess.run([str(BINARY), 'agent', *arguments], env=env, capture_output=True,
                                  text=True, timeout=90)
            assert done.returncode == 0, (arguments, done.stdout, done.stderr)
            return json.loads(done.stdout)

        try:
            with owned_worker.worker(BINARY, socket, config, env, root / 'worker.log'):
                control = owned_worker.Control(env, 'claude-team-delete')

                def live():
                    return {agent['conversation_key'] for agent in control.call('list_agents')['agents']}

                def teamed():
                    return {key for team in control.call('teams')['teams']
                            for key in [team['manager'], *team['members']]}

                created = [control.call('create_agent', {'provider': 'claude', 'cwd': str(work),
                                                         'project': 'work'}, timeout=120)
                           for _ in range(3)]

                def named(receipt):
                    return next((agent['conversation_key'] for agent in control.call('list_agents')['agents']
                                 if agent['pane'] == receipt['pane'] and agent['session_id']), None)
                keys = [waiting.wait(lambda: named(receipt), 'A member was not listed with its session', 60)
                        for receipt in created]
                lead = control.call('create_agent', {
                    'provider': 'claude', 'cwd': str(work), 'project': 'work', 'manager': True,
                    'members': keys, 'task': 'Hold the team.'}, timeout=120)['conversation_key']
                assert set(keys) | {lead} <= teamed(), control.call('teams')

                deleted = control.call('delete_agent', {'agent': keys[0]}, timeout=60)
                assert deleted['deleted'] is True, deleted
                assert keys[0] not in live() and keys[0] not in teamed(), control.call('teams')
                session = keys[0].rsplit(':', 1)[1]
                assert not list((claude / 'projects').glob(f'**/{session}.jsonl')), \
                    'Claude wrote a transcript before its first prompt'
                print('PASS deleting a live member that never took a prompt stops it and drops it '
                      'from its team')

                for receipt in created[1:]:
                    subprocess.run([*tmux, 'kill-pane', '-t', receipt['pane']], env=env, check=True)
                waiting.wait(lambda: not set(keys[1:]) & live(), 'The ended members are still listed', 30)
                assert set(keys[1:]) <= teamed(), control.call('teams')
                released = cli('release', keys[1])
                assert released['released'] == [keys[1]], released
                deleted = cli('delete', keys[2])
                assert deleted['deleted'] is True, deleted
                assert not set(keys) & teamed(), control.call('teams')
                print('PASS an ended member that never took a prompt is released or deleted by its key')
        finally:
            subprocess.run([*tmux, 'kill-server'], env=env, capture_output=True)
    finally:
        server.shutdown()
        shutil.rmtree(root, ignore_errors=True)


if __name__ == '__main__':
    sys.exit(main())
