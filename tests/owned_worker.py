"""An owned Vendetta worker for an isolated tmux server and state directory.

The chooser reaches agents, schedules, tasks, and history through the worker's
control socket, and every Vendetta process reaches tmux through the host the
worker supervises, so tmux tests run one beside their own tmux server. The
environment must isolate XDG_STATE_HOME, which also names the control socket,
and the config's `[plugins.terminal-tmux] socket` must name the owned tmux server.
The worker gives owner rights only to a terminal a person sees: a chooser or
shell that acts as the owner runs in a window a client shows (`attach`), or in
a popup of a server one is attached to.
"""
import contextlib
import json
import os
from pathlib import Path
import re
import select
import socket as sockets
import subprocess
import shutil
import time
import tomllib

from fixtures import reaper  # noqa: F401  (stops this test's processes when it ends)
from fixtures import git_env

# An agent Vendetta launched with a profile runs tests with its own launch
# marker; fixture agents inheriting it would need a snapshot the test lacks.
os.environ.pop('VENDETTA_SESSION_PROFILE', None)
# No worker a test starts looks for the internet while its coordinator is out of reach
# (src/worker/internet.rs): it finds none, unless the test names an address of its own.
os.environ.setdefault('VENDETTA_TEST_INTERNET_ADDRESSES', '')


def own_terminal():
    """Runs this test on a terminal of its own when it has none, as when an
    agent runs it: a pseudo-terminal whose other end this process keeps, as a
    terminal emulator does. The worker takes a caller as the owner only on a
    terminal a person could see (docs/protocol.md, "Who may call"); the test's
    own calls are the owner's there, its standard streams unchanged."""
    import fcntl
    import pty
    import signal
    import sys
    import termios
    if os.environ.get('VENDETTA_TEST_TERMINAL') or not sys.argv[0].endswith('.py'):
        return
    try:
        os.close(os.open('/dev/tty', os.O_RDWR))
        return
    except OSError:
        pass
    master, slave = pty.openpty()
    os.environ['VENDETTA_TEST_TERMINAL'] = '1'
    child = os.fork()
    if child == 0:
        os.close(master)
        os.setsid()
        fcntl.ioctl(slave, termios.TIOCSCTTY, 0)
        os.close(slave)
        return
    # The parent keeps its end of the slave open: with none open, the master reads as hung up,
    # select returns at once, and this loop spun a core for the whole test.
    for name in ('SIGINT', 'SIGTERM', 'SIGHUP'):
        signal.signal(getattr(signal, name), lambda number, _: os.kill(child, number))
    os.set_blocking(master, False)
    while True:
        select.select([master], [], [], 0.5)
        try:
            os.read(master, 65536)
        except OSError:
            pass
        done, status = os.waitpid(child, os.WNOHANG)
        if done:
            os._exit(os.waitstatus_to_exitcode(status))


own_terminal()


def state_key(state):
    """The short hex name the core gives `state` under `$XDG_RUNTIME_DIR/vendetta`."""
    value = 0xcbf29ce484222325
    for byte in os.fsencode(str(state)):
        value = ((value ^ byte) * 0x100000001b3) & 0xFFFFFFFFFFFFFFFF
    return f'{value:016x}'


def control_socket(env):
    """The control socket the core names for `env`'s state directory."""
    return Path(env['XDG_RUNTIME_DIR']) / 'vendetta/control' / f'{state_key(Path(env["XDG_STATE_HOME"]) / "vendetta")}.sock'


def native_records(env):
    """Where native bridges keep their status records for `env`."""
    state = Path(env['XDG_STATE_HOME']) / 'vendetta'
    runtime = env.get('XDG_RUNTIME_DIR')
    if runtime and Path(runtime).is_absolute():
        return Path(runtime) / 'vendetta/native' / state_key(state)
    return state


def write_journal(path, entries):
    """Writes a history journal as Vendetta does, renamed in: the worker reuses its listing of
    the folder while the folder's own times stay, and does not see one written in place."""
    written = path.with_suffix('.new')
    written.write_text(json.dumps(entries))
    written.replace(path)


def kept_runs(env, schedule):
    """The runs of `schedule` that the worker of `env` made; `schedule_history` lists every worker's."""
    state = Path(env['XDG_STATE_HOME']) / 'vendetta/schedules/state.json'
    return [run for run in json.loads(state.read_text())['history'] if run['id'] == schedule]


def terminal_socket(env, kind='tmux'):
    """The socket the worker's `kind` terminal serves for `env`'s state directory."""
    control = control_socket(env)
    return control.parent.parent / 'terminals' / f'{control.stem}-{kind}.sock'


# The chooser's tree layout, for tests of the tree: every project's agents in one
# list, history beneath it, and the preview on the right.
TREE_LAYOUT = '[tui.layout]\ncolumns = [{ panels = ["tree", "history"] }, { width = 40, panels = ["preview"] }]\n'


# Vendetta's keys in tmux; a host binds only the keys its table names.
TMUX_KEYS = ('[plugins.terminal-tmux.keys]\nchooser = "alt+s"\nhistory = "alt+d"\noverview = "alt+w"\n'
             'master = "alt+shift+a"\nprevious = "alt+shift+d"\nagents = "alt+a"\nlayout = "alt+z"\n')


# For a worker joined to a coordinator that gives it a Claude login: its reserve would read this account's own.
NO_RESERVE = '\n[plugins.claude-proxy]\nenabled = false\n'


def logs(*paths):
    """The ends of `paths`, for a failure to say what those processes did."""
    return ''.join(f'\n--- {path}\n' + (Path(path).read_text(errors='replace')[-4000:] if Path(path).exists()
                                          else 'no such file') for path in paths)


def tmux_table(socket):
    """The config lines that have the worker serve the tmux server at `socket`."""
    return f'[plugins.terminal-tmux]\nsocket = {json.dumps(str(socket))}\n'


def sandbox_projects(env, projects):
    """Lists sandbox projects in the worker's state, as `vendetta sandbox
    project add` would: `projects` maps each name to its repository."""
    directory = Path(env['XDG_STATE_HOME']) / 'vendetta' / 'sandboxes'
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
    text = (Path(env['XDG_STATE_HOME']) / 'vendetta/tmux/vendetta.conf').read_text()
    if config is not None:
        text = re.sub(r'"--config" "[^"]*"', f'"--config" "{config}"', text)
    return text


def serves(config, name):
    table = tomllib.loads(Path(config).read_text()).get('plugins', {}).get(name)
    return table is not None and table.get('enabled', True)


def serves_tmux(config):
    return serves(config, 'terminal-tmux')


def wait_for_terminal(env, process, log, kind='tmux'):
    path = terminal_socket(env, kind)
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
            raise AssertionError(f'The owned {kind} terminal did not start:\n'
                                 + open(log, errors='replace').read()[-4000:])
        time.sleep(0.05)


@contextlib.contextmanager
def tmux_terminal(binary, socket, env, directory):
    """A worker that serves only the tmux terminal, for tests about tmux alone."""
    config = Path(directory) / 'worker.toml'
    config.write_text(tmux_table(socket) + TMUX_KEYS)
    with worker(binary, socket, config, env, Path(directory) / 'worker.log') as process:
        yield process


def own_data(env):
    """Gives `env` an XDG_DATA_HOME of the test's own, in its state, unless
    it has one apart from the owner's: the worker makes the Master's folder and
    each chat's there (`vendetta_protocol::data_directory`). Changes `env` in
    place, so what the test launches with it after agrees. Returns the
    Vendetta data directory."""
    owner = os.environ.get('XDG_DATA_HOME') or str(Path.home() / '.local/share')
    if not env.get('XDG_DATA_HOME') or Path(env['XDG_DATA_HOME']).resolve() == Path(owner).resolve():
        env['XDG_DATA_HOME'] = str(Path(env['XDG_STATE_HOME']) / 'data')
        # Rootless Podman keeps its images and containers in XDG_DATA_HOME:
        # the owner's store, as before, so the test's runtime calls and the
        # worker's see the same containers.
        containers = Path(env['XDG_DATA_HOME']) / 'containers'
        if not containers.exists() and not containers.is_symlink():
            containers.parent.mkdir(parents=True, exist_ok=True)
            containers.symlink_to(Path(owner) / 'containers', target_is_directory=True)
    return Path(env['XDG_DATA_HOME']) / 'vendetta'


def master_directory(env, make=False):
    """The Master's folder for `env`'s data, its cwd (in session Chats). With
    `make`, made, as the worker does when it starts the Master, for a test
    that places its Master itself."""
    folder = own_data(env) / 'master'
    if make:
        folder.mkdir(parents=True, exist_ok=True)
    return folder


def chats_directory(env):
    """Where the worker makes each chat's folder for `env`'s data."""
    return own_data(env) / 'chats'


# The project and tmux session that hold the Master and every chat.
CHATS = 'Chats'


GIT_QUIET = {'GIT_CONFIG_NOSYSTEM': '1', 'GIT_CONFIG_GLOBAL': '/dev/null'}


def git(folder, *args):
    """git in `folder`, with no system or user config but a name to commit as."""
    return subprocess.run(['git', '-c', 'init.defaultBranch=main', '-c', 'user.name=Test', '-c',
                           'user.email=test@example.invalid', '-c', 'commit.gpgsign=false', *args],
                          cwd=folder, env={**git_env.clean(), **GIT_QUIET}, check=True,
                          capture_output=True, text=True)


def git_repo(folder):
    """A repository at `folder` with no remote, on `main`, one commit in: its
    project file is read from `main` (docs/dev/projects.md)."""
    Path(folder).mkdir(parents=True, exist_ok=True)
    git(folder, 'init', '-q')
    git(folder, 'commit', '-q', '--allow-empty', '-m', 'start')
    return Path(folder)


class Committed:
    """A repository's `vendetta.toml` whose every write is committed on its
    `main`, where the worker reads it, as a pushed edit would be."""

    def __init__(self, folder, name='vendetta.toml'):
        self.folder, self.name = Path(folder), name
        self.path = self.folder / name

    def __truediv__(self, other):
        return self.path / other

    def read_text(self):
        return self.path.read_text()

    def exists(self):
        return self.path.exists()

    def write_text(self, text):
        self.path.write_text(text)
        git(self.folder, 'add', '--', self.name)
        git(self.folder, 'commit', '-q', '--allow-empty', '-m', 'project file')

    def unlink(self):
        git(self.folder, 'rm', '-q', '--', self.name)
        git(self.folder, 'commit', '-q', '-m', 'no project file')


def master_start(command=None):
    """`[master.start]` config lines, which turn the Master on: started with
    `command`, else the default harness's launcher. A test that places its
    Master itself, in session Chats and `master_directory`, needs it too."""
    if command is None:
        return '[master.start]\n'
    return f'[master.start]\ncommand = {json.dumps([str(part) for part in command])}\n'


def own_harness_home(env):
    """Keeps the harnesses' tools folders of the worker `env` starts in the check's own home
    (`VENDETTA_TEST_HARNESS_HOME`, tests/fixtures/own_folders.py), whatever filter built `env`:
    a worker without it registers in the user's own configs. Changes `env` in place."""
    if not env.get('VENDETTA_TEST_HARNESS_HOME'):
        home = os.environ.get('VENDETTA_TEST_HARNESS_HOME')
        assert home, 'Run the check through tests/slot --integration: it gives the harnesses a home of their own'
        env['VENDETTA_TEST_HARNESS_HOME'] = home


def own_systemd_creds(env, config):
    """No owned worker reaches the real `systemd-creds` (a polkit password dialog on the owner's
    desktop): a guard first on `env`'s PATH unless one already is (tests/fixtures/own_folders.py).
    Returns the guard folder this made, or None."""
    import sys
    folder = str(Path(__file__).resolve().parent / 'fixtures')
    if folder not in sys.path:
        sys.path.append(folder)
    from fixtures import own_folders
    found = shutil.which('systemd-creds', path=env.get('PATH'))
    made = None
    if not (found and Path(found).parent.name.startswith('vt-g-')):
        made = own_folders.guard(env)
    return made


def guarded(env):
    """`env` for a coordinator (or any worker a test starts itself) with the systemd-creds guard first
    on its PATH, so a direct run never reaches the real one (a polkit password dialog on the owner's
    desktop). The guard folder goes when this process ends. Returns a copy."""
    import atexit
    import sys
    folder = str(Path(__file__).resolve().parent / 'fixtures')
    if folder not in sys.path:
        sys.path.append(folder)
    from fixtures import own_folders
    env = dict(env)
    found = shutil.which('systemd-creds', path=env.get('PATH'))
    if not (found and Path(found).parent.name.startswith('vt-g-')):
        atexit.register(shutil.rmtree, own_folders.guard(env), ignore_errors=True)
    return env


@contextlib.contextmanager
def worker(binary, socket, config, env, log):
    own_data(env)
    own_harness_home(env)
    guard_folder = own_systemd_creds(env, config)
    if os.environ.get('VENDETTA_TEST_SCOPES') == '1' and not serves(config, 'scopes'):
        # Every owned worker with the scopes plugin on: the tests that launch agents
        # must pass with each agent moved into a scope as well as without.
        Path(config).write_text(Path(config).read_text() + '\n[plugins.scopes]\n')
    if serves(config, 'shortcuts'):
        # Its binds would take the owner's keys on the real desktop.
        table = tomllib.loads(Path(config).read_text())['plugins']['shortcuts']
        command = ' '.join(table.get('command', []))
        assert table.get('platform') == 'macos' \
            or env.get('HYPRLAND_INSTANCE_SIGNATURE') != os.environ.get('HYPRLAND_INSTANCE_SIGNATURE') \
            or 'HYPRLAND_INSTANCE_SIGNATURE=' in command, 'Give the shortcuts plugin a stand-in Hyprland'
    if serves(config, 'terminal-kitty'):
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
            wait_for_terminal(env, process, log)
        yield process
    finally:
        # With its state removed already, as tests do before their exit stops it, a stop
        # cannot reach it: the owned process itself is stopped, as it is when one does not.
        state = env.get('XDG_STATE_HOME')
        if state is None or Path(state).exists():
            subprocess.run([*notify, 'stop'], env=env, capture_output=True, timeout=45)
        elif process.poll() is None:
            process.terminate()
        try:
            process.wait(timeout=30)
        except subprocess.TimeoutExpired:
            process.kill()
            process.wait()
        if guard_folder is not None:
            shutil.rmtree(guard_folder, ignore_errors=True)



_NO_TERMINAL = r'''
import json, sys
sys.path.insert(0, sys.argv[1])
import owned_worker
env, method, params, process_key = json.loads(sys.argv[2]), sys.argv[3], json.loads(sys.argv[4]), sys.argv[5]
control = owned_worker.Control(env, "no-terminal")
if process_key:
    params["id"] = next(agent["id"] for agent in control.call("list_agents")["agents"]
                        if agent["process_key"] == process_key)
print(json.dumps(control.receive(control.send(method, params))))
'''


def call_without_terminal(env, method, params=None, process_key=''):
    """`method`'s reply frame to a caller with no terminal and no agent above
    it, as a detached script is: neither an agent nor the owner. With
    `process_key`, `params["id"]` is that agent's handle on its connection."""
    import sys
    done = subprocess.run([sys.executable, '-c', _NO_TERMINAL, str(Path(__file__).resolve().parent),
                           json.dumps(env), method, json.dumps(params or {}), process_key],
                          env=env, capture_output=True, text=True, timeout=60,
                          stdin=subprocess.DEVNULL, start_new_session=True)
    assert done.returncode == 0, done
    return json.loads(done.stdout)


class Client:
    """A tmux client attached to `session` of the owned server at `socket` from
    a pseudo-terminal this test holds, as the owner's terminal is: the worker
    takes a chooser or shell in a window it shows as the owner's, and none in a
    window nobody shows. `drain()` reads what tmux drew; `close()` detaches it."""

    def __init__(self, socket, session, env, width=160, height=44, tmux='tmux'):
        import fcntl
        import pty
        import struct
        import termios
        self.master, self.slave = pty.openpty()
        os.set_blocking(self.master, False)
        fcntl.ioctl(self.slave, termios.TIOCSWINSZ, struct.pack('HHHH', height, width, 0, 0))
        slave = self.slave

        def controlling_terminal():
            os.setsid()
            fcntl.ioctl(slave, termios.TIOCSCTTY, 0)
        self.tmux = [tmux, '-S', str(socket)]
        self.env = env
        self.process = subprocess.Popen([*self.tmux, 'attach-session', '-t', session],
                                        stdin=slave, stdout=slave, stderr=slave, env=env,
                                        preexec_fn=controlling_terminal)
        self.name = os.ttyname(slave)
        self.screen = bytearray()
        deadline = time.time() + 15
        while self.name not in self.clients():
            self.drain()
            if self.process.poll() is not None or time.time() > deadline:
                raise AssertionError(f'The test client did not attach to {session}')
            time.sleep(0.05)

    def clients(self):
        return subprocess.run([*self.tmux, 'list-clients', '-F', '#{client_name}'], env=self.env,
                              capture_output=True, text=True).stdout.splitlines()

    def drain(self):
        while select.select([self.master], [], [], 0)[0]:
            try:
                chunk = os.read(self.master, 65536)
            except OSError:
                return
            if not chunk:
                return
            self.screen.extend(chunk)
            del self.screen[:-262144]

    def close(self):
        if self.process.poll() is None:
            subprocess.run([*self.tmux, 'detach-client', '-t', self.name], env=self.env, capture_output=True)
            deadline = time.time() + 5
            while self.process.poll() is None:
                # macOS ends no process whose terminal still has output to read.
                self.drain()
                if time.time() > deadline:
                    self.process.kill()
                time.sleep(0.05)
        for fd in (self.master, self.slave):
            with contextlib.suppress(OSError):
                os.close(fd)

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.close()


def attach(socket, session, env, **options):
    """A [`Client`] attached to `session`, detached again when the block ends."""
    return Client(socket, session, env, **options)


class Control:
    """A client of the owned worker's control socket, as `vendetta agent`, the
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
        handles, as a new `vendetta agent` command's would be."""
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

    def frame(self, method, params=None, timeout=10):
        """The answer's frame; a worker just started is asked again, as Vendetta's own client does."""
        deadline = time.monotonic() + timeout
        while True:
            frame = self.receive(self.send(method, params), timeout)
            if not str(frame.get('error')).startswith('worker_starting:') or time.monotonic() > deadline:
                return frame
            time.sleep(.05)

    def call(self, method, params=None, *, error=False, timeout=60):
        """The method's result; with `error`, assert it fails and return its message."""
        frame = self.frame(method, params, timeout)
        if error:
            assert frame.get('error') is not None, frame
            return frame['error']
        assert frame.get('error') is None, frame
        return frame['result']

    def close(self):
        self.socket.close()


@contextlib.contextmanager
def holder(binary, root, coordinator_env, url, tables, env):
    """An owned worker, `holder`, joined to the coordinator with `tables`: the computer
    that serves the fleet's proxies. Yields its control socket and config."""
    root = Path(root)
    root.mkdir(parents=True, exist_ok=True)
    tmux, config = str(root / 'tmux.sock'), root / 'worker.toml'
    config.write_text(tmux_table(tmux) + tables)
    with worker(binary, tmux, config, env, root / 'worker.log'):
        invited = subprocess.run([str(binary), 'coordinator', 'invite'], env=coordinator_env,
                                 capture_output=True, text=True, check=True, timeout=30)
        subprocess.run([str(binary), '--config', str(config), 'coordinator', 'join', url, invited.stdout.strip(),
                        '--name', 'holder'], env=env, capture_output=True, check=True, timeout=60)
        yield Control(env, 'holder'), config
