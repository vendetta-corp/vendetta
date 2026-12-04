#!/usr/bin/env python3
"""A chat is never stuck behind what omp's terminal shows, and nothing typed
for it lands in a selector there.

Real omp with the extension, an owned tmux server and worker, and a loopback
model. `/tree`'s selector, whose Enter switches the session, is opened by
typing into omp's terminal, as a person would:

- A message goes natively past it and reaches the model; no dialog is told.
- A slash command, which is typed, is refused `terminal_prompt`; asked with
  `screen`, read_agent_dialog shows the selector's text with Dismiss (Esc) and
  Leave it; Dismiss closes it, and the command then runs.

After cargo build --profile itest --locked:
    python3 tests/omp_unblock.py
"""
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

import tmux_control
from fixtures import openai_model, waiting, omp_extension  # noqa: E402


def wait_for(predicate, description, timeout=30):
    return waiting.wait(predicate, description, timeout, every=.05)


def main():
    omp = shutil.which('omp')
    if not omp:
        print('SKIP omp is not installed')
        return
    requests = []

    def reply(request):
        requests.append(request)
        return openai_model.text(f'OWNED_REPLY_{len(requests)}')

    with tempfile.TemporaryDirectory(prefix='vt-ou-') as temporary:
        directory = Path(temporary)
        for name in ('agent', 'project', 'state', 'data', 'cache', 'config', 'sessions'):
            (directory / name).mkdir()
        server = openai_model.serve(reply)
        (directory / 'agent/config.yml').write_text(
            'startup:\n  setupWizard: false\n  quiet: true\nmemory:\n  backend: off\n')
        (directory / 'agent/models.yml').write_text(json.dumps({'providers': {'openai': {
            'baseUrl': server.base_url, 'apiKey': 'owned-synthetic-key', 'api': 'openai-completions',
            'models': [{'id': 'fixture', 'name': 'Owned local fixture', 'reasoning': False, 'input': ['text'],
                        'cost': {'input': 0, 'output': 0, 'cacheRead': 0, 'cacheWrite': 0},
                        'contextWindow': 128000, 'maxTokens': 8192}],
        }}}))
        env = dict(os.environ)
        for key in ('TMUX', 'TMUX_PANE', 'OMP_PROFILE', 'PI_PROFILE'):
            env.pop(key, None)
        # Never repurpose HOME: omp's configuration and state stay in the owned folders.
        env.update(PI_CODING_AGENT_DIR=str(directory / 'agent'),
                   XDG_STATE_HOME=str(directory / 'state'), XDG_DATA_HOME=str(directory / 'data'),
                   XDG_CACHE_HOME=str(directory / 'cache'), XDG_CONFIG_HOME=str(directory / 'config'),
                   TERM='xterm-256color')
        socket = str(directory / 'tmux.sock')
        tmux = ['tmux', '-S', socket]
        target = 'vendetta-omp-unblock'
        command = [omp, '--cwd', str(directory / 'project'), '--session-dir', str(directory / 'sessions'),
                   '--no-extensions', '--no-skills', '--no-rules', '--no-lsp', '--no-title', '--tools', 'read',
                   '--thinking', 'off', '--approval-mode', 'write', '--system-prompt', 'Owned loopback fixture.',
                   '-e', omp_extension.path(), '--provider', 'openai', '--model', 'fixture']
        rpc = None
        try:
            subprocess.run(tmux + ['new-session', '-d', '-s', target, '-x', '140', '-y', '40'] + command,
                           env=env, check=True)
            rpc = tmux_control.Worker(socket, env)
            call = rpc.call

            def screen():
                return subprocess.check_output(tmux + ['capture-pane', '-p', '-t', target], env=env).decode()

            def keys(*names):
                subprocess.run(tmux + ['send-keys', '-t', target, *names], env=env, check=True)

            def ready():
                return next((agent for agent in call('list_agents')['agents']
                             if agent['state'] in ('idle', 'input')), None)

            def dialog(**extra):
                return call('read_agent_dialog', {'id': ready()['id'], **extra})['dialog']

            def editor():
                return any(line.startswith('╰─') and not line.rstrip().endswith('╯')
                           for line in screen().splitlines())

            agent = wait_for(ready, 'omp did not become ready')
            # omp takes keys once its first key is in; Esc in its editor does nothing else.
            keys('Escape')
            keys('-l', 'x')
            wait_for(lambda: '╰─ x' in screen(), lambda: f'omp did not take typing:\n{screen()}')
            keys('BSpace')
            keys('-l', '/tree')
            wait_for(lambda: '╰─ /tree' in screen(), lambda: f'/tree was not typed:\n{screen()}')
            keys('Enter')
            wait_for(lambda: 'Session Tree' in screen(), lambda: f'/tree did not open:\n{screen()}')

            receipt = call('send_message', {'id': agent['id'], 'text': 'SENT PAST THE TREE'})
            assert receipt.get('submitted') is True, receipt
            wait_for(lambda: any('SENT PAST THE TREE' in json.dumps(r) for r in requests),
                     'the message did not reach the model')
            assert 'Session Tree' in screen(), screen()
            assert dialog() is None, 'a selector told while nothing typed was refused'
            print('PASS a message goes natively past an open selector, which no chat is told of')

            refused = call('send_message', {'id': ready()['id'], 'text': '/session'})
            assert refused.get('rejected') is True and refused.get('reason') == 'terminal_prompt', refused
            assert 'Session Tree' in screen(), f'the refused command reached the selector:\n{screen()}'
            shown = wait_for(lambda: dialog(screen=True), lambda: f'No dialog read:\n{screen()}')
            assert [o['label'] for o in shown['options']] == ['Dismiss (Esc)', 'Leave it'], shown
            assert '\nSession Tree\n' in shown['question'], shown
            dismissed = call('answer_agent_dialog', {'id': ready()['id'], 'dialog_id': shown['id'], 'option': 0})
            assert dismissed.get('answered') is True, (dismissed, screen())
            wait_for(editor, lambda: f'the editor did not come back:\n{screen()}')
            receipt = call('send_message', {'id': ready()['id'], 'text': '/session'})
            assert receipt.get('submitted') is True, (receipt, screen())
            assert 'Session Tree' not in screen(), screen()
            print('PASS a typed command is refused while a selector shows, which is dismissed from the chat, '
                  'and then runs')
        finally:
            if rpc:
                rpc.close()
            subprocess.run(tmux + ['kill-server'], env=env, capture_output=True)
            server.shutdown()


if __name__ == '__main__':
    main()
