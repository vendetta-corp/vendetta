#!/usr/bin/env python3
"""Rendered cron/one-time chooser smoke; isolated state/socket and owned worker, no schedule worker or agent prompts.

Run against the integrated build: python3 tests/tmux_schedule_ui.py --binary PATH.
"""
import argparse
import contextlib
import json
import os
from pathlib import Path
import re
import shlex
import signal
import subprocess
import tempfile
import termios
import time

import owned_worker
from fixtures import pane_input  # noqa: E402
from fixtures import build  # noqa: E402
from fixtures import git_env  # noqa: E402


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--binary', type=Path, default=build.BIN / 'vendetta')
    args = parser.parse_args()
    binary = args.binary.resolve()
    with tempfile.TemporaryDirectory(prefix='vt-cu-') as temporary:
        root = Path(temporary)
        env = dict(os.environ, TERM='xterm-256color', XDG_STATE_HOME=str(root / 'state'),
                   XDG_CONFIG_HOME=str(root / 'config'), XDG_DATA_HOME=str(root / 'data'),
                   XDG_CACHE_HOME=str(root / 'cache'))
        env.pop('TMUX', None)
        socket = str(root / 'tmux.sock')
        config = root / 'chooser.toml'
        config.write_text('tui.view = "agents"\nicons = "text"\ntui.expand = "panes"\ntui.sort = "name"\n'
                          'tui.refresh_ms = 250\ntui.relative_jumps = true\ntui.confirm_jumps = true\n'
                          '[tui.history]\nenabled = false\n[tui.preview]\nenabled = false\n'
                          '[tui.compact]\nmode = "always"\n[tui.keys]\npreview_enter = ["F8"]\n'
                          + owned_worker.TREE_LAYOUT)

        def tmux(*values):
            return subprocess.check_output(['tmux', '-S', socket, *values], env=env, text=True).strip()

        def schedule(*values):
            return json.loads(subprocess.check_output([str(binary), '--socket', socket, 'schedule', *values], env=env, text=True))

        def screen():
            return tmux('capture-pane', '-p', '-t', chooser).replace('\u00a0', ' ')

        def wait(check, description):
            deadline = time.monotonic() + 8
            while time.monotonic() < deadline:
                if check():
                    return
                time.sleep(.08)
            raise AssertionError(description + '\n' + screen())

        def key(*values):
            tmux('send-keys', '-t', chooser, *values)
            pane_input.read_by(tmux, chooser)

        def text(value):
            tmux('send-keys', '-t', chooser, '-l', '--', value)
            pane_input.read_by(tmux, chooser)

        def replace(old, new):
            # The whole field: a new schedule's timing also names the local zone.
            key('-N', str(len(old) + 48), 'BSpace')
            text(new)

        def resize(height):
            # The narrow pane at `height`, once the chooser's terminal has that size too: tmux
            # cuts what it shows first.
            tmux('resize-window', '-t', chooser, '-x', '40', '-y', str(height))
            terminal = os.open(tmux('display-message', '-p', '-t', chooser, '#{pane_tty}'),
                               os.O_RDONLY | os.O_NOCTTY | os.O_NONBLOCK)
            try:
                wait(lambda: termios.tcgetwinsize(terminal) == (height, 40), 'the terminal kept its old size')
            finally:
                os.close(terminal)

        def record(identifier):
            return next((r for r in schedule('list') if r['schedule']['id'] == identifier), None)

        def editor(shown=None):
            # The form's title, near the left edge of the page it covers.
            return re.search(r'^.{2,4}(New schedule|Edit \S+)(?!\S)', shown or screen(), re.M)

        def listed():
            shown = screen()
            return 'Schedules ·' in shown and not editor(shown) and '?' not in shown.splitlines()[0]

        def selected(identifier):
            # The list has the saved schedule selected and shows its details.
            return listed() and re.search(r'▌. ' + re.escape(identifier) + r'\b', screen())

        def fields_to(label):
            # Move through the editor's visible fields to one by its label.
            for _ in range(10):
                if re.search(r'▌\s*' + label + r'\b', screen()):
                    return
                key('Tab')
            raise AssertionError('field ' + label + ' not reachable\n' + screen())

        stack = contextlib.ExitStack()
        try:
            tmux('-f', '/dev/null', 'new-session', '-d', '-s', 'alpha', '-c', str(root), '-x', '100', '-y', '30')
            # Schedules go through the owned worker, as in the app.
            worker_config = root / 'worker.toml'
            worker_config.write_text(f'[plugins.terminal-tmux]\nsocket = {socket!r}\n')
            stack.enter_context(owned_worker.worker(binary, socket, worker_config, env, root / 'worker.log'))
            for identifier, project in [('alpha-job', 'alpha'), ('missing-job', 'missing')]:
                schedule('add', '--id', identifier, '--cron', '0 9 * * *', '--provider', 'omp',
                         '--new', '--cwd', str(root), '--tmux-session', project,
                         '--prompt', 'ISOLATED UI ONLY NEVER DISPATCH')
            chooser_pid = root / 'chooser.pid'
            command = shlex.join([str(binary.with_name("vendetta-tui")), '--socket', socket, '--config', str(config)])
            # Beneath a shell: tmux continues a program of its own that is stopped.
            command = shlex.join(['sh', '-c', f'echo $$ > {shlex.quote(str(chooser_pid))}; exec {command}']) + '; true'
            # The chooser's own repository names its project; its tmux session never does.
            own = root / 'chooser'
            own.mkdir()
            subprocess.run(['git', 'init', '-q', str(own)], check=True, env=git_env.clean())
            chooser = tmux('new-session', '-d', '-P', '-F', '#{pane_id}', '-s', 'chooser', '-c', str(own),
                           '-x', '100', '-y', '30', command)
            wait(lambda: 'cron alpha-job' in screen() and 'cron missing-job' in screen(), 'cron-only rows missing in agents view')
            rendered = screen()
            assert rendered.index('alpha') < rendered.index('cron alpha-job') < rendered.index('missing') < rendered.index('cron missing-job'), rendered
            key('/')
            text('missing-job')
            key('Enter')
            wait(lambda: 'cron missing-job' in screen() and 'cron alpha-job' not in screen(), 'cron search did not filter IDs')
            key('Escape')  # Clear search and show every project; keep ESC separate from text keys.
            # The view cycles all, agents, then each harness in the worker's order.
            control = owned_worker.Control(env)
            order = [harness['id'] for harness in control.call('harnesses')['harnesses']]
            control.close()
            at = order.index('omp')
            assert at + 1 < len(order), order
            key(*['c'] * (at + 2))  # Agents, then up to OMP.
            wait(lambda: 'cron alpha-job' in screen(), 'provider filter lost matching cron')
            key('c')  # The harness after omp: both schedules are OMP.
            wait(lambda: 'cron alpha-job' not in screen() and 'cron missing-job' not in screen(), 'provider filter leaked other schedules')
            key(*['c'] * (len(order) - at))  # Past the rest and all, back to Agents.
            wait(lambda: 'cron alpha-job' in screen(), 'provider filter did not restore schedules')
            key('Home', 'Down')
            assert re.search(r'0\s+.*cron alpha-job', screen()), screen()
            # Cron rows cannot enter a preview, rename, or close an underlying pane.
            before = tmux('list-panes', '-a', '-F', '#{pane_id}')
            key('F8', 'x', 'R')
            pane_input.quiet()
            assert tmux('list-panes', '-a', '-F', '#{pane_id}') == before
            key('Escape')
            # The chooser's own project stays selectable even without agents.
            key('Tab')
            assert re.search(r'0\s+.*chooser', screen()), screen()
            key('Tab')
            assert re.search(r'0\s+.*missing', screen()), screen()
            key('Down', 'Enter')
            wait(lambda: listed() and 'missing-job' in screen() and 'No runs yet' in screen(),
                 'Enter did not open the schedule with its empty run history')
            key('r')
            wait(lambda: 'Run now?' in screen() and 'Sends the prompt for missing-job once now' in screen(),
                 'run now did not ask first')
            key('Escape')  # Never approve dispatch.
            key('d')
            wait(lambda: 'Delete this schedule?' in screen(), 'delete did not ask first')
            schedule('update', '--id', 'missing-job', '--cron', '0 9 * * *', '--provider', 'omp',
                     '--new', '--cwd', str(root), '--tmux-session', 'missing',
                     '--prompt', 'EXTERNALLY EDITED NEVER DISPATCH')
            key('Enter')
            wait(lambda: 'Schedule changed since confirmation' in screen(), 'stale delete confirmation was not rejected')
            assert record('missing-job')
            key('Escape')
            key('Home', 's')
            wait(lambda: editor() and re.search(r'▌\s*Name', screen()), 'configured scheduling action did not open the form')
            text('created-ui')
            fields_to('When')
            replace('0 9 * * *', 'invalid')
            fields_to('Prompt')
            prompt = 'UI ONLY NEVER DISPATCH\n\tLiteral #{pane_id}; λ'
            subprocess.run(['tmux', '-S', socket, 'load-buffer', '-b', 'owned-cron-prompt', '-'],
                           env=env, input=prompt, text=True, check=True)
            tmux('paste-buffer', '-p', '-r', '-d', '-b', 'owned-cron-prompt', '-t', chooser)
            key('Enter')
            wait(lambda: 'Cron requires five fields' in screen(), 'validation error not visible')
            assert not record('created-ui')
            fields_to('When')
            replace('invalid', '15 10 * * *')
            key('Enter')
            wait(lambda: selected('created-ui') and 'Saved' in screen(), 'create did not complete')
            created = record('created-ui')
            assert created['schedule']['tmux_session'] == 'alpha'
            assert created['schedule']['session_id'] is None
            assert created['schedule']['cron'] == '15 10 * * *'
            assert created['schedule']['prompt'] == prompt, 'Scheduling form changed literal pasted prompt'
            key('p')
            wait(lambda: not record('created-ui')['schedule']['enabled'], 'pause failed')
            key('e')
            wait(lambda: editor() and re.search(r'▌\s*When', screen()), 'edit did not open at the timing')
            replace('15 10 * * *', '30 11 * * *')
            key('Enter')
            wait(lambda: listed() and 'Saved' in screen(), 'edit did not complete')
            edited = record('created-ui')
            assert edited['schedule']['cron'] == '30 11 * * *' and not edited['schedule']['enabled']
            assert edited['created_minute'] == created['created_minute']
            # Resuming one exact conversation is explicit and remains paused; no agent is launched.
            key('e')
            fields_to('Conversation')
            key('Right')
            wait(lambda: 'Same agent each time' in screen(), 'conversation choice did not change')
            key('Right')
            wait(lambda: 'Resume one conversation' in screen(), 'conversation choice did not change')
            fields_to('Session ID')
            text('owned-exact-conversation')
            key('Enter')
            wait(lambda: listed() and 'Saved' in screen(), 'existing target edit did not complete')
            existing = record('created-ui')
            assert existing['schedule']['session_id'] == 'owned-exact-conversation'
            assert not existing['schedule']['enabled'] and existing['last_outcome'] is None
            assert tmux('list-panes', '-a', '-F', '#{pane_id}') == before
            # Cancelled edits retain durable values.
            key('e')
            text('discard')
            key('Escape')
            wait(listed, 'cancel did not return to the list')
            assert record('created-ui')['schedule']['cron'] == '30 11 * * *'
            for height in (24, 12):
                resize(height)
                key('e')
                fields_to('Prompt')
                wait(lambda: 'Esc back' in screen(), 'the form did not draw at the new size')
                key('Escape')
                wait(listed, 'cancel did not return to the list')
            # Resized and back before the editor's first frame: the size is the last frame's again,
            # but tmux cut what that frame drew.
            resize(24)
            key('e')
            forms = []
            wait(lambda: forms.append(screen()) or 'Esc back' in forms[-1], 'the form did not draw at the new size')
            key('Escape')
            wait(listed, 'cancel did not return to the list')
            pid = int(chooser_pid.read_text())
            os.kill(pid, signal.SIGSTOP)
            try:
                tmux('send-keys', '-t', chooser, 'e')
                resize(12)
                resize(24)
            finally:
                os.kill(pid, signal.SIGCONT)
            wait(lambda: screen() == forms[-1], 'the form opened during a resize is garbled')
            key('Escape')
            wait(listed, 'cancel did not return to the list')
            tmux('resize-window', '-t', chooser, '-x', '100', '-y', '30')
            key('d')
            wait(lambda: 'Delete this schedule?' in screen() and 'created-ui' in screen(), 'delete did not ask first')
            key('Escape')
            pane_input.quiet()
            assert record('created-ui')
            key('d', 'Enter')
            wait(lambda: not record('created-ui'), 'delete failed')
            assert schedule('history', '--id', 'created-ui') == []
            # One-offs use the same fields and key flow, with no worker dispatch.
            key('n')
            wait(lambda: editor() and re.search(r'▌\s*Name', screen()), 'new schedule form did not open')
            text('once-ui')
            fields_to('When')
            fractional_at = 'at 2099-01-01T10:00:00.5+02:00'
            exact_at = 'at 2099-01-01T10:00:00+02:00'
            replace('0 9 * * *', fractional_at)
            fields_to('Prompt')
            text('ONE-OFF UI ONLY NEVER DISPATCH')
            key('Enter')
            wait(lambda: 'whole seconds' in screen(), 'fractional one-off was not rejected')
            assert not record('once-ui')
            fields_to('When')
            replace(fractional_at, exact_at)
            key('Enter')
            wait(lambda: selected('once-ui') and 'Saved' in screen(), 'one-off create did not complete')
            once = record('once-ui')
            assert once['schedule'].get('cron') is None
            assert once['schedule']['at'] == '2099-01-01T08:00:00Z'
            assert once['schedule']['enabled'] and once['last_claimed_at'] is None
            key('Escape')
            wait(lambda: 'once once-ui' in screen() and '2099-01-01T08:00:00Z' in screen(),
                 'normalized one-off timestamp missing from tree')
            key('/')
            text('once-ui')
            key('Enter', 'Home', 'Down', 'Enter')
            wait(lambda: listed() and 'once-ui' in screen(), 'one-off row did not open the schedules screen')
            key('p')
            wait(lambda: not record('once-ui')['schedule']['enabled'], 'one-off pause failed')
            key('e')
            wait(lambda: 'at 2099-01-01T08:00:00Z' in screen(), 'edit lost one-off timing syntax')
            replace('at 2099-01-01T08:00:00Z', 'at 2099-02-01T09:00:00Z')
            key('Enter')
            wait(lambda: listed() and 'Saved' in screen(), 'one-off edit did not complete')
            changed_once = record('once-ui')
            assert changed_once['schedule']['at'] == '2099-02-01T09:00:00Z'
            assert changed_once['schedule'].get('cron') is None
            assert not changed_once['schedule']['enabled']
            assert changed_once['created_minute'] == once['created_minute']
            key('e')
            replace('at 2099-02-01T09:00:00Z', 'at 2000-01-01T00:00:00Z')
            key('Enter')
            wait(lambda: 'future' in screen(), 'past changed one-off was not rejected')
            assert record('once-ui') == changed_once
            key('Escape')
            key('e')
            replace('at 2099-02-01T09:00:00Z', '0 12 * * *')
            key('Enter')
            wait(lambda: listed() and 'Saved' in screen(), 'one-off to cron conversion did not complete')
            converted = record('once-ui')
            assert converted['schedule']['cron'] == '0 12 * * *'
            assert converted['schedule'].get('at') is None and not converted['schedule']['enabled']
            key('d', 'Enter')
            wait(lambda: not record('once-ui'), 'one-off cleanup failed')
            assert schedule('history', '--id', 'once-ui') == []
            assert tmux('list-panes', '-a', '-F', '#{pane_id}') == before
            assert schedule('status')['running'] is False
            print('PASS rendered cron/one-off projects, relative hints, Tab headers, safe row actions, create/validation/edit/pause/cancel/delete/history, timing conversion, failure atomicity and 40x24/40x12 forms; no dispatch')
        finally:
            stack.close()
            subprocess.run(['tmux', '-S', socket, 'kill-server'], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, check=False)


if __name__ == '__main__':
    main()
