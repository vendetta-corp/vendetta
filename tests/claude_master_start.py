#!/usr/bin/env python3
"""A Claude Master starts with no master-prompt.md of the owner's, as on an install placed
from a release, which never writes the config folder: an owned worker on an owned tmux
server, real Claude Code against a synthetic loopback model with an owned CLAUDE_CONFIG_DIR
and a dummy key. `start_master` starts it, its pane stays, it is listed as the Master, and it
runs with the default prompt and with the flags and variables of `[harnesses.claude]`. (An owner's own prompt winning is
crates/harness's unit test.)"""
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

import owned_worker
from fixtures import tmux_end  # noqa: E402
from fixtures import anthropic_model, build, waiting

BINARY = build.BIN / 'vendetta'
KEY = 'sk-ant-api03-' + 'm' * 80


def main():
    assert BINARY.is_file(), f'Build the test binary first: {BINARY}'
    if not shutil.which('claude'):
        print('SKIP Claude Code is not installed')
        return
    requests = []
    server = anthropic_model.serve(lambda text, request: requests.append(text) or 'Ready.')
    # Short names: the Mod's helper keeps sockets under the state folder.
    root = Path(tempfile.mkdtemp(prefix='vt-cms-', dir='/tmp'))
    try:
        env = {key: value for key, value in os.environ.items()
               if (not key.startswith(('TMUX', 'VENDETTA', 'CLAUDE', 'ANTHROPIC')) or key == 'VENDETTA_TEST_HARNESS_HOME')}
        for variable, name in (('XDG_STATE_HOME', 's'), ('XDG_CONFIG_HOME', 'c'),
                               ('XDG_DATA_HOME', 'd'), ('XDG_CACHE_HOME', 'k')):
            (root / name).mkdir(mode=0o700)
            env[variable] = str(root / name)
        (root / 'c/vendetta').mkdir()
        claude = root / 'claude'
        claude.mkdir()
        workspace = root / 'd/vendetta/master'
        (claude / '.claude.json').write_text(json.dumps({
            'hasCompletedOnboarding': True, 'theme': 'dark',
            'projects': {str(workspace): {'hasTrustDialogAccepted': True}},
            'customApiKeyResponses': {'approved': [KEY[-20:]], 'rejected': []}}))
        socket = str(root / 'tmux.sock')
        config = root / 'worker.toml'
        config.write_text(owned_worker.tmux_table(socket)
                          + f'[harnesses.claude]\nargs = ["--verbose"]\nenv = {{ OWNED_MARK = "configured", ANTHROPIC_BASE_URL = "{server.base_url}", '
                            f'ANTHROPIC_API_KEY = "{KEY}" }}\n\n[master.start]\nharness = "claude"\narguments = ["--debug"]\n')
        # Never override HOME; Claude's sessions and the Mod stay in the owned config.
        env.update(TERM='xterm-256color', VENDETTA_CONFIG=str(config), CLAUDE_CONFIG_DIR=str(claude),
                   DISABLE_AUTOUPDATER='1', CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC='1')
        subprocess.run([str(BINARY.with_name('vendetta-harness-claude')), 'install'], env=env,
                       capture_output=True, check=True)
        tmux = ['tmux', '-S', socket]
        subprocess.run([*tmux, '-f', '/dev/null', 'new-session', '-d', '-s', 'Work', 'sleep 900'],
                       env=env, check=True)
        try:
            with owned_worker.worker(BINARY, socket, config, env, root / 'worker.log'):
                control = owned_worker.Control(env, 'claude-master-start')
                assert not (root / 'c/vendetta/master-prompt.md').exists()
                started = control.call('start_master', timeout=120)
                assert started.get('created') is True, started

                def master():
                    return next((agent for agent in control.call('list_agents')['agents']
                                 if agent.get('master')), None)
                screen = lambda: subprocess.run([*tmux, 'capture-pane', '-p', '-t', started['pane']], env=env,
                                                capture_output=True, text=True).stdout
                found = waiting.wait(master, lambda: f'The Master is not listed; its pane:\n{screen()}', 60)
                assert found['provider'] == 'claude' and Path(found['cwd']) == workspace, found
                kept = root / 's/vendetta/launchers/master-prompt.md'
                assert kept.read_text() == (build.ROOT / 'integrations/master-prompt.md').read_text()
                command = Path(f'/proc/{found["pid"]}/cmdline').read_bytes().split(b'\0')
                assert str(kept).encode() in command, command
                environment = Path(f'/proc/{found["pid"]}/environ').read_bytes().split(b'\0')
                assert b'OWNED_MARK=configured' in environment, 'It lacks the variables of [harnesses.claude]'
                assert command.index(b'--verbose') < command.index(b'--debug'), command
                print('PASS with no master-prompt.md, the Claude Master starts on the default prompt')
        finally:
            tmux_end.kill_server(tmux, env)
    finally:
        server.shutdown()
        shutil.rmtree(root, ignore_errors=True)


if __name__ == '__main__':
    sys.exit(main())
