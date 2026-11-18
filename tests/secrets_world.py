"""An owned worker with the stand-in password manager (tests/stand_in_secrets.py)
and stand-in agents, for the secrets tests.

`World` owns a temporary state, runtime, and config, starts and restarts the
worker, and calls it as the owner (this test's own terminal), as a script (no
terminal, no agent), or as an agent. `Agent` is a Codex stand-in outside
every tmux server, on a pseudo-terminal of its own, in a git project; it runs
each command the test gives it as its own child, as an agent's shell does,
several at once, so `vendetta secret` and the control socket see an agent.

What core has not built yet is pending, never passed: a method the worker
does not know (`Unknown tool`) or a `vendetta secret` subcommand the CLI does
not have raises `Pending`, and `sections()` prints `PENDING` for that check and
goes on. No value is printed: a failure names fixtures by `VAULT/TITLE/FIELD`.
"""
import contextlib
import hashlib
import json
import os
from pathlib import Path
import shutil
import signal
import subprocess
import sys
import tempfile
import traceback

sys.path.insert(0, str(Path(__file__).resolve().parent))
import owned_worker  # noqa: E402
import stand_in_secrets as fake  # noqa: E402
from fixtures import build, waiting  # noqa: E402

BINARY = build.BIN / 'vendetta'
# What a CLI without a subcommand yet says.
MISSING_CLI = ("unrecognized subcommand 'secret'", "unrecognized subcommand 'exec'",
               "unrecognized subcommand 'save'", "unrecognized subcommand 'request'",
               "unrecognized subcommand 'confirm'", "unrecognized subcommand 'decide'",
               "unrecognized subcommand 'requests'", "unrecognized subcommand 'grants'",
               "unrecognized subcommand 'revoke'", "unrecognized subcommand 'audit'",
               "unrecognized subcommand 'search'", "unrecognized subcommand 'status'",
               # A method the worker declares but does not serve yet, as the CLI reports it.
               'is not served yet')


class Pending(Exception):
    """Core has not built what a check needs yet."""


def sha(text):
    return hashlib.sha256(text.encode() if isinstance(text, str) else text).hexdigest()


def missing(error):
    """The worker does not serve the method yet."""
    return isinstance(error, str) and (error.startswith('Unknown tool:') or 'is not served yet' in error)


def wait(predicate, message, timeout=30, every=.05):
    return waiting.wait(predicate, message, timeout, every=every)


# A Codex stand-in outside every tmux server, on its own pty. It runs each
# command dropped in its folder as `run-ID.json` as its own child, several at
# once, and writes `done-ID.json`; `session` names a new conversation. It ends
# when its folder or the test that started it is gone.
LAUNCHER = r'''
import ctypes, json, os, pathlib, pty, select, subprocess, sys, threading, time
state, ready, folder, session, test = sys.argv[1:]
folder = pathlib.Path(folder)
def started(pid):
    return pathlib.Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)[1].split()[19]
test_start = started(test)
def orphaned():
    try:
        return not folder.is_dir() or started(test) != test_start
    except (OSError, IndexError):
        return True
if os.fork():
    os._exit(0)
os.setsid()
pid, master = pty.fork()
if pid == 0:
    ctypes.CDLL(None).prctl(15, b"codex", 0, 0, 0)
    me = os.getpid()
    start = pathlib.Path(f"/proc/{me}/stat").read_text().rsplit(")", 1)[1].split()[19]
    def record(session):
        hook = dict(provider="codex", pid=me, process_start=start, session_id=session or None,
                    state="running", detail="Working", updated_ms=int(time.time() * 1000))
        path = pathlib.Path(state) / (str(me) + ".json")
        path.with_suffix(".tmp").write_text(json.dumps(hook))
        path.with_suffix(".tmp").replace(path)
    record(session)
    pathlib.Path(ready).write_text(str(me))
    def run(name, command):
        env = {**os.environ, **command.get("env", {})}
        try:
            done = subprocess.run(command["argv"], input=command.get("stdin", "").encode(),
                                  capture_output=True, timeout=command.get("timeout", 120), env=env,
                                  cwd=command.get("cwd"))
            result = dict(code=done.returncode, stdout=done.stdout.decode("utf-8", "replace"),
                          stderr=done.stderr.decode("utf-8", "replace"))
        except subprocess.TimeoutExpired:
            result = dict(code=None, stdout="", stderr="timed out")
        out = folder / (name + ".tmp")
        out.write_text(json.dumps(result))
        out.replace(folder / ("done-" + name + ".json"))
    while True:
        if orphaned():
            os.killpg(0, 9)
        renamed = folder / "session"
        if renamed.exists():
            record(renamed.read_text())
            renamed.unlink()
        for path in sorted(folder.glob("run-*.json")):
            command = json.loads(path.read_text())
            path.unlink()
            threading.Thread(target=run, args=(path.stem[4:], command), daemon=True).start()
        time.sleep(.03)
while True:
    try:
        if select.select([master], [], [], 1)[0] and not os.read(master, 4096):
            break
    except OSError:
        break
'''

# One control-socket call, run by an agent as its child: prints the reply frame.
CALL = r'''
import json, socket, sys
path, method, params = sys.argv[1], sys.argv[2], json.loads(sys.argv[3])
connection = socket.socket(socket.AF_UNIX)
connection.connect(path)
stream = connection.makefile("rb")
for ident, (name, args) in enumerate((("hello", {"plugin": "secrets-test-agent", "protocol": 1}),
                                      (method, params)), 1):
    connection.sendall((json.dumps({"type": "request", "id": ident, "method": name,
                                    "params": args}) + "\n").encode())
    while True:
        frame = json.loads(stream.readline())
        if frame.get("type") == "response" and frame.get("id") == ident:
            break
print(json.dumps(frame))
'''


class Agent:
    def __init__(self, world, name, project, session=None):
        self.world, self.name = world, name
        self.project = world.root / 'projects' / project
        (self.project / '.git').mkdir(parents=True, exist_ok=True)
        self.folder = world.root / 'agents' / name
        self.folder.mkdir(parents=True)
        ready = self.folder / 'ready'
        launcher = world.root / 'agents' / 'launcher.py'
        launcher.write_text(LAUNCHER)
        subprocess.run([sys.executable, str(launcher), str(world.hooks), str(ready), str(self.folder),
                        session if session is not None else f'{name}-{world.root.name}', str(os.getpid())],
                       cwd=self.project, env=world.env, check=True, timeout=10)
        self.pid = int(wait(lambda: ready.exists() and ready.read_text(), f'agent {name} did not start'))
        self.started = start_time(self.pid)
        self.counter = 0

    def listed(self):
        return wait(lambda: next((agent for agent in self.world.owner('list_agents')['agents']
                                  if agent['pid'] == self.pid), None),
                    f'the worker did not list agent {self.name}', timeout=30)

    @property
    def key(self):
        return self.listed()['conversation_key']

    def start(self, argv, stdin='', env=None, timeout=120):
        """Runs `argv` as this agent's child without waiting: `finish()` takes it."""
        self.counter += 1
        ident = f'{self.counter:04d}'
        temporary = self.folder / f'run.{ident}.tmp'
        temporary.write_text(json.dumps({'argv': [str(part) for part in argv], 'stdin': stdin,
                                         'env': env or {}, 'timeout': timeout,
                                         'cwd': str(self.project)}))
        temporary.replace(self.folder / f'run-{ident}.json')
        return ident

    def finish(self, ident, timeout=150):
        done = self.folder / f'done-{ident}.json'
        wait(done.exists, f'agent {self.name} did not finish command {ident}', timeout=timeout)
        result = json.loads(done.read_text())
        done.unlink()
        return result

    def run(self, argv, stdin='', env=None, timeout=120):
        return self.finish(self.start(argv, stdin, env, timeout), timeout + 30)

    def cli(self, *arguments, stdin='', env=None, timeout=120):
        """`vendetta secret ARGUMENTS` as this agent; `Pending` when the CLI lacks it."""
        result = self.run([BINARY, 'secret', *arguments], stdin, env, timeout)
        if any(text in result['stderr'] for text in MISSING_CLI):
            raise Pending(f'vendetta secret {arguments[0]}')
        return result

    def send(self, method, params=None, timeout=120):
        """Starts a control call as this agent; `receive()` takes its frame."""
        return self.start([sys.executable, '-c', CALL, owned_worker.control_socket(self.world.env), method,
                           json.dumps(params or {})], timeout=timeout)

    def receive(self, ident, timeout=150):
        result = self.finish(ident, timeout)
        assert result['code'] == 0, self.world.redact(result)
        frame = json.loads(result['stdout'])
        if missing(frame.get('error')):
            raise Pending(frame['error'])
        return frame

    def call(self, method, params=None, *, error=False, timeout=120):
        """The method's result as this agent; with `error`, its error."""
        frame = self.receive(self.send(method, params, timeout), timeout + 30)
        if error:
            assert frame.get('error') is not None, self.world.redact(frame)
            return frame['error']
        assert frame.get('error') is None, self.world.redact(frame)
        return frame['result']

    def new_conversation(self, session):
        """The provider names a new conversation in the same process, as `/clear` does."""
        (self.folder / 'session').write_text(session)
        wait(lambda: not (self.folder / 'session').exists(), 'the agent did not take its new session')

    def processes(self, text):
        """This agent's live descendants whose command line holds `text`."""
        return owned(self.pid, text, self.world.root / 'state')

    def stop(self):
        """Kills the agent and everything it started, and nothing else: a
        pid that now names another process is left alone."""
        if start_time(self.pid) != self.started:
            return
        for pid in [*descendants(self.pid), self.pid]:
            with contextlib.suppress(ProcessLookupError):
                os.kill(pid, signal.SIGKILL)
        with contextlib.suppress(ProcessLookupError, PermissionError):
            os.killpg(self.pid, signal.SIGKILL)


def start_time(pid):
    """A process's start time, which tells it from a later one with its pid."""
    try:
        return Path(f'/proc/{pid}/stat').read_text().rsplit(')', 1)[1].split()[19]
    except (OSError, IndexError):
        return None


def descendants(root):
    """Every live process below `root`, by parent links."""
    children = {}
    for entry in Path('/proc').iterdir():
        if entry.name.isdigit():
            try:
                parent = int(entry.joinpath('stat').read_text().rsplit(')', 1)[1].split()[1])
            except (OSError, IndexError, ValueError):
                continue
            children.setdefault(parent, []).append(int(entry.name))
    found, queue = [], list(children.get(root, []))
    while queue:
        pid = queue.pop()
        found.append(pid)
        queue.extend(children.get(pid, []))
    return found


def owned(root, text, state):
    """The processes below `root` whose command line holds `text` and whose
    environment names XDG_STATE_HOME `state`: only what this test started,
    never the owner's own processes, which a test must never signal. A process
    whose environment cannot be read (not dumpable, as `vendetta secret exec`
    makes itself) goes by its nearest ancestor below `root` whose can."""
    below = set(descendants(root)) | {root}
    wanted = f'XDG_STATE_HOME={state}'.encode()

    def ours(pid):
        while pid in below:
            try:
                return wanted in Path(f'/proc/{pid}/environ').read_bytes().split(b'\0')
            except PermissionError:
                pid = parent(pid)
            except OSError:
                return False
        return False

    found = []
    for pid in below - {root}:
        try:
            if text.encode() in Path(f'/proc/{pid}/cmdline').read_bytes() and ours(pid):
                found.append(pid)
        except OSError:
            pass
    return found


def parent(pid):
    """A process's parent, or 0 once it is gone."""
    try:
        return int(Path(f'/proc/{pid}/stat').read_text().rsplit(')', 1)[1].split()[1])
    except (OSError, IndexError, ValueError):
        return 0


# A plugin the test drives: for each `ask-NAME.json` ({method, params}) in its
# folder it makes that call on a connection of its own, as the plugin, and
# writes `answer-NAME.json`: the reply frame, each value replaced by its
# SHA-256 and length, so no value reaches a file.
PLUGIN = r"""
import hashlib, json, os, pathlib, socket, sys, threading, time
folder, name = pathlib.Path(sys.argv[1]), sys.argv[2]
threading.Thread(target=lambda: (sys.stdin.read(), os._exit(0)), daemon=True).start()
def ask(method, params):
    connection = socket.socket(socket.AF_UNIX)
    connection.connect(os.environ["VENDETTA_CONTROL_SOCKET"])
    stream = connection.makefile("rb")
    for ident, (called, args) in enumerate((("hello", {"plugin": name, "protocol": 1}),
                                            (method, params)), 1):
        connection.sendall((json.dumps({"type": "request", "id": ident, "method": called,
                                        "params": args}) + "\n").encode())
        while True:
            frame = json.loads(stream.readline())
            if frame.get("type") == "response" and frame.get("id") == ident:
                break
    connection.close()
    return frame
def hide(entry):
    if isinstance(entry, dict) and isinstance(entry.get("value"), str):
        value = entry.pop("value").encode()
        entry["sha256"], entry["bytes"] = hashlib.sha256(value).hexdigest(), len(value)
def answer(path):
    question = json.loads(path.read_text())
    frame = ask(question["method"], question["params"])
    result = frame.get("result")
    hide(result)
    for entry in (result.get("values") or []) if isinstance(result, dict) else []:
        hide(entry)
    out = folder / ("answer-" + path.name[2:] + ".tmp")
    out.write_text(json.dumps(frame))
    out.replace(folder / ("answer-" + path.name[2:]))
(folder / "ready").write_text(str(os.getpid()))
while True:
    for path in sorted(folder.glob("ask-*.json")):
        taken = folder / ("q-" + path.name[4:])
        path.replace(taken)
        threading.Thread(target=answer, args=(taken,), daemon=True).start()
    time.sleep(.03)
"""


class PluginCaller:
    """A supervised plugin named `name` that makes the calls the test asks of it."""

    def __init__(self, world, name):
        self.world, self.name = world, name
        self.folder = world.root / 'plugins' / name
        self.folder.mkdir(parents=True)
        self.script = world.root / 'plugins' / f'{name}.py'
        self.script.write_text(PLUGIN)
        self.counter = 0

    def table(self, extra='', hooks=None, **references):
        """Its config table: `KEY = { secret = REF }` for each of `references`,
        and with `hooks` one at `hooks.deploy.secret`, as webhooks' are."""
        lines = [f'\n[plugins.{self.name}]',
                 f'command = {json.dumps([sys.executable, str(self.script), str(self.folder), self.name])}']
        lines += [f'{key} = {{ secret = {json.dumps(reference)} }}' for key, reference in references.items()]
        if hooks:
            lines.append(f'hooks = {{ deploy = {{ secret = {{ secret = {json.dumps(hooks)} }} }} }}')
        return '\n'.join(lines) + '\n' + extra

    def pid(self):
        path = self.folder / 'ready'
        return int(path.read_text()) if path.exists() else None

    def wait_started(self, after=None):
        return wait(lambda: self.pid() not in (None, after) and self.pid() in self.world.plugins(str(self.script))
                    and self.pid(), f'plugin {self.name} did not start', timeout=60)

    def call(self, method, params=None, timeout=60):
        """The reply frame, values hashed; `Pending` for a method the worker lacks."""
        self.counter += 1
        name = f'{self.counter:04d}'
        temporary = self.folder / f'{name}.tmp'
        temporary.write_text(json.dumps({'method': method, 'params': params or {}}))
        temporary.replace(self.folder / f'ask-{name}.json')
        answer = self.folder / f'answer-{name}.json'
        wait(answer.exists, f'plugin {self.name} did not answer {method}', timeout=timeout)
        frame = json.loads(answer.read_text())
        if missing(frame.get('error')):
            raise Pending(frame['error'])
        return frame

    def config(self, reference, wait_ms=None, timeout=60):
        """`secret_config` as this plugin: `{sha256, bytes}` or `{error}`."""
        params = {'reference': reference}
        if wait_ms is not None:
            params['wait_ms'] = wait_ms
        frame = self.call('secret_config', params, timeout)
        if frame.get('error') is not None:
            return {'error': frame['error']}
        return {key: frame['result'][key] for key in ('sha256', 'bytes')}


class World:
    def __init__(self, name, config='', pending_allowed=None):
        """`pending_allowed` names what a whole test waits for, such as phase
        2's CLI: until it lands, its pending checks pass; remove it then."""
        self.pending_allowed = pending_allowed
        self.root = Path(tempfile.mkdtemp(prefix=f'vendetta-{name}-'))
        for folder in ('state', 'run', 'config'):
            (self.root / folder).mkdir(mode=0o700)
        self.hooks = self.root / 'state' / 'vendetta'
        self.hooks.mkdir(mode=0o700)
        self.vault = self.root / 'vault'
        self.vault.mkdir()
        self.config = self.root / 'config.toml'
        self.log = self.root / 'worker.log'
        # No session bus and no Proton Pass settings: nothing here can reach
        # the owner's password manager, whatever starts.
        self.env = {key: value for key, value in os.environ.items()
                    if not key.startswith(('TMUX', 'VENDETTA', 'PROTON_PASS'))
                    and key != 'DBUS_SESSION_BUS_ADDRESS' and not key.lower().endswith('_proxy')}
        self.env.update(XDG_STATE_HOME=str(self.root / 'state'), XDG_RUNTIME_DIR=str(self.root / 'run'),
                        XDG_CONFIG_HOME=str(self.root / 'config'), VENDETTA_CONFIG=str(self.config))
        self.write_config(config)
        self.stack = contextlib.ExitStack()
        self.control = None
        self.worker = None
        self.agents = []
        self.started = False
        # Grants `reset()` leaves, such as one a check waits to see end.
        self.keep = set()
        self.passed, self.pending, self.failed = [], [], []

    @property
    def state(self):
        return self.root / 'state' / 'vendetta'

    def write_config(self, extra=''):
        """The stand-in's table, `[harnesses]`, then `extra`."""
        self.config.write_text('[harnesses]\ndefault = "codex"\n' + fake.table(self.vault) + extra)

    def start(self, trust=None):
        """Starts the worker and waits for the stand-in. The first start
        confirms what the config holds (the owner trusting the stand-in, as
        any provider but the shipped Proton Pass plugin needs); `trust`
        decides for later ones."""
        assert BINARY.exists(), f'Build first: {build.BUILD}'
        (self.vault / 'ready').unlink(missing_ok=True)
        self.worker = self.stack.enter_context(owned_worker.worker(BINARY, self.root / 'tmux.sock', self.config,
                                                                   self.env, self.log))
        self.control = owned_worker.Control(self.env, 'secrets-test-owner')
        if not (self.vault / 'hold').exists():
            wait(lambda: (self.vault / 'ready').exists(),
                 lambda: f'The stand-in provider did not start:\n{self.log.read_text()[-3000:]}')
            if (not self.started) if trust is None else trust:
                with contextlib.suppress(Pending):
                    self.trust()
        services = [service['name'] for service in self.owner('services')['services']]
        assert 'secrets-pass' not in services, 'a real Proton Pass provider runs in a test'
        self.started = True

    def trust(self, scheme=fake.SCHEME):
        """Confirms what waits, once the provider of `scheme` is among it or
        trusted already."""
        def view():
            current = self.owner('secret_policy')
            pending = current.get('config_pending') or {}
            claims = [claim['scheme'] for claim in pending.get('providers', [])]
            served = [provider['scheme'] for provider in self.owner('secret_status')['providers']]
            return current if scheme in claims or (scheme in served and scheme not in claims) else None
        pending = wait(view, f'the provider of {scheme} never showed', timeout=20).get('config_pending')
        if pending:
            self.owner('secret_policy_confirm', {'hash': pending['hash']})

    def stop(self):
        if self.control:
            self.control.close()
            self.control = None
        self.stack.close()
        self.stack = contextlib.ExitStack()
        self.worker = None

    def restart(self):
        self.stop()
        self.start()

    def close(self):
        for agent in self.agents:
            agent.stop()
        self.stop()
        if os.environ.get('SECRETS_KEEP'):
            print('kept', self.root)
        else:
            shutil.rmtree(self.root, ignore_errors=True)

    def plugins(self, text):
        """The owned worker's live descendants whose command line holds
        `text`, such as its plugins: the only processes this test signals."""
        return owned(self.worker.pid, text, self.root / 'state') if self.worker else []

    def agent(self, name, project, session=None):
        agent = Agent(self, name, project, session)
        self.agents.append(agent)
        agent.listed()
        return agent

    def owner(self, method, params=None, *, error=False, timeout=120):
        """`method` as the owner, from this test's own terminal."""
        frame = self.control.receive(self.control.send(method, params), timeout)
        if missing(frame.get('error')):
            raise Pending(frame['error'])
        if error:
            assert frame.get('error') is not None, self.redact(frame)
            return frame['error']
        assert frame.get('error') is None, self.redact(frame)
        return frame['result']

    def script(self, method, params=None):
        """`method`'s reply frame to a caller with no terminal and no agent: neither."""
        frame = owned_worker.call_without_terminal(self.env, method, params)
        if missing(frame.get('error')):
            raise Pending(frame['error'])
        return frame

    def cli(self, *arguments, stdin=None, timeout=120):
        """`vendetta secret ARGUMENTS` from the owner's terminal."""
        done = subprocess.run([str(BINARY), 'secret', *arguments], env=self.env, input=stdin,
                              capture_output=True, text=True, timeout=timeout)
        if any(text in done.stderr for text in MISSING_CLI):
            raise Pending(f'vendetta secret {arguments[0]}')
        return done

    def require(self, subcommand, method=None):
        """`Pending` unless the CLI has `vendetta secret SUBCOMMAND` and the worker serves
        `method`, probed with no arguments (refused, so nothing happens)."""
        self.cli(subcommand, '--help')
        if method:
            self.owner(method, {}, error=True)

    def policy(self, **policy):
        """Replaces the apps' part of the policy (`secret_policy_set`)."""
        self.owner('secret_policy_set', {'policy': policy})

    def reset(self):
        """No grants, no app policy, no open requests: each check starts clean."""
        self.policy()
        for grant in self.owner('secret_grants')['grants']:
            if grant['id'] not in self.keep:
                self.owner('secret_revoke', {'grant': grant['id']})
        for request in self.owner('secret_requests')['requests']:
            self.owner('secret_decide', {'request': request['id'], 'allow': False})
        fake.set_state(self.vault, 'ready')

    def grants(self, agent=None):
        """The grants the owner, or `agent`, lists, less those kept."""
        listed = (agent.call('secret_grants') if agent else self.owner('secret_grants'))['grants']
        return [grant for grant in listed if grant['id'] not in self.keep]

    def audit(self, limit=200):
        return self.owner('secret_audit', {'limit': limit})['entries']

    def requests(self):
        return self.owner('secret_requests')['requests']

    def request_of(self, agent):
        """The open request `agent` made, once the worker lists it."""
        key = agent.key
        return wait(lambda: next((request for request in self.requests()
                                  if request['requester'].get('conversation_key') == key), None),
                    f'no request from {agent.name}', timeout=30)

    def redact(self, text, extra=None):
        """`text` with every fixture value named by its label, for a message."""
        text = text if isinstance(text, str) else json.dumps(text)
        for label, secret in sorted({**fake.values(self.vault), **(extra or {})}.items(),
                                    key=lambda pair: -len(pair[1])):
            text = text.replace(secret, f'[{label}]').replace(json.dumps(secret)[1:-1], f'[{label}]')
        return text

    def leaks(self, extra=None):
        """Every fixture value found in the worker's state, runtime folder, or
        logs, or in the stand-in's call log, by label."""
        secrets = {**fake.values(self.vault), **(extra or {})}
        return fake.leaks([self.root / 'state', self.root / 'run', self.log, self.vault / 'calls.jsonl'],
                          secrets)

    def check(self, name, work):
        """Runs one check: `PASS`, `PENDING` when core lacks what it needs, or
        `FAIL` with the assertion, then goes on to the next."""
        try:
            work()
        except Pending as pending:
            self.pending.append(name)
            print(f'PENDING {name}: not built yet ({pending})')
        except Exception as error:  # noqa: BLE001 - every failure is reported, then the next check runs
            self.failed.append(name)
            print(f'FAIL {name}: {self.redact(str(error))}', file=sys.stderr)
            traceback.print_exc(limit=-3)
        else:
            self.passed.append(name)
            print(f'PASS {name}')

    def summary(self):
        """1 when a check failed, or when one is pending, unless
        SECRETS_ALLOW_PENDING=1 lets that through while core is built: a
        renamed method must not pass by turning a check pending."""
        print(f'{len(self.passed)} passed, {len(self.pending)} pending, {len(self.failed)} failed')
        if self.pending and self.pending_allowed:
            print(f'Pending allowed until {self.pending_allowed} lands')
        elif self.pending and os.environ.get('SECRETS_ALLOW_PENDING') != '1':
            print('Pending checks fail; SECRETS_ALLOW_PENDING=1 allows them while core is built', file=sys.stderr)
            return 1
        return 1 if self.failed else 0


def run(name, checks, config=''):
    """Starts a world, runs `checks(world)`, and exits with its result."""
    world = World(name, config)
    code = 1
    try:
        world.start()
        checks(world)
        code = world.summary()
    except AssertionError as error:
        print(f'FAIL {error}', file=sys.stderr)
        traceback.print_exc(limit=-3)
    finally:
        world.close()
    sys.exit(code)
