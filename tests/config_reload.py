#!/usr/bin/env python3
"""The worker applies config.toml when it changes, on owned state.

Two scripted plugins run under an owned worker with no tmux server. Checks:
turning a plugin off in the file stops it and on starts it; a change to one
plugin's table restarts it alone; an invalid edit changes nothing, the worker
logs it and tells the owner, and `vendetta config check` and `config reload`
fail with it; rapid edits are one reload; `vendetta config reload` applies the
file at once; a tmux socket change restarts the worker in place.

After cargo build --profile itest --locked:
    python3 tests/config_reload.py [--binary target/itest/vendetta]
"""
import argparse
import json
import os
from pathlib import Path
import socket as sockets
import subprocess
import sys
import tempfile
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
import owned_worker  # noqa: E402
from fixtures import build, waiting  # noqa: E402

ROOT = Path(__file__).resolve().parents[1]
PLUGIN = r'''
import os, sys
with open(sys.argv[1], 'a') as log:
    log.write(f"{sys.argv[2]} {os.getpid()}\n")
sys.stdin.read()
'''


def wait_for(predicate, description, timeout=20):
    return waiting.wait(predicate, description, timeout, every=.05)


def call(env, method, params=None):
    with sockets.socket(sockets.AF_UNIX) as connection:
        connection.connect(str(owned_worker.control_socket(env)))
        stream = connection.makefile('rb')
        for ident, (name, arguments) in enumerate(
                (('hello', {'plugin': 'config-test', 'protocol': 1}), (method, params or {})), 1):
            connection.sendall(json.dumps({'type': 'request', 'id': ident, 'method': name,
                                           'params': arguments}).encode() + b'\n')
            frame = json.loads(stream.readline())
        return frame


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--binary', type=Path, default=build.BIN / 'vendetta')
    binary = parser.parse_args().binary.resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix='vendetta-config-reload-', dir='/tmp') as temporary:
        root = Path(temporary)
        env = dict(os.environ)
        for variable in ('XDG_STATE_HOME', 'XDG_CONFIG_HOME', 'XDG_CACHE_HOME',
                         'XDG_DATA_HOME', 'XDG_RUNTIME_DIR'):
            directory = root / variable.lower()
            directory.mkdir(mode=0o700)
            env[variable] = str(directory)
        env.pop('VENDETTA_CONFIG', None)
        (Path(env['XDG_CONFIG_HOME']) / 'vendetta').mkdir()
        config = Path(env['XDG_CONFIG_HOME']) / 'vendetta/config.toml'
        script = root / 'plugin.py'
        script.write_text(PLUGIN)
        starts = root / 'starts.log'

        def source(one=True, setting=1, socket='tmux.sock', extra=''):
            text = (f'{extra}[plugins.host-tmux]\nenabled = false\nsocket = "{root / socket}"\n')
            for name, enabled, value in (('one', one, setting), ('two', True, 1)):
                text += (f'[plugins.{name}]\ncommand = ["{sys.executable}", "{script}", '
                         f'"{starts}", "{name}"]\nenabled = {str(enabled).lower()}\n'
                         f'setting = {value}\n')
            return text

        def save(text):
            # An editor's atomic save: a temporary file renamed over the config.
            temporary = config.with_name('.config.toml.swp')
            temporary.write_text(text)
            temporary.rename(config)

        def started(name):
            if not starts.exists():
                return []
            return [int(line.split()[1]) for line in starts.read_text().splitlines()
                    if line.split()[0] == name]

        def alive(pid):
            try:
                return 'Z' not in Path(f'/proc/{pid}/stat').read_text().split(')')[-1].split()[0]
            except OSError:
                return False

        def vendetta(*arguments):
            return subprocess.run([str(binary), *arguments], env=env, capture_output=True,
                                  text=True, timeout=60)

        save(source())
        log_path = root / 'worker.log'
        log = log_path.open('w')
        worker = subprocess.Popen([str(binary), 'notify', 'run'], env=env, stdin=subprocess.DEVNULL,
                                  stdout=log, stderr=subprocess.STDOUT)
        try:
            wait_for(lambda: len(started('one')) == 1 and len(started('two')) == 1,
                     'Plugins did not start')
            two = started('two')[0]

            save(source(one=False))
            wait_for(lambda: not alive(started('one')[0]), 'A plugin turned off kept running')
            save(source(one=True))
            wait_for(lambda: len(started('one')) == 2, 'A plugin turned on did not start')
            assert started('two') == [two] and alive(two), 'Another plugin was restarted'
            print('PASS a plugin turned off in the file stops, and turned on starts')

            save(source(setting=2))
            wait_for(lambda: len(started('one')) == 3, "A changed plugin table did not restart it")
            time.sleep(2)
            assert started('two') == [two] and alive(two), 'An unchanged plugin was restarted'
            assert len(started('one')) == 3
            print('PASS a change to one plugin table restarts that plugin alone')

            save(source(setting=3, extra='refresh_ms = 1\n'))
            wait_for(lambda: 'not applied' in log_path.read_text(), 'An invalid file was not logged')
            time.sleep(2)
            assert len(started('one')) == 3, 'An invalid file changed a plugin'
            alerts = call(env, 'alerts')['result']['alerts']
            assert any('config.toml was not applied' in json.dumps(item) for item in alerts), alerts
            checked = vendetta('config', 'check')
            assert checked.returncode != 0 and 'refresh_ms' in checked.stderr, checked
            reloaded = vendetta('config', 'reload')
            assert reloaded.returncode != 0 and 'refresh_ms' in reloaded.stderr, reloaded
            print('PASS an invalid edit changes nothing, is logged, reaches the owner, and fails check and reload')

            for setting in range(10, 15):
                save(source(setting=setting))
                time.sleep(.1)
            wait_for(lambda: len(started('one')) == 4, 'Rapid edits were not applied')
            time.sleep(3)
            assert len(started('one')) == 4, f'Rapid edits restarted it {len(started("one")) - 3} times'
            assert vendetta('config', 'check').returncode == 0
            print('PASS rapid edits are one reload')

            unchanged = vendetta('config', 'reload')
            assert unchanged.returncode == 0 and 'unchanged' in unchanged.stdout, unchanged
            # Written in place, and asked for before the watcher's quiet second ends.
            config.write_text(source(setting=20))
            reloaded = vendetta('config', 'reload')
            assert reloaded.returncode == 0 and 'restarted one' in reloaded.stdout, reloaded
            wait_for(lambda: len(started('one')) == 5, 'The asked reload did not restart the plugin')
            print('PASS vendetta config reload applies the file at once')

            pid = worker.pid
            save(source(setting=20, socket='other.sock'))
            wait_for(lambda: 'the worker restarts' in log_path.read_text(),
                     'A socket change did not restart the worker')
            wait_for(lambda: len(started('two')) == 2 and len(started('one')) == 6,
                     'The restarted worker did not start its plugins')
            assert worker.poll() is None and worker.pid == pid, 'The worker did not restart in place'
            assert not alive(two), 'A plugin outlived the worker that restarted'
            wait_for(lambda: vendetta('config', 'reload').returncode == 0,
                     'The restarted worker does not reload')
            print('PASS a tmux socket change restarts the worker in place')
        finally:
            stopped = vendetta('notify', 'stop')
            try:
                worker.wait(timeout=30)
            except subprocess.TimeoutExpired:
                worker.kill()
                worker.wait()
            log.close()
            if stopped.returncode != 0:
                print(log_path.read_text(), file=sys.stderr)

        # `notify start` hands the worker its id and waits until it reports ready under it.
        begun = vendetta('notify', 'start')
        try:
            assert begun.returncode == 0 and 'Notification worker started' in begun.stdout, begun
            print('PASS notify start runs a worker under the id it chose')
        finally:
            ended = vendetta('notify', 'stop')
            assert ended.returncode == 0, ended


if __name__ == '__main__':
    main()
