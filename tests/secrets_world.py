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
               "unrecognized subcommand 'search'", "unrecognized subcommand 'status'")


class Pending(Exception):
    """Core has not built what a check needs yet."""


def sha(text):
    return hashlib.sha256(text.encode() if isinstance(text, str) else text).hexdigest()


def missing(error):
    """The worker does not serve the method yet."""
    return isinstance(error, str) and error.startswith('Unknown tool:')


def wait(predicate, message, timeout=30, every=.05):
    return waiting.wait(predicate, message, timeout, every=every)


# A Codex stand-in outside every tmux server, on its own pty. It runs each
# command dropped in its folder as `run-ID.json` as its own child, several at
# once, and writes `done-ID.json`; `session` names a new conversation.
LAUNCHER = r'''
import ctypes, json, os, pathlib, pty, select, subprocess, sys, threading, time
state, ready, folder, session = sys.argv[1:]
folder = pathlib.Path(folder)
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
                        session if session is not None else f'{name}-{world.root.name}'],
                       cwd=self.project, env=world.env, check=True, timeout=10)
        self.pid = int(wait(lambda: ready.exists() and ready.read_text(), f'agent {name} did not start'))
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

    def stop(self):
        with contextlib.suppress(ProcessLookupError):
            os.kill(self.pid, signal.SIGKILL)


def pids(text):
    """Live processes whose command line holds `text`."""
    found = []
    for entry in Path('/proc').iterdir():
        if entry.name.isdigit():
            try:
                if text.encode() in (entry / 'cmdline').read_bytes():
                    found.append(int(entry.name))
            except OSError:
                pass
    return found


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
        return wait(lambda: self.pid() not in (None, after) and self.pid() in pids(str(self.script))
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
    def __init__(self, name, config=''):
        self.root = Path(tempfile.mkdtemp(prefix=f'vendetta-{name}-'))
        for folder in ('state', 'run', 'config'):
            (self.root / folder).mkdir(mode=0o700)
        self.hooks = self.root / 'state' / 'vendetta'
        self.hooks.mkdir(mode=0o700)
        self.vault = self.root / 'vault'
        self.vault.mkdir()
        self.config = self.root / 'config.toml'
        self.log = self.root / 'worker.log'
        self.env = {key: value for key, value in os.environ.items()
                    if not key.startswith(('TMUX', 'VENDETTA')) and not key.lower().endswith('_proxy')}
        self.env.update(XDG_STATE_HOME=str(self.root / 'state'), XDG_RUNTIME_DIR=str(self.root / 'run'),
                        XDG_CONFIG_HOME=str(self.root / 'config'), VENDETTA_CONFIG=str(self.config))
        self.write_config(config)
        self.stack = contextlib.ExitStack()
        self.control = None
        self.agents = []
        self.started = False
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
        self.stack.enter_context(owned_worker.worker(BINARY, self.root / 'tmux.sock', self.config, self.env,
                                                     self.log))
        self.control = owned_worker.Control(self.env, 'secrets-test-owner')
        if not (self.vault / 'hold').exists():
            wait(lambda: (self.vault / 'ready').exists(),
                 lambda: f'The stand-in provider did not start:\n{self.log.read_text()[-3000:]}')
            if (not self.started) if trust is None else trust:
                with contextlib.suppress(Pending):
                    self.trust()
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

    def require(self, subcommand):
        """`Pending` unless the CLI has `vendetta secret SUBCOMMAND`."""
        self.cli(subcommand, '--help')

    def policy(self, **policy):
        """Replaces the apps' part of the policy (`secret_policy_set`)."""
        self.owner('secret_policy_set', {'policy': policy})

    def reset(self):
        """No grants, no app policy, no open requests: each check starts clean."""
        self.policy()
        for grant in self.owner('secret_grants')['grants']:
            self.owner('secret_revoke', {'grant': grant['id']})
        for request in self.owner('secret_requests')['requests']:
            self.owner('secret_decide', {'request': request['id'], 'allow': False})
        fake.set_state(self.vault, 'ready')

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
        except AssertionError as error:
            self.failed.append(name)
            print(f'FAIL {name}: {error}', file=sys.stderr)
            traceback.print_exc(limit=-3)
        else:
            self.passed.append(name)
            print(f'PASS {name}')

    def summary(self):
        print(f'{len(self.passed)} passed, {len(self.pending)} pending, {len(self.failed)} failed')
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
