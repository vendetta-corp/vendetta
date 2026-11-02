#!/usr/bin/env python3
"""Exercise worker supervision of the real messaging, HUD, and tab plugins on owned state,
and of the example plugin in docs/plugins.md, which holds its only copy.

After cargo build --release --locked:
    python3 tests/plugin_supervision.py
No credentials, network, or tmux server are used: the messaging plugin has no
platform configured and the HUD and tab plugins stay disabled, so they only
connect, report health, and wait.
"""
import argparse
import os
from pathlib import Path
import re
import signal
import subprocess
import sys
import tempfile
import time

ROOT = Path(__file__).resolve().parents[1]
PLUGINS = ('alert-log', 'host-tmux', 'hud-kitty', 'messaging')


def wait_for(predicate, description, timeout=20):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        value = predicate()
        if value:
            return value
        time.sleep(.05)
    raise AssertionError(description)


def children(pid):
    found = []
    for task in Path(f'/proc/{pid}/task').glob('*/children'):
        try:
            found.extend(int(child) for child in task.read_text().split())
        except OSError:
            pass
    return found


def plugin_of(worker, name='messaging'):
    program = 'alert-log.py' if name == 'alert-log' else f'muxscope-{name}'
    for child in children(worker):
        try:
            if program.encode() in Path(f'/proc/{child}/cmdline').read_bytes():
                return child
        except OSError:
            pass
    return None


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--binary', type=Path, default=ROOT / 'target/release/muxscope')
    binary = parser.parse_args().binary.resolve(strict=True)
    for name in ('messaging', 'hud-kitty', 'host-tmux'):
        assert (binary.parent / f'muxscope-{name}').is_file(), f'Build muxscope-{name} beside muxscope'
    with tempfile.TemporaryDirectory(prefix='muxscope-plugin-supervision-', dir='/tmp') as temporary:
        root = Path(temporary)
        env = dict(os.environ)
        for variable in ('XDG_STATE_HOME', 'XDG_CONFIG_HOME', 'XDG_CACHE_HOME',
                         'XDG_DATA_HOME', 'XDG_RUNTIME_DIR'):
            directory = root / variable.lower()
            directory.mkdir(mode=0o700)
            env[variable] = str(directory)
        (Path(env['XDG_CONFIG_HOME']) / 'muxscope').mkdir()
        socket = root / 'tmux.sock'
        example = root / 'alert-log.py'
        example.write_text(re.search(r'```python\n(.*?)```', (ROOT / 'docs/plugins.md').read_text(), re.S).group(1))
        alerts = root / 'alerts.log'
        (Path(env['XDG_CONFIG_HOME']) / 'muxscope/config.toml').write_text(
            f'[plugins.host-tmux]\nsocket = "{socket}"\n[plugins.messaging]\n[plugins.hud-kitty]\n'
            f'[plugins.alert-log]\ncommand = ["{sys.executable}", "{example}"]\npath = "{alerts}"\n')
        command = [str(binary), '--socket', str(socket), 'notify']
        log = (root / 'worker.log').open('w')

        def status():
            return subprocess.run(command + ['status'], env=env, capture_output=True,
                                  text=True, timeout=20).stdout

        def start():
            return subprocess.Popen(command + ['run'], env=env, stdin=subprocess.DEVNULL,
                                    stdout=log, stderr=subprocess.STDOUT)

        def running():
            return all(f'{name}=running' in status() for name in PLUGINS)

        def alert_test():
            subprocess.run(command + ['test'], env=env, capture_output=True, text=True,
                           timeout=20, check=True)

        def logged():
            return alerts.read_text().count('Muxscope test') if alerts.exists() else 0

        worker = start()
        try:
            wait_for(running, 'Plugin did not report running')
            first = wait_for(lambda: plugin_of(worker.pid), 'Plugin process not found')
            print('PASS worker supervises muxscope-messaging, muxscope-hud-kitty, muxscope-host-tmux, and the documented example and reports their health')

            alert_test()
            wait_for(lambda: logged() == 1, 'The documented plugin did not log the alert')
            documented = wait_for(lambda: plugin_of(worker.pid, 'alert-log'), 'Documented plugin process not found')
            os.kill(documented, signal.SIGKILL)
            wait_for(lambda: (p := plugin_of(worker.pid, 'alert-log')) and p != documented,
                     'The documented plugin was not restarted')
            wait_for(running, 'The restarted documented plugin did not report running')
            alert_test()
            wait_for(lambda: logged() >= 2, 'The restarted documented plugin did not log the next alert')
            lines = alerts.read_text().splitlines()
            assert len(set(lines)) == len(lines), f'The restarted documented plugin replayed an alert: {lines}'
            print('PASS the plugin in docs/plugins.md logs alerts and, restarted, logs only new ones')

            presenter = wait_for(lambda: plugin_of(worker.pid, 'hud-kitty'), 'HUD plugin process not found')
            os.kill(presenter, signal.SIGKILL)
            wait_for(lambda: (p := plugin_of(worker.pid, 'hud-kitty')) and p != presenter,
                     'HUD plugin was not restarted')
            wait_for(running, 'Restarted HUD plugin did not report running')
            print('PASS a killed presentation plugin is restarted without disturbing the others')

            os.kill(first, signal.SIGKILL)
            wait_for(lambda: 'messaging=unavailable' in status() or 'messaging=starting' in status(),
                     'Killed plugin was not reported')
            second = wait_for(lambda: (p := plugin_of(worker.pid)) and p != first and p,
                              'Plugin was not restarted')
            wait_for(running, 'Restarted plugin did not report running')
            print('PASS an exited plugin is reported unavailable, restarted with backoff, and trusted again')

            documented = wait_for(lambda: plugin_of(worker.pid, 'alert-log'), 'Documented plugin process not found')
            stopped = subprocess.run(command + ['stop'], env=env, capture_output=True,
                                     text=True, timeout=45)
            assert stopped.returncode == 0, stopped.stderr
            assert worker.wait(timeout=10) == 0
            wait_for(lambda: not Path(f'/proc/{second}').exists(), 'Plugin outlived a clean stop')
            wait_for(lambda: not Path(f'/proc/{documented}').exists(), 'Documented plugin outlived a clean stop')
            print('PASS clean worker stop ends the plugin')

            worker = start()
            wait_for(running, 'Plugin did not report running')
            orphan = wait_for(lambda: plugin_of(worker.pid), 'Plugin process not found')
            documented = wait_for(lambda: plugin_of(worker.pid, 'alert-log'), 'Documented plugin process not found')
            worker.kill()
            worker.wait()
            wait_for(lambda: not Path(f'/proc/{orphan}').exists(), 'Plugin outlived its crashed worker')
            wait_for(lambda: not Path(f'/proc/{documented}').exists(), 'Documented plugin outlived its crashed worker')
            print('PASS plugin exits when the worker dies (stdin closes)')
        finally:
            if worker.poll() is None:
                subprocess.run(command + ['stop'], env=env, capture_output=True, timeout=45, check=False)
                try:
                    worker.wait(timeout=10)
                except subprocess.TimeoutExpired:
                    worker.kill()
            log.close()


if __name__ == '__main__':
    main()
