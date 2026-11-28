#!/usr/bin/env python3
"""An idle Claude Code session reads idle and takes Vendetta input after its Mod
is rewritten and after the worker restarts, as a deploy does, while nobody looks
at its terminal.

Uses an owned tmux server, an isolated CLAUDE_CONFIG_DIR with the Mod installed,
an owned worker, and a synthetic loopback model. Nothing touches the terminal.
"""
import json
import os
from pathlib import Path
import shutil
import signal
import subprocess
import sys
import tempfile
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
import tmux_control  # noqa: E402
from fixtures import anthropic_model, build  # noqa: E402
from fixtures.waiting import wait  # noqa: E402
from fixtures import git_env  # noqa: E402

BINARY = build.BIN / 'vendetta'
KEY = 'sk-ant-api03-' + 'x' * 80
PROMPT = 'SYNTHETIC IDLE PROMPT about the owned fixture'
SECOND = 'SYNTHETIC SECOND PROMPT after the reload'
TITLE = 'Synthetic fixture rename'
REPLY = 'SYNTHETIC IDLE REPLY'
SECOND_REPLY = 'SYNTHETIC SECOND REPLY'
# The Mod's own title request, as plugins/harness-claude/integrations/hooks/titles.js asks it.
TITLE_ASK = 'Write a title of 3 to 6 words'


def reply(text, request):
    """What the stand-in model says to each request."""
    if TITLE_ASK in text:
        return TITLE
    if SECOND in text and 'Write the title' not in text:
        return SECOND_REPLY
    if PROMPT in text and 'Write the title' not in text:
        return REPLY
    return 'ok'


def main():
    if not shutil.which('claude'):
        print('SKIP claude is not installed')
        return
    root = Path(tempfile.mkdtemp(prefix='vendetta-claude-idle-reload-'))
    server = anthropic_model.serve(reply)
    socket = str(root / 'tmux.sock')
    rpc = None
    try:
        config = root / 'claude-config'
        config.mkdir()
        (config / '.claude.json').write_text(json.dumps({
            'hasCompletedOnboarding': True, 'theme': 'dark', 'projects': {},
            'customApiKeyResponses': {'approved': [KEY[-20:]], 'rejected': []}}))
        project = root / 'project'
        subprocess.run(['git', 'init', '-q', str(project)], check=True, env=git_env.clean())
        (root / 'config.toml').write_text('')
        env = {key: value for key, value in os.environ.items()
               if not key.startswith(('CLAUDE', 'ANTHROPIC', 'TMUX'))}
        # Never override HOME; Claude's sessions and the Mod stay in the owned config.
        env.update(CLAUDE_CONFIG_DIR=str(config), ANTHROPIC_API_KEY=KEY,
                   ANTHROPIC_BASE_URL=server.base_url,
                   XDG_STATE_HOME=str(root / 'state'), VENDETTA_CONFIG=str(root / 'config.toml'),
                   DISABLE_AUTOUPDATER='1', CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC='1')
        # The Mod runs its helper from this copy, which the test replaces as a deploy does.
        installed = root / 'bin/vendetta'
        installed.parent.mkdir()
        shutil.copy2(BINARY, installed)
        # Its plugins live beside it.
        for plugin in BINARY.parent.glob('vendetta-*'):
            if plugin.is_file() and os.access(plugin, os.X_OK) and not plugin.suffix:
                shutil.copy2(plugin, installed.parent / plugin.name)
        # The Mod runs its helper from the harness's copy beside it.
        harness = installed.with_name('vendetta-harness-claude')
        subprocess.run([str(harness), 'install'], check=True, env=env, capture_output=True)
        # The worker runs the same installation, so it trusts the helpers it starts.
        tmux_control.BINARY = installed
        projects = json.loads((config / '.claude.json').read_text())
        projects['projects'][str(project)] = {'hasTrustDialogAccepted': True}
        (config / '.claude.json').write_text(json.dumps(projects))

        def tmux(*args):
            return subprocess.run(['tmux', '-f', '/dev/null', '-S', socket, *args],
                                  capture_output=True, text=True, env=env).stdout

        tmux('new-session', '-d', '-s', 'idle', '-x', '160', '-y', '40', '-c', str(project), 'claude')
        screen = lambda: tmux('capture-pane', '-p', '-t', 'idle')
        wait(lambda: '❯' in screen(), f'Claude did not start:\n{screen()}')
        helpers = lambda: set((root / 'state/vendetta').glob('claude-native-*.json'))
        rpc = tmux_control.Worker(socket, env)

        call = rpc.call

        idle = lambda: next((agent for agent in call('list_agents')['agents']
                             if agent['provider'] == 'claude' and agent['state'] == 'idle'), None)
        agent = wait(idle, f'Claude never became ready for Vendetta:\n{screen()}', timeout=60)
        receipt = call('send_message', {'id': agent['id'], 'text': PROMPT})
        assert receipt.get('submitted') is True, receipt
        wait(lambda: REPLY in screen(), f'The first prompt did not run:\n{screen()}', timeout=60)
        agent = wait(idle, f'Claude did not read idle after its first turn:\n{screen()}', timeout=30)

        # An update rewrites the Mod while the session sits idle at its prompt.
        before = helpers()
        bridge = config / 'skills/vendetta/hooks/bridge.js'
        bridge.write_text(bridge.read_text() + '\n// An owned test change.\n')
        wait(lambda: helpers() - before, f'The Mod did not reload while idle:\n{screen()}', timeout=60)
        agent = wait(idle, 'Claude did not read idle again after its Mod reloaded while idle: '
                     f'{call("list_agents")["agents"]}\n{screen()}', timeout=30)
        print('PASS an idle Claude session reads idle again after its Mod reloads, untouched')

        # A deploy replaces the harness's binary: the helper exits, and the Mod starts a new one.
        for _ in range(3):
            before = helpers()
            fresh = harness.with_name('vendetta-harness-claude.new')
            shutil.copy2(BINARY.with_name(harness.name), fresh)
            fresh.replace(harness)
            wait(lambda: helpers() - before, f'No new helper after the binary was replaced:\n{screen()}', timeout=60)
            agent = wait(idle, 'Claude did not read idle after its helper was replaced: '
                         f'{call("list_agents")["agents"]}\n{screen()}', timeout=30)
        print('PASS it reads idle again each time the binary is replaced and its helper restarts')

        # The helper exits while the Mod's requests wait on it unanswered: held still, then replaced.
        for _ in range(3):
            before = helpers()
            helper = int(sorted(before, key=lambda path: path.stat().st_mtime)[-1].stem.split('-')[4])
            os.kill(helper, signal.SIGSTOP)
            time.sleep(2)
            fresh = harness.with_name('vendetta-harness-claude.new')
            shutil.copy2(BINARY.with_name(harness.name), fresh)
            fresh.replace(harness)
            os.kill(helper, signal.SIGCONT)
            wait(lambda: helpers() - before, 'No new helper after one exited with requests waiting:\n'
                 f'{screen()}', timeout=60)
            agent = wait(idle, 'Claude did not read idle after its helper exited with requests waiting: '
                         f'{call("list_agents")["agents"]}\n{screen()}', timeout=30)
        print('PASS a helper that exits with the Mod\'s requests unanswered is replaced, and the session reads idle')

        # The terminal shows another view than the prompt (the transcript), as a pane left that
        # way does, while the binary is replaced and the Mod rewritten.
        tmux('send-keys', '-t', 'idle', 'C-o')
        wait(lambda: 'Showing detailed transcript' in screen(), f'The transcript view did not show:\n{screen()}')
        before = helpers()
        fresh = harness.with_name('vendetta-harness-claude.new')
        shutil.copy2(BINARY.with_name(harness.name), fresh)
        fresh.replace(harness)
        bridge.write_text(bridge.read_text() + '\n// Another owned test change.\n')
        try:
            wait(lambda: helpers() - before, f'No new helper while the transcript view shows:\n{screen()}', timeout=60)
            agent = wait(idle, 'Claude did not read idle while the transcript view shows: '
                         f'{call("list_agents")["agents"]}\n{screen()}', timeout=30)
        finally:
            tmux('send-keys', '-t', 'idle', 'Escape')
        print('PASS with another view showing, a replaced helper comes back and the session reads idle')

        # The worker restarts, as deploys do, several times.
        for _ in range(3):
            rpc.close()
            tmux_control.stop_tmux_host(env)
            rpc = tmux_control.Worker(socket, env)
            call = rpc.call
            agent = wait(idle, 'Claude did not read idle after the worker restarted: '
                         f'{call("list_agents")["agents"]}\n{screen()}', timeout=60)
        receipt = call('send_message', {'id': agent['id'], 'text': SECOND})
        assert receipt.get('submitted') is True, receipt
        wait(lambda: SECOND_REPLY in screen(), f'The second prompt did not run:\n{screen()}', timeout=60)
        print('PASS it still reads idle across worker restarts and takes the next prompt')
    finally:
        if rpc is not None:
            rpc.close()
        subprocess.run(['tmux', '-S', socket, 'kill-server'], capture_output=True)
        server.shutdown()
        shutil.rmtree(root, ignore_errors=True)


if __name__ == '__main__':
    try:
        main()
    except AssertionError as error:
        print(f'FAIL {error}', file=sys.stderr)
        sys.exit(1)
