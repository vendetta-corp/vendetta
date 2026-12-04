#!/usr/bin/env python3
"""A chat is never stuck behind a dialog in OpenCode's terminal, and nothing
typed for it lands in one.

Real OpenCode with Vendetta's plugin installed in an owned config folder, its
data, state, and cache owned too, on an owned tmux server and worker. Its
model picker is opened by typing `/models`, as a person would:

- A message goes natively past it into the session; no dialog is told.
- A slash command, which is typed, is refused `terminal_prompt` and never
  reaches the picker's search box; asked with `screen`, read_agent_dialog
  shows the picker's text with Dismiss (Esc) and Leave it; Dismiss closes it,
  and the command then goes.

OpenCode installs its plugin package into the config folder from npm on its
first start there, so this needs the network once per run.

After cargo build --profile itest --locked:
    python3 tests/opencode_unblock.py
"""
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

import tmux_control
from fixtures import waiting  # noqa: E402


def wait_for(predicate, description, timeout=30):
    return waiting.wait(predicate, description, timeout, every=.1)


def main():
    opencode = shutil.which('opencode')
    if not opencode:
        print('SKIP opencode is not installed')
        return
    with tempfile.TemporaryDirectory(prefix='vt-ocu-') as temporary:
        directory = Path(temporary)
        for name in ('config', 'project', 'state', 'data', 'cache', 'xdg-config'):
            (directory / name).mkdir()
        (directory / 'config/opencode.json').write_text(json.dumps({'autoupdate': False, 'share': 'disabled'}))
        env = {key: value for key, value in os.environ.items()
               if not key.startswith(('TMUX', 'OPENCODE', 'HERDR'))}
        # Never repurpose HOME: OpenCode's config, data, and state stay in the owned folders.
        env.update(OPENCODE_CONFIG_DIR=str(directory / 'config'), XDG_CONFIG_HOME=str(directory / 'xdg-config'),
                   XDG_STATE_HOME=str(directory / 'state'), XDG_DATA_HOME=str(directory / 'data'),
                   XDG_CACHE_HOME=str(directory / 'cache'), TERM='xterm-256color')
        subprocess.run([str(tmux_control.BINARY.with_name('vendetta-harness-opencode')), 'install'],
                       env=env, check=True, capture_output=True, timeout=30)
        socket = str(directory / 'tmux.sock')
        tmux = ['tmux', '-S', socket]
        target = 'vendetta-opencode-unblock'
        rpc = None
        try:
            subprocess.run(tmux + ['new-session', '-d', '-s', target, '-x', '140', '-y', '40',
                                   '-c', str(directory / 'project'), opencode], env=env, check=True)
            rpc = tmux_control.Worker(socket, env)
            call = rpc.call

            def screen():
                return subprocess.check_output(tmux + ['capture-pane', '-p', '-t', target], env=env).decode()

            def keys(*names):
                subprocess.run(tmux + ['send-keys', '-t', target, *names], env=env, check=True)

            def agent():
                return next((found for found in call('list_agents')['agents']
                             if found['provider'] == 'opencode'), None)

            def dialog(**extra):
                return call('read_agent_dialog', {'id': agent()['id'], **extra})['dialog']

            # Its first start here installs its plugin package before it draws.
            wait_for(lambda: 'Ask anything' in screen(), lambda: f'OpenCode did not draw:\n{screen()}', 180)
            # Keys reach it once its first key is in; Esc in its editor does nothing else.
            keys('Escape')
            keys('-l', 'START THE SESSION')
            wait_for(lambda: 'START THE SESSION' in screen(), lambda: f'OpenCode did not take typing:\n{screen()}')
            keys('Enter')
            wait_for(lambda: agent() and agent()['state'] in ('idle', 'input'),
                     lambda: f'OpenCode is not listed ready: {agent()}\n{screen()}', 60)
            print('PASS OpenCode in an owned config folder is listed with its session')

            # It is listed once its session exists, before its terminal leaves the start
            # screen for the session's: keys typed meanwhile are lost in the switch.
            wait_for(lambda: 'Context' in (shown := screen()) and 'START THE SESSION' in shown,
                     lambda: f'OpenCode did not show the session:\n{screen()}')
            keys('-l', '/models')
            wait_for(lambda: '/models' in screen(), lambda: f'/models was not typed:\n{screen()}')
            keys('Enter')
            wait_for(lambda: 'Select model' in screen(), lambda: f'/models did not open:\n{screen()}')

            receipt = call('send_message', {'id': agent()['id'], 'text': 'SENT PAST THE PICKER'})
            assert receipt.get('submitted') is True, receipt
            wait_for(lambda: 'SENT PAST THE PICKER' in screen(), lambda: f'The message did not arrive:\n{screen()}')
            assert 'Select model' in screen(), screen()
            assert dialog() is None, 'a picker told while nothing typed was refused'
            print('PASS a message goes natively past an open picker, which no chat is told of')

            refused = call('send_message', {'id': agent()['id'], 'text': '/compact'})
            assert refused.get('rejected') is True and refused.get('reason') == 'terminal_prompt', refused
            assert '/compact' not in screen(), f'the refused command reached the picker:\n{screen()}'
            shown = wait_for(lambda: dialog(screen=True), lambda: f'No dialog read:\n{screen()}')
            assert [o['label'] for o in shown['options']] == ['Dismiss (Esc)', 'Leave it'], shown
            assert '\nSelect model\n' in shown['question'], shown
            dismissed = call('answer_agent_dialog', {'id': agent()['id'], 'dialog_id': shown['id'], 'option': 0})
            assert dismissed.get('answered') is True, (dismissed, screen())
            wait_for(lambda: 'Select model' not in screen(), lambda: f'The picker stayed open:\n{screen()}')
            receipt = call('send_message', {'id': agent()['id'], 'text': '/compact'})
            assert receipt.get('submitted') is True, (receipt, screen())
            assert 'Select model' not in screen(), screen()
            print('PASS a typed command is refused while a picker shows, which is dismissed from the chat, '
                  'and then goes')
        finally:
            if rpc:
                rpc.close()
            subprocess.run(tmux + ['kill-server'], env=env, capture_output=True)


if __name__ == '__main__':
    main()
