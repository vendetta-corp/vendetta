#!/usr/bin/env python3
"""A project's vendetta.toml in the chooser, on an owned tmux server through an
owned worker: the project shows its file waiting for trust and why; the trust
key confirms with the agents (provider and team) and schedules it starts, and
trusting starts the declared team, which nests beneath its manager with the
declared badge; renaming one is refused; file schedules are marked and offer
pause and run now, never edit or delete; a stopped declared agent shows paused
and Enter starts it again. The file has a row of its own that folds, kept by
folder, and Enter on it shows what it declares; the overview lists it while it
needs the owner. Every agent is the harmless fixture `omp` of
tests/project_file.py. `--screens` prints the rendered views."""
import contextlib
import fcntl
import json
import os
from pathlib import Path
import pty
import select
import struct
import subprocess
import sys
import tempfile
import termios
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
import owned_worker  # noqa: E402
from fixtures import pane_input  # noqa: E402
from project_file import FAKE  # noqa: E402
from fixtures import build  # noqa: E402

BINARY = build.BIN / 'vendetta'
TUI = BINARY.with_name('vendetta-tui')
SHOW = '--screens' in sys.argv

FILE = '''
[agents.lead]
name = "Lead"
provider = "omp"
manager = true
brief = "LEAD BRIEF"

[agents.helper]
name = "Helper"
provider = "omp"
manager = "lead"
brief = "HELPER BRIEF"

[schedules.nightly]
cron = "0 3 * * *"
timezone = "Europe/Athens"
agent = "lead"
prompt = "NIGHTLY"
'''


def main():
    assert BINARY.is_file(), f'Build the test binary first: {BINARY}'
    master, slave = pty.openpty()
    fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack('HHHH', 44, 170, 0, 0))
    stack = contextlib.ExitStack()
    client = None
    # Short, so the state folder holds native bridges' socket paths; vendetta-*, so the reaper
    # (tests/fixtures/reaper.py) knows its tmux server.
    with tempfile.TemporaryDirectory(prefix='vendetta-tpf-') as temporary:
        temp = Path(temporary).resolve()
        socket = str(temp / 'tmux.sock')
        state = temp / 'state'
        hooks = state / 'vendetta'
        (hooks / 'history').mkdir(parents=True)
        hooks.chmod(0o700)
        config_home = temp / 'config'
        (config_home / 'vendetta').mkdir(parents=True)
        sessions = temp / 'omp' / 'sessions'
        bin_dir = temp / 'bin'
        bin_dir.mkdir()
        fake = bin_dir / 'omp'
        fake.write_text(FAKE.format(python=sys.executable, temp=str(temp), hooks=str(hooks),
                                    sessions=str(sessions)))
        fake.chmod(0o755)
        shop = temp / 'shop'
        owned_worker.git_repo(shop)
        owned_worker.Committed(shop).write_text(FILE)
        env = {**os.environ, 'TERM': 'xterm-256color', 'XDG_STATE_HOME': str(state),
               'XDG_CONFIG_HOME': str(config_home), 'CLAUDE_CONFIG_DIR': str(temp / 'claude'),
               'PI_CODING_AGENT_DIR': str(temp / 'omp'),
               'PATH': str(bin_dir) + os.pathsep + os.environ['PATH'],
               # The new worker looks for project files every second, not every 5.
               'VENDETTA_TEST_FAST_RESTARTS': '1'}
        for name in ('TMUX', 'TMUX_PANE', 'VENDETTA_SESSION_PROFILE', 'NO_COLOR'):
            env.pop(name, None)
        worker_config = config_home / 'vendetta/config.toml'
        worker_config.write_text(owned_worker.tmux_table(socket) + '[harnesses]\ndefault = "omp"\n'
                                 '[plugins.dashboard]\n')

        def tmux(*args):
            return subprocess.check_output(['tmux', '-S', socket, *args], env=env, text=True,
                                           timeout=5).rstrip('\n')

        def drain():
            while select.select([master], [], [], 0)[0]:
                try:
                    os.read(master, 65536)
                except OSError:
                    break

        chooser = None

        def screen():
            if chooser is None:
                return ''
            return tmux('capture-pane', '-p', '-t', chooser).replace(' ', ' ')

        def wait_for(predicate, message, timeout=20):
            deadline = time.monotonic() + timeout
            while time.monotonic() < deadline:
                drain()
                result = predicate()
                if result:
                    return result
                time.sleep(.1)
            raise AssertionError(f'{message}\n{screen()}')

        def key(*keys):
            tmux('send-keys', '-t', chooser, *keys)
            pane_input.read_by(tmux, chooser)
            drain()

        def selected():
            return next((row.split('││')[0] for row in screen().splitlines() if row.startswith('│›')), '')

        def select_project(name):
            """Select the project row `name` with Tab, waiting for each move."""
            for _ in range(10):
                current = selected()
                if f' {name} ' in current and '└' not in current and '▾' not in current:
                    return
                key('Tab')
                wait_for(lambda: selected() != current, 'Tab did not move', timeout=3)
            raise AssertionError(f'no project {name}\n{screen()}')

        def show(title):
            if SHOW:
                print(f'----- {title} -----\n{screen()}\n')

        log = temp / 'worker.log'
        try:
            tmux('-f', '/dev/null', 'new-session', '-d', '-s', 'shop', '-x', '170', '-y', '44',
                 '-c', str(shop), 'sleep', '100000')
            tmux('new-session', '-d', '-s', 'chooser-home', '-n', 'home', 'sleep 600')

            def controlling_terminal():
                os.setsid()
                fcntl.ioctl(slave, termios.TIOCSCTTY, 0)

            client = subprocess.Popen(['tmux', '-S', socket, 'attach-session', '-t', 'chooser-home'],
                                      stdin=slave, stdout=slave, stderr=slave, env=env,
                                      preexec_fn=controlling_terminal)
            client_name = wait_for(lambda: tmux('list-clients', '-F', '#{client_name}'), 'no owned client')
            stack.enter_context(owned_worker.worker(BINARY, socket, worker_config, env, log))
            control = owned_worker.Control(env, 'project-test', drain)
            folder = str(shop)

            def ours():
                return next((file for file in control.call('project_files')['files']
                             if file['folder'] == folder), None)

            wait_for(lambda: (file := ours()) and file['state'] == 'untrusted' and file['agents'],
                     'the worker did not find the project file', timeout=90)

            config = temp / 'chooser.toml'
            config.write_text('icons = "text"\ntui.refresh_ms = 250\n')
            chooser = tmux('new-window', '-P', '-F', '#{pane_id}', '-t', 'chooser-home:', '-n', 'chooser',
                           'env', f'XDG_STATE_HOME={state}', f'XDG_CONFIG_HOME={config_home}',
                           str(TUI), '--socket', socket, '--client', client_name,
                           '--config', str(config))
            tmux('switch-client', '-c', client_name, '-t', chooser)

            # The project shows its file waiting for trust, and why.
            wait_for(lambda: 'shop ⚿' in screen(), 'the project did not mark its untrusted file')
            select_project('shop')
            wait_for(lambda: 'Waiting for your trust' in screen(), 'the preview did not say why')
            wait_for(lambda: 'A trust project file' in screen(), 'the footer did not offer the trust key')
            show('projects view, untrusted file')
            print('PASS an untrusted file marks its project and the preview says why')

            # The dashboard's page lists the file among what needs the owner,
            # and opens on its notice: Enter shows its info.
            key('w')
            wait_for(lambda: 'vendetta.toml waits for you to trust its folder' in screen(),
                     'the overview did not list the project file')
            show('overview, a file waiting for trust')
            key('Enter')
            wait_for(lambda: "shop's vendetta.toml" in screen() and 'Folder' in screen(),
                     'Enter in the overview did not show the file')
            key('Escape')
            wait_for(lambda: 'Folder' not in screen(), 'the info did not close')
            print('PASS the overview lists the file and opens its info')

            # Its agents, not running, are listed beneath their declared manager,
            # inside the file's own row, open while it waits for trust.
            select_project('shop')
            key('Enter')
            wait_for(lambda: '≡ ⚿ ⚑ Lead' in screen() and '≡ ⚿ Helper' in screen(),
                     'the declared agents were not listed')
            rows = [row.split('││')[0] for row in screen().splitlines()]
            file_row = next(row for row in rows if 'vendetta.toml' in row)
            assert '▾ ≡ vendetta.toml  ⚿ Waiting for trust' in file_row, file_row
            lead = next(row for row in rows if 'Lead' in row and '≡' in row)
            helper = next(row for row in rows if 'Helper' in row and '≡' in row)
            assert helper.index('└') > lead.index('└') > file_row.index('▾'), (file_row, lead, helper)
            print('PASS declared agents not running nest beneath their declared manager')

            # Enter on the file's row shows what it declares.
            for _ in range(6):
                if 'vendetta.toml' in selected():
                    break
                key('Up')
            wait_for(lambda: 'vendetta.toml' in selected(), 'the file row could not be selected')
            wait_for(lambda: 'Enter info' in screen(), 'the footer did not offer the info')
            key('Enter')
            wait_for(lambda: "shop's vendetta.toml" in screen(), 'Enter did not show the info')
            text = screen()
            for shown in [f'Folder   {folder}', 'State    Waiting for trust',
                          'Lead (lead) · OMP · ⚑ manages a team', 'waiting for the file',
                          'nightly · Daily at 03:00, Europe/Athens (0 3 * * *)', 'prompts Lead',
                          'A trust project file', 'Esc close']:
                assert shown in text, (shown, text)
            show('file info')
            key('Escape')
            wait_for(lambda: 'Folder' not in screen(), 'the info did not close')
            # The fold key folds it to one row, and back; kept by folder.
            key('Left')
            wait_for(lambda: '≡ ⚿ Helper' not in screen(), 'Left did not fold the file row')
            assert '▸ ≡ vendetta.toml  ⚿ Waiting for trust' in selected(), selected()
            show('file row folded')
            key('Right')
            wait_for(lambda: '≡ ⚿ Helper' in screen(), 'Right did not open the file row')
            def kept():
                try:
                    return json.loads((hooks / 'chooser.json').read_text()).get('project_file_open')
                except (OSError, ValueError):
                    return None
            chosen = wait_for(kept, 'the fold was not kept')
            assert chosen == {folder: True}, chosen
            key('Escape')
            wait_for(lambda: 'shop' in selected(), 'Esc did not return to the projects')
            print('PASS the file row folds and unfolds, kept by folder, and Enter shows its info')

            # Trusting confirms with what it starts and schedules.
            key('A')
            wait_for(lambda: "Trust shop's vendetta.toml?" in screen(), 'no trust confirmation')
            text = screen()
            assert 'Lead (lead) · OMP · ⚑ manages a team' in text, text
            assert "Helper (helper) · OMP · in Lead's team, muted" in text, text
            assert 'nightly · cron 0 3 * * * Europe/Athens · prompts Lead' in text, text
            show('trust confirmation')
            key('Enter')
            wait_for(lambda: (file := ours()) and file['state'] == 'trusted'
                     and all(agent['state'] == 'running' for agent in file['agents']),
                     'trusting did not start the declared team', timeout=90)
            wait_for(lambda: 'shop ⚿' not in screen(), 'the project still marks the file untrusted')
            print('PASS the trust key confirms what it starts and trusting starts the team')

            # The team runs, its member beneath its manager, each with the badge.
            key('Enter')
            # Both running: the member may start a moment after its manager.
            def nested():
                rows = [row.split('││')[0] for row in screen().splitlines()]
                lead = next((row for row in rows if '[Manager] Lead' in row and '└' in row), None)
                helper = next((row for row in rows if 'Helper' in row and '└' in row), None)
                return lead and helper and helper.index('└') > lead.index('└')
            wait_for(nested, 'the running team was not listed, its member beneath its manager', timeout=30)
            rows = [row.split('││')[0] for row in screen().splitlines()]
            lead = next(row for row in rows if '[Manager] Lead' in row and '└' in row)
            helper = next(row for row in rows if 'Helper' in row and '└' in row)
            assert '≡' in lead and '≡' in helper, (lead, helper)
            assert helper.index('└') > lead.index('└'), (lead, helper)
            show('projects view, the declared team running')
            # Renaming a declared agent is refused with the file's reason.
            for _ in range(6):
                if 'Lead' in selected():
                    break
                key('Down')
            wait_for(lambda: 'Lead' in selected(), 'the manager could not be selected')
            key('R')
            wait_for(lambda: 'rename it there' in screen(), 'renaming a declared agent was not refused')
            print('PASS the declared team shows nested with its badge, and renaming is refused')

            # Trusted now, the file row stays as the owner left it, open, its
            # schedules first inside it; folded, it is one line.
            for _ in range(8):
                if 'vendetta.toml' in selected():
                    break
                key('Up')
            wait_for(lambda: '▾ ≡ vendetta.toml  Trusted' in selected(), 'the file row was not open')
            key('Left')
            wait_for(lambda: '▸ ≡ vendetta.toml  Trusted' in selected() and 'cron file-' not in screen(),
                     'Left did not fold the trusted file row')
            show('trusted file row folded')
            key('Right')
            wait_for(lambda: 'cron file-' in screen(), 'Right did not open the file row')
            # File schedules: marked, pause and run now, no edit or delete.
            # Listed first in the file's row; s opens the selected one.
            for _ in range(6):
                if 'cron file-' in selected():
                    break
                key('Down')
            wait_for(lambda: 'cron file-' in selected() and '≡' in selected(),
                     'the file schedule row was not marked')
            key('s')
            wait_for(lambda: 'nightly ≡' in screen(), 'the file schedule was not marked')
            wait_for(lambda: 'edit the file to change or remove' in screen(), 'no file note')
            show('schedules screen')
            key('Enter')
            wait_for(lambda: 'Run now' in screen(), 'no actions menu')
            text = screen()
            assert 'Pause' in text and 'Edit' not in text and 'Delete' not in text, text
            key('Escape')
            key('Escape')
            wait_for(lambda: 'nightly ≡' not in screen(), 'the schedules screen did not close')
            print('PASS file schedules are marked and read-only, with pause and run now')

            # Stopping a declared agent pauses it; Enter starts it again.
            for _ in range(6):
                if 'Helper' in selected():
                    break
                key('Down')
            wait_for(lambda: 'Helper' in selected(), 'the member could not be selected')
            key('S')
            wait_for(lambda: 'Stop' in screen() and 'Helper' in screen(), 'no stop confirmation')
            key('Enter')
            wait_for(lambda: (file := ours()) and any(agent['id'] == 'helper' and agent['state'] == 'paused'
                                                     for agent in file['agents']),
                     'stopping did not pause the declared agent', timeout=30)
            # In the history, and in its project's agents.
            wait_for(lambda: any('Helper' in row and '≡ ‖' in row for row in screen().splitlines()),
                     'the history did not show it paused')
            select_project('shop')
            key('Enter')
            wait_for(lambda: 'shop · tabs / panes' in screen(), 'Enter did not open the project')
            wait_for(lambda: any('Helper' in row.split('││')[0] and '≡ ‖' in row.split('││')[0]
                                 for row in screen().splitlines()),
                     'the paused agent did not show paused in its project')
            for _ in range(6):
                if 'Helper' in selected():
                    break
                key('Down')
            wait_for(lambda: 'Helper' in selected(), 'the paused agent could not be selected')
            show('a paused declared agent')
            key('Enter')
            wait_for(lambda: (file := ours()) and any(agent['id'] == 'helper' and agent['state'] == 'running'
                                                     for agent in file['agents']),
                     'Enter did not start the paused agent', timeout=60)
            print('PASS a stopped declared agent shows paused and Enter starts it')
        except BaseException:
            print(log.read_text(errors='replace')[-4000:] if log.exists() else '', file=sys.stderr)
            raise
        finally:
            stack.close()
            if client is not None:
                client.terminate()
            subprocess.run(['tmux', '-S', socket, 'kill-server'], env=env, capture_output=True)
            os.close(master)
            os.close(slave)
    print('tmux project file passed')


if __name__ == '__main__':
    main()
