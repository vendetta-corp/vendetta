#!/usr/bin/env python3
"""Rendered ordinary-session creation on an owned, isolated tmux server.

Run after integration: python3 tests/tmux_session_ui.py --binary PATH.
No providers are launched; HOME and CODEX_HOME are left untouched. This smoke
intentionally does not accept a live socket or modify a user's tmux settings.
"""
import argparse
import fcntl
import os
from pathlib import Path
import pty
import re
import select
import struct
import subprocess
import tempfile
import termios
import time

import owned_worker
from fixtures import build  # noqa: E402


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--binary', type=Path,
                        default=build.BIN / 'vendetta')
    binary = parser.parse_args().binary.resolve()
    with tempfile.TemporaryDirectory(prefix='vt-su-') as temporary:
        root = Path(temporary)
        project = root / 'project'
        project.mkdir()
        literal_cwd = root / 'literal cwd #{pane_id};'
        literal_cwd.mkdir()
        not_directory = root / 'file'
        not_directory.write_text('not a directory\n')
        env = dict(os.environ, TERM='xterm-256color', SHELL='/bin/sh',
                   XDG_STATE_HOME=str(root / 'state'), XDG_CONFIG_HOME=str(root / 'config'),
                   XDG_DATA_HOME=str(root / 'data'), XDG_CACHE_HOME=str(root / 'cache'))
        for name in ('TMUX', 'TMUX_PANE', 'VENDETTA_SESSION_PROFILE', 'ENV', 'BASH_ENV'):
            env.pop(name, None)
        socket = str(root / 'tmux.sock')
        config = root / 'chooser.toml'
        clients = []
        chooser = None

        def tmux(*args):
            args = [arg[:-1] + '\\;' if arg.endswith(';') else arg for arg in args]
            return subprocess.check_output(['tmux', '-S', socket, *args],
                                           env=env, text=True).strip()

        def screen():
            return tmux('capture-pane', '-p', '-t', chooser).replace('\u00a0', ' ') if chooser else ''

        def drain():
            for _, master, _, _ in clients:
                while select.select([master], [], [], 0)[0]:
                    try:
                        if not os.read(master, 65536):
                            break
                    except OSError:
                        break

        def wait(check, description):
            deadline = time.monotonic() + 12
            while time.monotonic() < deadline:
                drain()
                result = check()
                if result:
                    return result
                time.sleep(.06)
            raise AssertionError(description + '\n' + screen())

        def rendered(*parts):
            def check():
                capture = screen()
                return capture if all(part in capture for part in parts) else None
            return wait(check, 'missing rendered state: ' + repr(parts))

        def key(*keys):
            tmux('send-keys', '-t', chooser, *keys)

        def text(value):
            tmux('send-keys', '-t', chooser, '-l', '--', value)

        def replace(old, new):
            if old:
                key(*(['BSpace'] * len(old)))
            if new:
                text(new)

        def sessions():
            return set(tmux('list-sessions', '-F', '#{session_id}\t#{session_name}').splitlines())

        def panes():
            # The chooser's cwd disappears when it exits, and tmux 3.8 drops a
            # dead pane's pid; compare durable pane identity and membership, and
            # check the new shell's cwd separately.
            rows = set()
            for row in tmux('list-panes', '-a', '-F',
                            '#{session_id}\t#{session_name}\t#{window_id}\t#{pane_id}'
                            '\t#{pane_pid}').splitlines():
                fields = row.split('\t')
                if fields[3] == chooser:
                    fields[4] = ''
                rows.add('\t'.join(fields))
            return rows

        def snapshot():
            return sessions(), panes()

        def unchanged(before):
            assert snapshot() == before, ('unexpected tmux mutation', before, snapshot())

        def location(client):
            rows = tmux('list-clients', '-F',
                        '#{client_name}\t#{session_id}\t#{window_id}\t#{pane_id}')
            return dict(row.split('\t', 1) for row in rows.splitlines())[client]

        def attach():
            master, slave = pty.openpty()
            fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack('HHHH', 44, 160, 0, 0))

            def controlling_terminal():
                os.setsid()
                fcntl.ioctl(0, termios.TIOCSCTTY, 0)

            try:
                process = subprocess.Popen(['tmux', '-S', socket, 'attach-session', '-t', '=alpha'],
                                           env=env, stdin=slave, stdout=slave, stderr=slave,
                                           preexec_fn=controlling_terminal)
            except BaseException:
                os.close(master)
                os.close(slave)
                raise
            name = os.ttyname(slave)
            clients.append((process, master, slave, name))
            wait(lambda: name in tmux('list-clients', '-F', '#{client_name}').splitlines(),
                 'owned PTY client did not attach')
            return name

        def start(remapped=False):
            nonlocal chooser
            config.write_text('tui.view = "all"\nicons = "text"\ntui.expand = "sessions"\n'
                              'tui.sort = "name"\ntui.refresh_ms = 250\ntui.confirm_jumps = true\n'
                              '[tui.history]\nenabled = false\n[tui.preview]\nenabled = false\n'
                              + owned_worker.TREE_LAYOUT
                              + ('[tui.keys]\nnew_session = ["F6"]\nconfirm = ["F7"]\n'
                                 if remapped else ''))
            args = [str(binary.with_name("vendetta-tui")), '--socket', socket, '--client', origin, '--config', str(config)]
            if chooser is None:
                chooser = tmux('new-session', '-d', '-P', '-F', '#{pane_id}',
                               '-s', 'chooser', '-c', str(root), '-x', '160', '-y', '44', *args)
            else:
                tmux('resize-window', '-t', chooser, '-x', '160', '-y', '44')
                tmux('respawn-pane', '-k', '-t', chooser, *args)
            rendered('VENDETTA', 'alpha')
            key('Home')

        def open_form(open_key='N'):
            key(open_key)
            capture = rendered('New session', 'Name', 'Folder')
            # The empty, focused name shows only its cursor inside the dialog.
            name_line = next(line for line in capture.splitlines() if re.search(r'▌\s*Name', line))
            assert re.search(r'▌\s*Name\s+▏\s*$', name_line), name_line
            folder_line = next(line for line in capture.splitlines() if 'Folder' in line)
            assert re.search(re.escape(str(project)) + r'\s*▏?\s*$', folder_line), \
                ('cwd not seeded from selected project', capture)

        def cancel():
            key('Escape')
            wait(lambda: 'New session' not in screen() and 'VENDETTA' in screen(),
                 'cancel did not return to chooser')

        def review(confirm='Enter'):
            key(confirm)
            rendered('Create this session?')

        def verify_created(name, before, other_before):
            wait(lambda: any(row.endswith('\t' + name) for row in sessions()),
                 'confirmed session was not created')
            # Dots are legal in session names but split name targets; use the exact ID.
            session_id = next(row.split('\t')[0] for row in sessions() if row.endswith('\t' + name))
            receipt = tmux('display-message', '-p', '-t', session_id + ':',
                           '#{socket_path}\t#{session_id}\t#{window_id}\t#{pane_id}'
                           '\t#{pane_pid}\t#{pane_current_path}').split('\t')
            assert receipt[0] == socket, receipt
            assert receipt[5] == str(literal_cwd), receipt
            wait(lambda: location(origin) == '\t'.join(receipt[1:4]),
                 'originating client did not open exact created terminal')
            assert location(other) == other_before, 'second client was switched'
            after = snapshot()
            assert before[0] < after[0] and len(after[0] - before[0]) == 1, (before, after)
            assert before[1] < after[1] and len(after[1] - before[1]) == 1, (before, after)
            assert tmux('list-windows', '-t', session_id, '-F', '#{window_id}') == receipt[2]
            assert tmux('list-panes', '-t', session_id + ':', '-F', '#{pane_id}') == receipt[3]
            # pane_pid is tmux's fork, which reads `tmux: server` until it execs the shell.
            comm = Path('/proc', receipt[4], 'comm')
            wait(lambda: comm.read_text().strip() == 'sh',
                 f'the pane runs {comm.read_text().strip()!r}, not sh: {receipt}')
            return receipt

        host = owned_worker.tmux_terminal(binary, socket, env, root)
        host.__enter__()
        try:
            tmux('-f', '/dev/null', 'new-session', '-d', '-s', 'alpha', '-c', str(project),
                 '-x', '160', '-y', '44', '/bin/sh', '-i')
            # Only this disposable server is configured. Ordinary creation must
            # start a shell, never a provider or a user's shell startup command.
            tmux('set-option', '-g', 'default-shell', '/bin/sh')
            tmux('set-option', '-g', 'default-command', 'exec /bin/sh -i')
            tmux('set-option', '-g', 'remain-on-exit', 'on')
            tmux('new-window', '-d', '-t', '=alpha:', '-n', 'untouched',
                 '-c', str(project), '/bin/sh', '-i')
            origin = attach()
            other = attach()
            other_before = location(other)
            start()
            rendered('N new session')
            key('?')
            help_screen = rendered('ordinary tmux session')
            assert re.search(r'\bN\b.*ordinary tmux session', help_screen), help_screen
            key('Escape')
            rendered('VENDETTA', 'N new session')
            baseline = snapshot()
            key('n')
            rendered('New agent')
            key('Escape')
            rendered('VENDETTA', 'N new session')
            unchanged(baseline)

            open_form()
            cancel()
            unchanged(baseline)
            open_form()
            key('Enter')
            rendered('Enter a session name')
            unchanged(baseline)
            for invalid in ('bad:name',):
                text(invalid)
                rendered(invalid)
                key('Enter')
                rendered('Enter a session name')
                assert 'Create this session?' not in screen()
                unchanged(baseline)
                replace(invalid, '')
                wait(lambda: invalid not in screen(), 'name edit was not rendered')
            text('ordinary.net #{pid};')
            rendered('ordinary.net #{pid};')
            key('Tab')
            rendered('▌Folder')
            previous = str(project)
            for invalid in ('relative/path', str(root / 'missing'), str(not_directory)):
                replace(previous, invalid)
                rendered(invalid)
                key('Enter')
                rendered("Give the folder's full path" if invalid == 'relative/path' else 'is not an existing folder')
                assert 'Create this session?' not in screen()
                unchanged(baseline)
                previous = invalid
            replace(previous, str(literal_cwd))
            rendered(str(literal_cwd))
            review()
            unchanged(baseline)
            cancel()
            unchanged(baseline)

            open_form()
            text('ordinary.net #{pid};')
            rendered('ordinary.net #{pid};')
            key('Tab')
            rendered('▌Folder')
            replace(str(project), str(literal_cwd))
            rendered(str(literal_cwd))
            review()
            unchanged(baseline)
            assert location(other) == other_before
            key('Enter')
            created = verify_created('ordinary.net #{pid};', baseline, other_before)
            print('PASS discoverability, preserved n, empty name/project cwd, cancel, validation, two confirmations, literal name/cwd, public socket and exact-client navigation')

            start()
            baseline = snapshot()
            origin_before = location(origin)
            open_form()
            text('ordinary.net #{pid};')
            rendered('ordinary.net #{pid};')
            key('Enter')
            rendered('already exists')
            assert 'Create this session?' not in screen()
            unchanged(baseline)
            assert location(origin) == origin_before and location(other) == other_before
            assert tmux('display-message', '-p', '-t', created[3], '#{pane_pid}') == created[4]
            cancel()
            unchanged(baseline)
            print('PASS duplicate rejection preserves original session, window, pane, PID and clients')

            start(remapped=True)
            rendered('F6 new session')
            key('?')
            help_screen = rendered('ordinary tmux session')
            assert re.search(r'F6.*ordinary tmux session', help_screen), help_screen
            key('Escape')
            rendered('VENDETTA', 'F6 new session')
            baseline = snapshot()
            open_form('F6')
            text('compact-created')
            rendered('compact-created', 'F7 review')
            key('Tab')
            rendered('▌Folder')
            replace(str(project), str(literal_cwd))
            rendered(str(literal_cwd))
            # Exercise full edits before shrinking; long literal cwd need not fit.
            for width, height in ((40, 12), (30, 8)):
                tmux('resize-window', '-t', chooser, '-x', str(width), '-y', str(height))
                # Drawn, a row is painted to its end (-N keeps the painted blanks).
                wait(lambda: any(len(line) == width for line in
                                 tmux('capture-pane', '-p', '-N', '-t', chooser).splitlines()),
                     f'form did not redraw at {width}x{height}')
                rendered('New session', '▌Folder', 'cancel')
                unchanged(baseline)
            review('F7')
            rendered('F7', 'cancel')
            unchanged(baseline)
            key('F7')
            verify_created('compact-created', baseline, other_before)
            print('PASS 40x12/30x8 compact form and review, remapped NewSession/Confirm, exactly one shell per creation, pre-existing identity preservation')
        finally:
            # Detach our PTYs before removing the server they reference. Always
            # attempt every detach/close even if an earlier client already exited.
            for process, master, slave, name in clients:
                subprocess.run(['tmux', '-S', socket, 'detach-client', '-t', name],
                               env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                               check=False)
                try:
                    process.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    process.kill()
                    process.wait(timeout=5)
                finally:
                    os.close(master)
                    os.close(slave)
            subprocess.run(['tmux', '-S', socket, 'kill-server'], env=env,
                           stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, check=False)
            host.__exit__(None, None, None)


if __name__ == '__main__':
    main()
