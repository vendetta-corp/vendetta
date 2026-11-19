#!/usr/bin/env python3
"""A managed Claude Code agent whose Mod stops reporting is marked stale and can be
stopped for inactivity by the state its Mod last knew, unless its prompt holds
unsent text.

Uses an owned tmux server and worker, an isolated CLAUDE_CONFIG_DIR with the Mod
installed, and a synthetic loopback model. The idle agent's Mod is rewritten into
one that never reports, as a Mod whose timers Claude ended; the agent reads
unknown with `bridge_stale_ms`, `idle_agent_status` finds it safely idle, text
typed into its prompt and not sent makes it ineligible until cleared, and
`close_idle_agent` stops exactly that process.
"""
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
import tmux_control  # noqa: E402
from fixtures import anthropic_model, build  # noqa: E402
from fixtures.waiting import wait  # noqa: E402

BINARY = build.BIN / 'vendetta'
KEY = 'sk-ant-api03-' + 'x' * 80
PROMPT = 'SYNTHETIC STALE PROMPT about the owned fixture'
REPLY = 'SYNTHETIC STALE REPLY'
UNSENT = 'works now'
# The Mod's own title request, as integrations/claude/hooks/titles.js asks it.
TITLE_ASK = 'Write a title of 3 to 6 words'


def reply(text, request):
    if TITLE_ASK in text:
        return 'Synthetic stale fixture'
    return REPLY if PROMPT in text else 'ok'


def main():
    if not shutil.which('claude'):
        print('SKIP claude is not installed')
        return
    root = Path(tempfile.mkdtemp(prefix='vendetta-claude-stale-'))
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
        subprocess.run(['git', 'init', '-q', str(project)], check=True)
        (root / 'config.toml').write_text('')
        env = {key: value for key, value in os.environ.items()
               if not key.startswith(('CLAUDE', 'ANTHROPIC', 'TMUX'))}
        # Never override HOME; Claude's sessions and the Mod stay in the owned config.
        env.update(CLAUDE_CONFIG_DIR=str(config), ANTHROPIC_API_KEY=KEY,
                   ANTHROPIC_BASE_URL=server.base_url,
                   XDG_STATE_HOME=str(root / 'state'), XDG_CONFIG_HOME=str(root / 'xdg'),
                   VENDETTA_CONFIG=str(root / 'config.toml'),
                   DISABLE_AUTOUPDATER='1', CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC='1')
        subprocess.run([str(BINARY), 'install-claude'], check=True, env=env, capture_output=True)

        def tmux(*args):
            return subprocess.run(['tmux', '-f', '/dev/null', '-S', socket, *args],
                                  capture_output=True, text=True, env=env).stdout

        tmux('new-session', '-d', '-s', 'fixtures', '-x', '160', '-y', '40')
        rpc = tmux_control.Worker(socket, env)
        call = rpc.call
        receipt = call('create_agent', {'provider': 'claude', 'cwd': str(project), 'project': 'stale'},
                       timeout=120)
        target = receipt['target']
        screen = lambda: tmux('capture-pane', '-p', '-t', target)

        def listed():
            return next((a for a in call('list_agents')['agents'] if a['provider'] == 'claude'), None)

        agent = wait(lambda: (a := listed()) and a['state'] == 'idle' and a,
                     f'Claude never became ready for Vendetta:\n{screen()}', timeout=90)
        assert 'bridge_stale_ms' not in agent, agent
        sent = call('send_message', {'id': agent['id'], 'text': PROMPT})
        assert sent.get('submitted') is True, sent
        wait(lambda: f'● {REPLY}' in screen(), f'The prompt did not run:\n{screen()}', timeout=60)
        agent = wait(lambda: (a := listed()) and a['state'] == 'idle' and a,
                     f'Claude did not read idle after its turn:\n{screen()}', timeout=30)
        pid = agent['pid']

        # The Mod is replaced by one that binds but never reports, as one whose
        # timers Claude ended: Claude reloads it while idle.
        bridge = config / 'skills/vendetta/hooks/bridge.js'
        source = bridge.read_text()
        start = '  start(api) {\n    if (this.enabled) return;\n    this.enabled = true;\n'
        assert source.count(start) == 1, 'The Mod has no start to quiet'
        bridge.write_text(source.replace(start, start + '    return;\n'))
        stale = wait(lambda: (a := listed()) and a['state'] == 'unknown' and 'bridge_stale_ms' in a and a,
                     f'The quiet Mod was never marked stale: {listed()}\n{screen()}', timeout=90)
        print('PASS a Mod that stops reporting reads unknown, marked with when it last reported')

        def status():
            return call('idle_agent_status', {'id': stale['id']})

        eligible = wait(lambda: (s := status())['eligible'] and s,
                        f'A stale Mod that last read idle is not eligible: {status()}\n{screen()}',
                        timeout=30)
        print('PASS its last known idle state makes it eligible for an idle stop')

        tmux('send-keys', '-t', target, '-l', UNSENT)
        wait(lambda: UNSENT in screen(), f'The typed text never showed:\n{screen()}', timeout=15)
        refused = wait(lambda: not (s := status())['eligible'] and s,
                       f'Unsent text did not block the stop: {status()}\n{screen()}', timeout=15)
        assert 'unsent text' in refused['reason'], refused
        stopped = call('close_idle_agent', {'id': stale['id'], 'activity_key': eligible['activity_key']})
        assert stopped.get('terminated') is False, stopped
        print('PASS unsent text in its prompt blocks the stop')

        for _ in UNSENT:
            tmux('send-keys', '-t', target, 'BSpace')
        wait(lambda: UNSENT not in screen(), f'The typed text was not cleared:\n{screen()}', timeout=15)
        eligible = wait(lambda: (s := status())['eligible'] and s,
                        f'Cleared, it is not eligible again: {status()}\n{screen()}', timeout=30)
        stopped = call('close_idle_agent', {'id': stale['id'], 'activity_key': eligible['activity_key']})
        assert stopped.get('terminated') is True, stopped
        wait(lambda: not os.path.exists(f'/proc/{pid}'), 'The stopped Claude is still running', timeout=15)
        print('PASS cleared, the stop goes through and ends exactly that Claude')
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
