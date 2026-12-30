#!/usr/bin/env python3
"""An install of the Claude Mod reaches a running Claude whole, and a session that keeps an older one is told of.

Uses an owned tmux server and worker, an isolated CLAUDE_CONFIG_DIR and a synthetic loopback model.
Three times another version of the Mod comes under an idle session, by an install or as another release
had it: that same process reloads it each time and takes a prompt. Then its Mod says it is another version than the one
installed, as one Claude did not reload: its chat is told once, and the session is not restarted.
"""
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
from fixtures import tmux_end  # noqa: E402
import owned_worker  # noqa: E402
from fixtures import anthropic_model, build, claude_mod, git_env  # noqa: E402
from fixtures.waiting import wait  # noqa: E402

BINARY = build.BIN / 'vendetta'
KEY = 'sk-ant-api03-' + 'x' * 80


def reply(text, request):
    return next((f'SYNTHETIC REPLY {name}' for name in ('AGAIN', 'LAST', 'THIRD', 'SECOND', 'FIRST')
                 if f'SYNTHETIC PROMPT {name}' in text), 'ok')


def main():
    if not shutil.which('claude'):
        print('SKIP claude is not installed')
        return
    # Short: the Mod's helper binds sockets under it.
    root = Path(tempfile.mkdtemp(prefix='vcm-')).resolve()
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
               if not key.startswith(('CLAUDE', 'ANTHROPIC', 'TMUX', 'VENDETTA_AGENT', 'VENDETTA_CHAT', 'VENDETTA_SESSION'))}
        # Never override HOME; Claude's sessions and the Mod stay in the owned config.
        env.update(CLAUDE_CONFIG_DIR=str(config), ANTHROPIC_API_KEY=KEY, ANTHROPIC_BASE_URL=server.base_url,
                   XDG_STATE_HOME=str(root / 'state'), XDG_CONFIG_HOME=str(root / 'xdg'),
                   VENDETTA_CONFIG=str(root / 'config.toml'),
                   # Two looks take far longer than Claude's reload does.
                   VENDETTA_TEST_CLAUDE_PRUNE_MS='6000', VENDETTA_TEST_REPLACED_IDLE_MS='1000',
                   VENDETTA_TEST_AGENT_RESTARTS_CHECK_MS='500',
                   DISABLE_AUTOUPDATER='1', CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC='1')
        if sys.platform == 'darwin':
            (root / 'run').mkdir(mode=0o700)
            env['XDG_RUNTIME_DIR'] = str(root / 'run')

        def install():
            subprocess.run([str(BINARY.with_name('vendetta-harness-claude')), 'install'], check=True, env=env,
                           capture_output=True)
            return claude_mod.modules(config)

        def another(name):
            """Puts the same Mod in place as release `name` had."""
            installed = install()
            folder = shutil.copytree(installed, installed.with_name(name))
            host = folder / 'host.js'
            host.write_text(host.read_text().replace(installed.name, name))
            hooks = installed.with_name('hooks.json')
            changed = hooks.with_name('.hooks.new')
            changed.write_text(hooks.read_text().replace(installed.name, name))
            os.replace(changed, hooks)

        def tmux(*args):
            return subprocess.run(['tmux', '-f', '/dev/null', '-S', socket, *args],
                                  capture_output=True, text=True, env=env).stdout

        another('one')
        tmux('new-session', '-d', '-s', 'fixtures', '-x', '160', '-y', '40')
        with owned_worker.worker(BINARY, socket, root / 'config.toml', env, root / 'worker.log'):
            rpc = owned_worker.Control(env, 'claude-mod-update-test')
            rpc.call('create_agent', {'provider': 'claude', 'cwd': str(project), 'project': 'update'}, timeout=120)

            def listed(state=None):
                found = next((a for a in rpc.call('list_agents')['agents'] if a['provider'] == 'claude'), None)
                return found if found and state in (None, found['state']) else None

            def screen():
                agent = listed()
                return tmux('capture-pane', '-p', '-t', agent['pane']) if agent else 'no agent'

            def helpers(agent):
                return {path.name for path in
                        owned_worker.native_records(env).glob(f'claude-native-{agent["pid"]}-*.json')}

            def ask(name):
                agent = wait(lambda: listed('idle'), lambda: f'Never idle before {name}: {listed()}\n{screen()}',
                             timeout=90)
                sent = rpc.call('send_message', {'id': agent['id'], 'text': f'SYNTHETIC PROMPT {name}'})
                assert sent.get('submitted') is True, f'{sent}\n{screen()}'
                wait(lambda: f'SYNTHETIC REPLY {name}' in screen(), lambda: f'{name} did not run:\n{screen()}', timeout=60)
                return wait(lambda: listed('idle'), lambda: f'Not idle after {name}: {listed()}', timeout=30)

            def notes():
                return [note['text'] for note in rpc.call('agent_notes')['notes']
                        if note['conversation_key'] == first['conversation_key']]

            first = ask('FIRST')
            for change, prompt in ((install, 'SECOND'), (lambda: another('two'), 'THIRD'), (install, 'LAST')):
                before = helpers(first)
                folder = change()
                wait(lambda: helpers(first) - before,
                     lambda: f'Not reloaded before {prompt}: {listed()}\n{screen()}', timeout=60)
                assert ask(prompt)['pid'] == first['pid'], (first, listed())
            assert {path.name for path in folder.parent.iterdir()} == {'hooks.json', folder.name, 'two'}, \
                sorted(folder.parent.iterdir())
            print('PASS each install is reloaded by the running session, and only the one before it is kept')

            before = helpers(first)
            host = folder / 'host.js'
            host.write_text(host.read_text().replace(folder.name, 'earlier'))
            wait(lambda: helpers(first) - before, lambda: f'The Mod was not reloaded: {listed()}\n{screen()}', timeout=60)
            assert notes() == [], notes()
            wait(notes, lambda: f'Its chat was not told: {listed()}\n{screen()}', timeout=60)
            assert 'an earlier version' in notes()[0], notes()
            # Idle again for many of the worker's checks.
            ask('AGAIN')
            told = wait(lambda: (agent := listed('idle')) and time.time() * 1000 - agent['updated_ms'] > 5000 and agent,
                        lambda: f'Not idle for long: {listed()}', timeout=60)
            assert told['pid'] == first['pid'] and len(notes()) == 1, (told, notes())
            print('PASS a session on an older Mod is told of once, and not restarted')
    finally:
        if rpc is not None:
            rpc.socket.close()
        tmux_end.kill_server(['tmux', '-S', socket])
        server.shutdown()
        # The tools plugin's store is read-only.
        subprocess.run(['chmod', '-R', 'u+w', str(root)], check=False)
        shutil.rmtree(root)


if __name__ == '__main__':
    try:
        main()
    except AssertionError as error:
        print(f'FAIL {error}', file=sys.stderr)
        sys.exit(1)
