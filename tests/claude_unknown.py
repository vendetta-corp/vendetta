#!/usr/bin/env python3
"""A Claude Code session whose state is lost comes back by itself, in its conversation.

Uses an owned tmux server and worker, an isolated CLAUDE_CONFIG_DIR with the Mod
installed, and a synthetic loopback model. The idle session's Mod is rewritten into
one that takes up nothing the Mod before it kept, as a reload that loses the state:
it asks Claude, reads idle in the same process, and takes a prompt. Then one that
cannot ask either: the session stays unknown, is left alone while its prompt holds
unsent text, and once cleared is restarted by the worker, its conversation going on;
so is one whose Mod goes silent.
"""
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
from fixtures import tmux_end  # noqa: E402
import owned_worker  # noqa: E402
from fixtures import anthropic_model, build  # noqa: E402
from fixtures.waiting import wait  # noqa: E402
from fixtures import git_env  # noqa: E402

BINARY = build.BIN / 'vendetta'
KEY = 'sk-ant-api03-' + 'x' * 80
FIRST, ASKED, RESTARTED, SILENT = (f'SYNTHETIC {name} PROMPT about the owned fixture'
                                   for name in ('FIRST', 'ASKED', 'RESTARTED', 'SILENT'))
UNSENT = 'half a thought'
TITLE_ASK = 'Write a title of 3 to 6 words'
# What each prompt's request held, by prompt.
seen = {}


def reply(text, request):
    if TITLE_ASK in text:
        return 'Synthetic unknown fixture'
    newest = max((FIRST, ASKED, RESTARTED, SILENT), key=text.rfind)
    if newest not in text:
        return 'ok'
    seen[newest] = text
    return newest.replace('PROMPT', 'REPLY')


def main():
    if not shutil.which('claude'):
        print('SKIP claude is not installed')
        return
    root = Path(tempfile.mkdtemp(prefix='vcu-')).resolve()
    server = anthropic_model.serve(reply)
    socket = str(root / 'tmux.sock')
    rpc = None
    try:
        config, project = root / 'claude-config', root / 'project'
        config.mkdir()
        (config / '.claude.json').write_text(json.dumps({
            'hasCompletedOnboarding': True, 'theme': 'dark',
            'projects': {str(project): {'hasTrustDialogAccepted': True}},
            'customApiKeyResponses': {'approved': [KEY[-20:]], 'rejected': []}}))
        subprocess.run(['git', 'init', '-q', str(project)], check=True, env=git_env.clean())
        (root / 'config.toml').write_text(owned_worker.tmux_table(socket))
        env = {key: value for key, value in os.environ.items()
               if not key.startswith(('CLAUDE', 'ANTHROPIC', 'TMUX'))}
        # Never override HOME; Claude's sessions and the Mod stay in the owned config.
        env.update(CLAUDE_CONFIG_DIR=str(config), ANTHROPIC_API_KEY=KEY, ANTHROPIC_BASE_URL=server.base_url,
                   XDG_STATE_HOME=str(root / 'state'), XDG_CONFIG_HOME=str(root / 'xdg'),
                   VENDETTA_CONFIG=str(root / 'config.toml'),
                   # Longer than the Mod takes to ask Claude, so only what it can't tell is restarted.
                   VENDETTA_TEST_UNKNOWN_FOR_MS='8000', VENDETTA_TEST_UNKNOWN_QUIET_MS='1000',
                   VENDETTA_TEST_AGENT_RESTARTS_CHECK_MS='500',
                   DISABLE_AUTOUPDATER='1', CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC='1')
        subprocess.run([str(BINARY.with_name('vendetta-harness-claude')), 'install'], check=True, env=env,
                       capture_output=True)

        def tmux(*args):
            return subprocess.run(['tmux', '-f', '/dev/null', '-S', socket, *args],
                                  capture_output=True, text=True, env=env).stdout

        tmux('new-session', '-d', '-s', 'fixtures', '-x', '160', '-y', '40')
        with owned_worker.worker(BINARY, socket, root / 'config.toml', env, root / 'worker.log'):
            rpc = owned_worker.Control(env, 'claude-unknown-test')
            rpc.call('create_agent', {'provider': 'claude', 'cwd': str(project), 'project': 'unknown'}, timeout=120)

            def listed(state=None):
                found = next((a for a in rpc.call('list_agents')['agents'] if a['provider'] == 'claude'), None)
                return found if found and state in (None, found['state']) else None

            def screen():
                agent = listed()
                return tmux('capture-pane', '-p', '-t', agent['pane']) if agent else 'no agent'

            def ask(prompt):
                agent = wait(lambda: listed('idle'), lambda: f'Never idle before {prompt}: {listed()}\n{screen()}',
                             timeout=90)
                sent = rpc.call('send_message', {'id': agent['id'], 'text': prompt})
                assert sent.get('submitted') is True, sent
                wait(lambda: prompt.replace('PROMPT', 'REPLY') in screen(), lambda: f'{prompt} did not run:\n{screen()}',
                     timeout=60)
                return wait(lambda: listed('idle'), lambda: f'Not idle after {prompt}: {listed()}', timeout=30)

            before = ask(FIRST)
            bridge = config / 'skills/vendetta/hooks/bridge.js'
            # Claude draws its prompt anew at this reload, which says idle too: in this process alone,
            # the Mod goes by it no more, as when nothing draws it.
            register = bridge.with_name('register.js')
            drawn = "bridge.state === 'unknown') {"
            assert register.read_text().count(drawn) == 2, 'The Mod reads the drawn prompt elsewhere'
            register.write_text(register.read_text().replace(
                drawn, f"bridge.state === 'unknown' && bridge.root && !bridge.root.startsWith('{before['pid']}:')) {{"))
            source = bridge.read_text()

            def without(source, call):
                assert source.count(call) == 1, f'The Mod has no {call}'
                return source.replace(call, '')

            keeps_nothing = without(source, '      await this.restoreLoop(api);\n')
            bridge.write_text(keeps_nothing)
            wait(lambda: listed('unknown'), lambda: f'The reloaded Mod lost nothing: {listed()}', timeout=60, every=.05)
            after = ask(ASKED)
            assert after['pid'] == before['pid'], (before, after)
            print('PASS a reloaded Mod that lost the state asks Claude for it, and the session takes prompts')

            tmux('send-keys', '-t', after['pane'], '-l', UNSENT)
            wait(lambda: UNSENT in screen(), lambda: f'The typed text never showed:\n{screen()}', timeout=15)
            bridge.write_text(without(keeps_nothing, '      await this.askState(api);\n'))
            wait(lambda: listed('unknown'), lambda: f'The Mod that cannot ask lost nothing: {listed()}', timeout=60)
            refused = rpc.call('restart_agent', {'id': listed()['id']})
            assert refused.get('rejected') is True and refused['reason'].startswith('busy'), refused
            assert listed('unknown')['pid'] == before['pid'], listed()
            print('PASS unsent text in its prompt holds the restart')

            for _ in UNSENT:
                tmux('send-keys', '-t', after['pane'], 'BSpace')
            fresh = wait(lambda: (a := listed('idle')) and a['pid'] != before['pid'] and a,
                         lambda: f'It was not restarted: {listed()}\n{screen()}', timeout=120)
            assert fresh['conversation_key'] == before['conversation_key'], (before, fresh)
            ask(RESTARTED)
            assert FIRST in seen[RESTARTED] and ASKED in seen[RESTARTED], 'The restarted session lost its conversation'
            print('PASS a session that stays unknown is restarted by the worker, its conversation going on')

            # A Mod that says nothing any more, not even that it is there.
            start = '  start(api) {\n    if (this.enabled) return;\n    this.enabled = true;\n'
            assert source.count(start) == 1, 'The Mod has no start to quiet'
            bridge.write_text(source.replace(start, start + '    return;\n'))
            again = wait(lambda: (a := listed()) and a['pid'] != fresh['pid'] and a,
                         lambda: f'The silent one was not restarted: {listed()}\n{screen()}', timeout=120)
            assert again['conversation_key'] == before['conversation_key'], (before, again)
            bridge.write_text(source)
            ask(SILENT)
            print('PASS one whose Mod went silent is restarted too')
    finally:
        if rpc is not None:
            rpc.socket.close()
        tmux_end.kill_server(['tmux', '-S', socket])
        server.shutdown()
        shutil.rmtree(root, ignore_errors=True)


if __name__ == '__main__':
    try:
        main()
    except AssertionError as error:
        print(f'FAIL {error}', file=sys.stderr)
        sys.exit(1)
