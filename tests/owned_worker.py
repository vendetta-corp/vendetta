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
import select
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


# The chooser's tree layout, for tests of the tree: every project's agents in one
# list, history beneath it, and the preview on the right.
TREE_LAYOUT = '[tui.layout]\ncolumns = [{ panels = ["tree", "history"] }, { width = 40, panels = ["preview"] }]\n'


# Muxscope's keys in tmux; a host binds only the keys its table names.
TMUX_KEYS = ('[plugins.host-tmux.keys]\nchooser = "alt+s"\nhistory = "alt+d"\noverview = "alt+w"\n'
             'master = "alt+shift+a"\nprevious = "alt+shift+d"\nagents = "alt+a"\nlayout = "alt+z"\n')


def tmux_table(socket):
    """The config lines that have the worker serve the tmux server at `socket`."""
    return f'[plugins.host-tmux]\nsocket = {json.dumps(str(socket))}\n'


def container_projects(env, projects):
    """Lists container projects in the worker's state, as `muxscope machine
    project add` would: `projects` maps each name to its repository."""
    directory = Path(env['XDG_STATE_HOME']) / 'muxscope' / 'machines'
    directory.mkdir(parents=True, exist_ok=True)
    for folder in (directory.parent.parent, directory.parent, directory):
        folder.chmod(0o700)
    path = directory / 'projects.json'
    listed = {name: {'repo': str(repo), 'origin': 'existing', 'created_ms': 0}
              for name, repo in projects.items()}
    path.write_text(json.dumps(listed))
    path.chmod(0o600)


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
    config.write_text(tmux_table(socket) + TMUX_KEYS)
    with worker(binary, socket, config, env, Path(directory) / 'worker.log') as process:
        yield process


@contextlib.contextmanager
def worker(binary, socket, config, env, log):
    if serves(config, 'shortcuts'):
        # Its binds would take the owner's keys on the real desktop.
        table = tomllib.loads(Path(config).read_text())['plugins']['shortcuts']
        command = ' '.join(table.get('command', []))
        assert table.get('platform') == 'macos' \
            or env.get('HYPRLAND_INSTANCE_SIGNATURE') != os.environ.get('HYPRLAND_INSTANCE_SIGNATURE') \
            or 'HYPRLAND_INSTANCE_SIGNATURE=' in command, 'Give the shortcuts plugin a stand-in Hyprland'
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



class Control:
    """A client of the owned worker's control socket, as `muxscope agent`, the
    chooser, the apps, and messaging are. Handles from `list_agents` and
    `list_history` are valid only on the connection that listed them.
    `idle` runs while a reply is awaited, such as to drain a test's terminal."""

    def __init__(self, env, name='test', idle=None):
        self.env = env
        self.name = name
        self.idle = idle or (lambda: None)
        self.connect()

    def connect(self):
        deadline = time.monotonic() + 30
        while True:
            self.socket = sockets.socket(sockets.AF_UNIX)
            try:
                self.socket.connect(str(control_socket(self.env)))
                break
            except OSError:
                self.socket.close()
                assert time.monotonic() < deadline, 'The owned worker\'s control socket is unavailable'
                self.idle()
                time.sleep(.05)
        self.socket.setblocking(False)
        self.buffer = bytearray()
        self.sequence = 0
        self.call('hello', {'plugin': self.name, 'protocol': 1})

    def closed(self):
        """The worker ended this connection, as when a test replaces it."""
        try:
            return self.socket.recv(1, sockets.MSG_PEEK) == b''
        except BlockingIOError:
            return False
        except OSError:
            return True

    def send(self, method, params=None):
        """Write a request without waiting; `receive` takes its reply. A
        connection the worker ended is replaced first, which invalidates its
        handles, as a new `muxscope agent` command's would be."""
        if method != 'hello' and not self.buffer and self.closed():
            self.socket.close()
            self.connect()
        self.sequence += 1
        frame = {'type': 'request', 'id': self.sequence, 'method': method, 'params': params or {}}
        self.socket.setblocking(True)
        try:
            self.socket.sendall(json.dumps(frame).encode() + b'\n')
        finally:
            self.socket.setblocking(False)
        return self.sequence

    def receive(self, request, timeout=60):
        """The reply to `request`: a frame with `result` or `error`."""
        deadline = time.monotonic() + timeout
        while True:
            while b'\n' in self.buffer:
                line, _, rest = self.buffer.partition(b'\n')
                self.buffer = bytearray(rest)
                frame = json.loads(line)
                if frame.get('type') == 'response' and frame.get('id') == request:
                    return frame
            self.idle()
            assert time.monotonic() < deadline, f'The worker did not answer request {request}'
            if select.select([self.socket], [], [], .05)[0]:
                chunk = self.socket.recv(1 << 20)
                assert chunk, 'The worker closed the control connection'
                self.buffer.extend(chunk)

    def call(self, method, params=None, *, error=False, timeout=60):
        """The method's result; with `error`, assert it fails and return its message."""
        frame = self.receive(self.send(method, params), timeout)
        if error:
            assert frame.get('error') is not None, frame
            return frame['error']
        assert frame.get('error') is None, frame
        return frame['result']

    def close(self):
        self.socket.close()
