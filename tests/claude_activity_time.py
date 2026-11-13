#!/usr/bin/env python3
"""An idle Claude Code session keeps its activity time when Muxscope is reinstalled
and its worker restarted, as a deploy does, and when its bridge helper is killed;
the records the replaced helpers left are removed.

Uses an owned tmux server, an isolated CLAUDE_CONFIG_DIR with the Mod installed
from a copy of the binaries in the test's own folder, and a synthetic loopback
model. Nothing touches the terminal.

Usage: tests/claude_activity_time.py [BINARY_DIR] (defaults to this tree's target/release).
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
from fixtures import anthropic_model  # noqa: E402
from fixtures.waiting import wait  # noqa: E402

RELEASE = Path(__file__).resolve().parents[1] / 'target/release'
BINARIES = ('muxscope', 'muxscope-host-tmux')
KEY = 'sk-ant-api03-' + 'x' * 80
PROMPT = 'SYNTHETIC PROMPT before the restart'


def reply(text, request):
    """What the stand-in model says to each request."""
    if 'Write a title' in text or 'Write the title' in text:
        return 'Synthetic activity title'
    if PROMPT in text:
        return 'SYNTHETIC REPLY BEFORE'
    return 'ok'


def install(source, bin_dir):
    """As install.sh's install_binary: a new file moved over the old."""
    for name in BINARIES:
        temporary = bin_dir / f'.{name}.new'
        shutil.copy2(source / name, temporary)
        temporary.chmod(0o755)
        os.replace(temporary, bin_dir / name)


def main():
    if not shutil.which('claude'):
        print('SKIP claude is not installed')
        return
    binaries = Path(sys.argv[1]).resolve() if len(sys.argv) > 1 else RELEASE
    for name in BINARIES:
        assert (binaries / name).is_file(), f'Build the release binaries first: {binaries / name}'
    root = Path(tempfile.mkdtemp(prefix='muxscope-claude-activity-'))
    server = anthropic_model.serve(reply)
    socket = str(root / 'tmux.sock')
    rpc = None
    try:
        bin_dir = root / 'bin'
        bin_dir.mkdir()
        install(binaries, bin_dir)
        tmux_control.BINARY = bin_dir / 'muxscope'
        config = root / 'claude-config'
        config.mkdir()
        (config / '.claude.json').write_text(json.dumps({
            'hasCompletedOnboarding': True, 'theme': 'dark', 'projects': {},
            'customApiKeyResponses': {'approved': [KEY[-20:]], 'rejected': []}}))
        project = root / 'project'
        subprocess.run(['git', 'init', '-q', str(project)], check=True)
        (root / 'config.toml').write_text('')
        env = {key: value for key, value in os.environ.items()
               if not key.startswith(('CLAUDE', 'ANTHROPIC', 'TMUX'))}
        # Never override HOME; Claude's sessions and the Mod stay in the owned config.
        env.update(CLAUDE_CONFIG_DIR=str(config), ANTHROPIC_API_KEY=KEY,
                   ANTHROPIC_BASE_URL=server.base_url,
                   XDG_STATE_HOME=str(root / 'state'), MUXSCOPE_CONFIG=str(root / 'config.toml'),
                   DISABLE_AUTOUPDATER='1', CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC='1')
        subprocess.run([str(bin_dir / 'muxscope'), 'install-claude'], check=True, env=env, capture_output=True)
        projects = json.loads((config / '.claude.json').read_text())
        projects['projects'][str(project)] = {'hasTrustDialogAccepted': True}
        (config / '.claude.json').write_text(json.dumps(projects))

        def tmux(*args):
            return subprocess.run(['tmux', '-f', '/dev/null', '-S', socket, *args],
                                  capture_output=True, text=True, env=env).stdout

        tmux('new-session', '-d', '-s', 'activity', '-x', '160', '-y', '40', '-c', str(project), 'claude')
        screen = lambda: tmux('capture-pane', '-p', '-t', 'activity')
        wait(lambda: '❯' in screen(), f'Claude did not start:\n{screen()}')
        rpc = tmux_control.Worker(socket, env)
        state = root / 'state/muxscope'
        records = lambda: sorted(state.glob('claude-native-*.json'))
        helpers = lambda: {int(path.name[:-5].split('-')[4]) for path in records()}

        def claude():
            return next((agent for agent in rpc.call('list_agents')['agents']
                         if agent['provider'] == 'claude'), None)

        def idle():
            agent = claude()
            return agent if agent and agent['state'] == 'idle' else None

        agent = wait(idle, f'Claude never became ready for Muxscope:\n{screen()}', timeout=60)
        receipt = rpc.call('send_message', {'id': agent['id'], 'text': PROMPT})
        assert receipt.get('submitted') is True, receipt
        wait(lambda: 'SYNTHETIC REPLY BEFORE' in screen(), f'The prompt did not run:\n{screen()}', timeout=60)
        settled = wait(idle, f'Claude did not settle after the prompt:\n{screen()}', timeout=60)
        at = settled['updated_ms']
        time.sleep(3)

        # The deploy: new binaries over the old, then the worker restarts.
        first = helpers()
        rpc.close()
        rpc = None
        tmux_control.stop_tmux_host(env)
        install(binaries, bin_dir)
        rpc = tmux_control.Worker(socket, env)
        wait(lambda: helpers() - first, f'No new helper started after the reinstall: {records()}', timeout=60)
        agent = wait(lambda: (agent := idle()) and helpers() - first and agent,
                     lambda: f'Claude did not read idle after the reinstall: {claude()}', timeout=60)
        assert agent['updated_ms'] == at, (at, agent)
        wait(lambda: len(records()) == 1, lambda: f'Replaced helpers left records: {records()}', timeout=90)
        print('PASS an idle Claude keeps its activity time across a reinstall and worker restart; old records go')

        # A helper killed outright is replaced; that is no activity either.
        second = helpers()
        for helper in second:
            try:
                os.kill(helper, signal.SIGKILL)
            except ProcessLookupError:
                pass
        wait(lambda: helpers() - second, f'No helper replaced the killed one: {records()}', timeout=30)
        agent = wait(idle, lambda: f'Claude did not read idle after its helper was killed: {claude()}', timeout=30)
        assert agent['updated_ms'] == at, (at, agent)
        wait(lambda: len(records()) == 1, lambda: f'The killed helper left its record: {records()}', timeout=90)
        print('PASS an idle Claude keeps its activity time when its helper is killed and replaced')
    finally:
        if rpc is not None:
            rpc.close()
        tmux_control.stop_tmux_hosts()
        subprocess.run(['tmux', '-S', socket, 'kill-server'], capture_output=True)
        server.shutdown()
        shutil.rmtree(root, ignore_errors=True)


if __name__ == '__main__':
    try:
        main()
    except AssertionError as error:
        print(f'FAIL {error}', file=sys.stderr)
        sys.exit(1)
