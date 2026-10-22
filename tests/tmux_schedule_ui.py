#!/usr/bin/env python3
"""Rendered cron/one-time chooser smoke; isolated state/socket, no workers or agent prompts.

Run against the integrated build: python3 tests/tmux_schedule_ui.py --binary PATH.
"""
import argparse
import json
import os
from pathlib import Path
import re
import shlex
import subprocess
import tempfile
import time


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--binary', type=Path, default=Path(__file__).resolve().parents[1] / 'target/release/muxscope')
    args = parser.parse_args()
    binary = args.binary.resolve()
    with tempfile.TemporaryDirectory(prefix='muxscope-cron-ui-') as temporary:
        root = Path(temporary)
        env = dict(os.environ, TERM='xterm-256color', XDG_STATE_HOME=str(root / 'state'),
                   XDG_CONFIG_HOME=str(root / 'config'), XDG_DATA_HOME=str(root / 'data'),
                   XDG_CACHE_HOME=str(root / 'cache'))
        env.pop('TMUX', None)
        socket = str(root / 'tmux.sock')
        config = root / 'chooser.toml'
        config.write_text('view = "agents"\nicons = "text"\nexpand = "panes"\nsort = "name"\n'
                          'refresh_ms = 250\nrelative_jumps = true\nconfirm_jumps = true\n'
                          '[history]\nenabled = false\n[preview]\nenabled = false\n'
                          '[compact]\nmode = "always"\n[keys]\npreview_enter = ["F8"]\n')

        def tmux(*values):
            return subprocess.check_output(['tmux', '-S', socket, *values], env=env, text=True).strip()

        def schedule(*values):
            return json.loads(subprocess.check_output([str(binary), '--socket', socket, 'schedule', *values], env=env, text=True))

        def screen():
            return tmux('capture-pane', '-p', '-t', chooser)

        def wait(check, description):
            deadline = time.monotonic() + 8
            while time.monotonic() < deadline:
                if check():
                    return
                time.sleep(.08)
            raise AssertionError(description + '\n' + screen())

        def key(*values):
            tmux('send-keys', '-t', chooser, *values)
            time.sleep(.15)

        def text(value):
            tmux('send-keys', '-t', chooser, '-l', '--', value)
            time.sleep(.15)

        def replace(old, new):
            for _ in old:
                key('BSpace')
            text(new)

        def menu(index):
            if not re.search(r'> (Edit schedule|Create schedule|History|Enable|Pause|Acknowledge|Delete|Run now|Start worker|Stop worker|Worker status|Back)', screen()):
                key('Escape')
            key('Home', *(['Down'] * index), 'Enter')

        try:
            tmux('-f', '/dev/null', 'new-session', '-d', '-s', 'alpha', '-c', str(root), '-x', '100', '-y', '30')
            for identifier, project in [('alpha-job', 'alpha'), ('missing-job', 'missing')]:
                schedule('add', '--id', identifier, '--cron', '0 9 * * *', '--provider', 'codex',
                         '--new', '--cwd', str(root), '--tmux-session', project,
                         '--prompt', 'ISOLATED UI ONLY NEVER DISPATCH')
            command = shlex.join([str(binary), '--socket', socket, '--config', str(config)])
            chooser = tmux('new-session', '-d', '-P', '-F', '#{pane_id}', '-s', 'chooser', '-x', '100', '-y', '30', command)
            wait(lambda: 'cron alpha-job' in screen() and 'cron missing-job' in screen(), 'cron-only rows missing in agents view')
            rendered = screen()
            assert rendered.index('alpha') < rendered.index('cron alpha-job') < rendered.index('missing') < rendered.index('cron missing-job'), rendered
            key('/')
            text('missing-job')
            key('Enter')
            wait(lambda: 'cron missing-job' in screen() and 'cron alpha-job' not in screen(), 'cron search did not filter IDs')
            key('Escape')  # Clear search and switch to All; keep ESC separate from text keys.
            key('c', 'c')  # Agents, then Codex.
            wait(lambda: 'cron alpha-job' in screen(), 'provider filter lost matching cron')
            key('c')  # OMP: both schedules are Codex.
            wait(lambda: 'cron alpha-job' not in screen() and 'cron missing-job' not in screen(), 'provider filter leaked other schedules')
            key('c', 'c', 'c', 'c', 'c', 'c')  # Return to Agents.
            wait(lambda: 'cron alpha-job' in screen(), 'provider filter did not restore schedules')
            key('Home', 'Down')
            assert re.search(r'0\s+.*cron alpha-job', screen()), screen()
            # Cron rows cannot enter a preview, rename, or close an underlying pane.
            before = tmux('list-panes', '-a', '-F', '#{pane_id}')
            key('F8', 'x', 'R')
            assert tmux('list-panes', '-a', '-F', '#{pane_id}') == before
            # The chooser's own project stays selectable even without agents.
            key('Tab')
            assert re.search(r'0\s+.*chooser', screen()), screen()
            key('Tab')
            assert re.search(r'0\s+.*missing', screen()), screen()
            key('Down', 'Enter')
            wait(lambda: 'Edit schedule' in screen(), 'Enter did not open cron manager')
            menu(2)
            wait(lambda: '[]' in screen(), 'empty occurrence history not rendered')
            menu(7)
            assert 'Dispatch missing-job NOW' in screen(), screen()
            key('Escape')  # Never approve dispatch.
            menu(6)
            schedule('update', '--id', 'missing-job', '--cron', '0 9 * * *', '--provider', 'codex',
                     '--new', '--cwd', str(root), '--tmux-session', 'missing',
                     '--prompt', 'EXTERNALLY EDITED NEVER DISPATCH')
            key('Enter')
            wait(lambda: 'Schedule changed since confirmation' in screen(), 'stale delete confirmation was not rejected')
            assert any(r['schedule']['id'] == 'missing-job' for r in schedule('list'))
            key('Escape')
            key('Home', 's')
            wait(lambda: '>ID:' in screen(), 'configured scheduling action did not open form')
            text('created-ui')
            key('Tab')
            replace('0 9 * * *', 'invalid')
            key('Tab', 'Tab', 'Tab', 'Tab', 'Tab', 'Tab', 'Tab')
            prompt = 'UI ONLY NEVER DISPATCH\n\tLiteral #{pane_id}; λ'
            subprocess.run(['tmux', '-S', socket, 'load-buffer', '-b', 'owned-cron-prompt', '-'],
                           env=env, input=prompt, text=True, check=True)
            tmux('paste-buffer', '-p', '-r', '-d', '-b', 'owned-cron-prompt', '-t', chooser)
            key('Enter')
            wait(lambda: 'Cron requires five fields' in screen(), 'validation error not visible')
            assert not any(r['schedule']['id'] == 'created-ui' for r in schedule('list'))
            key('Tab', 'Tab')  # Prompt -> ID -> cron
            replace('invalid', '15 10 * * *')
            key('Enter')
            wait(lambda: 'Edit schedule' in screen(), 'create did not complete')
            records = schedule('list')
            created = next(r for r in records if r['schedule']['id'] == 'created-ui')
            assert created['schedule']['tmux_session'] == 'alpha'
            assert created['schedule']['session_id'] is None
            assert created['schedule']['cron'] == '15 10 * * *'
            assert created['schedule']['prompt'] == prompt, 'Scheduling form changed literal pasted prompt'
            menu(4)
            wait(lambda: any(r['schedule']['id'] == 'created-ui' and not r['schedule']['enabled'] for r in schedule('list')), 'pause failed')
            menu(0)
            key('Tab')
            replace('15 10 * * *', '30 11 * * *')
            key('Enter')
            wait(lambda: 'Edit schedule' in screen(), 'edit did not complete')
            edited = next(r for r in schedule('list') if r['schedule']['id'] == 'created-ui')
            assert edited['schedule']['cron'] == '30 11 * * *' and not edited['schedule']['enabled']
            assert edited['created_minute'] == created['created_minute']
            # Exact existing mode is explicit and remains paused; no agent is launched.
            menu(0)
            key('Tab', 'Tab', 'Tab')
            replace('new', 'existing')
            key('Tab')
            text('owned-exact-conversation')
            key('Enter')
            wait(lambda: 'Edit schedule' in screen(), 'existing target edit did not complete')
            existing = next(r for r in schedule('list') if r['schedule']['id'] == 'created-ui')
            assert existing['schedule']['session_id'] == 'owned-exact-conversation'
            assert not existing['schedule']['enabled'] and existing['last_outcome'] is None
            assert tmux('list-panes', '-a', '-F', '#{pane_id}') == before
            # Cancelled edits retain durable values.
            menu(0)
            key('Tab')
            text('discard')
            key('Escape')
            assert next(r for r in schedule('list') if r['schedule']['id'] == 'created-ui')['schedule']['cron'] == '30 11 * * *'
            for height in (24, 12):
                tmux('resize-window', '-t', chooser, '-x', '40', '-y', str(height))
                menu(0)
                key(*(['Tab'] * 8))
                wait(lambda: '>Prompt:' in screen(), 'active input clipped in compact form')
                assert 'cancel' in screen() and 'worker stopped' in screen(), screen()
                key('Escape')
            menu(6)
            assert 'Delete schedule created-ui?' in screen(), screen()
            key('Escape')
            assert any(r['schedule']['id'] == 'created-ui' for r in schedule('list'))
            menu(6)
            key('Enter')
            wait(lambda: not any(r['schedule']['id'] == 'created-ui' for r in schedule('list')), 'delete failed')
            assert schedule('history', '--id', 'created-ui') == []
            # One-offs use the same nine fields and key flow, with no worker/dispatch.
            tmux('resize-window', '-t', chooser, '-x', '100', '-y', '30')
            menu(1)
            text('once-ui')
            key('Tab')
            fractional_at = 'at 2099-01-01T10:00:00.5+02:00'
            exact_at = 'at 2099-01-01T10:00:00+02:00'
            replace('30 11 * * *', fractional_at)
            key('Enter')
            wait(lambda: 'whole seconds' in screen(), 'fractional one-off was not rejected')
            assert not any(r['schedule']['id'] == 'once-ui' for r in schedule('list'))
            replace(fractional_at, exact_at)
            key('Enter')
            wait(lambda: 'Edit schedule' in screen(), 'one-off create did not complete')
            once = next(r for r in schedule('list') if r['schedule']['id'] == 'once-ui')
            assert once['schedule'].get('cron') is None
            assert once['schedule']['at'] == '2099-01-01T08:00:00Z'
            assert once['schedule']['enabled'] and once['last_claimed_at'] is None
            key('Escape')
            wait(lambda: 'once once-ui' in screen() and '2099-01-01T08:00:00Z' in screen(),
                 'normalized one-off timestamp missing from tree')
            key('/')
            text('once-ui')
            key('Enter', 'Home', 'Down', 'Enter')
            wait(lambda: 'Edit schedule' in screen(), 'one-off row did not open manager')
            menu(4)
            wait(lambda: any(r['schedule']['id'] == 'once-ui' and not r['schedule']['enabled']
                             for r in schedule('list')), 'one-off pause failed')
            menu(0)
            key('Tab')
            wait(lambda: 'at 2099-01-01T08:00:00Z' in screen(), 'edit lost one-off timing syntax')
            replace('at 2099-01-01T08:00:00Z', 'at 2099-02-01T09:00:00Z')
            key('Enter')
            wait(lambda: 'Edit schedule' in screen(), 'one-off edit did not complete')
            changed_once = next(r for r in schedule('list') if r['schedule']['id'] == 'once-ui')
            assert changed_once['schedule']['at'] == '2099-02-01T09:00:00Z'
            assert changed_once['schedule'].get('cron') is None
            assert not changed_once['schedule']['enabled']
            assert changed_once['created_minute'] == once['created_minute']
            menu(0)
            key('Tab')
            replace('at 2099-02-01T09:00:00Z', 'at 2000-01-01T00:00:00Z')
            key('Enter')
            wait(lambda: 'future' in screen(), 'past changed one-off was not rejected')
            assert next(r for r in schedule('list') if r['schedule']['id'] == 'once-ui') == changed_once
            key('Escape')
            menu(0)
            key('Tab')
            replace('at 2099-02-01T09:00:00Z', '0 12 * * *')
            key('Enter')
            wait(lambda: 'Edit schedule' in screen(), 'one-off to cron conversion did not complete')
            converted = next(r for r in schedule('list') if r['schedule']['id'] == 'once-ui')
            assert converted['schedule']['cron'] == '0 12 * * *'
            assert converted['schedule'].get('at') is None and not converted['schedule']['enabled']
            menu(6)
            key('Enter')
            wait(lambda: not any(r['schedule']['id'] == 'once-ui' for r in schedule('list')), 'one-off cleanup failed')
            assert schedule('history', '--id', 'once-ui') == []
            assert tmux('list-panes', '-a', '-F', '#{pane_id}') == before
            assert schedule('status')['running'] is False
            print('PASS rendered cron/one-off projects, relative hints, Tab headers, safe row actions, create/validation/edit/pause/cancel/delete/history, timing conversion, failure atomicity and 40x24/40x12 forms; no dispatch')
        finally:
            subprocess.run(['tmux', '-S', socket, 'kill-server'], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, check=False)


if __name__ == '__main__':
    main()
