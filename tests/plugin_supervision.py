#!/usr/bin/env python3
"""Exercise worker supervision of the real app, Telegram, HUD, and tab plugins on owned
state, and of the example plugin in docs/plugins.md, which holds its only copy.

After cargo build --profile itest --locked:
    python3 tests/plugin_supervision.py
No credentials, network, or tmux server are used: the app plugin has no device, the
Telegram plugin no token (it reports itself unavailable and serves its checkpoints
alone), and the HUD and tab plugins stay disabled, so they only connect, report
health, and wait. A killed Telegram plugin must leave the app plugin serving.
"""
import argparse
import os
from pathlib import Path
import re
import signal
import socket as sock
import subprocess
import sys
import tempfile
from fixtures import build, waiting  # noqa: E402

ROOT = Path(__file__).resolve().parents[1]
PLUGINS = ('alert-log', 'host-tmux', 'hud-kitty', 'app')


def wait_for(predicate, description, timeout=20):
    return waiting.wait(predicate, description, timeout, every=.05)


def children(pid):
    found = []
    for task in Path(f'/proc/{pid}/task').glob('*/children'):
        try:
            found.extend(int(child) for child in task.read_text().split())
        except OSError:
            pass
    return found


def plugin_of(worker, name='app'):
    program = 'alert-log.py' if name == 'alert-log' else f'vendetta-{name}'
    for child in children(worker):
        try:
            if program.encode() in Path(f'/proc/{child}/cmdline').read_bytes():
                return child
        except OSError:
            pass
    return None


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--binary', type=Path, default=build.BIN / 'vendetta')
    binary = parser.parse_args().binary.resolve(strict=True)
    for name in ('app', 'telegram', 'hud-kitty', 'host-tmux'):
        assert (binary.parent / f'vendetta-{name}').is_file(), f'Build vendetta-{name} beside vendetta'
    with tempfile.TemporaryDirectory(prefix='vendetta-plugin-supervision-', dir='/tmp') as temporary:
        root = Path(temporary)
        env = dict(os.environ)
        for variable in ('XDG_STATE_HOME', 'XDG_CONFIG_HOME', 'XDG_CACHE_HOME',
                         'XDG_DATA_HOME', 'XDG_RUNTIME_DIR'):
            directory = root / variable.lower()
            directory.mkdir(mode=0o700)
            env[variable] = str(directory)
        (Path(env['XDG_CONFIG_HOME']) / 'vendetta').mkdir()
        socket = root / 'tmux.sock'
        with sock.socket() as probe:
            probe.bind(('127.0.0.1', 0))
            port = probe.getsockname()[1]
        example = root / 'alert-log.py'
        example.write_text(re.search(r'```python\n(.*?)```', (ROOT / 'docs/plugins.md').read_text(), re.S).group(1))
        alerts = root / 'alerts.log'
        (Path(env['XDG_CONFIG_HOME']) / 'vendetta/config.toml').write_text(
            f'[plugins.host-tmux]\nsocket = "{socket}"\n[plugins.hud-kitty]\n'
            f'[plugins.app]\nlisten = "127.0.0.1:{port}"\npublic_url = "wss://127.0.0.1:{port}/v1"\n'
            '[plugins.telegram]\nowner_id = 1\ntoken = { env = "VENDETTA_TEST_TELEGRAM_TOKEN_UNSET" }\n'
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
            return alerts.read_text().count('Vendetta test') if alerts.exists() else 0

        worker = start()
        try:
            wait_for(running, 'Plugin did not report running')
            first = wait_for(lambda: plugin_of(worker.pid), 'Plugin process not found')
            print('PASS worker supervises vendetta-app, vendetta-hud-kitty, vendetta-host-tmux, and the documented example and reports their health')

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
            wait_for(lambda: 'app=unavailable' in status() or 'app=starting' in status(),
                     'Killed plugin was not reported')
            second = wait_for(lambda: (p := plugin_of(worker.pid)) and p != first and p,
                              'Plugin was not restarted')
            wait_for(running, 'Restarted plugin did not report running')
            print('PASS an exited plugin is reported unavailable, restarted with backoff, and trusted again')

            telegram = wait_for(lambda: plugin_of(worker.pid, 'telegram'), 'Telegram plugin process not found')
            os.kill(telegram, signal.SIGKILL)
            wait_for(lambda: (p := plugin_of(worker.pid, 'telegram')) and p != telegram,
                     'Telegram plugin was not restarted')
            assert plugin_of(worker.pid) == second, 'The app plugin restarted with Telegram'
            assert 'app=running' in status(), status()
            with sock.create_connection(('127.0.0.1', port), timeout=5):
                pass
            print('PASS a killed Telegram plugin is restarted alone; the app plugin keeps serving')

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
