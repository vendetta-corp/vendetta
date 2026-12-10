#!/usr/bin/env python3
"""A tmux socket change in config.toml restarts the worker in place, and
`notify start` runs one under the id it chose, on owned state.

What a reload applies, keeps, and answers is `worker::notifications::tests`
and `worker::config_reload::tests`.

After cargo build --profile itest --locked:
    python3 tests/config_reload.py [--binary target/itest/vendetta]
"""
import argparse
import os
from pathlib import Path
import subprocess
import sys
import tempfile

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


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--binary', type=Path, default=build.BIN / 'vendetta')
    binary = parser.parse_args().binary.resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix='vt-cr-', dir='/tmp') as temporary:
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
            text = (f'{extra}[plugins.terminal-tmux]\nenabled = false\nsocket = "{root / socket}"\n')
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

            pid = worker.pid
            save(source(setting=20, socket='other.sock'))
            wait_for(lambda: 'the worker restarts' in log_path.read_text(),
                     'A socket change did not restart the worker')
            wait_for(lambda: len(started('two')) == 2 and len(started('one')) == 2,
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
