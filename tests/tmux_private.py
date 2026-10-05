#!/usr/bin/env python3
"""Owned-server smoke: private launches, literal env, exact scope, and disposable tabs.

Run after building target/release/muxscope. No real providers or live sockets are used.
"""
import fcntl
import json
import os
from pathlib import Path
import pty
import re
import select
import shlex
import shutil
import signal
import struct
import subprocess
import sys
import tempfile
import termios
import time

from tmux_mcp import Rpc, BINARY, process_start, physical_tmux, cleanup_servers


def wait(predicate, message):
    deadline = time.monotonic() + 10
    while time.monotonic() < deadline:
        value = predicate()
        if value:
            return value
        time.sleep(.05)
    raise AssertionError(message)


def main():
    with tempfile.TemporaryDirectory(prefix='muxscope-private-') as temporary:
        root = Path(temporary)
        socket = str(root / 'public')
        hooks = root / 'state' / 'muxscope'
        hooks.mkdir(parents=True, mode=0o700)
        fake = root / 'bin'
        fake.mkdir()
        config = root / 'config.toml'
        viewer_socket = str(root / 'viewer')
        real_tmux = shutil.which('tmux')
        assert real_tmux is not None
        interrupt = root / 'interrupt-creation'
        interrupted = root / 'creation-released'
        # Stop the real opener at the subprocess boundary after tmux has
        # committed the complete record and released its gate, before navigation
        # or fence clearing. No production fault-injection path is involved.
        wrapper = fake / 'tmux'
        wrapper.write_text(f'''#!{sys.executable}
import json, os, pathlib, subprocess, sys, time
real = {real_tmux!r}
armed = pathlib.Path({str(interrupt)!r})
if armed.exists() and any('display-message -p projection-ready' in arg for arg in sys.argv[1:]):
    armed.unlink()
    result = subprocess.run([real, *sys.argv[1:]], capture_output=True)
    if result.returncode == 0 and result.stdout.strip() == b'projection-ready':
        opener = os.getppid()
        pathlib.Path({str(interrupted)!r}).write_text(json.dumps(dict(opener=opener)))
        while pathlib.Path('/proc/'+str(opener)).exists():
            time.sleep(.01)
    sys.stdout.buffer.write(result.stdout)
    sys.stderr.buffer.write(result.stderr)
    sys.exit(result.returncode)
os.execv(real, [real, *sys.argv[1:]])
''')
        wrapper.chmod(0o700)
        config.write_text('')
        env = dict(os.environ, XDG_STATE_HOME=str(root / 'state'), TERM='xterm-256color',
                   PATH=str(fake) + os.pathsep + os.environ['PATH'])
        env.pop('TMUX', None)
        env.pop('TMUX_PANE', None)
        provider = fake / 'codex'
        provider.write_text(f'''#!{sys.executable}
import json, os, pathlib, time
pid = os.getpid()
start = pathlib.Path('/proc/self/stat').read_text().rsplit(')', 1)[1].split()[19]
root = pathlib.Path({str(root)!r})
(root / str(pid)).write_text(json.dumps(dict(pid=pid, start=start, value=os.environ.get('PRIVATE_LITERAL'), tmux=os.environ['TMUX'])))
hook = dict(provider='codex', pid=pid, process_start=start, session_id='private-'+str(pid), title='PRIVATE_READY', state='idle', detail='Private fixture', updated_ms=int(time.time()*1000))
path = pathlib.Path({str(hooks)!r}) / (str(pid)+'.json')
path.write_text(json.dumps(hook))
print('PRIVATE_READY', pid, flush=True)
while True: time.sleep(1)
''')
        provider.chmod(0o700)
        master, slave = pty.openpty()
        fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack('HHHH', 48, 180, 0, 0))
        client = rpc = None

        def tmux(*args):
            return subprocess.check_output(['tmux', '-S', socket, *args], env=env, text=True).strip()

        def client_session(terminal):
            rows = tmux('list-clients', '-F', '#{client_name}\x1f#{session_name}')
            return dict(row.split('\x1f', 1) for row in rows.splitlines()).get(terminal)

        def drain():
            while select.select([master], [], [], 0)[0]:
                os.read(master, 65536)

        def call(name, arguments=None):
            result = rpc.request('tools/call', dict(name=name, arguments=arguments or {}))
            assert not result.get('isError'), result
            return result['structuredContent']

        def projections():
            rows = tmux('list-windows', '-a', '-F', '#{window_id}\x1f#{@muxscope_projection}')
            return [(row.split('\x1f', 1)[0], row.split('\x1f', 1)[1])
                    for row in rows.splitlines() if '\x1f' in row and row.split('\x1f', 1)[1]]

        try:
            tmux('-f', '/dev/null', 'new-session', '-d', '-s', 'home', '-x', '180', '-y', '48', '/bin/sleep', '300')
            tmux('set-option', '-g', 'remain-on-exit', 'on')
            tmux('new-session', '-d', '-s', 'collision', '/bin/sleep', '300')
            # Existing user hook must survive owned indexed-hook installation.
            tmux('set-hook', '-g', 'client-detached[7]', 'set-option -g @user_hook survived')
            user_hook = tmux('show-hooks', '-g', 'client-detached[7]')
            local_hooks = {}
            for project in ('home', 'private-project', 'second-project'):
                if project != 'home':
                    tmux('new-session', '-d', '-s', project, '/bin/sleep', '300')
                for hook, label in (('client-session-changed', 'switch'), ('client-detached', 'detach')):
                    indexed = hook + '[7]'
                    tmux('set-hook', '-t', project, indexed,
                         f'set-option -g @user_{label}_{project} survived')
                    local_hooks[project, indexed] = tmux('show-hooks', '-t', project, indexed)
            literal = 'first line\nsecond line = literal $(not-executed)'
            tmux('set-environment', '-g', 'PRIVATE_LITERAL', literal)
            with (root / 'mcp.log').open('wb') as log:
                rpc = Rpc(socket, env, log, drain, config)
                rpc.initialize()
                receipt = call('create_agent', dict(provider='codex', cwd=str(root), project='private-project'))
                transport = physical_tmux(receipt)
                assert transport[-1] != socket
                target = receipt['target']
                pid = int(subprocess.check_output(transport + ['display-message', '-p', '-t', target, '#{pane_pid}'], text=True))
                launch = wait(lambda: json.loads((root / str(pid)).read_text()) if (root / str(pid)).exists() else None, 'Provider never executed')
                assert launch['value'] == literal
                start = launch['start']
                public_roots = set(tmux('list-panes', '-a', '-F', '#{pane_pid}').splitlines())
                assert str(pid) not in public_roots, 'Managed process leaked onto ordinary server'
                snapshot = json.loads(subprocess.check_output([str(BINARY), '--socket', socket, '--config', str(config), 'snapshot'], env=env, text=True))
                pane = next(p for p in snapshot if p['server'] == receipt['server_key'] and p['pid'] == pid)
                assert pane['scope'] == socket and pane['managed_project'] == 'private-project'
                assert pane['session_name'] == 'private-project'
                assert tmux('display-message', '-p', '-t', pane['id'], '#{pane_pid}') != str(pid), 'Fixture did not exercise colliding pane IDs'
                # A provider-inherited socket resolves to the same public universe.
                inherited = json.loads(subprocess.check_output([str(BINARY), '--socket', transport[-1], '--config', str(config), 'snapshot'], env=env, text=True))
                assert {(p['server'], p['id']) for p in inherited} == {(p['server'], p['id']) for p in snapshot}
                tmux('set-environment', '-gu', 'PRIVATE_LITERAL')
                second = call('create_agent', dict(provider='codex', cwd=str(root), project='second-project'))
                second_pid = int(subprocess.check_output(physical_tmux(second) + ['display-message', '-p', '-t', second['target'], '#{pane_pid}'], text=True))
                second_launch = wait(lambda: json.loads((root / str(second_pid)).read_text()) if (root / str(second_pid)).exists() else None, 'Second launch missing')
                assert second_launch['value'] is None, 'Private server retained removed public environment'
                assert second['target'].split(':')[0] != target.split(':')[0], 'Agents share a backing session'

                def controlling_terminal():
                    os.setsid()
                    fcntl.ioctl(slave, termios.TIOCSCTTY, 0)

                tty = os.ttyname(slave)

                def attach_client():
                    attached = subprocess.Popen(['tmux', '-S', socket, 'attach-session', '-t', 'home'], env=env,
                                                stdin=slave, stdout=slave, stderr=slave, preexec_fn=controlling_terminal)
                    wait(lambda: tty in tmux('list-clients', '-F', '#{client_name}').splitlines(), 'Client did not attach')
                    return attached

                client = attach_client()

                def open_managed(crash=False):
                    errors = root / 'chooser-errors'
                    command = shlex.join([str(BINARY), '--socket', socket, '--config', str(config),
                                          '--client', tty, '--focus', 'tree'])
                    chooser = tmux('new-window', '-P', '-F', '#{pane_id}', '-t', 'home:', '-n', 'chooser',
                                   '/bin/sh', '-c', f'exec {command} 2>{shlex.quote(str(errors))}')
                    tmux('set-option', '-p', '-t', chooser, 'remain-on-exit', 'on')
                    tmux('switch-client', '-c', tty, '-t', chooser)
                    wait(lambda: 'PRIVATE_READY' in tmux('capture-pane', '-p', '-t', chooser), 'Managed agents did not render')
                    tmux('send-keys', '-t', chooser, 'Home', 'Down')
                    def selected_managed_screen():
                        drain()
                        screen = tmux('capture-pane', '-p', '-t', chooser)
                        selected = [line for line in screen.splitlines() if line.startswith(('│›', '│\uf0da'))]
                        # The preview can contain PRIVATE_READY beside a project
                        # header. Wait for the tab without queuing more movement.
                        if any(re.search(r'\b\d+: ', line.split('│')[1]) for line in selected) and 'PRIVATE_READY' in screen:
                            return screen
                        return None
                    screen = wait(selected_managed_screen, 'Managed tab was not selected')
                    tmux('send-keys', '-t', chooser, 'Enter')
                    def completed_projection():
                        opened = projections()
                        if not opened:
                            return None
                        try:
                            records = [json.loads(raw) for _, raw in opened]
                        except json.JSONDecodeError:
                            return None
                        assert len(records) == 1
                        return records[0]

                    try:
                        metadata = wait(completed_projection, 'Enter did not complete a temporary project tab')
                    except AssertionError as error:
                        raise AssertionError(
                            f'{error}\nSELECTED:\n{screen}\nCHOOSER:\n'
                            f'{tmux("capture-pane", "-p", "-t", chooser)}\nERRORS:\n{errors.read_text()}'
                            f'\nRAW PROJECTIONS:\n{projections()}'
                        ) from error
                    source = receipt if metadata['source_pid'] == pid else second
                    assert metadata['source'] == dict(server=source['server_key'], target=source['target'])
                    if crash:
                        marker = wait(lambda: json.loads(interrupted.read_text()) if interrupted.exists() else None,
                                      'Projection release did not reach the interruption boundary')
                        assert marker['opener'] == metadata['opener_pid']
                        assert tmux('show-options', '-gqv', '@muxscope_projection_pending') == metadata['owner']
                        tmux('kill-pane', '-t', chooser)
                        wait(lambda: not Path(f"/proc/{metadata['opener_pid']}").exists(), 'Interrupted opener survived')
                    else:
                        expected_project = 'private-project' if metadata['source_pid'] == pid else 'second-project'
                        wait(lambda: client_session(tty) == expected_project,
                             'Chooser did not navigate to the managed project')
                        try:
                            wait(lambda: f'PRIVATE_READY {metadata["source_pid"]}' in tmux(
                                'capture-pane', '-p', '-t', metadata['pane']), 'Projection did not render its canonical agent')
                        except AssertionError as error:
                            raise AssertionError(f'{error}\n{tmux("capture-pane", "-p", "-t", metadata["pane"])}') from error
                        tmux('kill-pane', '-t', chooser)
                    return metadata

                metadata = open_managed()
                opened_pid = metadata['source_pid']
                opened_start = process_start(opened_pid)
                assert opened_pid in (pid, second_pid)
                project = 'private-project' if opened_pid == pid else 'second-project'
                assert client_session(tty) == project
                assert tmux('show-hooks', '-g', 'client-detached[7]') == user_hook
                for (session, hook), expected in local_hooks.items():
                    assert tmux('show-hooks', '-t', session, hook) == expected, 'Local user hook was overwritten'
                assert tmux('show-options', '-gqv', f'@user_switch_{project}') == 'survived'
                tmux('set-option', '-gu', '@user_switch_home')
                tmux('switch-client', '-c', tty, '-t', 'home')
                wait(lambda: not projections(), 'Leaving project stranded an owned tab')
                assert tmux('show-options', '-gqv', '@user_switch_home') == 'survived'
                assert process_start(opened_pid) == opened_start, 'Closing projection ended its backing process'
                assert process_start(pid) == start
                lost_view = open_managed()
                assert process_start(lost_view['pid']) == lost_view['start']
                os.kill(lost_view['pid'], signal.SIGTERM)
                wait(lambda: not projections(), 'Terminated viewer left a dead inspection tab')
                assert process_start(lost_view['source_pid']) == lost_view['source_start'], 'Viewer exit ended its agent'
                # Project sessions are shared: leaving one client must retain
                # the tab while another client is still using that project.
                metadata = open_managed()
                project = 'private-project' if metadata['source_pid'] == pid else 'second-project'
                other_master, other_slave = pty.openpty()
                other = None
                try:
                    fcntl.ioctl(other_slave, termios.TIOCSWINSZ, struct.pack('HHHH', 48, 180, 0, 0))
                    def other_terminal():
                        os.setsid()
                        fcntl.ioctl(other_slave, termios.TIOCSCTTY, 0)
                    other_tty = os.ttyname(other_slave)
                    other = subprocess.Popen(['tmux', '-S', socket, 'attach-session', '-t', project], env=env,
                                             stdin=other_slave, stdout=other_slave, stderr=other_slave,
                                             preexec_fn=other_terminal)
                    wait(lambda: other_tty in tmux('list-clients', '-F', '#{client_name}').splitlines(),
                         'Second client did not attach')
                    tmux('switch-client', '-c', tty, '-t', 'home')
                    subprocess.check_call([str(BINARY), '--socket', socket, 'projection-cleanup',
                                           '--server', metadata['public']], env=env)
                    assert projections(), 'Leaving one client closed a tab used by another'
                    assert client_session(other_tty) == project, 'Other client was moved out of its project'
                    tmux('detach-client', '-t', other_tty)
                    other.wait(timeout=5)
                    wait(lambda: not projections(), 'Last client detach stranded the shared tab')
                    assert process_start(metadata['source_pid']) == metadata['source_start']
                finally:
                    if other is not None and other.poll() is None:
                        other.terminate()
                        other.wait(timeout=5)
                    os.close(other_master)
                    os.close(other_slave)

                # A user-repurposed projection is an ordinary pane again. Its
                # stale metadata must neither hide nor delete the new process.
                replaced = open_managed()
                tmux('respawn-pane', '-k', '-t', replaced['pane'], '/bin/sleep', '300')
                replacement_pid = int(tmux('display-message', '-p', '-t', replaced['pane'], '#{pane_pid}'))
                assert replacement_pid != replaced['pid']
                replacement_start = process_start(replacement_pid)
                tmux('switch-client', '-c', tty, '-t', 'home')
                subprocess.check_call([str(BINARY), '--socket', socket, 'projection-cleanup',
                                       '--server', replaced['public']], env=env)
                assert process_start(replacement_pid) == replacement_start, 'Cleanup ended the replacement process'
                visible = json.loads(subprocess.check_output(
                    [str(BINARY), '--socket', socket, '--config', str(config), 'snapshot'], env=env, text=True))
                assert any(p['server'] == replaced['public'] and p['id'] == replaced['pane']
                           and p['pid'] == replacement_pid for p in visible), 'Stale projection hid the replacement pane'
                assert process_start(replaced['source_pid']) == replaced['source_start']
                tmux('kill-pane', '-t', replaced['pane'])

                metadata = open_managed()
                project = 'private-project' if metadata['source_pid'] == pid else 'second-project'
                tmux('detach-client', '-t', tty)
                client.wait(timeout=5)
                wait(lambda: not projections(), 'Session-local detach hook suppressed owned cleanup')
                assert tmux('show-options', '-gqv', f'@user_detach_{project}') == 'survived'
                assert tmux('show-hooks', '-g', 'client-detached[7]') == user_hook
                assert process_start(pid) == start and process_start(second_pid) == second_launch['start']
                client = attach_client()

                interrupt.touch()
                abandoned = open_managed(crash=True)
                subprocess.check_call([str(BINARY), '--socket', socket, 'projection-cleanup',
                                       '--server', abandoned['public']], env=env)
                assert not projections(), 'Exact abandoned projection was not reconciled'
                assert not tmux('show-options', '-gqv', '@muxscope_projection_pending'), 'Completed creation left a permanent fence'
                assert process_start(abandoned['source_pid']) == abandoned['source_start'], 'Recovery ended the canonical source'
                unknown = 'v1-00000000-0000-0000-0000-000000000001'
                tmux('set-option', '-g', '@muxscope_projection_pending', unknown)
                subprocess.check_call([str(BINARY), '--socket', socket, 'projection-cleanup',
                                       '--server', abandoned['public']], env=env)
                assert tmux('show-options', '-gqv', '@muxscope_projection_pending') == unknown, 'Unknown creation outcome was replayable'
                tmux('set-option', '-gu', '@muxscope_projection_pending')
                metadata = open_managed()
                closed = receipt if metadata['source_pid'] == pid else second
                surviving = second_pid if metadata['source_pid'] == pid else pid
                survivor_start = process_start(surviving)
                subprocess.check_call(physical_tmux(closed) + ['kill-pane', '-t', closed['target']], env=env)
                wait(lambda: not projections(), 'Closing canonical source stranded its public projection')
                assert process_start(surviving) == survivor_start, 'Source closure touched an unrelated agent'

                survivor = second if surviving == second_pid else receipt
                survivor_project = 'second-project' if surviving == second_pid else 'private-project'
                private_name = subprocess.check_output(
                    physical_tmux(survivor) + ['display-message', '-p', '-t', survivor['target'], '#{session_name}'],
                    env=env, text=True).strip()
                rpc.close()
                rpc = None
                tmux('kill-server')
                client.wait(timeout=5)
                client = None
                assert subprocess.run(['tmux', '-S', socket, 'show-options', '-s'],
                                      env=env, capture_output=True).returncode != 0
                viewer = ['tmux', '-S', viewer_socket]
                subprocess.check_call(viewer + ['-f', '/dev/null', 'new-session', '-d', '-s', 'private-only-view',
                                               '-x', '180', '-y', '48', 'env', '-u', 'TMUX', '-u', 'TMUX_PANE',
                                               str(BINARY), '--socket', socket, '--config', str(config), '--focus', 'tree'], env=env)

                def private_only_screen():
                    screen = subprocess.check_output(viewer + ['capture-pane', '-p', '-t', 'private-only-view:'],
                                                     env=env, text=True)
                    return screen if 'MUXSCOPE' in screen and 'PRIVATE_READY' in screen and survivor_project in screen else None

                screen = wait(private_only_screen, 'Private-only TUI did not render the surviving managed row')
                assert private_name not in screen, 'TUI exposed internal storage identity'
                absent = subprocess.run(['tmux', '-S', socket, 'show-options', '-s'], env=env, capture_output=True)
                assert absent.returncode != 0, 'Read-only TUI discovery started the ordinary server'
                assert process_start(surviving) == survivor_start, 'Private-only discovery ended the source'
                print('PRIVATE-ONLY RENDERED ROWS:\n' + '\n'.join(
                    line for line in screen.splitlines() if 'PRIVATE_READY' in line or survivor_project in line))
                subprocess.check_call(viewer + ['kill-server'], env=env)
                subprocess.check_call(physical_tmux(survivor) + ['kill-pane', '-t', survivor['target']], env=env)
                assert not subprocess.check_output(physical_tmux(survivor) + ['list-sessions'], env=env, text=True).strip()
                empty = json.loads(subprocess.check_output(
                    [str(BINARY), '--socket', socket, '--config', str(config), 'snapshot'], env=env, text=True))
                assert empty == [], 'Empty persistent backing was not discoverable'
                tmux('-f', '/dev/null', 'new-session', '-d', '-s', 'recreated', '/bin/sleep', '300')
                rpc = Rpc(socket, env, log, drain, config)
                rpc.initialize()
                relaunched = call('create_agent', dict(provider='codex', cwd=str(root), project='recreated'))
                assert relaunched['server_key'] == survivor['server_key'], 'Empty backing was unnecessarily replaced'
                fresh = json.loads(subprocess.check_output(
                    [str(BINARY), '--socket', socket, '--config', str(config), 'snapshot'], env=env, text=True))
                assert any(p['server'] == relaunched['server_key']
                           and f"{p['session']}:{p['window']}.{p['id']}" == relaunched['target'] for p in fresh)
                print('PASS private placement, colliding IDs, inherited scope, literal/removed environment, local/global hooks, multi-client retention, crash-fence recovery, unknown-fence retention, source closure, private-only TUI, and empty-backing discovery/relaunch')
        finally:
            if rpc is not None:
                rpc.close()
            if client is not None:
                client.terminate()
                client.wait(timeout=5)
            cleanup_servers(socket, env)
            subprocess.run(['tmux', '-S', viewer_socket, 'kill-server'], env=env, capture_output=True)
            os.close(master)
            os.close(slave)


if __name__ == '__main__':
    main()
