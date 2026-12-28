#!/usr/bin/env python3
"""Control harmless agents through an owned worker on an owned, isolated tmux server."""
import atexit
import fcntl
import json
import os
from pathlib import Path
import pty
import select
import shutil
import signal
import socket as sockets
import struct
import subprocess
import sys
import tempfile
import termios
import threading
import time
from fixtures import build  # noqa: E402

sys.path.insert(0, str(Path(__file__).resolve().parent))
import owned_worker  # noqa: E402

# An agent Vendetta launched with a profile runs tests with its own launch
# marker; fixture agents inheriting it would need a snapshot the test lacks.
os.environ.pop('VENDETTA_SESSION_PROFILE', None)

BOOT = Path('/proc/sys/kernel/random/boot_id').read_text().strip()


BINARY = build.BIN / 'vendetta'
PROVIDERS = ('codex', 'omp', 'claude', 'opencode', 'agy')
# Host launches keep each provider's own approvals: no YOLO flag or permission env.
DEFAULT_ARGS = {'codex': [], 'omp': [], 'claude': [], 'opencode': []}
YOLO = {'--dangerously-bypass-approvals-and-sandbox', '--dangerously-bypass-hook-trust', '--approval-mode=yolo', '--dangerously-skip-permissions'}

OBSERVED_SERVERS = {}
# Owned workers serving a test's tmux host, by its state directory.
TMUX_TERMINALS = {}
# Seconds a stop waits for the agent it signalled to exit.
CLOSE_EXIT = 2


def state_of(env):
    return Path(env['XDG_STATE_HOME']).resolve()


def ensure_tmux_terminal(socket, env, config=None):
    """Vendetta reaches tmux only through the host a worker supervises, and
    agents through that worker. Start an owned one serving `socket` for `env`'s
    state, with `config` (and the tmux table it needs), unless the test's own
    worker already answers."""
    state = env.get('XDG_STATE_HOME')
    assert state and Path(state).resolve() != (Path.home() / '.local/state').resolve(), \
        'Isolate XDG_STATE_HOME before starting Vendetta'
    text = Path(config).read_text() if config is not None else ''
    if state_of(env) in TMUX_TERMINALS:
        _, _, served, _, served_text, _ = TMUX_TERMINALS[state_of(env)]
        if served == socket and (config is None or served_text == text):
            return
        # One worker per state directory serves one tmux server and config.
        stop_tmux_terminal(env)
    else:
        with sockets.socket(sockets.AF_UNIX) as probe:
            try:
                probe.connect(str(owned_worker.terminal_socket(env)))
                return  # The test's own worker serves it.
            except OSError:
                pass
    directory = tempfile.mkdtemp(prefix='vt-th-')
    worker_config = Path(directory) / 'worker.toml'
    if config is not None and owned_worker.serves_tmux(config):
        worker_config.write_text(text)
    else:
        worker_config.write_text(text + '\n' + owned_worker.tmux_table(socket))
    host = owned_worker.worker(BINARY, socket, worker_config, env, Path(directory) / 'worker.log')
    host.__enter__()
    TMUX_TERMINALS[state_of(env)] = (host, directory, socket, env, text, config)


def stop_tmux_terminal(env):
    host, directory, *_ = TMUX_TERMINALS.pop(state_of(env), (None, None))
    if host is not None:
        host.__exit__(None, None, None)
        shutil.rmtree(directory, ignore_errors=True)


def yield_tmux_terminal(env):
    """Stop the owned tmux host of `env`'s state, for another worker of that
    state to serve tmux; returns the arguments that start it again."""
    entry = TMUX_TERMINALS.get(state_of(env))
    if entry is None:
        return None
    stop_tmux_terminal(env)
    return entry[2], entry[3], entry[5]


@atexit.register
def stop_tmux_terminals():
    for host, directory, *_ in TMUX_TERMINALS.values():
        host.__exit__(None, None, None)
        shutil.rmtree(directory, ignore_errors=True)
    TMUX_TERMINALS.clear()


def physical_tmux(receipt):
    """Resolve the exact native server identity before addressing its pane."""
    socket, pid, start, _boot = receipt['server_key'].rsplit(',', 3)
    assert process_start(pid) == start, 'Receipt names a replaced tmux server'
    return ['tmux', '-S', socket]


def cleanup_servers(socket, env):
    stop_tmux_terminal(env)
    observed = OBSERVED_SERVERS.pop(socket, set())
    panes = subprocess.run(['tmux', '-S', socket, 'list-panes', '-a', '-F', '#{pane_pid}'], env=env,
                           capture_output=True, text=True, timeout=10).stdout.split()
    processes = descendants(int(pid) for pid in panes if pid.isdigit())
    subprocess.run(['tmux', '-S', socket, 'kill-server'], env=env,
                   capture_output=True, timeout=10)
    # Exiting agents still record their exit in the owned state directory;
    # let them finish before the test removes it.
    deadline = time.monotonic() + 10
    while any(alive(pid) for pid in processes) and time.monotonic() < deadline:
        time.sleep(0.05)
    assert all(server.rsplit(',', 3)[0] == socket for server in observed), \
        'Managed launch escaped the owned native server (unowned servers were not touched)'


def descendants(roots):
    """Every live process under `roots`, the roots included."""
    children = {}
    for stat in Path('/proc').glob('[0-9]*/stat'):
        try:
            parent = int(stat.read_text().rsplit(')', 1)[1].split()[1])
        except (OSError, ValueError, IndexError):
            continue
        children.setdefault(parent, []).append(int(stat.parent.name))
    found, pending = set(), list(roots)
    while pending:
        pid = pending.pop()
        if pid not in found:
            found.add(pid)
            pending.extend(children.get(pid, []))
    return found


def alive(pid):
    try:
        return Path(f'/proc/{pid}/stat').read_text().rsplit(')', 1)[1].split()[0] != 'Z'
    except (OSError, IndexError):
        return False


def assert_native_launch(launch, provider, arguments, *, native_args=None, native_env=None,
                         inherited_permission=None):
    assert launch['provider'] == provider, launch
    assert launch['argv'] == (DEFAULT_ARGS[provider] if native_args is None else native_args) + arguments, launch
    if native_env is None:
        native_env = {}
    assert launch['opencode_permission'] == native_env.get('OPENCODE_PERMISSION', inherited_permission), launch


def process_start(pid):
    return Path(f'/proc/{pid}/stat').read_text().rsplit(')', 1)[1].split()[19]


def atomic_json(path, value):
    scratch = path.with_suffix('.tmp')
    scratch.write_text(json.dumps(value))
    scratch.replace(path)


class Worker(owned_worker.Control):
    """A control connection to the owned worker serving the test's tmux server,
    as `vendetta agent` reaches agents. The worker runs `config`, by default
    the test's own `$XDG_CONFIG_HOME/vendetta/config.toml` when it has one."""

    def __init__(self, socket, env, drain=None, config=None):
        home = env.get('XDG_CONFIG_HOME')
        if config is None and home and Path(home).resolve() != (Path.home() / '.config').resolve():
            default = Path(home) / 'vendetta/config.toml'
            config = default if default.exists() else None
        ensure_tmux_terminal(socket, env, config)
        self.tmux = socket
        super().__init__(env, 'tmux-control-test', drain)

    def call(self, method, params=None, *, error=False, timeout=60):
        value = super().call(method, params, error=error, timeout=timeout)
        if not error:
            for receipt in [value, *value.get('agents', [])]:
                if isinstance(receipt, dict) and receipt.get('server_key'):
                    OBSERVED_SERVERS.setdefault(self.tmux, set()).add(receipt['server_key'])
        return value


def main():
    assert BINARY.is_file(), f'Build the test binary first: {BINARY}'
    # A stop waits this long for an exit it signalled (5 s for the owner).
    env = {**os.environ, 'TERM': 'xterm-256color', 'VENDETTA_TEST_CLOSE_EXIT_MS': str(int(CLOSE_EXIT * 1000))}
    for key in ('TMUX', 'TMUX_PANE', 'OPENCODE_PERMISSION', 'VENDETTA_NATIVE_FIXTURE'):
        env.pop(key, None)
    master, slave = pty.openpty()
    fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack('HHHH', 48, 180, 0, 0))
    client = None
    rpc = None
    with tempfile.TemporaryDirectory(prefix='vt-c-') as temporary:
        temp = Path(temporary)
        config = temp / 'config.toml'
        config.write_text('')
        socket = str(temp / 'tmux.sock')
        prefix = ['tmux', '-S', socket]
        state = temp / 'state'
        hooks = state / 'vendetta'
        history = hooks / 'history'
        history.mkdir(parents=True)
        hooks.chmod(0o700)
        fake_bin = temp / 'bin'
        fake_bin.mkdir()
        launch_log = temp / 'launches.jsonl'
        workdir = temp / 'project with spaces #{pane_id}; literal'
        workdir.mkdir()
        custom_sessions = workdir / 'custom transcripts outside provider roots'
        custom_sessions.mkdir()
        env.update(
            XDG_STATE_HOME=str(state),
            # Launch-time Claude workspace trust stays in the test's own config.
            CLAUDE_CONFIG_DIR=str(temp / 'claude-config'),
            PATH=str(fake_bin) + os.pathsep + env['PATH'],
        )
        # Never override HOME/CODEX_HOME or touch actual provider session files.
        fixture = temp / 'raw.py'
        raw_body = '''ctypes.CDLL(None).prctl(15, provider.encode(), 0, 0, 0)
tty.setraw(0)
with open(received, 'ab', buffering=0) as log:
    os.write(1, b'\\x1b[2J\\x1b[?2004h\\x1b[HRAW FIXTURE READY')
    # agy's screen holds its terminal until it draws its prompt box.
    if provider == 'agy':
        rule = '\\u2500' * 40
        os.write(1, f'\\r\\n{rule}\\r\\n> \\r\\n{rule}\\r\\n'.encode())
    # So does Codex's.
    if provider == 'codex':
        sys.path.append(FIXTURES)
        from codex_screen import Box
        os.write(1, b'\\r\\n')
        Box().serve(log)
    while True:
        data = os.read(0, 4096)
        if not data:
            break
        log.write(data)
'''.replace('FIXTURES', repr(str(Path(__file__).parent / 'fixtures')))
        # Claude status is accepted only from a native helper that is a direct
        # child of the provider process, so the Claude fixture runs a real one.
        native_claude = f'''
if provider == 'claude':
    import http.client, json, socket, subprocess, threading, time
    bridge = subprocess.Popen([{str(BINARY.with_name('vendetta-harness-claude'))!r}, 'bridge'], stdin=subprocess.PIPE,
                              stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True)
    bridge.stdin.write(json.dumps(dict(v=1, session_id='fixture-claude', cwd=os.getcwd())) + '\\n')
    bridge.stdin.flush()
    control = json.loads(bridge.stdout.readline())['control_socket']
    def report():
        sequence = 0
        while True:
            sequence += 1
            body = json.dumps(dict(v=1, seq=sequence, session_id='fixture-claude', cwd=os.getcwd(), state='idle',
                                   can_submit=True, question=None, todos=None, todos_supported=False, tools=[])).encode()
            try:
                with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as connection:
                    connection.settimeout(2)
                    connection.connect(control)
                    connection.sendall(('POST /state HTTP/1.1\\r\\nContent-Length: ' + str(len(body)) + '\\r\\n\\r\\n').encode() + body)
                    response = http.client.HTTPResponse(connection)
                    response.begin()
                    response.read()
            except OSError:
                pass
            time.sleep(.5)
    threading.Thread(target=report, daemon=True).start()
'''
        fixture.write_text('import ctypes, os, sys, tty\n'
                           'provider, received = sys.argv[1:]\n'
                           'ctypes.CDLL(None).prctl(15, provider.encode(), 0, 0, 0)\n' + native_claude + raw_body)
        # The rest are installed as far as PATH tells, which is when their
        # harness plugins run; nothing here launches them.
        for provider in PROVIDERS[4:]:
            (fake_bin / provider).write_text('#!/bin/sh\nexit 1\n')
            (fake_bin / provider).chmod(0o755)
        # Each executable is a real harmless file, not a symlink whose basename
        # changes when provider resolution canonicalizes it.
        for provider in PROVIDERS[:4]:
            fake = fake_bin / provider
            fake.write_text(f'#!{sys.executable}\n'
                            'import ctypes, json, os, pathlib, sys, time, tty\n'
                            f'provider = {provider!r}\n'
                            f'received = str(pathlib.Path({str(temp)!r}) / ("launch-" + os.environ["TMUX_PANE"]))\n'
                            f'with open({str(launch_log)!r}, "a") as log:\n'
                            '    log.write(json.dumps(dict(provider=provider, argv=sys.argv[1:], cwd=os.getcwd(), '
                            'pid=os.getpid(), pane=os.environ["TMUX_PANE"], received=received, '
                            'fixture_env=os.environ.get("VENDETTA_NATIVE_FIXTURE"), '
                            'opencode_permission=os.environ.get("OPENCODE_PERMISSION"))) + "\\n")\n'
                            'start = pathlib.Path(f"/proc/{os.getpid()}/stat").read_text().rsplit(")", 1)[1].split()[19]\n'
                            'hook = dict(provider=provider, pid=os.getpid(), process_start=start, '
                            'session_id="launched-" + str(os.getpid()), state="idle", detail="Fixture ready", '
                            'updated_ms=int(time.time()*1000))\n'
                            f'path = pathlib.Path({str(hooks)!r}) / (str(os.getpid()) + ".json")\n'
                            'scratch = path.with_suffix(".tmp")\n'
                            'scratch.write_text(json.dumps(hook))\n'
                            'scratch.replace(path)\n' + raw_body)
            fake.chmod(0o755)
        message_fixture = temp / 'message-omp.py'
        message_fixture.write_text(
            'import ctypes, json, os, pathlib, sys, time\n'
            'session_id, hooks, ready = sys.argv[1:]\n'
            'ctypes.CDLL(None).prctl(15, b"omp", 0, 0, 0)\n'
            'pid = os.getpid()\n'
            'start = pathlib.Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)[1].split()[19]\n'
            'hook = dict(provider="omp", pid=pid, process_start=start, session_id=session_id,\n'
            '            state="idle", detail="Fixture ready", updated_ms=int(time.time()*1000))\n'
            'path = pathlib.Path(hooks) / (str(pid) + ".json")\n'
            'scratch = path.with_suffix(".tmp")\n'
            'scratch.write_text(json.dumps(hook))\n'
            'scratch.replace(path)\n'
            'pathlib.Path(ready + ".tmp").write_text(str(pid))\n'
            'pathlib.Path(ready + ".tmp").replace(ready)\n'
            'while True:\n'
            '    time.sleep(1)\n'
        )
        message_fixture.chmod(0o755)
        close_fixture = temp / 'close-agent.py'
        close_fixture.write_text('''import ctypes, json, os, pathlib, select, signal, subprocess, sys, time, tty
mode, hooks, ready, signals, socket, binary = sys.argv[1:]
if mode == "ambiguous":
    # A plain launcher starts both agents, so neither belongs to the other's turn.
    peer = [hooks, ready + ".child", signals + ".child", socket, binary]
    subprocess.Popen([sys.executable, __file__, "idle", *peer])
    sys.exit(subprocess.call([sys.executable, __file__, "ambiguous-agent", *sys.argv[2:]]))
ctypes.CDLL(None).prctl(15, b"bash" if mode == "shell" else b"omp", 0, 0, 0)
if mode == "background":
    os.setpgid(0, 0)
pid = os.getpid()
start = pathlib.Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)[1].split()[19]
hook = dict(provider="omp", pid=pid, process_start=start, session_id=pathlib.Path(ready).name,
            state=mode if mode in ("running", "approval") else "input" if mode in ("question", "ambiguous-agent") else "idle",
            question_pending=mode == "question", detail="Owned close fixture", updated_ms=int(time.time()*1000))
path = pathlib.Path(hooks) / (str(pid) + ".json")
path.write_text(json.dumps(hook))
def terminated(signum, frame):
    signal_at = time.monotonic()
    with open(signals, "ab", buffering=0) as log:
        log.write(b"T")
    if mode == "ignore":
        pathlib.Path(signals + ".at").write_text(str(signal_at))
    else:
        raise SystemExit(0)
signal.signal(signal.SIGTERM, terminated)
if mode == "ambiguous-agent":
    tty.setraw(0)
    pathlib.Path(ready + ".input").write_bytes(b"")
if mode == "ancestor":
    # The agent runs the CLI on itself, as an agent's shell would.
    def agent(*arguments):
        done = subprocess.run([binary, "agent", *arguments], capture_output=True, text=True, timeout=30)
        return dict(code=done.returncode, value=json.loads(done.stdout) if done.stdout else None,
                    error=done.stderr)
    agents = agent("list")["value"]["agents"]
    own = next(entry for entry in agents if entry["pid"] == pid)["process_key"]
    pathlib.Path(ready + ".ancestor").write_text(json.dumps(dict(
        result=agent("close", own), snapshot=agent("read", own, "--check-input"),
        submission=agent("send", own, "must not arrive"))))
pathlib.Path(ready + ".tmp").write_text(str(pid))
pathlib.Path(ready + ".tmp").replace(ready)
while True:
    if mode == "ambiguous-agent" and select.select([0], [], [], .05)[0]:
        with open(ready + ".input", "ab", buffering=0) as log:
            log.write(os.read(0, 4096))
    else:
        time.sleep(.05)
''')

        def tmux(*args):
            result = subprocess.check_output([*prefix, *args], env=env, text=True,
                                             timeout=5).rstrip('\n')
            if client is not None and args[0] != 'detach-client':
                assert client.poll() is None, f'Owned client exited during {args[0]}'
            return result

        def drain():
            while select.select([master], [], [], 0)[0]:
                try:
                    os.read(master, 65536)
                except OSError:
                    break

        def wait_for(predicate, message, timeout=10):
            deadline = time.monotonic() + timeout
            while time.monotonic() < deadline:
                drain()
                result = predicate()
                if result:
                    return result
                time.sleep(.03)
            raise AssertionError(message() if callable(message) else message)

        def launches():
            if not launch_log.exists():
                return []
            return [json.loads(line) for line in launch_log.read_text().splitlines()]

        def focus():
            session = tmux('display-message', '-p', '-c', os.ttyname(slave), '#{client_session}')
            return tmux('display-message', '-p', '-t', '=' + session,
                        '#{session_id}:#{window_id}.#{pane_id}')

        def call(name, arguments=None, *, error=False):
            result = rpc.call(name, arguments, error=error)
            assert focus() == original_focus, f'{name} changed client focus'
            if error:
                assert isinstance(result, str) and result, result
            return result

        def assert_managed(result, project):
            assert result['placement'] == 'managed', result
            assert result['project'] == project, result
            assert result['target'] == f'{result["tmux_session_id"]}:{result["window"]}.{result["pane"]}'
            assert_native_placement(result, project)

        def assert_native_placement(result, project):
            transport = physical_tmux(result)
            assert transport[-1] == socket, 'Managed terminal escaped the native server'
            actual_socket, name, index, owner = subprocess.check_output(transport + [
                'display-message', '-p', '-t', result['target'],
                '#{socket_path}\t#{session_name}\t#{window_index}\t#{@vendetta_agents}'],
                env=env, text=True).strip().split('\t')
            assert actual_socket == socket and name == project and index == '0', result
            metadata = json.loads(tmux('show-options', '-pqv', '-t', result['target'], '@vendetta_launch'))
            assert owner.startswith('v1-') and metadata['owner'] == owner, metadata
            assert metadata['pid'] == int(tmux('display-message', '-p', '-t', result['target'], '#{pane_pid}'))
            assert metadata['start'] == process_start(metadata['pid'])

        def manual_windows(session='fixtures'):
            return tmux('list-windows', '-t', session, '-f', '#{==:#{@vendetta_agents},}',
                        '-F', '#{window_id}:#{window_name}:#{window_active}')

        def assert_managed_restore(result, launch, project):
            assert_native_placement(result, project)
            discovered = wait_for(
                lambda: next((a for a in call('list_agents')['agents']
                              if a['pid'] == launch['pid']), None),
                'restored agent was not discovered')
            assert discovered['project'] == project, discovered
            assert discovered['server_key'] == result['server_key'], discovered
            assert result['target'] == (
                f'{discovered["tmux_session_id"]}:{discovered["window"]}.{discovered["pane"]}')

        def set_state(provider, value):
            entry = records[provider]
            entry['state'] = value
            entry['updated_ms'] = int(time.time() * 1000)
            atomic_json(hooks / f'{entry["pid"]}.json', entry)

        try:
            panes = {}
            logs = {}
            records = {}
            for provider in PROVIDERS:
                log = temp / f'input-{provider}'
                command = ('-f', '/dev/null', 'new-session', '-d', '-s', 'fixtures', '-x', '180', '-y', '48') if not panes else (
                    'new-window', '-d', '-t', 'fixtures:')
                pane = tmux(*command, '-n', provider, '-P', '-F', '#{pane_id}',
                            sys.executable, str(fixture), provider, str(log))
                panes[provider] = pane
                logs[provider] = log
                wait_for(log.exists, f'{provider} fixture did not start')
                pid = int(tmux('display-message', '-p', '-t', pane, '#{pane_pid}'))
                records[provider] = dict(provider=provider, pid=pid, process_start=process_start(pid),
                                         session_id=f'fixture-{provider}', state='idle', detail='Fixture ready',
                                         updated_ms=int(time.time() * 1000))
                set_state(provider, 'idle')
            tmux('select-window', '-t', panes['agy'])

            def controlling_terminal():
                os.setsid()
                fcntl.ioctl(slave, termios.TIOCSCTTY, 0)

            client = subprocess.Popen([*prefix, 'attach-session', '-t', 'fixtures'], env=env,
                                      stdin=slave, stdout=slave, stderr=slave,
                                      preexec_fn=controlling_terminal)
            wait_for(lambda: os.ttyname(slave) in tmux('list-clients', '-F', '#{client_name}'),
                     'isolated tmux client did not attach')
            original_focus = focus()
            rpc = Worker(socket, env, drain, config)
            assert focus() == original_focus
            # Harness plugins' agents are listed once each plugin declares
            # its harness, which may follow the worker's start.
            wait_for(lambda: {agent['provider'] for agent in call('list_agents')['agents']}
                     == set(PROVIDERS), 'every fixture harness listed its agent', timeout=30)
            agents = call('list_agents')['agents']
            by_provider = {agent['provider']: agent for agent in agents}
            assert set(by_provider) == set(PROVIDERS), agents
            key_fields = [(agent['conversation_key'], agent['process_key']) for agent in agents]
            assert all(isinstance(conversation, str) and conversation
                       and isinstance(process, str) and process
                       for conversation, process in key_fields), agents
            assert len({conversation for conversation, _ in key_fields}) == len(agents), agents
            assert len({process for _, process in key_fields}) == len(agents), agents
            for provider, agent in by_provider.items():
                assert agent['pane'] == panes[provider] and agent['pid'] == records[provider]['pid'], agent
                assert agent['project'] == 'fixtures', agent
                assert agent['state'] == 'idle' and agent['session_id'] == f'fixture-{provider}', agent
                assert agent['id'] != panes[provider], 'A raw pane served as a control handle'
                snapshot = call('read_agent', {'id': agent['id']})
                assert 'RAW FIXTURE READY' in snapshot['text']
                assert 'input_ready' not in snapshot and 'input_blocked_reason' not in snapshot, snapshot
                snapshot = call('read_agent', {'id': agent['id'], 'check_input': True})
                assert snapshot['input_ready'] is True and snapshot['input_blocked_reason'] is None, snapshot
                assert logs[provider].read_bytes() == b'', 'readiness inspection sent input'
            handle = by_provider['codex']['id']
            assert {a['provider']: a['id'] for a in call('list_agents')['agents']} == {
                p: a['id'] for p, a in by_provider.items()}, 'list changed live handles'
            for raw_id in (panes['codex'], str(records['codex']['pid']), 'fixture-codex'):
                assert call('send_message', {'id': raw_id, 'text': 'must not arrive'}) == {
                    'id': raw_id, 'submitted': False, 'rejected': True, 'reason': 'unavailable',
                }
                assert call('close_agent', {'id': raw_id}) == {
                    'id': raw_id, 'terminated': False, 'rejected': True,
                }
            for lines in (0, 2001):
                call('read_agent', {'id': handle, 'lines': lines}, error=True)
            other_rpc = Worker(socket, env, drain, config)
            try:
                peer_agents = other_rpc.call('list_agents')['agents']
                peer_by_key = {
                    (agent['provider'], agent['pid'], agent['session_id']): agent
                    for agent in peer_agents
                }
                for agent in agents:
                    peer = peer_by_key[(agent['provider'], agent['pid'], agent['session_id'])]
                    assert peer['conversation_key'] == agent['conversation_key'], peer
                    assert peer['process_key'] == agent['process_key'], peer
                rejected = other_rpc.call('send_message', {'id': handle, 'text': 'wrong connection'})
                assert rejected == {
                    'id': handle, 'submitted': False, 'rejected': True, 'reason': 'unavailable',
                }, rejected
            finally:
                other_rpc.close()
            records['agy']['session_id'] = ''
            set_state('agy', 'idle')
            no_session = wait_for(
                lambda: next(
                    (
                        agent for agent in call('list_agents')['agents']
                        if agent['provider'] == 'agy' and agent['pid'] == records['agy']['pid']
                        and agent['session_id'] == ''
                    ),
                    None,
                ),
                'empty-session fixture was not rediscovered',
            )
            assert no_session['conversation_key'] == no_session['process_key'], no_session
            assert no_session['process_key'] == by_provider['agy']['process_key'], no_session
            records['agy']['session_id'] = 'fixture-agy'
            set_state('agy', 'idle')
            restored_session = wait_for(
                lambda: next((agent for agent in call('list_agents')['agents']
                              if agent['provider'] == 'agy'
                              and agent['session_id'] == 'fixture-agy'), None),
                'known-session fixture was not rediscovered',
            )
            assert restored_session['process_key'] == no_session['process_key'], restored_session
            assert restored_session['conversation_key'] == by_provider['agy']['conversation_key'], restored_session
            assert focus() == original_focus
            print('PASS stable conversation/process keys, all-provider list/read, connection-local handles, bounded reads')

            for forbidden in ('', ' \t\n', 'escape\x1b[31m', 'control\x03', 'carriage\rreturn'):
                assert call('send_message', {'id': handle, 'text': forbidden}) == {
                    'id': handle, 'submitted': False, 'rejected': True, 'reason': 'unavailable',
                }
            assert logs['codex'].read_bytes() == b'', 'invalid prompts reached the terminal'
            message = 'literal ; $(never-run) "quotes" 界\nsecond line'
            call('send_message', {'id': handle, 'text': message})
            # The space ends what a list under the prompt would complete.
            expected = b'\x1b[200~' + message.encode() + b' \x1b[201~\r'
            wait_for(lambda: logs['codex'].read_bytes() == expected, 'prompt or Enter was not delivered exactly')
            set_state('codex', 'input')
            snapshot = call('read_agent', {'id': handle, 'check_input': True})
            assert snapshot['input_ready'] is True and snapshot['input_blocked_reason'] is None, snapshot
            assert logs['codex'].read_bytes() == expected, 'waiting readiness inspection sent input'
            call('send_message', {'id': handle, 'text': 'answer'})
            expected += b'\x1b[200~answer \x1b[201~\r'
            wait_for(lambda: logs['codex'].read_bytes() == expected, 'waiting agent did not receive answer')
            for state_name in ('approval', 'unknown'):
                set_state('codex', state_name)
                snapshot = call('read_agent', {'id': handle, 'check_input': True})
                reason = 'approval' if state_name == 'approval' else 'unknown_state'
                assert snapshot['input_ready'] is False and snapshot['input_blocked_reason'] == reason, snapshot
                assert call('send_message', {'id': handle, 'text': 'forbidden'}) == {
                    'id': handle, 'submitted': False, 'rejected': True, 'reason': reason,
                }
                assert call('interrupt_agent', {'id': handle}) == {
                    'id': handle, 'interrupt_sent': False, 'rejected': True, 'reason': reason,
                }
                assert logs['codex'].read_bytes() == expected, f'{state_name} guard sent input'
            set_state('codex', 'idle')
            assert call('interrupt_agent', {'id': handle}) == {
                'id': handle, 'interrupt_sent': False, 'rejected': True, 'reason': 'not_running',
            }
            assert logs['codex'].read_bytes() == expected, 'an idle agent was interrupted'
            set_state('codex', 'running')
            snapshot = call('read_agent', {'id': handle, 'check_input': True})
            assert snapshot['input_ready'] is True and snapshot['input_blocked_reason'] is None, snapshot
            assert call('send_message', {'id': handle, 'text': 'forbidden', 'require_idle': True}) == {
                'id': handle, 'submitted': False, 'rejected': True, 'reason': 'unknown_state',
            }
            assert logs['codex'].read_bytes() == expected, 'idle-only input reached a running agent'
            call('send_message', {'id': handle, 'text': 'while running'})
            expected += b'\x1b[200~while running \x1b[201~\r'
            wait_for(lambda: logs['codex'].read_bytes() == expected,
                     'running prompt was not delivered normally without an interrupt')
            call('interrupt_agent', {'id': handle})
            expected += b'\x03'
            wait_for(lambda: logs['codex'].read_bytes() == expected, 'interrupt did not send exactly Ctrl+C')
            assert all(logs[p].read_bytes() == b'' for p in PROVIDERS if p != 'codex'), 'unrelated pane received input'
            print('PASS exact literal prompt/Enter, waiting input, guarded states, interrupt, unrelated panes')

            native_directory = hooks / 'interactive'
            native_directory.mkdir(mode=0o700, exist_ok=True)
            assert native_directory.stat().st_mode & 0o777 == 0o700
            native_socket = native_directory / (
                f'omp-{records["omp"]["pid"]}-{records["omp"]["process_start"]}.sock'
            )
            native_socket.write_text('owned invalid socket fixture')
            native_socket.chmod(0o600)
            try:
                unchecked = call('read_agent', {'id': by_provider['omp']['id'], 'check_input': False})
                assert 'input_ready' not in unchecked, unchecked
                snapshot = call('read_agent', {'id': by_provider['omp']['id'], 'check_input': True})
                assert snapshot['input_ready'] is False, snapshot
                assert snapshot['input_blocked_reason'] == 'native_inspection', snapshot
                receipt = call('send_message', {
                    'id': by_provider['omp']['id'], 'text': 'must not bypass inspection',
                })
                assert receipt['submitted'] is False and receipt['rejected'] is True, receipt
                assert receipt['reason'] == snapshot['input_blocked_reason'], receipt
                assert logs['omp'].read_bytes() == b'', 'failed native inspection sent input'
            finally:
                native_socket.unlink()
            records['omp']['question_pending'] = True
            set_state('omp', 'input')
            snapshot = call('read_agent', {'id': by_provider['omp']['id'], 'check_input': True})
            assert snapshot['input_ready'] is False and snapshot['input_blocked_reason'] == 'question_pending', snapshot
            receipt = call('send_message', {
                'id': by_provider['omp']['id'], 'text': 'must not answer a question',
            })
            assert receipt['submitted'] is False and receipt['rejected'] is True, receipt
            assert receipt['reason'] == snapshot['input_blocked_reason'], receipt
            assert logs['omp'].read_bytes() == b'', 'ordinary input reached a native question'
            records['omp']['question_pending'] = False
            set_state('omp', 'idle')
            print('PASS native inspection failures reject before any terminal input')

            set_state('codex', 'idle')
            before = time.monotonic()
            result = call('wait_for_agent', {'id': handle, 'state': 'running', 'timeout_seconds': 1})
            assert result['timed_out'] and not result['changed'] and result['agent']['state'] == 'idle', result
            assert .8 <= time.monotonic() - before < 5, 'wait ignored its bounded timeout'
            # Keep publishing readiness events until wait captures one: a single
            # timer can fire before the initial discovery under concurrent load.
            stop_updates = threading.Event()
            def update_while_waiting():
                while not stop_updates.wait(.4):
                    set_state('codex', 'input')
            updater = threading.Thread(target=update_while_waiting, daemon=True)
            updater.start()
            try:
                result = call('wait_for_agent', {'id': handle, 'timeout_seconds': 3})
            finally:
                stop_updates.set()
                updater.join()
            assert result['changed'] and not result['timed_out'] and result['agent']['state'] == 'input', result
            result = call('wait_for_agent', {'id': handle, 'state': 'input', 'timeout_seconds': 0})
            assert not result['timed_out'] and result['agent']['state'] == 'input', result
            print('PASS wait timeout, observed state change, and already-matching state')

            replacement = temp / 'replacement-input'
            tmux('respawn-pane', '-k', '-t', panes['codex'], sys.executable, str(fixture), 'codex', str(replacement))
            wait_for(replacement.exists, 'replacement fixture did not start')
            for tool, extra in (('read_agent', {}), ('wait_for_agent', {'timeout_seconds': 0})):
                call(tool, {'id': handle, **extra}, error=True)
            assert call('interrupt_agent', {'id': handle}) == {
                'id': handle, 'interrupt_sent': False, 'rejected': True, 'reason': 'unavailable',
            }
            assert call('send_message', {'id': handle, 'text': 'stale'}) == {
                'id': handle, 'submitted': False, 'rejected': True, 'reason': 'unavailable',
            }
            assert call('close_agent', {'id': handle}) == {
                'id': handle, 'terminated': False, 'rejected': True,
            }
            assert replacement.read_bytes() == b'', 'stale handle reached replacement process'
            print('PASS stale process handles cannot read, send, interrupt, close, or wait on a replacement')

            preserved_windows = manual_windows()
            for provider in PROVIDERS[:4]:
                count = len(launches())
                project = f'created-{provider}'
                result = call('create_agent', {'provider': provider, 'cwd': str(workdir), 'project': project})
                launch = wait_for(lambda: launches()[count] if len(launches()) > count else None,
                                  f'{provider} create did not execute fixture')
                assert_native_launch(launch, provider, [])
                assert not YOLO & set(launch['argv']), f'a host launch passed a YOLO flag: {launch}'
                assert launch['opencode_permission'] is None, f'a host launch allowed every tool: {launch}'
                assert launch['cwd'] == str(workdir), launch
                assert subprocess.check_output(physical_tmux(result) + [
                    'display-message', '-p', '-t', result['target'], '#{pane_id}'],
                    env=env, text=True).strip() == launch['pane'], result
                assert_managed(result, project)
                discovered = wait_for(
                    lambda: next((a for a in call('list_agents')['agents']
                                  if a['pid'] == launch['pid']), None),
                    'new agent was not discoverable')
                assert discovered['project'] == project, discovered
                assert discovered['server_key'] == result['server_key'], discovered
                repeated = call('list_agents')['agents']
                assert next(a for a in repeated if a['pid'] == launch['pid'])['id'] == discovered['id']
                assert len({(a['server_key'], a['pane'], a['pid']) for a in repeated}) == len(repeated)
                assert sum(a['pane'] == discovered['pane'] for a in repeated) == 1, \
                    'Native pane identity is not unique on its server'
                assert call('read_agent', {'id': discovered['id']})['id'] == discovered['id']
                assert manual_windows() == preserved_windows, 'managed create changed manual windows'
                wait_for(lambda: Path(launch['received']).exists(), 'created raw fixture was not ready')
                assert Path(launch['received']).read_bytes() == b'', 'creation sent an unsolicited prompt'
                public_input = {name: path.read_bytes() for name, path in logs.items()}
                text = f'exact native input for {provider}'
                sent = call('send_message', {'id': discovered['id'], 'text': text})
                if provider == 'claude':
                    # Claude input uses only its native Mod API; this fixture has no helper.
                    assert sent.get('rejected') or sent.get('delivery') == 'waiting', sent
                    time.sleep(.5)  # sleep-ok: a window in which no fallback may reach the terminal.
                    assert Path(launch['received']).read_bytes() == b'', 'Claude input fell back to the terminal'
                    call('create_agent', {'provider': provider, 'cwd': str(workdir), 'project': project,
                                          'new_session_name': project}, error=True)
                    assert len(launches()) == count + 1, 'removed placement field launched another process'
                    continue
                assert sent['submitted'], sent
                ended = b' ' if provider == 'codex' else b''
                expected_native = b'\x1b[200~' + text.encode() + ended + b'\x1b[201~\r'
                wait_for(lambda: Path(launch['received']).read_bytes() == expected_native,
                         'Input did not reach the exact native terminal')
                assert all(path.read_bytes() == public_input[name] for name, path in logs.items()), \
                    'Managed input reached an unrelated terminal'
                call('create_agent', {'provider': provider, 'cwd': str(workdir), 'project': project,
                                      'new_session_name': project}, error=True)
                assert len(launches()) == count + 1, 'removed placement field launched another process'
            for invalid in ({'provider': 'absent', 'cwd': str(workdir), 'project': 'invalid'},
                            {'provider': 'codex', 'cwd': 'relative', 'project': 'invalid'},
                            {'provider': 'codex', 'cwd': str(workdir), 'project': 'invalid\nname'}):
                call('create_agent', invalid, error=True)
            assert len(launches()) == 4, 'invalid creation launched a process'
            print('PASS managed creation, exact argv/cwd/target (no YOLO flag on the host), logical project, unchanged manual windows and invalid arguments')
            server = tmux('display-message', '-p', '#{socket_path},#{pid}')
            server += ',' + process_start(server.rsplit(',', 1)[1])
            server += ',' + Path('/proc/sys/kernel/random/boot_id').read_text().strip()

            def omp_line(message_id, parent_id, role, content, stop_reason=None):
                message = {'role': role, 'content': content}
                if stop_reason is not None:
                    message['stopReason'] = stop_reason
                return json.dumps({
                    'type': 'message',
                    'id': message_id,
                    'parentId': parent_id,
                    'timestamp': '2026-09-22T00:00:00.000Z',
                    'message': message,
                }) + '\n'

            message_cases = []
            for suffix in ('a', 'b'):
                session_id = f'{temp.name}-omp-messages-{suffix}'
                session_file = custom_sessions / f'literal transcript {suffix}.jsonl'
                ready = temp / f'messages-{suffix}.ready'
                session_file.write_text(
                    json.dumps({
                        'type': 'session',
                        'version': 1,
                        'id': session_id,
                        'timestamp': '2026-09-22T00:00:00.000Z',
                        'cwd': str(workdir),
                    }) + '\n'
                    + omp_line(
                        f'{suffix}-old-user', None, 'user',
                        [{'type': 'text', 'text': f'PRIVATE_OLD_USER_{suffix}'}],
                    )
                    + omp_line(
                        f'{suffix}-old-final', f'{suffix}-old-user', 'assistant',
                        [{'type': 'text', 'text': f'PRIVATE_OLD_REPLY_{suffix}'}],
                        'stop',
                    )
                )
                pane = tmux(
                    'new-window', '-d', '-t', 'fixtures:', '-n', f'messages-{suffix}',
                    '-P', '-F', '#{pane_id}', sys.executable, str(message_fixture),
                    session_id, str(hooks), str(ready),
                )
                wait_for(ready.exists, f'OMP transcript fixture {suffix} did not start')
                pid = int(ready.read_text())
                message_cases.append({
                    'suffix': suffix,
                    'session_id': session_id,
                    'session_file': session_file,
                    'pane': pane,
                    'pid': pid,
                    'process_start': process_start(pid),
                })
            atomic_json(
                history / 'message-fixtures.json',
                [
                    dict(
                        boot=BOOT,
                        server=server,
                        pane=case['pane'],
                        tmux_session=tmux('display-message', '-p', '-t', case['pane'], '#{session_id}'),
                        provider='omp',
                        pid=case['pid'],
                        process_start=case['process_start'],
                        session_id=case['session_id'],
                        cwd=str(workdir),
                        session_file=str(case['session_file']),
                        state='idle',
                        detail='Fixture archive',
                        updated_ms=int(time.time() * 1000),
                        title=f'Messages {case["suffix"]}',
                        project='fixtures',
                        tab=f'messages-{case["suffix"]}',
                    )
                    for case in message_cases
                ],
            )
            wait_for(
                lambda: all(
                    any(
                        agent['provider'] == 'omp'
                        and agent['session_id'] == case['session_id']
                        for agent in call('list_agents')['agents']
                    )
                    for case in message_cases
                ),
                'OMP transcript fixtures were not discoverable',
            )
            message_agents = {
                agent['session_id']: agent
                for agent in call('list_agents')['agents']
                if agent['session_id'] in {case['session_id'] for case in message_cases}
            }
            assert len(message_agents) == len(message_cases), message_agents
            # No plugin writes the transcript of this stand-in.
            unwritten = call('read_agent_messages', {'id': by_provider['opencode']['id']})
            assert unwritten['supported'] is True and unwritten['unwritten'] is True, unwritten
            assert unwritten['messages'] == [] and unwritten['untrusted'] is True, unwritten

            first = message_cases[0]
            second = message_cases[1]
            first_handle = message_agents[first['session_id']]['id']
            second_handle = message_agents[second['session_id']]['id']
            first_baseline = call('read_agent_messages', {'id': first_handle})
            second_baseline = call('read_agent_messages', {'id': second_handle})
            for baseline in (first_baseline, second_baseline):
                assert baseline['supported'] is True
                assert baseline['messages'] == []
                assert baseline['untrusted'] is True
                assert isinstance(baseline['cursor'], str) and baseline['cursor'], baseline
                assert 'PRIVATE_OLD_' not in json.dumps(baseline), baseline
            first_cursor = first_baseline['cursor']
            second_cursor = second_baseline['cursor']
            saved_second = second['session_file'].read_bytes()
            second['session_file'].unlink()
            call(
                'read_agent_messages',
                {'id': second_handle, 'cursor': second_cursor},
                error=True,
            )
            second['session_file'].write_bytes(saved_second)
            call(
                'read_agent_messages',
                {'id': first_handle, 'cursor': second_cursor},
                error=True,
            )
            call(
                'read_agent_messages',
                {'id': first_handle, 'cursor': 'foreign-cursor'},
                error=True,
            )
            # A newly authorized handle on another connection can
            # continue the exact same conversation/file cursor.
            reconnect = Worker(socket, env, drain, config)
            try:
                peers = reconnect.call('list_agents')['agents']
                peer = next(agent for agent in peers
                            if agent['session_id'] == first['session_id'])
                assert peer['id'] != first_handle, peer
                continued = reconnect.call('read_agent_messages',
                                           {'id': peer['id'], 'cursor': first_cursor})
                assert continued['cursor'] == first_cursor, continued
                assert continued['messages'] == [], continued
            finally:
                reconnect.close()

            with first['session_file'].open('a') as stream:
                stream.write(omp_line(
                    'a-private-user', 'a-old-final', 'user',
                    [{'type': 'text', 'text': 'PRIVATE_USER_PROMPT'}],
                ))
                stream.write(omp_line(
                    'a-private-tool', 'a-private-user', 'assistant',
                    [
                        {'type': 'thinking', 'thinking': 'PRIVATE_THINKING'},
                        {'type': 'toolCall', 'id': 'tool-1', 'name': 'shell',
                         'arguments': {'command': 'PRIVATE_TOOL_ARGUMENT'}},
                    ],
                    'toolUse',
                ))
                stream.write(omp_line(
                    'a-final-one', 'a-private-tool', 'assistant',
                    [{'type': 'text', 'text': 'VISIBLE_FINAL_ONE'}],
                    'stop',
                ))
            first_delta = call(
                'read_agent_messages',
                {'id': first_handle, 'cursor': first_cursor},
            )
            assert [message['id'] for message in first_delta['messages']] == ['a-final-one'], first_delta
            assert [message['text'] for message in first_delta['messages']] == ['VISIBLE_FINAL_ONE'], first_delta
            assert 'PRIVATE_' not in json.dumps(first_delta), first_delta
            first_cursor = first_delta['cursor']

            partial = omp_line(
                'a-final-two', 'a-final-one', 'assistant',
                [{'type': 'text', 'text': 'VISIBLE_FINAL_TWO'}],
                'length',
            )
            with first['session_file'].open('a') as stream:
                stream.write(partial[:-1])
            pending = call(
                'read_agent_messages',
                {'id': first_handle, 'cursor': first_cursor},
            )
            assert pending['messages'] == [] and pending['cursor'] == first_cursor, pending
            with first['session_file'].open('a') as stream:
                stream.write('\n')
            second_delta = call(
                'read_agent_messages',
                {'id': first_handle, 'cursor': first_cursor},
            )
            assert [message['id'] for message in second_delta['messages']] == ['a-final-two'], second_delta
            assert [message['text'] for message in second_delta['messages']] == ['VISIBLE_FINAL_TWO'], second_delta
            first_cursor = second_delta['cursor']

            with first['session_file'].open('a') as stream:
                stream.write(omp_line(
                    'a-final-after-exit', 'a-final-two', 'assistant',
                    [{'type': 'text', 'text': 'VISIBLE_AFTER_EXIT'}],
                    'stop',
                ))
            tmux('kill-pane', '-t', first['pane'])
            wait_for(
                lambda: not Path(f'/proc/{first["pid"]}').exists(),
                'OMP transcript fixture did not exit',
            )
            exited_delta = call(
                'read_agent_messages',
                {'id': first_handle, 'cursor': first_cursor},
            )
            assert [message['id'] for message in exited_delta['messages']] == ['a-final-after-exit'], exited_delta
            assert [message['text'] for message in exited_delta['messages']] == ['VISIBLE_AFTER_EXIT'], exited_delta
            assert exited_delta['untrusted'] is True
            tmux('kill-pane', '-t', second['pane'])
            print('PASS OMP final-text extraction, baseline cursor, partial records, foreign cursors, unsupported providers, and exited-handle reads')


            transcript = workdir / 'omp session ; literal.jsonl'
            transcript.write_text('owned transcript sentinel\n')
            # Claude resumes only UUID-shaped native session IDs.
            archive_ids = dict(codex='archive-codex', omp='archive-omp', opencode='archive-opencode',
                               claude='a7c41e00-0000-4000-8000-00000000c1a0')
            # An owned transcript outside provider roots, never ~/.claude.
            claude_transcript = custom_sessions / f"{archive_ids['claude']}.jsonl"
            claude_transcript.write_text(json.dumps(dict(
                type='user', isSidechain=False, sessionId=archive_ids['claude'], cwd=str(workdir))) + '\n')
            cases = [('codex', '', ['resume', archive_ids['codex']]),
                     ('omp', str(transcript), ['--resume', str(transcript)]),
                     ('claude', str(claude_transcript), ['--resume', str(claude_transcript)]),
                     ('opencode', '', ['--session', archive_ids['opencode']])]
            archives = []
            for index, (provider, session_file, _) in enumerate(cases):
                archives.append(dict(boot=BOOT, server=server, pane='%99999', tmux_session='$99999',
                                     provider=provider, pid=42424400 + index, process_start='0',
                                     session_id=archive_ids[provider], cwd=str(workdir), session_file=session_file,
                                     state='idle', detail='Fixture archive', updated_ms=int(time.time()*1000),
                                     title=f'Archived {provider}', project=f'resumed-{provider}', tab='0: archive'))
            atomic_json(history / 'fixtures.json', archives)
            entries = call('list_history')['entries']
            preserved_windows = manual_windows()
            for provider, _, argv in cases:
                archived = next(entry for entry in entries if entry['session_id'] == archive_ids[provider])
                assert archived['exited'], archived
                count = len(launches())
                result = call('resume_agent', {'id': archived['id']})
                launch = wait_for(lambda: launches()[count] if len(launches()) > count else None,
                                  f'{provider} resume did not execute fixture')
                assert_native_launch(launch, provider, argv)
                assert launch['cwd'] == str(workdir), launch
                assert subprocess.check_output(physical_tmux(result) + ['display-message', '-p',
                    '-t', result['target'], '#{pane_id}'], env=env, text=True).strip() == launch['pane'], result
                assert_managed_restore(result, launch, f'resumed-{provider}')
                assert (result['server_key'], launch['pane']) != (archived['server'], archived['pane']), 'restore reused original pane'
                assert manual_windows() == preserved_windows, 'managed resume changed manual windows'
                wait_for(lambda: Path(launch['received']).exists(), 'resumed fixture was not ready')
                assert Path(launch['received']).read_bytes() == b'', 'resume sent unsolicited input'
                call('resume_agent', {'id': archived['id']}, error=True)
                assert len(launches()) == count + 1, 'same archive was resumed twice'
            assert transcript.read_text() == 'owned transcript sentinel\n', 'resume modified archived transcript'
            call('resume_agent', {'id': 'archive-codex'}, error=True)
            live = next(entry for entry in call('list_history')['entries']
                        if entry['session_id'] == 'fixture-omp')
            assert not live['exited'], live
            call('resume_agent', {'id': live['id']}, error=True)
            assert len(launches()) == 8, 'invalid resume launched another process'
            assert focus() == original_focus
            assert all(logs[p].read_bytes() == b'' for p in PROVIDERS if p != 'codex')
            print('PASS archived native resume argv/cwd/target for every supported provider, no focus changes')

            # Each selected config gets its own worker. Omitted fields
            # retain defaults; explicit empty fields clear only vendetta
            # overrides, never the inherited environment. Every mode runs for
            # Claude, whose resume names a session file; the other providers
            # take the custom one, so each still launches and resumes for real
            # with literal args and env. How fields merge is crates/base/src/config.rs's
            # harness tests.
            rpc.close()
            literal_args = ['--fixture-option', 'two words', '$HOME; #{pane_id} | & *',
                            '$(printf must-not-expand)', '"quoted"', '']
            inherited_env = 'inherited value; $HOME'
            custom_env = 'custom value; $(printf must-not-expand) #{pane_id}'
            inherited_permission = '"deny"'
            scenarios = [
                ('empty', [], {}),
                ('args-empty', [], None),
                ('env-empty', None, {}),
                ('custom', literal_args, {'VENDETTA_NATIVE_FIXTURE': custom_env}),
                ('args-only', literal_args, None),
                ('env-only', None, {'VENDETTA_NATIVE_FIXTURE': custom_env}),
            ]
            for case_index, (index, selected, mode, native_args, native_env) in enumerate(
                (index, provider, mode, arguments, environment)
                for index, provider in enumerate(PROVIDERS[:4])
                for mode, arguments, environment in scenarios
                if provider == 'claude' or mode == 'custom'
            ):
                selected_config = temp / f'{selected}-{mode}-native.toml'
                settings = f'[harnesses.{selected}]\n'
                if native_args is not None:
                    settings += 'args = ' + json.dumps(native_args) + '\n'
                if native_env is not None:
                    settings += 'env = {' + ', '.join(
                        f'{key} = {json.dumps(value)}' for key, value in native_env.items()) + '}\n'
                selected_config.write_text(settings)
                control = PROVIDERS[(index + 1) % 4]
                rpc = Worker(socket, env, drain, selected_config)
                configured_panes = []
                tmux('set-environment', '-g', 'OPENCODE_PERMISSION', inherited_permission)
                tmux('set-environment', '-g', 'VENDETTA_NATIVE_FIXTURE', inherited_env)
                try:
                    for provider in (selected, control):
                        count = len(launches())
                        created = call('create_agent', {
                            'provider': provider, 'cwd': str(workdir),
                            'project': f'configured-{selected}-{mode}-{provider}',
                        })
                        launch = wait_for(lambda: launches()[count] if len(launches()) > count else None,
                                          'configured fresh agent did not launch')
                        configured_panes.append(created)
                        assert_native_launch(
                            launch, provider, [],
                            native_args=native_args if provider == selected else None,
                            native_env=native_env if provider == selected else None,
                            inherited_permission=inherited_permission)
                        expected_env = (native_env or {}).get('VENDETTA_NATIVE_FIXTURE', inherited_env)
                        assert launch['fixture_env'] == (expected_env if provider == selected else inherited_env), launch
                        assert launch['cwd'] == str(workdir), launch
                        assert subprocess.check_output(physical_tmux(created) + ['display-message', '-p',
                            '-t', created['target'], '#{pane_id}'], env=env, text=True).strip() == launch['pane']
                        assert_managed(created, f'configured-{selected}-{mode}-{provider}')
                        wait_for(lambda: Path(launch['received']).exists(), 'configured agent not ready')
                        assert Path(launch['received']).read_bytes() == b'', 'configured create replayed input'

                    identity = f'configured-resume-{selected}-{mode}'
                    session_id, session_file = identity, ''
                    if selected == 'claude':
                        session_id = f'c0f1a000-0000-4000-8000-{case_index:012x}'
                        resume_transcript = custom_sessions / f'{session_id}.jsonl'
                        resume_transcript.write_text(json.dumps(dict(
                            type='user', isSidechain=False, sessionId=session_id, cwd=str(workdir))) + '\n')
                        session_file = str(resume_transcript)
                    archived = dict(archives[index], session_id=session_id, session_file=session_file,
                                    pid=42425000 + case_index, project=identity)
                    atomic_json(history / f'{identity}.json', [archived])
                    entry = next(entry for entry in call('list_history')['entries']
                                 if entry['session_id'] == session_id)
                    assert entry['exited'], entry
                    count = len(launches())
                    restored = call('resume_agent', {'id': entry['id']})
                    launch = wait_for(lambda: launches()[count] if len(launches()) > count else None,
                                      'configured exact resume did not launch')
                    configured_panes.append(restored)
                    resume_args = ['resume' if selected == 'codex' else
                                   '--session' if selected == 'opencode' else '--resume',
                                   session_file or identity]
                    assert_native_launch(launch, selected, resume_args, native_args=native_args,
                                         native_env=native_env, inherited_permission=inherited_permission)
                    assert launch['fixture_env'] == expected_env, launch
                    assert launch['cwd'] == str(workdir), launch
                    assert subprocess.check_output(physical_tmux(restored) + ['display-message', '-p',
                        '-t', restored['target'], '#{pane_id}'], env=env, text=True).strip() == launch['pane']
                    assert_managed_restore(restored, launch, identity)
                    wait_for(lambda: Path(launch['received']).exists(), 'configured resume not ready')
                    assert Path(launch['received']).read_bytes() == b'', 'configured resume replayed input'
                    call('resume_agent', {'id': entry['id']}, error=True)
                    assert len(launches()) == count + 1, 'configured resume was replayed'
                    assert tmux('show-environment', '-g', 'VENDETTA_NATIVE_FIXTURE') == (
                        'VENDETTA_NATIVE_FIXTURE=' + inherited_env), 'native env escaped into tmux'
                    assert tmux('show-environment', '-g', 'OPENCODE_PERMISSION') == (
                        'OPENCODE_PERMISSION=' + inherited_permission), 'permission env escaped into tmux'
                finally:
                    rpc.close()
                    tmux('set-environment', '-gu', 'OPENCODE_PERMISSION')
                    tmux('set-environment', '-gu', 'VENDETTA_NATIVE_FIXTURE')
                    for receipt in configured_panes:
                        subprocess.run(physical_tmux(receipt) + ['kill-pane', '-t', receipt['target']],
                                       env=env, check=True)
            rpc = Worker(socket, env, drain, config)
            print('PASS literal native args/env, independent field/provider defaults, empty overrides, inheritance and exact restore')

            older = tmux('new-session', '-d', '-s', 'aaa-recency', '-P',
                         '-F', '#{session_id}', 'sleep', '600')
            old_activity = int(tmux('display-message', '-p', '-t', older, '#{session_activity}'))
            wait_for(lambda: int(time.time()) > old_activity, 'Clock did not advance')
            newer = tmux('new-session', '-d', '-s', 'zzz-recency', '-P',
                         '-F', '#{session_id}', 'sleep', '600')
            recent_activity = int(tmux('display-message', '-p', '-t', newer, '#{session_activity}'))
            # The worker just restarted: its tmux host lists sessions once it is up.
            sessions = wait_for(lambda: (listed := call('list_tmux_sessions')['sessions'])
                                and {older, newer} <= {s['tmux_session_id'] for s in listed} and listed,
                                'the restarted worker did not list the new sessions')
            ids = [s['tmux_session_id'] for s in sessions]
            older_handle = next(s['id'] for s in sessions if s['tmux_session_id'] == older)
            assert ids.index(newer) < ids.index(older), 'Session list used names instead of recency'
            wait_for(lambda: int(time.time()) > recent_activity, 'Clock did not advance')
            tmux('switch-client', '-c', os.ttyname(slave), '-t', older)
            wait_for(lambda: int(tmux('display-message', '-p', '-t', older,
                                     '#{session_activity}')) > recent_activity,
                     'Attaching the owned client did not update activity')
            sessions = call('list_tmux_sessions')['sessions']
            ids = [s['tmux_session_id'] for s in sessions]
            assert ids.index(older) < ids.index(newer), 'Reused session did not move ahead'
            assert next(s['id'] for s in sessions if s['tmux_session_id'] == older) == older_handle
            tmux('switch-client', '-c', os.ttyname(slave), '-t', original_focus.split(':')[0])
            assert focus() == original_focus
            # Keep these sessions until final server cleanup, after client detachment.
            print('PASS sessions sort by recent activity, reuse moves them ahead, exact handles stay stable')

            # A project whose session closed and whose last agent is gone stays offered
            # from the folder the worker kept for it, while that folder is there.
            gone_dir = workdir / 'gone-project'
            gone_dir.mkdir()
            gone = tmux('new-session', '-d', '-s', 'gone-project', '-c', str(gone_dir).replace('#', '##'),
                        '-P', '-F', '#{session_id}', 'sleep', '600')
            listed = call('list_tmux_sessions')
            assert any(s['tmux_session_id'] == gone for s in listed['sessions'])
            assert all(p['name'] != 'gone-project' for p in listed['projects']), 'An open session was offered twice'
            tmux('kill-session', '-t', gone)
            listed = call('list_tmux_sessions')
            assert all(s['tmux_session_id'] != gone for s in listed['sessions'])
            assert {'name': 'gone-project', 'cwd': str(gone_dir)} in listed['projects'], (
                'A closed project was not offered from its known folder', listed['projects'])
            gone_dir.rmdir()
            assert all(p['name'] != 'gone-project' for p in call('list_tmux_sessions')['projects']), (
                'A project whose folder is gone was offered')
            print('PASS a project whose session closed is offered from its known folder until the folder goes')

            # Agent events (including remote prompts) do not touch tmux's
            # session clock. They must still reorder the new-session picker.
            recency_agents = {}
            for session in (older, newer):
                count = len(launches())
                pane = tmux('new-window', '-d', '-P', '-F', '#{pane_id}',
                            '-t', session + ':', '-c', str(workdir).replace('#', '##'),
                            str(fake_bin / 'codex'))
                launch = wait_for(lambda: launches()[count] if len(launches()) > count else None,
                                  'Recency agent did not launch')
                wait_for(lambda: any(a['pid'] == launch['pid'] for a in call('list_agents')['agents']),
                         'Recency agent was not discovered')
                recency_agents[session] = (pane, launch['pid'])
            terminal_activity = {
                session: tmux('display-message', '-p', '-t', session, '#{session_activity}')
                for session in (older, newer)
            }
            event_time = int(time.time() * 1000)

            def agent_event(session, state, timestamp):
                path = hooks / f'{recency_agents[session][1]}.json'
                record = json.loads(path.read_text())
                record.update(state=state, updated_ms=timestamp)
                atomic_json(path, record)

            def assert_agent_order(expected):
                listed = call('list_tmux_sessions')['sessions']
                actual = [s['tmux_session_id'] for s in listed
                          if s['tmux_session_id'] in recency_agents]
                assert actual == expected, ('Session picker ignored agent history', actual, expected)
                assert next(s['id'] for s in listed if s['tmux_session_id'] == older) == older_handle
                for session, previous in terminal_activity.items():
                    assert tmux('display-message', '-p', '-t', session,
                                '#{session_activity}') == previous, 'Ranking changed terminal usage'

            agent_event(older, 'idle', event_time)
            agent_event(newer, 'idle', event_time + 1)
            assert_agent_order([newer, older])
            agent_event(older, 'input', event_time + 2)
            assert_agent_order([older, newer])
            agent_event(newer, 'running', event_time)
            assert_agent_order([newer, older])
            # Exited history remains useful when the project has only its shell.
            for pane, pid in recency_agents.values():
                tmux('kill-pane', '-t', pane)
                wait_for(lambda: not Path(f'/proc/{pid}').exists(), 'Recency agent did not exit')
            assert_agent_order([older, newer])
            print('PASS picker follows shared live/archived agent recency without changing tmux activity; handles stay stable')

            session_id = tmux('new-session', '-d', '-s', 'selected-shell', '-n', 'manual-shell',
                              '-c', str(workdir).replace('#', '##'), '-P', '-F', '#{session_id}', '/bin/sh')
            selected = next(s for s in call('list_tmux_sessions')['sessions']
                            if s['tmux_session_id'] == session_id)
            assert selected['tmux_session_name'] == 'selected-shell', selected
            assert selected['cwd'] == str(workdir) and selected['attached_clients'] == 0, selected
            preserved = tmux('list-panes', '-s', '-t', session_id,
                             '-F', '#{pane_id}:#{pane_pid}:#{window_id}:#{window_active}')
            tmux('rename-session', '-t', session_id, 'selected-renamed')
            refreshed = next(s for s in call('list_tmux_sessions')['sessions']
                             if s['tmux_session_id'] == session_id)
            assert refreshed['id'] == selected['id'], 'rename invalidated exact identity'

            def placement(project):
                count = len(launches())
                result = call('create_agent', {
                    'provider': 'codex', 'cwd': str(workdir), 'project': project,
                })
                launch = wait_for(lambda: launches()[count] if len(launches()) > count else None,
                                  'placed agent did not start')
                discovered = wait_for(
                    lambda: next((a for a in call('list_agents')['agents']
                                  if a['pid'] == launch['pid']), None),
                    'placed agent was not discovered',
                )
                assert discovered['tmux_session_id'] == result['tmux_session_id'], (result, discovered)
                assert discovered['window'] == result['window'] and discovered['pane'] == result['pane']
                assert_managed(result, project)
                assert discovered['project'] == project, discovered
                assert result['server_key'] == server, result
                assert_native_launch(launch, 'codex', [])
                assert launch['cwd'] == str(workdir), launch
                wait_for(lambda: Path(launch['received']).exists(), 'placed raw fixture was not ready')
                assert Path(launch['received']).read_bytes() == b'', 'placement submitted input'
                return result

            preserved_windows = manual_windows(session_id)
            placed = placement('independent-project-label')
            automatic = placement('selected-renamed')
            assert automatic['window'] != placed['window'], 'managed create clobbered a window'
            assert automatic['tmux_session_id'] != placed['tmux_session_id']
            assert automatic['tmux_session_id'] == session_id, 'Managed agent did not join its real project'
            assert manual_windows(session_id) == preserved_windows
            assert tmux('list-panes', '-s', '-t', session_id, '-f', '#{==:#{@vendetta_agents},}',
                        '-F', '#{pane_id}:#{pane_pid}:#{window_id}:#{window_active}') == preserved
            original_pane = tmux('display-message', '-p', '-t', session_id + ':', '#{pane_id}')
            wait_for(lambda: tmux('display-message', '-p', '-t', original_pane,
                                  '#{pane_current_command}') == 'sh', 'Original shell was not ready')
            archived = dict(archives[0], session_id='original-shell-restore',
                            pane=original_pane, tmux_session=session_id,
                            project='selected-renamed', pid=42429999)
            atomic_json(history / 'original-shell.json', [archived])
            entry = next(entry for entry in call('list_history')['entries']
                         if entry['session_id'] == archived['session_id'])
            assert entry['exited'], entry
            count = len(launches())
            restored = call('resume_agent', {'id': entry['id']})
            launch = wait_for(lambda: launches()[count] if len(launches()) > count else None,
                              'Original-shell restore did not launch')
            assert_managed_restore(restored, launch, 'selected-renamed')
            assert_native_launch(launch, 'codex', ['resume', archived['session_id']])
            assert (restored['server_key'], launch['pane']) != (server, original_pane), 'Restore reused an available original shell'
            wait_for(lambda: Path(launch['received']).exists(), 'Restored raw fixture was not ready')
            assert Path(launch['received']).read_bytes() == b'', 'Restore submitted unsolicited input'
            assert manual_windows(session_id) == preserved_windows, (preserved_windows, manual_windows(session_id))
            assert tmux('list-panes', '-s', '-t', session_id, '-f', '#{==:#{@vendetta_agents},}',
                        '-F', '#{pane_id}:#{pane_pid}:#{window_id}:#{window_active}') == preserved
            assert tmux('display-message', '-p', '-t', original_pane, '#{pane_current_command}') == 'sh'
            count = len(launches())
            unchanged = tmux('list-panes', '-a', '-F', '#{session_id}:#{window_id}.#{pane_id}:#{pane_pid}')
            for invalid in (
                {'tmux_session': session_id},
                {'tmux_session': selected['id']},
                {'tmux_session': None},
                {'tmux_session': selected['id'], 'new_session_name': 'conflicting-new'},
                {'new_session_name': 'deliberate-new'},
                {'new_session_name': None},
                {'project': 'invalid:project'},
            ):
                call('create_agent', {'provider': 'codex', 'cwd': str(workdir),
                                      'project': 'must-not-create', **invalid}, error=True)
            assert tmux('list-panes', '-a', '-F', '#{session_id}:#{window_id}.#{pane_id}:#{pane_pid}') == unchanged
            assert len(launches()) == count, 'removed placement fields launched a process'
            print('PASS projects use native Agents tabs; manual windows unchanged; removed fields reject atomically')

            def close_case(mode):
                ready = temp / f'close-{mode}.ready'
                signals = temp / f'close-{mode}.signals'
                survived = temp / f'close-{mode}.shell'
                pane = tmux(
                    'new-window', '-d', '-t', 'fixtures:', '-n', f'close-{mode}',
                    '-P', '-F', '#{pane_id}', 'bash', '--noprofile', '--norc', '-c',
                    'after=$1; shift; "$@"; printf survived > "$after"; while IFS= read -r line; do :; done',
                    'close-shell', str(survived), sys.executable, str(close_fixture),
                    mode, str(hooks), str(ready), str(signals), socket, str(BINARY),
                )
                try:
                    # Ancestor readiness includes four CLI commands across the
                    # accumulated panes, not just Python process startup.
                    wait_for(ready.exists, f'{mode} close fixture did not start',
                             timeout=30 if mode == 'ancestor' else 10)
                except AssertionError as error:
                    raise AssertionError(f'{error}\n{tmux("capture-pane", "-p", "-t", pane)}') from error
                pid = int(ready.read_text())
                agent = wait_for(
                    lambda: next((agent for agent in call('list_agents')['agents']
                                  if agent['pid'] == pid), None),
                    f'{mode} close fixture was not discovered',
                )
                return agent, pane, ready, signals, survived

            for mode in ('running', 'question', 'approval'):
                agent, pane, ready, signals, survived = close_case(mode)
                if mode == 'question':
                    assert agent['question_pending'] is True, agent
                else:
                    assert agent['state'] == mode, agent
                shell = int(tmux('display-message', '-p', '-t', pane, '#{pane_pid}'))
                assert shell != agent['pid']
                shell_start = process_start(shell)
                panes_before = tmux('list-panes', '-a', '-F', '#{window_id}:#{pane_id}:#{pane_pid}')
                peers = {entry['pid']: process_start(entry['pid'])
                         for entry in call('list_agents')['agents'] if entry['pid'] != agent['pid']}
                if mode in ('question', 'approval'):
                    start = process_start(agent['pid'])
                    assert call('close_agent', {'id': agent['id'], 'guard_state': True}) == {
                        'id': agent['id'], 'terminated': False, 'rejected': True,
                    }
                    assert process_start(agent['pid']) == start, 'guarded close killed a dialog target'
                    assert not signals.exists() and not survived.exists(), 'guarded close dispatched SIGTERM'
                assert call('close_agent', {'id': agent['id']}) == {
                    'id': agent['id'], 'terminated': True,
                }
                wait_for(survived.exists, 'close did not return control to the surviving shell')
                assert not Path(f'/proc/{agent["pid"]}').exists(), 'terminated receipt preceded process exit'
                assert signals.read_bytes() == b'T', 'close did not send exactly one SIGTERM'
                assert process_start(shell) == shell_start, 'close replaced or killed the shell'
                assert tmux('list-panes', '-a', '-F', '#{window_id}:#{pane_id}:#{pane_pid}') == panes_before
                assert all(process_start(pid) == start for pid, start in peers.items()), 'close killed an unrelated agent'
                assert transcript.read_text() == 'owned transcript sentinel\n', 'close changed a conversation file'
                assert all(logs[p].read_bytes() == b'' for p in PROVIDERS if p != 'codex')
                assert call('close_agent', {'id': agent['id']}) == {
                    'id': agent['id'], 'terminated': False, 'rejected': True,
                }
            print('PASS exact SIGTERM closes running/question/approval agents; shells, panes, windows, peers, transcripts and dialogs preserved')

            for mode in ('ambiguous', 'background', 'shell', 'ancestor', 'session'):
                agent, pane, ready, signals, survived = close_case(mode)
                if mode == 'ambiguous':
                    wait_for(
                        lambda: len([entry for entry in call('list_agents')['agents']
                                     if entry['pane'] == pane]) == 2,
                        'ambiguous pane did not expose both agents',
                    )
                    snapshot = call('read_agent', {'id': agent['id'], 'check_input': True})
                    assert snapshot['input_ready'] is False, snapshot
                    assert agent['state'] == 'input', agent
                    assert snapshot['input_blocked_reason'] == 'ambiguous_pane', snapshot
                    assert call('send_message', {'id': agent['id'], 'text': 'must not arrive'}) == {
                        'id': agent['id'], 'submitted': False, 'rejected': True,
                        'reason': snapshot['input_blocked_reason'],
                    }
                    assert Path(str(ready) + '.input').read_bytes() == b'', 'ambiguous input reached the terminal'
                if mode == 'background':
                    snapshot = call('read_agent', {'id': agent['id'], 'check_input': True})
                    assert snapshot['input_ready'] is False, snapshot
                    assert snapshot['input_blocked_reason'] == 'not_foreground', snapshot
                    assert call('send_message', {'id': agent['id'], 'text': 'must not arrive'}) == {
                        'id': agent['id'], 'submitted': False, 'rejected': True,
                        'reason': snapshot['input_blocked_reason'],
                    }
                if mode == 'ancestor':
                    # Through the worker, the guard walks the caller's
                    # ancestors, not the worker's.
                    ancestor = json.loads(Path(str(ready) + '.ancestor').read_text())
                    assert ancestor['result'] == {'code': 1, 'error': '', 'value': {
                        'terminated': False, 'rejected': True}}, ancestor
                    snapshot = ancestor['snapshot']
                    assert snapshot['code'] == 0, snapshot
                    assert snapshot['value']['input_ready'] is False, snapshot
                    assert snapshot['value']['input_blocked_reason'] == 'own_terminal', snapshot
                    assert ancestor['submission'] == {'code': 1, 'error': '', 'value': {
                        'submitted': False, 'rejected': True, 'reason': 'own_terminal'}}, ancestor
                else:
                    if mode == 'session':
                        hook_path = hooks / f'{agent["pid"]}.json'
                        hook = json.loads(hook_path.read_text())
                        hook['session_id'] += '-replacement'
                        hook['updated_ms'] += 1
                        atomic_json(hook_path, hook)
                    assert call('close_agent', {'id': agent['id']}) == {
                        'id': agent['id'], 'terminated': False, 'rejected': True,
                    }
                assert process_start(agent['pid']), f'{mode} rejection killed the agent'
                assert not signals.exists() and not survived.exists(), f'{mode} rejection signaled the target'
                if mode == 'background':
                    # Its own process group escapes the owned server's hangup.
                    os.kill(agent['pid'], signal.SIGKILL)
            print('PASS ambiguous, background, shell, own-ancestor and replaced-session closes reject without signaling')

            agent, pane, ready, signals, survived = close_case('ignore')
            # Never stopped: nothing to force.
            assert call('kill_agent', {'id': agent['id']}) == {
                'id': agent['id'], 'killed': False, 'rejected': True,
                'reason': 'not_stopping: Force stop ends only an agent a Stop did not end; stop it first.',
            }
            assert not signals.exists() and process_start(agent['pid'])
            stopped_ms = time.time() * 1000
            assert call('close_agent', {'id': agent['id']}) == {
                'id': agent['id'], 'terminated': False, 'stopping': True,
            }
            # Discovery precedes SIGTERM; bound the actual exit wait rather
            # than charging every accumulated pane scan to its deadline.
            elapsed = time.monotonic() - float(Path(str(signals) + '.at').read_text())
            assert CLOSE_EXIT - .5 <= elapsed < CLOSE_EXIT + 4, f'close ignored bounded exit wait: {elapsed}'
            assert process_start(agent['pid']), 'close escalated after SIGTERM was ignored'
            assert signals.read_bytes() == b'T', 'close replayed an uncertain signal'
            assert not survived.exists(), 'timeout falsely reported a terminated agent'
            listed = next(entry for entry in call('list_agents')['agents'] if entry['pid'] == agent['pid'])
            assert stopped_ms - 1000 <= listed['stopping_ms'] <= stopped_ms + CLOSE_EXIT * 1000 + 4000, listed
            assert all('stopping_ms' not in entry for entry in call('list_agents')['agents']
                       if entry['pid'] != agent['pid']), 'another agent reads stopping'
            # Stopped again: the first Stop's time stands.
            assert call('close_agent', {'id': agent['id']})['stopping'] is True
            again = next(entry for entry in call('list_agents')['agents'] if entry['pid'] == agent['pid'])
            assert again['stopping_ms'] == listed['stopping_ms'], again
            print('PASS an agent that ignores Stop reads stopping, with the first Stop\'s time, without retry or escalation')
            assert call('kill_agent', {'id': listed['id']}) == {'id': listed['id'], 'killed': True}
            assert not Path(f'/proc/{agent["pid"]}').exists(), 'killed receipt preceded process exit'
            wait_for(survived.exists, 'force stop did not return control to the surviving shell')
            assert call('kill_agent', {'id': listed['id']})['killed'] is False
            print('PASS Force stop ends the stopping process alone, once')

            survivors = tmux('list-panes', '-a', '-F', '#{pane_id}:#{pane_pid}')
            rpc.close()
            rpc = None
            assert tmux('list-panes', '-a', '-F', '#{pane_id}:#{pane_pid}') == survivors, \
                'closing the control connection touched agents'
            assert focus() == original_focus
            print('PASS closing the control connection leaves agents and client focus alone')

            rpc = Worker(socket, env, drain, config)
            old_sessions = rpc.call('list_tmux_sessions')['sessions']
            old_session = next(s for s in old_sessions if s['tmux_session_id'] == '$0')
            managed_before = {
                a['pid']: a for a in rpc.call('list_agents')['agents']
                if a['managed']}
            tmux('detach-client', '-t', os.ttyname(slave))
            client.wait(timeout=5)
            client = None
            server_fd = os.pidfd_open(int(tmux('display-message', '-p', '#{pid}')))
            try:
                tmux('kill-server')
                wait_for(lambda: select.select([server_fd], [], [], 0)[0],
                         'owned tmux server did not finish shutting down')
            finally:
                os.close(server_fd)
            absent_public = rpc.call('list_agents')['agents']
            assert absent_public == [], 'Stopped native server left ghost managed agents'
            replacement_id = tmux('-f', '/dev/null', 'new-session', '-d', '-s', 'replacement-server',
                                  '-P', '-F', '#{session_id}', 'sleep', '600')
            assert replacement_id == old_session['tmux_session_id'], 'fixture did not reuse old tmux ID'
            restarted_public = rpc.call('list_agents')['agents']
            assert restarted_public == [], 'Reused native IDs resurrected stale handles'
            for previous in managed_before.values():
                if previous['provider'] == 'claude':
                    continue  # below
                stale = rpc.call('send_message', {'id': previous['id'], 'text': 'stale'})
                assert stale['rejected'] and not stale['submitted'], stale
            rpc.call('create_agent', {
                'provider': 'codex', 'cwd': str(workdir), 'project': 'must-not-create',
                'tmux_session': old_session['id'],
            }, error=True)
            assert tmux('list-windows', '-a', '-F', '#{session_name}:#{window_index}') == 'replacement-server:0'
            # The worker saves a message to a Claude whose conversation it knows, and starts it again;
            # one that never named its conversation has none to go on with.
            claudes = [previous for previous in managed_before.values() if previous['provider'] == 'claude']
            count = len(launches())
            for previous in sorted(claudes, key=lambda one: bool(one['session_id'])):
                sent = rpc.call('send_message', {'id': previous['id'], 'text': 'saved'})
                if previous['session_id']:
                    assert sent['submitted'] and sent['delivery'] == 'waiting', (previous, sent)
                else:
                    assert sent['rejected'] and not sent['submitted'], (previous, sent)
            known = [one['session_id'] for one in claudes if one['session_id']]
            assert known == [archive_ids['claude']] and len(claudes) == 2, claudes
            launch = wait_for(lambda: launches()[count] if len(launches()) > count else None,
                              lambda: f"no Claude started: {rpc.call('prompts')}", timeout=30)
            assert_native_launch(launch, 'claude', ['--resume', str(claude_transcript)])
            assert len(launches()) == count + 1, launches()[count:]
            print('PASS a message to a Claude gone with its server starts it again in its conversation')
            rpc.close()
            rpc = None
            print('PASS removed physical placement field rejects after server restart without creating windows')
        finally:
            if rpc:
                rpc.close()
            if client:
                subprocess.run([*prefix, 'detach-client', '-t', os.ttyname(slave)], env=env,
                               capture_output=True, timeout=5)
                try:
                    client.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    client.terminate()
                    client.wait(timeout=5)
            # This socket lives in our unique temporary directory. No external
            # server is ever accepted, inspected, detached, or killed.
            cleanup_servers(socket, env)
            os.close(master)
            os.close(slave)


if __name__ == '__main__':
    main()
