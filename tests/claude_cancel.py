#!/usr/bin/env python3
"""The owner withdraws a prompt or slash command a Claude Code session holds mid-turn.

Uses an owned tmux server, an owned worker, an isolated CLAUDE_CONFIG_DIR with
the Mod installed, and the synthetic loopback model and /probe command of
tests/claude_slash.py. While a tool runs, a prompt and a /probe command are
sent and each is accepted as waiting, listed `cancellable`. Claude is given one at
a time, so each shows above its prompt once the one before it is gone. `cancel_prompt`
withdraws both there: they leave that band, read `cancelled`, the model never receives
the prompt, and the command never runs, while a prompt sent after them still joins the
turn. A second cancel says the same, and a cancel of a prompt already read is refused,
changing nothing. Nothing touches the
terminal.
"""
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import threading
import http.server

sys.path.insert(0, str(Path(__file__).resolve().parent))
import claude_slash as slash  # noqa: E402
import owned_worker  # noqa: E402
from fixtures import tmux_end  # noqa: E402
from fixtures import git_env  # noqa: E402

DROP = 'SYNTHETIC PROMPT THE OWNER CANCELS'
KEEP = 'SYNTHETIC PROMPT THAT STILL GOES'
BUSY_ARG = 'cancelled-argument'
IDLE = 'SYNTHETIC IDLE PROMPT'


def main():
    if not shutil.which('claude'):
        print('SKIP claude is not installed')
        return
    root = Path(tempfile.mkdtemp(prefix='vt-cancel-'))
    server = http.server.ThreadingHTTPServer(('127.0.0.1', 0), slash.Model)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    socket = str(root / 'tmux.sock')
    control = None
    try:
        config = root / 'claude-config'
        config.mkdir()
        (config / '.claude.json').write_text(json.dumps({
            'hasCompletedOnboarding': True, 'theme': 'dark', 'projects': {},
            'customApiKeyResponses': {'approved': [slash.KEY[-20:]], 'rejected': []}}))
        (config / 'settings.json').write_text(json.dumps({'permissions': {'allow': ['Bash(python3:*)']}}))
        project = root / 'project'
        subprocess.run(['git', 'init', '-q', str(project)], check=True, env=git_env.clean())
        (project / '.claude' / 'commands').mkdir(parents=True)
        (project / '.claude' / 'commands' / 'probe.md').write_text(
            f'---\ndescription: Owned fixture probe\n---\n{slash.PROBE} $ARGUMENTS\n')
        (root / 'config.toml').write_text(owned_worker.tmux_table(socket))
        state = root / 'state'
        state.mkdir(mode=0o700)
        env = {key: value for key, value in os.environ.items()
               if not key.startswith(('CLAUDE', 'ANTHROPIC', 'TMUX'))}
        # Never override HOME; Claude's sessions and the Mod stay in the owned config.
        env.update(CLAUDE_CONFIG_DIR=str(config), ANTHROPIC_API_KEY=slash.KEY,
                   ANTHROPIC_BASE_URL=f'http://127.0.0.1:{server.server_address[1]}',
                   XDG_STATE_HOME=str(state), VENDETTA_CONFIG=str(root / 'config.toml'),
                   DISABLE_AUTOUPDATER='1', CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC='1')
        subprocess.run([str(slash.BINARY.with_name('vendetta-harness-claude')), 'install'],
                       check=True, env=env, capture_output=True)
        projects = json.loads((config / '.claude.json').read_text())
        projects['projects'][str(project)] = {'hasTrustDialogAccepted': True}
        (config / '.claude.json').write_text(json.dumps(projects))

        def tmux(*args):
            return subprocess.run(['tmux', '-f', '/dev/null', '-S', socket, *args],
                                  capture_output=True, text=True, env=env).stdout

        tmux('new-session', '-d', '-s', 'cancel', '-x', '160', '-y', '50', '-c', str(project),
             'claude', '--permission-mode', 'default')
        screen = lambda: tmux('capture-pane', '-p', '-t', 'cancel')
        wait = slash.wait
        wait(lambda: '❯' in screen(), lambda: f'Claude did not start:\n{screen()}')
        with owned_worker.worker(slash.BINARY, socket, root / 'config.toml', env, root / 'worker.log'):
            control = owned_worker.Control(env, 'claude-cancel-test')

            def claude():
                return next((agent for agent in control.call('list_agents')['agents']
                             if agent['provider'] == 'claude'), None)

            def idle():
                agent = claude()
                return agent if agent and agent['state'] == 'idle' else None

            def send(text):
                receipt = control.call('send_message', {'id': claude()['id'], 'text': text})
                assert receipt.get('submitted') is True, receipt
                return receipt

            def listed(prompt):
                return next((p for p in control.call('prompts')['prompts'] if p['prompt'] == prompt), None)

            def cancel(prompt):
                return control.call('cancel_prompt', {'prompt': prompt})

            wait(idle, lambda: f'Claude never became ready for Vendetta:\n{screen()}', timeout=60)
            # A prompt already read is not withdrawn.
            read = send(IDLE)['prompt']
            wait(lambda: (listed(read) or {}).get('delivery') == 'read',
                 lambda: f'The idle prompt was not read: {listed(read)}')
            refused = cancel(read)
            assert refused == {'prompt': read, 'cancelled': False, 'reason': 'read'}, refused
            assert cancel('nope') == {'prompt': 'nope', 'cancelled': False, 'reason': 'unknown'}
            wait(idle, lambda: f'Claude did not end its turn:\n{screen()}')

            send(slash.TOOL)
            wait(lambda: 'os.path.exists' in screen(), lambda: f'The tool did not start:\n{screen()}')
            held = {text: send(text) for text in (DROP, f'/probe {BUSY_ARG}', KEEP)}
            for text, receipt in held.items():
                assert receipt.get('delivery') == 'waiting' and receipt.get('prompt'), (text, receipt)
                assert listed(receipt['prompt']).get('cancellable') is True, (text, listed(receipt['prompt']))
            for text, shown in ((DROP, DROP), (f'/probe {BUSY_ARG}', BUSY_ARG)):
                wait(lambda: shown in screen(),
                     lambda: f'{text} is not shown above the prompt:\n{screen()}')
                prompt = held[text]['prompt']
                done = cancel(prompt)
                assert done == {'prompt': prompt, 'cancelled': True}, (text, done)
                assert listed(prompt)['delivery'] == 'cancelled', listed(prompt)
                assert 'cancellable' not in listed(prompt)
                again = cancel(prompt)
                assert again == {'prompt': prompt, 'cancelled': True}, again
            wait(lambda: DROP not in screen() and BUSY_ARG not in screen() and KEEP in screen(),
                 lambda: f'Not the kept prompt alone shows above the prompt:\n{screen()}')

            slash.GATE.touch()
            wait(lambda: slash.carrying(slash.TOOL_ID), lambda: f'The tool never finished:\n{screen()}')
            assert KEEP in slash.carrying(slash.TOOL_ID)[0], 'The prompt left held did not join the tool result'
            wait(lambda: (listed(held[KEEP]['prompt']) or {}).get('delivery') == 'read',
                 lambda: f'The kept prompt was not read: {listed(held[KEEP]["prompt"])}')
            wait(idle, lambda: f'Claude did not end the turn:\n{screen()}')
            assert not slash.carrying(DROP), 'The model received a withdrawn prompt'
            assert not slash.carrying(BUSY_ARG), 'A withdrawn command ran'
            for text in (DROP, f'/probe {BUSY_ARG}'):
                assert listed(held[text]['prompt'])['delivery'] == 'cancelled'
        print('PASS a prompt and a slash command a Claude session holds mid-turn are withdrawn: '
              'they never reach the model, the one after them still goes, and a read one '
              'is refused')
    finally:
        if control is not None:
            control.socket.close()
        tmux_end.kill_server(['tmux', '-S', socket])
        server.shutdown()
        slash.GATE.unlink(missing_ok=True)
        shutil.rmtree(root, ignore_errors=True)


if __name__ == '__main__':
    try:
        main()
    except AssertionError as error:
        print(f'FAIL {error}', file=sys.stderr)
        sys.exit(1)
