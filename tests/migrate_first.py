#!/usr/bin/env python3
"""Every `vendetta` command moves old names before it reads the config, on
owned state: an install upgraded over a config from before sandboxes.

Checks: an owned worker (`vendetta notify run`) started on a config with the
old tables comes up on its first start, with the config migrated and the old
file beside it; a config edited back to the old names after the migration is
moved again by the next command (`vendetta config check`), which then passes;
`vendetta migrate --dry-run` still changes nothing.

After cargo build --profile itest --locked:
    python3 tests/migrate_first.py [--binary target/itest/vendetta]
"""
import argparse
import json
import os
from pathlib import Path
import socket as sockets
import subprocess
import sys
import tempfile
import tomllib

sys.path.insert(0, str(Path(__file__).resolve().parent))
import owned_worker  # noqa: E402
from fixtures import build, waiting  # noqa: E402

OLD = '''# upgraded
[machines]
memory = "4g"

[machines.boxes.lab]
ssh = "me@lab"

[people]
machines = 3

[plugins.host-tmux]
enabled = false
socket = "{socket}"
'''


def ready(env):
    """The worker's answer to a hello on its control socket, or None."""
    try:
        with sockets.socket(sockets.AF_UNIX) as connection:
            connection.settimeout(5)
            connection.connect(str(owned_worker.control_socket(env)))
            connection.sendall(json.dumps({'type': 'request', 'id': 1, 'method': 'hello', 'params': {
                'plugin': 'migrate-test', 'protocol': 1}}).encode() + b'\n')
            return json.loads(connection.makefile('rb').readline()).get('result')
    except OSError:
        return None


def migrated(config):
    table = tomllib.loads(config.read_text())
    return ('machines' not in table and table['sandboxes'] == {'memory': '4g'}
            and table['hosts'] == {'lab': {'ssh': 'me@lab'}} and table['people'] == {'sandboxes': 3}
            and 'host-tmux' not in table['plugins'] and 'terminal-tmux' in table['plugins'])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--binary', type=Path, default=build.BIN / 'vendetta')
    binary = parser.parse_args().binary.resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix='vt-mf-', dir='/tmp') as temporary:
        root = Path(temporary)
        env = dict(os.environ)
        for variable in ('XDG_STATE_HOME', 'XDG_CONFIG_HOME', 'XDG_CACHE_HOME',
                         'XDG_DATA_HOME', 'XDG_RUNTIME_DIR'):
            directory = root / variable.lower()
            directory.mkdir(mode=0o700)
            env[variable] = str(directory)
        for variable in ('VENDETTA_CONFIG', 'VENDETTA_CONTROL_SOCKET', 'TMUX', 'TMUX_PANE'):
            env.pop(variable, None)
        config = Path(env['XDG_CONFIG_HOME']) / 'vendetta/config.toml'
        config.parent.mkdir()
        old = OLD.format(socket=root / 'tmux.sock')
        config.write_text(old)

        def vendetta(*arguments):
            return subprocess.run([str(binary), *arguments], env=env, capture_output=True,
                                  text=True, timeout=60)

        log_path = root / 'worker.log'
        with log_path.open('w') as log:
            worker = subprocess.Popen([str(binary), 'notify', 'run'], env=env,
                                      stdin=subprocess.DEVNULL, stdout=log,
                                      stderr=subprocess.STDOUT)
        try:
            def up():
                assert worker.poll() is None, (
                    f'The worker exited {worker.returncode} on its first start:\n'
                    f'{log_path.read_text()}')
                return ready(env)
            waiting.wait(up, lambda: f'The worker did not come up:\n{log_path.read_text()}',
                         timeout=30, every=.05)
            assert migrated(config), config.read_text()
            assert Path(f'{config}.before-sandboxes').read_text() == old
            assert 'Migration: ' in log_path.read_text(), log_path.read_text()
            print('PASS a worker started on a config with the old tables comes up first try, '
                  'the config migrated and the old file beside it')
        finally:
            stopped = vendetta('notify', 'stop')
            try:
                worker.wait(timeout=30)
            except subprocess.TimeoutExpired:
                worker.kill()
                worker.wait()
        assert stopped.returncode == 0, stopped

        config.write_text(old)
        dry = vendetta('migrate', '--dry-run')
        assert dry.returncode == 0 and config.read_text() == old, dry
        checked = vendetta('config', 'check')
        assert checked.returncode == 0, checked
        assert migrated(config), config.read_text()
        print('PASS a command run on old names moves them before it reads the config; '
              'migrate --dry-run changes nothing')


if __name__ == '__main__':
    try:
        main()
    except AssertionError as error:
        print(f'FAIL {error}', file=sys.stderr)
        sys.exit(1)
