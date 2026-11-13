"""People for tests: added by the real `muxscope instance add` under the test's
own account, with only `systemctl` and `tailscale` stood in
(tests/stand_in_instances.py).

The stand-in `systemctl` runs each person's workers from the template units
`instance add` writes in the admin's own (the test's) XDG_CONFIG_HOME, as the
test's processes: never the owner's user manager, units, or tailnet. The admin
is the test's login name, as on a real computer.
"""
import importlib
import json
import os
from pathlib import Path
import socket
import subprocess
import sys
import tempfile
import time

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))

ADMIN = subprocess.run(['id', '-un'], capture_output=True, text=True, check=True).stdout.strip()


def free_port():
    with socket.socket() as probe:
        probe.bind(('127.0.0.1', 0))
        return probe.getsockname()[1]


class People:
    """The admin's environment and config, the stand-ins, and its people.

    `env` must isolate XDG_STATE_HOME, XDG_CONFIG_HOME, and XDG_RUNTIME_DIR;
    `config` is the admin's config file, which gets `[people] master = false`
    unless it says otherwise (no Podman needed)."""

    def __init__(self, scratch, binary, env, config):
        self.scratch = Path(scratch)
        self.binary = Path(binary)
        self.config = Path(config)
        for variable in ('XDG_STATE_HOME', 'XDG_CONFIG_HOME', 'XDG_RUNTIME_DIR'):
            assert env.get(variable), f'isolate {variable} first'
        real = (Path.home() / '.config').resolve()
        assert Path(env['XDG_CONFIG_HOME']).resolve() != real, 'the owner\'s config is never the test\'s'
        self.base = self.scratch / 'stand-ins'
        (self.base / 'root').mkdir(parents=True, exist_ok=True)
        bin_dir = self.base / 'bin'
        bin_dir.mkdir(exist_ok=True)
        for program in ('systemctl', 'tailscale', 'curl'):
            link = bin_dir / program
            if not link.exists():
                link.symlink_to(HERE / 'stand_in_instances.py')
        env['MUXSCOPE_INSTANCE_ROOT'] = str(self.base / 'root')
        env['MUXSCOPE_INSTANCE_BIN'] = str(bin_dir)
        self.env = env
        text = self.config.read_text() if self.config.exists() else ''
        if '[people]' not in text:
            self.config.write_text(text + '\n[people]\nmaster = false\n')
        self.state = Path(env['XDG_STATE_HOME']) / 'muxscope'
        self.runtime = Path(env['XDG_RUNTIME_DIR'])

    def root(self, name):
        return self.state / 'people' / name

    def config_of(self, name):
        return self.root(name) / 'config/muxscope/config.toml'

    def app_port(self, name):
        """The port `instance add` gave their app endpoint."""
        import tomllib
        listen = tomllib.loads(self.config_of(name).read_text())['plugins']['messaging']['app']['listen']
        return int(listen.rsplit(':', 1)[1])

    def links(self):
        return self.runtime / 'muxscope/links'

    def env_of(self, name):
        """The environment `muxscope person NAME` gives their worker: what a
        client of their control socket uses."""
        root = self.root(name)
        env = dict(self.env, XDG_STATE_HOME=str(root / 'state'),
                   XDG_CONFIG_HOME=str(root / 'config'),
                   XDG_RUNTIME_DIR=str(self.runtime / 'muxscope/people' / name))
        env.pop('MUXSCOPE_CONTROL_SOCKET', None)
        env.pop('MUXSCOPE_CONFIG', None)
        return env

    def instance(self, *args, check=True, timeout=1200):
        result = subprocess.run(
            [str(self.binary), '--config', str(self.config), 'instance', *args],
            env=self.env, stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=timeout)
        if check and result.returncode != 0:
            raise AssertionError(f'instance {args}:\n{result.stdout}\n{result.stderr}')
        return result

    def add(self, name, display_name=None, extra='', shares=()):
        """Adds `name` and waits for their worker; `extra` is appended to their
        config (plugins of their own), their workers restarted to take it.
        `shares` are `instance add` flags, such as ('--services', 'own')."""
        arguments = ['add', '--no-pair', '--tailnet-host', 'test.ts.net', '--port', str(free_port())]
        if display_name:
            arguments += ['--display-name', display_name]
        self.instance(*arguments, *shares, '--', name)
        if extra:
            path = self.config_of(name)
            path.write_text(path.read_text() + '\n' + extra)
            self.restart(name)
        self.wait_running(name)
        return self.env_of(name)

    def restart(self, name):
        units = [f'muxscope-person-{kind}@{name}.service' for kind in ('schedule', 'notify')]
        subprocess.run([str(self.base / 'bin/systemctl'), '--user', 'restart', *units],
                       env=self.env, check=True, timeout=120)
        self.wait_running(name)

    def wait_running(self, name, timeout=60):
        env = self.env_of(name)
        deadline = time.monotonic() + timeout
        while 'Notification worker running' not in subprocess.run(
                [str(self.binary), 'notify', 'status'], env=env,
                capture_output=True, text=True).stdout:
            if time.monotonic() > deadline:
                raise AssertionError(f'{name}\'s worker did not start:\n{self.log(name)[-4000:]}')
            time.sleep(0.1)

    def log(self, name):
        path = self.base / 'units' / f'muxscope-person-notify@{name}.service.log'
        return path.read_text(errors='replace') if path.exists() else ''

    def remove(self, name):
        self.instance('remove', '--confirm', name, '--', name)

    def stop(self):
        """Every person's workers the stand-in started."""
        os.environ['MUXSCOPE_INSTANCE_ROOT'] = self.env['MUXSCOPE_INSTANCE_ROOT']
        os.environ['XDG_CONFIG_HOME'] = self.env['XDG_CONFIG_HOME']
        stand_in = importlib.import_module('stand_in_instances')
        stand_in = importlib.reload(stand_in)
        stand_in.stop_all()


def short_runtime(prefix='mxp-'):
    """A runtime folder short enough for every link socket's path."""
    return Path(tempfile.mkdtemp(prefix=prefix))


def raw(path, claim):
    """A link's caller, as another worker is: the socket a worker serves one
    caller on, a hello naming a person, and plain frames."""
    connection = socket.socket(socket.AF_UNIX)
    connection.settimeout(30)
    connection.connect(str(path))
    stream = connection.makefile()
    counter = [0]

    def call(method, params=None):
        counter[0] += 1
        connection.sendall((json.dumps({'type': 'request', 'id': counter[0], 'method': method,
                                        'params': params or {}}) + '\n').encode())
        while True:
            line = stream.readline()
            assert line, f'the link ended during {method}'
            frame = json.loads(line)
            if frame.get('id') == counter[0]:
                return frame
    hello = call('hello', {'plugin': f'peer:{claim}', 'protocol': 1})
    assert 'result' in hello, hello
    return call, connection
