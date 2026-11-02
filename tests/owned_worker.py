"""An owned Muxscope worker for an isolated tmux server and state directory.

The chooser reaches agents, schedules, tasks, and history through the worker's
control socket, and every Muxscope process reaches tmux through the host the
worker supervises, so tmux tests run one beside their own tmux server. The
environment must isolate XDG_STATE_HOME, which also names the control socket,
and the config's `[plugins.host-tmux] socket` must name the owned tmux server.
"""
import contextlib
import json
import os
from pathlib import Path
import re
import socket as sockets
import subprocess
import time
import tomllib

# An agent Muxscope launched with a profile runs tests with its own launch
# marker; fixture agents inheriting it would need a snapshot the test lacks.
os.environ.pop('MUXSCOPE_SESSION_PROFILE', None)


def control_socket(env):
    """The control socket the core names for `env`'s state directory."""
    value = 0xcbf29ce484222325
    for byte in os.fsencode(str(Path(env['XDG_STATE_HOME']) / 'muxscope')):
        value = ((value ^ byte) * 0x100000001b3) & 0xFFFFFFFFFFFFFFFF
    return Path(env['XDG_RUNTIME_DIR']) / 'muxscope/control' / f'{value:016x}.sock'


def host_socket(env, kind='tmux'):
    """The socket the worker's `kind` host serves for `env`'s state directory."""
    control = control_socket(env)
    return control.parent.parent / 'hosts' / f'{control.stem}-{kind}.sock'


def tmux_table(socket):
    """The config lines that have the worker serve the tmux server at `socket`."""
    return f'[plugins.host-tmux]\nsocket = {json.dumps(str(socket))}\n'


def tmux_bindings(env, config=None):
    """The tmux bindings the owned worker's host wrote and its server loaded,
    run with `config` instead when given."""
    text = (Path(env['XDG_STATE_HOME']) / 'muxscope/tmux/muxscope.conf').read_text()
    if config is not None:
        text = re.sub(r'"--config" "[^"]*"', f'"--config" "{config}"', text)
    return text


def serves(config, name):
    table = tomllib.loads(Path(config).read_text()).get('plugins', {}).get(name)
    return table is not None and table.get('enabled', True)


def serves_tmux(config):
    return serves(config, 'host-tmux')


def wait_for_host(env, process, log, kind='tmux'):
    path = host_socket(env, kind)
    deadline = time.time() + 30
    while True:
        with sockets.socket(sockets.AF_UNIX) as probe:
            try:
                probe.connect(str(path))
                return
            except OSError:
                pass
        if process.poll() is not None:
            raise AssertionError('Owned worker exited:\n' + open(log, errors='replace').read()[-4000:])
        if time.time() > deadline:
            raise AssertionError(f'The owned {kind} host did not start:\n'
                                 + open(log, errors='replace').read()[-4000:])
        time.sleep(0.05)


@contextlib.contextmanager
def tmux_host(binary, socket, env, directory):
    """A worker that serves only the tmux host, for tests about tmux alone."""
    config = Path(directory) / 'worker.toml'
    config.write_text(tmux_table(socket))
    with worker(binary, socket, config, env, Path(directory) / 'worker.log') as process:
        yield process


@contextlib.contextmanager
def worker(binary, socket, config, env, log):
    if serves(config, 'host-kitty'):
        # The Kitty host includes its shortcuts from kitty.conf.
        real = (Path.home() / '.config').resolve()
        assert env.get('XDG_CONFIG_HOME') and Path(env['XDG_CONFIG_HOME']).resolve() != real \
            and 'KITTY_CONFIG_DIRECTORY' not in env, 'Isolate XDG_CONFIG_HOME before running the Kitty host'
    notify = [str(binary), '--socket', str(socket), '--config', str(config), 'notify']
    with open(log, 'ab') as output:
        process = subprocess.Popen([*notify, 'run'], env=env, stdout=output, stderr=output)
    try:
        deadline = time.time() + 30
        while 'Notification worker running' not in subprocess.run(
                [*notify, 'status'], env=env, capture_output=True, text=True).stdout:
            if process.poll() is not None:
                raise AssertionError('Owned worker exited:\n' + open(log, errors='replace').read()[-4000:])
            if time.time() > deadline:
                raise AssertionError('Owned worker did not start')
            time.sleep(0.1)
        if serves_tmux(config):
            wait_for_host(env, process, log)
        yield process
    finally:
        subprocess.run([*notify, 'stop'], env=env, capture_output=True, timeout=45)
        try:
            process.wait(timeout=30)
        except subprocess.TimeoutExpired:
            process.kill()
            process.wait()
