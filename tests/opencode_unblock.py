#!/usr/bin/env python3
"""A chat is never stuck behind a dialog in OpenCode's terminal, and nothing
typed for it lands in one.

Real OpenCode 1 with Vendetta's plugin installed in an owned config folder, its
data, state, and cache owned too, on an owned tmux server and worker. Its
model picker is opened by typing `/models`, as a person would:

- Before its first prompt, typed there, it takes no message and says why.
- A message goes natively past it into the session; no dialog is told.
- A slash command, which is typed, is refused `terminal_prompt` and never
  reaches the picker's search box; asked with `screen`, read_agent_dialog
  shows the picker's text with Dismiss (Esc) and Leave it; Dismiss closes it,
  and the command then goes.

OpenCode installs its plugin package into each config folder it reads, from npm,
before it draws: tests/fixtures/opencode_plugin.py makes it once per version (the
network once) and copies it into both owned ones.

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
from fixtures import opencode_plugin, waiting  # noqa: E402
from fixtures import tmux_end  # noqa: E402


def wait_for(predicate, description, timeout=30):
    return waiting.wait(predicate, description, timeout, every=.1)


def main():
    opencode = shutil.which('opencode')
    if not opencode or not opencode_plugin.version(opencode).startswith('1.'):
        print('SKIP OpenCode 1 is not installed')
        return
    with tempfile.TemporaryDirectory(prefix='vt-ocu-') as temporary:
        directory = Path(temporary)
        for name in ('config', 'project', 'state', 'data', 'cache', 'xdg-config/opencode', 'home', 'bin'):
            (directory / name).mkdir(parents=True)
        (directory / 'config/opencode.json').write_text(json.dumps({'autoupdate': False, 'share': 'disabled'}))
        env = {key: value for key, value in os.environ.items()
               if not key.startswith(('TMUX', 'OPENCODE', 'HERDR'))}
        # Never repurpose HOME: OpenCode's config, data, and state stay in the owned folders, and
        # OPENCODE_TEST_HOME keeps it out of ~/.opencode, which it would fill from npm first.
        env.update(OPENCODE_CONFIG_DIR=str(directory / 'config'), XDG_CONFIG_HOME=str(directory / 'xdg-config'),
                   OPENCODE_TEST_HOME=str(directory / 'home'),
                   XDG_STATE_HOME=str(directory / 'state'), XDG_DATA_HOME=str(directory / 'data'),
                   XDG_CACHE_HOME=str(directory / 'cache'), OPENCODE_DISABLE_AUTOUPDATE='1', TERM='xterm-256color')
        # OpenCode asks Homebrew whether it installed it, whatever `autoupdate` says; the real one
        # goes on writing its cache here after OpenCode ended.
        (directory / 'bin/brew').write_text('#!/bin/sh\nexit 1\n')
        (directory / 'bin/brew').chmod(0o755)
        env['PATH'] = f'{directory / "bin"}{os.pathsep}{env["PATH"]}'
        subprocess.run([str(tmux_control.BINARY.with_name('vendetta-harness-opencode')), 'install'],
                       env=env, check=True, capture_output=True, timeout=30)
        # Each config folder it reads gets the plugin package, or it installs one from npm before drawing.
        for config in ('config', 'xdg-config/opencode'):
            opencode_plugin.install(opencode, directory / config)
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

            # Its plugin package is in place: it draws once started.
            wait_for(lambda: 'Ask anything' in screen(), lambda: f'OpenCode did not draw:\n{screen()}', 60)
            waits = wait_for(lambda: (agent() or {}).get('detail') and agent(), lambda: f'Its plugin records nothing: {agent()}')
            assert 'first prompt is typed in its terminal' in waits['detail'], waits
            refused = call('send_message', {'id': waits['id'], 'text': 'TOO EARLY'})
            assert refused.get('rejected') is True and refused.get('reason') == 'unknown_state', refused
            assert refused.get('message') == waits['detail'] + '.', refused
            held = call('deliver_first', {'agent': waits['process_key'], 'prompt': 'TOO EARLY', 'wait_ms': 1})
            assert held['outcome'] == 'waiting' and held['reason'] == waits['detail'], held
            print('PASS OpenCode that has had no prompt refuses a message, and is listed with why')
            # Keys reach it once its first key is in, an Esc, which does nothing else in its
            # editor; a key that follows it within the escape time reads as Alt+x, so x is
            # typed again until it shows. (End there aborts OpenCode 1.17.)
            keys('Escape')
            for sent in range(1, 11):
                keys('-l', 'x')
                if waiting.soon(lambda: 'Ask anything' not in screen(), 3):
                    break
            else:
                raise AssertionError(f'OpenCode did not take typing:\n{screen()}')
            keys(*['BSpace'] * sent)
            wait_for(lambda: 'Ask anything' in screen(), lambda: f'x was not erased:\n{screen()}')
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
            # A prompt ending in a backslash and one with backslash-newline go natively intact.
            for marker in ('OPENCODE_BACKSLASH\\', 'OPENCODE_SLASHNL\\\nSECOND_LINE'):
                receipt = call('send_message', {'id': agent()['id'], 'text': marker})
                assert receipt.get('submitted') is True, receipt
                wait_for(lambda m=marker.splitlines()[0]: m in screen(),
                         lambda m=marker: f'{m!r} did not arrive:\n{screen()}')
            print('PASS a typed command is refused while a picker shows, which is dismissed from the chat, '
                  'and then goes')
        finally:
            if rpc:
                rpc.close()
                # Before its folder goes, which it would write into again.
                tmux_control.stop_tmux_terminal(env)
            tmux_end.kill_server(tmux, env)


if __name__ == '__main__':
    main()
