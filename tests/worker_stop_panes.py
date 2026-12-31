#!/usr/bin/env python3
"""Stopping the worker's systemd service ends no pane. tmux makes each pane's scope part of the
unit its server runs in, and a stop of that unit reaches what is part of it. The worker, run as a
service of the test's own, starts a tmux server for a session and, once more, for an agent; a
shell pane of each goes on after `systemctl --user stop`. A server that lives in a service, as
one an earlier worker started, keeps its panes when a deploy goes back (`stop_service` in
scripts/deploy/host.sh). Needs systemd's user manager; never touches the owner's units.

Run after the itest build: python3 tests/worker_stop_panes.py"""
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
from fixtures import build  # noqa: E402
from agent_scopes import FAKE, alive, scope_of, show  # noqa: E402
from kitty_terminal import Terminal  # noqa: E402
import owned_worker  # noqa: E402
import teams  # noqa: E402

BINARY = build.BIN / 'vendetta'
HOST = Path(__file__).resolve().parent.parent / 'scripts/deploy/host.sh'
NAME = f'vendetta-test-stop-{os.getpid()}'
wait_for = teams.wait_for


def service(unit, env, command, log):
    """`command` as a user service that stops as the worker's own does: its main process alone."""
    slice_ = os.environ.get('VENDETTA_TEST_SLICE')
    subprocess.run(['systemd-run', '--user', '--quiet', '--collect', f'--unit={unit}',
                    '--property=KillMode=process', f'--property=StandardOutput=append:{log}',
                    f'--property=StandardError=append:{log}', *([f'--slice={slice_}'] if slice_ else []),
                    *[f'--setenv={name}={value}' for name, value in env.items() if '\n' not in value],
                    '--', *map(str, command)], check=True, timeout=30)


def stopped(unit):
    return show(unit, 'ActiveState').get('ActiveState') in ('inactive', 'failed')


def main():
    if not shutil.which('systemctl') or subprocess.run(
            ['systemctl', '--user', 'show-environment'], capture_output=True).returncode != 0:
        print('SKIP no systemd user manager')
        return
    assert BINARY.is_file(), f'Build the test binaries first: {BINARY.parent}'
    with tempfile.TemporaryDirectory(prefix='vendetta-stop-') as temporary:
        temp = Path(temporary)
        socket, state, log = temp / 'tmux.sock', temp / 'state', temp / 'worker.log'
        hooks = state / 'vendetta'
        (hooks / 'history').mkdir(parents=True)
        hooks.chmod(0o700)
        (hooks / 'history').chmod(0o700)
        (temp / 'bin').mkdir()
        (temp / 'work').mkdir()
        fake = temp / 'bin/omp'
        fake.write_text(FAKE.format(python=sys.executable, temp=str(temp), hooks=str(hooks)))
        fake.chmod(0o755)
        env = {**os.environ, 'TERM': 'xterm-256color', 'XDG_STATE_HOME': str(state),
               'XDG_CONFIG_HOME': str(temp / 'config'), 'XDG_DATA_HOME': str(temp / 'data'),
               'CLAUDE_CONFIG_DIR': str(temp / 'claude'),
               'PATH': str(temp / 'bin') + os.pathsep + os.environ['PATH']}
        for name in ('TMUX', 'TMUX_PANE', 'INVOCATION_ID'):
            env.pop(name, None)
        config = temp / 'worker.toml'
        config.write_text(owned_worker.tmux_table(socket))
        owned_worker.own_data(env)
        owned_worker.own_harness_home(env)
        guard = owned_worker.own_systemd_creds(env, config)

        def tmux(*args):
            return subprocess.run(['tmux', '-S', str(socket), *args], env=env, check=True,
                                  capture_output=True, text=True, timeout=10).stdout.strip()

        def shell_pane():
            """A pane whose process is a plain one, in a scope that is part of its server's unit:
            tmux's own, or, from a tmux built without systemd, one made as tmux makes it."""
            home = scope_of(int(tmux('display', '-p', '#{pid}')))
            pid = int(tmux('new-window', '-d', '-P', '-F', '#{pane_pid}', 'exec sleep 900'))
            # tmux moves the pane once it has forked it, before it runs the command.
            wait_for(lambda: Path(f'/proc/{pid}/comm').read_text().strip() == 'sleep', 'The pane did not start')
            if scope_of(pid) == home:
                made = f'{NAME}-pane-{pid}.scope'
                slice_ = os.environ.get('VENDETTA_TEST_SLICE')
                pid = int(tmux('new-window', '-d', '-P', '-F', '#{pane_pid}', ' '.join([
                    'exec systemd-run --user --scope --quiet --collect', f'--unit={made}',
                    f'--property=PartOf={home}', *([f'--slice={slice_}'] if slice_ else []), 'sleep 900'])))
                wait_for(lambda: scope_of(pid) == made, 'The pane got no scope')
            part_of = show(scope_of(pid), 'PartOf').get('PartOf', '')
            assert part_of == home, f'The pane is in {scope_of(pid)}, part of {part_of or "nothing"}, not of {home}'
            print(f'     the pane is in {scope_of(pid)}, part of {part_of}')
            return pid

        def goes_on(pane, unit, stop):
            server, scope = int(tmux('display', '-p', '#{pid}')), scope_of(pane)
            subprocess.run(stop, check=True, timeout=60)
            wait_for(lambda: stopped(unit), f'{unit} did not stop')
            assert alive(server), f'Stopping {unit} ended the tmux server'
            # The stop is done, and with it every stop it brought about: systemctl waits for its own alone.
            wait_for(lambda: not subprocess.run(['systemctl', '--user', 'list-jobs', '--no-legend', scope],
                                                capture_output=True, text=True, timeout=10).stdout.strip(),
                     'A stop of a pane\'s scope went on')
            assert alive(pane), f'Stopping {unit} ended a shell pane'

        def serving():
            """The worker's tmux terminal answers; an earlier one's socket file may still lie there."""
            try:
                return Terminal(owned_worker.terminal_socket(env)).call('sessions') is not None
            except (OSError, RuntimeError, ValueError):
                return False

        def start_worker(unit):
            service(unit, env, [BINARY, '--socket', socket, '--config', config, 'notify', 'run'], log)
            wait_for(serving,
                     lambda: 'The worker did not start:\n' + log.read_text(errors='replace')[-3000:], timeout=60)

        def for_a_session():
            Terminal(owned_worker.terminal_socket(env)).call(
                'create_session', {'name': 'work', 'cwd': str(temp / 'work')})

        def for_an_agent():
            owned_worker.Control(env, 'stop-test').call(
                'create_agent', {'provider': 'omp', 'cwd': str(temp / 'work'), 'project': 'work'}, timeout=90)

        units = []
        try:
            for name, create in (('session', for_a_session), ('agent', for_an_agent)):
                unit = f'{NAME}-{name}.service'
                units.append(unit)
                start_worker(unit)
                assert not socket.exists() or subprocess.run(
                    ['tmux', '-S', str(socket), 'list-sessions'], env=env, capture_output=True).returncode != 0
                create()
                server = int(tmux('display', '-p', '#{pid}'))
                assert scope_of(server) != unit, f'The tmux server lives in the worker\'s service: {unit}'
                goes_on(shell_pane(), unit, ['systemctl', '--user', 'stop', unit])
                print(f'PASS a shell pane of the server the worker started for its first {name} outlives the service')
                tmux('kill-server')
                wait_for(lambda: not alive(server), 'The tmux server did not end')

            unit = f'{NAME}-old.service'
            units.append(unit)
            service(unit, env, ['sh', '-c', f'tmux -S {socket} -f /dev/null new-session -d "sleep 900"; exec sleep 900'],
                    log)
            wait_for(lambda: subprocess.run(['tmux', '-S', str(socket), 'list-sessions'], env=env,
                                            capture_output=True).returncode == 0, 'The old server did not start')
            assert scope_of(int(tmux('display', '-p', '#{pid}'))) == unit
            stop = re.search(r'^stop_service\(\).*?^\}', HOST.read_text(), re.S | re.M).group()
            goes_on(shell_pane(), unit, ['bash', '-c', f'mac=""; {stop}\nstop_service "$1"', 'stop', unit])
            print('PASS going back leaves the panes of a server that lives in the service')
        finally:
            subprocess.run(['tmux', '-S', str(socket), 'kill-server'], env=env, capture_output=True, timeout=10)
            for unit in units:
                subprocess.run(['systemctl', '--user', 'stop', unit], capture_output=True, timeout=60)
            if guard is not None:
                shutil.rmtree(guard, ignore_errors=True)


if __name__ == '__main__':
    main()
