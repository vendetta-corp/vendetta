#!/usr/bin/env python3
"""A Claude Code session takes Vendetta input after its Mod reloads mid-turn.

Uses an owned tmux server, an isolated CLAUDE_CONFIG_DIR with the Mod installed,
and a synthetic loopback model that holds the first turn open while the Mod is
changed on disk, as an update does. Nothing touches the terminal.

Then a turn starts a background subagent whose command waits on the test and
ends while the Mod is changed again: Claude keeps the old Mod for the call in
flight, and the reloaded Mod's helper must take over within seconds, the
session never left reading unknown until the subagent's call ends (#189).
"""
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import threading
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
import tmux_control  # noqa: E402
from fixtures import anthropic_model, build  # noqa: E402
from fixtures.waiting import wait  # noqa: E402
from fixtures import git_env  # noqa: E402

BINARY = build.BIN / 'vendetta'
KEY = 'sk-ant-api03-' + 'x' * 80
PROMPT = 'SYNTHETIC RELOAD PROMPT about the owned fixture'
SECOND = 'SYNTHETIC SECOND PROMPT after the reload'
TITLE = 'Synthetic fixture rename'
REPLY = 'SYNTHETIC RELOAD REPLY'
SECOND_REPLY = 'SYNTHETIC SECOND REPLY'
# The Mod's own title request, as plugins/harness-claude/integrations/hooks/titles.js asks it.
TITLE_ASK = 'Write a title of 3 to 6 words'
BACKGROUND = 'SYNTHETIC BACKGROUND PROMPT before another reload'
TASK = 'SYNTHETIC RELOAD TASK for the owned fixture'
REPORT = 'SYNTHETIC RELOAD REPORT'
BACKGROUND_REPLY = 'SYNTHETIC BACKGROUND REPLY'
SPAWN_ID = 'toolu_owned_reload_spawn'
WAIT_ID = 'toolu_owned_reload_wait'
# The longest the reloaded Mod's helper may take to report, from the turn's end.
TAKEOVER_S = int(os.environ.get('VENDETTA_TEST_RELOAD_TAKEOVER_MS', '8000')) / 1000
kinds = []
release = threading.Event()
# The file the subagent's command waits for, once the folder exists.
gate = []


def reply(text, request):
    """What the stand-in model says to each request."""
    if TITLE_ASK in text:
        kinds.append('title')
        answer = TITLE
    elif WAIT_ID in text:
        kinds.append('report')
        answer = REPORT
    elif SPAWN_ID in text:
        kinds.append('spawned')
        answer = BACKGROUND_REPLY
    elif TASK in text:
        # Only the subagent's own requests: the main loop's carry the task in its spawn call.
        kinds.append('task')
        # Bounded: the command ends within a minute whatever the test does.
        command = f'for i in $(seq 600); do [ -e {gate[0]} ] && break; sleep 0.1; done'
        return anthropic_model.tool(WAIT_ID, 'Bash', {'command': command, 'description': 'Owned fixture wait'})
    elif BACKGROUND in text:
        kinds.append('spawn')
        tools = {tool.get('name') for tool in request.get('tools', [])}
        spawn = next((name for name in ('Agent', 'Task') if name in tools), None)
        assert spawn, f'No subagent tool offered: {sorted(tools)}'
        return anthropic_model.tool(SPAWN_ID, spawn, {
            'description': 'Owned fixture wait', 'prompt': TASK,
            'subagent_type': 'general-purpose', 'run_in_background': True})
    elif SECOND in text and 'Write the title' not in text:
        kinds.append('second')
        answer = SECOND_REPLY
    elif PROMPT in text and 'Write the title' not in text:
        kinds.append('turn')
        # The first turn stays open while the Mod reloads.
        release.wait(60)
        answer = REPLY
    else:
        kinds.append('other')
        answer = 'ok'
    return answer


def main():
    if not shutil.which('claude'):
        print('SKIP claude is not installed')
        return
    root = Path(tempfile.mkdtemp(prefix='vt-cr-'))
    server = anthropic_model.serve(reply)
    socket = str(root / 'tmux.sock')
    rpc = None
    try:
        config = root / 'claude-config'
        config.mkdir()
        (config / '.claude.json').write_text(json.dumps({
            'hasCompletedOnboarding': True, 'theme': 'dark', 'projects': {},
            'customApiKeyResponses': {'approved': [KEY[-20:]], 'rejected': []}}))
        (config / 'settings.json').write_text(json.dumps({
            'permissions': {'allow': ['Agent', 'Task', 'Bash']}}))
        gate.append(root / 'gate')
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
        subprocess.run([str(BINARY.with_name('vendetta-harness-claude')), 'install'], check=True, env=env, capture_output=True)
        projects = json.loads((config / '.claude.json').read_text())
        projects['projects'][str(project)] = {'hasTrustDialogAccepted': True}
        (config / '.claude.json').write_text(json.dumps(projects))

        def tmux(*args):
            return subprocess.run(['tmux', '-f', '/dev/null', '-S', socket, *args],
                                  capture_output=True, text=True, env=env).stdout

        # Auto mode would stop the subagent at a notice about the loopback gateway.
        tmux('new-session', '-d', '-s', 'reload', '-x', '160', '-y', '40', '-c', str(project),
             'claude', '--permission-mode', 'default')
        screen = lambda: tmux('capture-pane', '-p', '-t', 'reload')
        wait(lambda: '❯' in screen(), f'Claude did not start:\n{screen()}')
        helpers = lambda: set((root / 'state/vendetta').glob('claude-native-*.json'))
        rpc = tmux_control.Worker(socket, env)

        call = rpc.call

        idle = lambda: next((agent for agent in call('list_agents')['agents']
                             if agent['provider'] == 'claude' and agent['state'] == 'idle'), None)
        agent = wait(idle, f'Claude never became ready for Vendetta:\n{screen()}', timeout=60)
        receipt = call('send_message', {'id': agent['id'], 'text': PROMPT})
        assert receipt.get('submitted') is True, receipt
        wait(lambda: 'turn' in kinds, f'The first prompt never ran:\n{screen()}', timeout=60)
        before = helpers()
        # An update rewrites the Mod while the turn runs.
        bridge = config / 'skills/vendetta/hooks/bridge.js'
        bridge.write_text(bridge.read_text() + '\n// An owned test change.\n')
        release.set()
        wait(lambda: REPLY in screen(), f'The first turn did not finish:\n{screen()}', timeout=60)
        # Claude reloads a Mod changed mid-turn once the turn ends.
        wait(lambda: helpers() - before, f'The Mod did not reload:\n{screen()}', timeout=60)
        # Nothing touches the terminal: the reloaded Mod must take input again.
        agent = wait(idle, f'Claude did not take input again after the Mod reloaded mid-turn:\n{screen()}', timeout=30)
        receipt = call('send_message', {'id': agent['id'], 'text': SECOND})
        assert receipt.get('submitted') is True, receipt
        wait(lambda: SECOND_REPLY in screen(), f'The second prompt did not run:\n{screen()}', timeout=60)
        print('PASS a Claude session takes Vendetta input again after its Mod reloads mid-turn, untouched')

        agent = wait(idle, f'Claude did not end the second turn:\n{screen()}', timeout=30)
        receipt = call('send_message', {'id': agent['id'], 'text': BACKGROUND})
        assert receipt.get('submitted') is True, receipt
        wait(lambda: 'task' in kinds, f'The background subagent never ran its command:\n{screen()}\n{kinds}', timeout=60)
        before = helpers()
        # Claude's own notices of each Mod reload, the scrollback included.
        reloads = lambda: tmux('capture-pane', '-p', '-S', '-', '-t', 'reload').count('vendetta: reloaded')
        reloaded = reloads()
        bridge.write_text(bridge.read_text() + '\n// Another owned test change.\n')
        wait(lambda: BACKGROUND_REPLY in screen(), f'The background turn did not finish:\n{screen()}', timeout=60)
        turn_ended = time.monotonic()
        # When Claude reloads the Mod is its own, and slow on a loaded host: the takeover is
        # timed from the reload.
        wait(lambda: reloads() > reloaded, f'Claude did not reload the Mod again:\n{screen()}', timeout=60)
        ended = time.monotonic()
        # The subagent's command still runs in the old Mod; the reloaded one reports regardless.
        wait(lambda: helpers() - before,
             f'The reloaded Mod\'s helper did not take over while the old Mod held a call:\n{screen()}',
             timeout=TAKEOVER_S)
        known = lambda: next((agent for agent in call('list_agents')['agents']
                              if agent['provider'] == 'claude' and agent['state'] != 'unknown'), None)
        agent = wait(known, f'The session read unknown after the reload:\n{screen()}',
                     timeout=max(.5, TAKEOVER_S - (time.monotonic() - ended)))
        assert not gate[0].exists() and 'report' not in kinds, kinds
        took = time.monotonic() - ended
        since_turn = time.monotonic() - turn_ended
        gate[0].touch()
        wait(lambda: 'report' in kinds, f'The subagent never reported:\n{screen()}\n{kinds}', timeout=60)
        wait(idle, f'Claude did not read idle once the subagent ended:\n{screen()}', timeout=60)
        print(f'PASS a reloaded Mod reports {took:.1f}s after Claude reloaded it ({since_turn:.1f}s after the turn) '
              'while the old one holds a background call')
    finally:
        release.set()
        if gate:
            gate[0].touch()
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
