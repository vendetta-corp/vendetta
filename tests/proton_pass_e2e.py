#!/usr/bin/env python3
"""Proton Pass through the worker: an owned worker runs the real
vendetta-proton-pass plugin over its stand-in pass-cli, secret-tool, and
busctl (plugins/proton-pass/tests/fake.py), and the test calls the worker's
secret_* methods as the owner, as a stand-in agent, and as a supervised
plugin: its `secrets-pass` service the worker's alone and idle until asked, status, search in the vaults agents see, a config reference read once
confirmed, the real ntfy plugin posting to a loopback server with the token
its `{ secret }` names, the owner's reveal, and save.

Run after the itest build: python3 tests/proton_pass_e2e.py [--binary PATH].
Never runs the real pass-cli, reads a real keyring, or uses a user's worker.
No value is printed: values are compared in memory or by SHA-256.
"""
import argparse
import contextlib
import hashlib
import http.server
import json
import os
from pathlib import Path
import signal
import subprocess
import sys
import tempfile
import threading

import owned_worker
from fixtures import build, waiting  # noqa: E402

ROOT = Path(__file__).resolve().parents[1]
FAKE = ROOT / 'plugins/proton-pass/tests/fake.py'
TOKEN = 'pst_e2e-fixture::fixture-key'
GITHUB = 'pp-e2e-github-Q7rX2mPz9LwK'
NPM = 'pp-e2e-npm-T3vY8cHs1QaZ'
TELEGRAM = '123456:pp-e2e-telegram-Ab4Cd7Ef'
BANK = 'pp-e2e-bank-Zc8Vm1Qk5Tr3'
NTFY = 'tk_pp-e2e-ntfy-Wm5Rj2Gt7Lp0'
SAVED = 'pp-e2e-saved-Hn6Kd3Bv8Ys1'
VALUES = [GITHUB, NPM, TELEGRAM, BANK, NTFY, SAVED, TOKEN]
METHODS = ['status', 'search', 'describe', 'reveal', 'urls', 'save']


def sha(text):
    return hashlib.sha256(text.encode()).hexdigest()


def wait(predicate, message, timeout=30):
    return waiting.wait(predicate, message, timeout, every=.05)


FIXTURES = {
    'token': TOKEN, 'name': 'e2e',
    'shares': [
        {'id': 's-agents', 'name': 'Agents', 'role': 'Editor'},
        {'id': 's-personal', 'name': 'Personal', 'role': 'Owner'},
        {'id': 's-shared', 'name': 'Shared', 'role': 'Viewer'},
    ],
    'items': [
        {'id': 'i-github', 'share': 's-agents', 'title': 'GitHub PAT', 'type': 'login',
         'fields': {'password': GITHUB}},
        {'id': 'i-npm', 'share': 's-agents', 'title': 'npm token', 'type': 'login',
         'fields': {'password': NPM}},
        {'id': 'i-telegram', 'share': 's-personal', 'title': 'Telegram token', 'type': 'login',
         'fields': {'password': TELEGRAM}},
        {'id': 'i-bank', 'share': 's-personal', 'title': 'Bank', 'type': 'login',
         'fields': {'password': BANK}},
        {'id': 'i-ntfy', 'share': 's-personal', 'title': 'ntfy push', 'type': 'login',
         'fields': {'password': NTFY}},
    ],
    'values': VALUES,
}

# A Codex stand-in outside every tmux server, on its own pty, in a git
# project: it runs each `run-ID.json` in its folder as its own child and
# writes `done-ID.json`, so the worker takes its children's calls as an
# agent's. It ends when its folder or the test is gone.
AGENT = r'''
import ctypes, json, os, pathlib, pty, select, subprocess, sys, time
state, ready, folder, test = sys.argv[1:]
folder = pathlib.Path(folder)
def started(pid):
    return pathlib.Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)[1].split()[19]
test_start = started(test)
def orphaned():
    try:
        return not folder.is_dir() or started(test) != test_start
    except OSError:
        return True
if os.fork():
    os._exit(0)
os.setsid()
pid, master = pty.fork()
if pid == 0:
    ctypes.CDLL(None).prctl(15, b"codex", 0, 0, 0)
    me = os.getpid()
    start = pathlib.Path(f"/proc/{me}/stat").read_text().rsplit(")", 1)[1].split()[19]
    hook = dict(provider="codex", pid=me, process_start=start, session_id="e2e-agent",
                state="running", detail="Working", updated_ms=int(time.time() * 1000))
    path = pathlib.Path(state) / (str(me) + ".json")
    path.with_suffix(".tmp").write_text(json.dumps(hook))
    path.with_suffix(".tmp").replace(path)
    pathlib.Path(ready).write_text(str(me))
    while not orphaned():
        for job in sorted(folder.glob("run-*.json")):
            command = json.loads(job.read_text())
            job.unlink()
            done = subprocess.run(command["argv"], capture_output=True, timeout=120)
            out = folder / (job.stem + ".tmp")
            out.write_text(json.dumps(dict(code=done.returncode, stdout=done.stdout.decode(),
                                           stderr=done.stderr.decode())))
            out.replace(folder / ("done-" + job.stem[4:] + ".json"))
        time.sleep(.03)
    os.killpg(0, 9)
while True:
    try:
        if select.select([master], [], [], 1)[0] and not os.read(master, 4096):
            break
    except OSError:
        break
'''

# One control call as the process running it: prints the reply frame.
CALL = r'''
import json, socket, sys
path, method, params = sys.argv[1], sys.argv[2], json.loads(sys.argv[3])
connection = socket.socket(socket.AF_UNIX)
connection.connect(path)
stream = connection.makefile("rb")
for ident, (name, args) in enumerate((("hello", {"plugin": "e2e", "protocol": 1}), (method, params)), 1):
    connection.sendall((json.dumps({"type": "request", "id": ident, "method": name, "params": args}) + "\n").encode())
    while True:
        frame = json.loads(stream.readline())
        if frame.get("type") == "response" and frame.get("id") == ident:
            break
print(json.dumps(frame))
'''

# A supervised plugin the test drives: for each `ask-N.json` ({method,
# params}) it makes the call as itself and writes `answer-N.json`, a value
# replaced by its SHA-256, so no value reaches a file.
READER = r'''
import hashlib, json, os, pathlib, socket, sys, threading, time
folder, name = pathlib.Path(sys.argv[1]), sys.argv[2]
threading.Thread(target=lambda: (sys.stdin.read(), os._exit(0)), daemon=True).start()
def ask(method, params):
    connection = socket.socket(socket.AF_UNIX)
    connection.connect(os.environ["VENDETTA_CONTROL_SOCKET"])
    stream = connection.makefile("rb")
    for ident, (called, args) in enumerate((("hello", {"plugin": name, "protocol": 1}), (method, params)), 1):
        connection.sendall((json.dumps({"type": "request", "id": ident, "method": called, "params": args}) + "\n").encode())
        while True:
            frame = json.loads(stream.readline())
            if frame.get("type") == "response" and frame.get("id") == ident:
                break
    connection.close()
    return frame
(folder / "ready").write_text(str(os.getpid()))
while True:
    for path in sorted(folder.glob("ask-*.json")):
        question = json.loads(path.read_text())
        path.unlink()
        frame = ask(question["method"], question["params"])
        result = frame.get("result")
        if isinstance(result, dict) and isinstance(result.get("value"), str):
            result["sha256"] = hashlib.sha256(result.pop("value").encode()).hexdigest()
        out = folder / ("answer-" + path.name[4:] + ".tmp")
        out.write_text(json.dumps(frame))
        out.replace(folder / ("answer-" + path.name[4:]))
    time.sleep(.03)
'''


class Agent:
    def __init__(self, root, env, hooks):
        self.env, self.folder = env, root / 'agent'
        project = root / 'project'
        (project / '.git').mkdir(parents=True)
        self.folder.mkdir()
        launcher = root / 'agent.py'
        launcher.write_text(AGENT)
        ready = self.folder / 'ready'
        subprocess.run([sys.executable, str(launcher), str(hooks), str(ready), str(self.folder),
                        str(os.getpid())], cwd=project, env=env, check=True, timeout=10)
        self.pid = int(wait(lambda: ready.exists() and ready.read_text(), 'the agent did not start'))
        self.started = start_time(self.pid)
        self.counter = 0

    def call(self, method, params=None):
        self.counter += 1
        job = self.folder / f'run-{self.counter:04d}.json'
        argv = [sys.executable, '-c', CALL, str(owned_worker.control_socket(self.env)), method,
                json.dumps(params or {})]
        job.with_suffix('.tmp').write_text(json.dumps({'argv': argv}))
        job.with_suffix('.tmp').replace(job)
        done = self.folder / f'done-{self.counter:04d}.json'
        wait(done.exists, f'the agent did not finish {method}', timeout=150)
        result = json.loads(done.read_text())
        assert result['code'] == 0, result['stderr'][-2000:]
        return json.loads(result['stdout'])

    def stop(self):
        """Kills the agent's group, only while its pid still names the agent
        this test started."""
        if start_time(self.pid) == self.started:
            with contextlib.suppress(ProcessLookupError, PermissionError):
                os.killpg(self.pid, signal.SIGKILL)


def start_time(pid):
    try:
        return Path(f'/proc/{pid}/stat').read_text().rsplit(')', 1)[1].split()[19]
    except (OSError, IndexError):
        return None


class Ntfy:
    """A loopback ntfy server: each POST's path and Authorization header,
    kept in memory and never printed."""

    def __init__(self):
        self.posts, lock = [], threading.Lock()
        posts = self.posts

        class Handler(http.server.BaseHTTPRequestHandler):
            def log_message(self, *_args):
                pass

            def do_POST(self):
                self.rfile.read(int(self.headers.get('Content-Length', 0)))
                with lock:
                    posts.append((self.path, self.headers.get('Authorization')))
                self.send_response(200)
                self.send_header('Content-Length', '0')
                self.end_headers()

        self.server = http.server.ThreadingHTTPServer(('127.0.0.1', 0), Handler)
        threading.Thread(target=self.server.serve_forever, daemon=True).start()

    @property
    def port(self):
        return self.server.server_port


class Reader:
    """The supervised plugin `reader`, whose table names `token = { secret = REF }`."""

    def __init__(self, root):
        self.folder = root / 'reader'
        self.folder.mkdir()
        self.script = root / 'reader.py'
        self.script.write_text(READER)
        self.counter = 0

    def table(self, reference):
        command = [sys.executable, str(self.script), str(self.folder), 'reader']
        return f'[plugins.reader]\ncommand = {json.dumps(command)}\ntoken = {{ secret = {json.dumps(reference)} }}\n'

    def call(self, method, params):
        wait((self.folder / 'ready').exists, 'the reader plugin did not start')
        self.counter += 1
        name = f'{self.counter:04d}.json'
        (self.folder / f'q{name}').write_text(json.dumps({'method': method, 'params': params}))
        (self.folder / f'q{name}').replace(self.folder / f'ask-{name}')
        answer = self.folder / f'answer-{name}'
        wait(answer.exists, f'the reader did not answer {method}', timeout=90)
        return json.loads(answer.read_text())


def leaks(paths):
    """Files under `paths` holding a fixture value or the token."""
    found = []
    for root in paths:
        for path in [root] if root.is_file() else sorted(p for p in root.rglob('*') if p.is_file()):
            with contextlib.suppress(OSError):
                data = path.read_bytes()
                found += [(str(path), sha(value)[:8]) for value in VALUES if value.encode() in data]
    return found


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--binary', type=Path, default=build.BIN / 'vendetta')
    args = parser.parse_args()
    binary = args.binary.resolve()
    assert binary.is_file() and (binary.parent / 'vendetta-proton-pass').is_file(), \
        f'Build the test binaries first: {build.BUILD}'
    with tempfile.TemporaryDirectory(prefix='vendetta-pp-e2e-') as temporary:
        temp = Path(temporary)
        for name in ('state', 'runtime', 'config', 'fake', 'bin'):
            (temp / name).mkdir(mode=0o700)
        hooks = temp / 'state/vendetta'
        hooks.mkdir(mode=0o700)
        fake = temp / 'fake'
        (fake / 'fixtures.json').write_text(json.dumps(FIXTURES))
        (fake / 'session_root').write_text(str(hooks / 'proton-pass'))
        (fake / 'keyring.json').write_text(json.dumps(
            {'attributes': {'application': 'vendetta', 'credential': 'proton-pass'}, 'token': TOKEN}))
        for tool in ('pass-cli', 'secret-tool', 'busctl'):
            wrapper = temp / 'bin' / tool
            wrapper.write_text(f'#!/bin/sh\nexec {sys.executable} {FAKE} {fake} {tool} "$@"\n')
            wrapper.chmod(0o700)
        env = {key: value for key, value in os.environ.items()
               if not key.startswith(('TMUX', 'VENDETTA', 'PROTON_PASS')) and not key.lower().endswith('_proxy')}
        config = temp / 'config.toml'
        env.update(XDG_STATE_HOME=str(temp / 'state'), XDG_RUNTIME_DIR=str(temp / 'runtime'),
                   XDG_CONFIG_HOME=str(temp / 'config'), VENDETTA_CONFIG=str(config),
                   PATH=f'{temp / "bin"}:{env.get("PATH", "")}',
                   # A bus no real keyring answers on; only the stand-in busctl reads it.
                   DBUS_SESSION_BUS_ADDRESS=f'unix:path={temp / "no-bus"}',
                   VENDETTA_NTFY_ALLOW_LOCAL_HTTP='1')
        reader = Reader(temp)
        ntfy = Ntfy()
        config.write_text('[harnesses]\ndefault = "codex"\n\n[secrets]\nagent_vaults = ["pass://Agents"]\n\n'
                          f'[plugins.proton-pass]\npass_cli = "{temp / "bin/pass-cli"}"\n\n'
                          + reader.table('pass://Personal/Telegram token')
                          + f'\n[plugins.ntfy]\nurl = "http://127.0.0.1:{ntfy.port}/e2e-topic"\n'
                          'token = { secret = "pass://Personal/ntfy push" }\n')
        log = temp / 'worker.log'
        agent = None
        with owned_worker.worker(binary, temp / 'tmux.sock', config, env, log):
            owner = owned_worker.Control(env, 'e2e-owner')

            # Before anyone asks: secrets-pass is declared for the worker alone, the
            # owner's own calls to it are refused, and nothing has run pass-cli yet.
            def declared():
                services = owner.call('services')['services']
                return next((service for service in services if service['name'] == 'secrets-pass'), None)

            service = wait(declared, 'secrets-pass was never declared')
            assert service['plugin'] == 'proton-pass', service
            assert [method['name'] for method in service['methods']] == METHODS, service
            for method in service['methods']:
                assert method['callers'] == [] and method['deadline_ms'] == 60000, method
            for method in METHODS:
                error = owner.call('service_call', {'service': 'secrets-pass', 'method': method, 'args': {}},
                                   error=True)
                assert error.startswith('service_refused'), error
            assert not (fake / 'calls.jsonl').exists(), (fake / 'calls.jsonl').read_text()
            print('PASS secrets-pass is the worker\'s alone, refuses the owner, and ran nothing before it was asked')

            def status():
                return owner.call('secret_status')

            ready = wait(lambda: next((p for p in status()['providers'] if p['scheme'] == 'pass'
                                       and p['status']['state'] == 'ready'), None),
                         lambda: f'Proton Pass never became ready: {status()}\n{log.read_text()[-3000:]}')
            assert ready['plugin'] == 'proton-pass', ready
            assert ready['status']['name'] == 'Proton Pass' and ready['status']['account'] == 'e2e', ready
            assert [(v['id'], v['writable']) for v in ready['status']['vaults']] == \
                [('s-agents', True), ('s-personal', True), ('s-shared', False)], ready
            calls = [json.loads(line) for line in (fake / 'calls.jsonl').read_text().splitlines()]
            assert {'busctl', 'secret-tool', 'pass-cli'} <= {call['tool'] for call in calls}, calls
            print('PASS status: the shipped plugin is trusted unasked, signed in with the keyring\'s token')

            # Config: the reference and [secrets] wait for the owner.
            view = owner.call('secret_policy')
            pending = view.get('config_pending')
            assert pending, view
            assert not pending.get('providers'), 'the shipped Proton Pass plugin needs no confirming'
            assert sorted((r['plugin'], r['path'], r['new']) for r in pending['references']) == \
                [('ntfy', ['token'], True), ('reader', ['token'], True)], pending
            assert ready['agent_vaults'] == [], 'agent_vaults applied before the owner confirmed'
            refused = reader.call('secret_config', {'reference': 'pass://Personal/Telegram token'})
            assert (refused.get('error') or '').startswith('secrets_pending'), refused
            print('PASS a config reference and [secrets] wait for the owner')

            owner.call('secret_policy_confirm', {'hash': pending['hash']})
            answer = reader.call('secret_config', {'reference': 'pass://Personal/Telegram token'})
            assert answer.get('error') is None, answer
            assert answer['result']['sha256'] == sha(TELEGRAM), 'the config read another value'
            views = [json.loads(line) for line in (fake / 'calls.jsonl').read_text().splitlines()
                     if '"view"' in line]
            assert views[-1]['reason'] == 'Vendetta config: plugins.reader.token', views[-1]
            print('PASS once confirmed, the plugin reads its reference, with the config path as the reason')

            # The real ntfy plugin reads its token through the worker at its first delivery.
            notify = [str(binary), '--socket', str(temp / 'tmux.sock'), '--config', str(config), 'notify']
            sent = subprocess.run([*notify, 'test'], env=env, capture_output=True, text=True, timeout=90)
            assert sent.returncode == 0, (sent.stdout, sent.stderr[-2000:])
            assert len(ntfy.posts) == 1 and ntfy.posts[0][0] == '/e2e-topic', [path for path, _ in ntfy.posts]
            assert ntfy.posts[0][1] == f'Bearer {NTFY}', 'ntfy posted without the token its { secret } names'
            views = [json.loads(line) for line in (fake / 'calls.jsonl').read_text().splitlines()
                     if '"view"' in line]
            assert any(view['reason'] == 'Vendetta config: plugins.ntfy.token' for view in views), views
            audit = owner.call('secret_audit', {})['entries']
            assert any(entry['actor'] == {'kind': 'plugin', 'name': 'ntfy', 'path': ['token']}
                       and entry['outcome'] == 'ok' for entry in audit), audit
            print('PASS ntfy posts with the token its { secret } names, read through Proton Pass and audited')

            after = next(p for p in status()['providers'] if p['scheme'] == 'pass')
            assert after['agent_vaults'] == ['s-agents'], after
            agent = Agent(temp, env, hooks)
            wait(lambda: any(listed['pid'] == agent.pid for listed in owner.call('list_agents')['agents']),
                 lambda: 'the worker never listed the stand-in agent: '
                 + json.dumps({'agents': [(a.get('pid'), a.get('provider')) for a in owner.call('list_agents')['agents']],
                               'comm': Path(f'/proc/{agent.pid}/comm').read_text().strip()
                               if Path(f'/proc/{agent.pid}').exists() else 'gone',
                               'hooks': sorted(path.name for path in hooks.glob('*.json'))}))
            seen = agent.call('secret_status')
            assert seen.get('error') is None, seen
            [provider] = seen['result']['providers']
            assert [v['id'] for v in provider['status']['vaults']] == ['s-agents'], provider
            assert provider['status'].get('account') is None, provider
            found = agent.call('secret_search', {'query': 'token'})
            assert found.get('error') is None, found
            assert [i['item']['id'] for i in found['result']['items']] == ['i-npm'], found
            nothing = agent.call('secret_search', {'query': 'bank'})
            assert nothing['result']['items'] == [], nothing
            mine = owner.call('secret_search', {'query': 'token'})
            assert sorted(i['item']['id'] for i in mine['items']) == ['i-npm', 'i-telegram'], mine
            print('PASS an agent sees and searches only the vaults agents see; the owner every one')

            revealed = owner.call('secret_reveal', {'references': ['pass://Agents/GitHub PAT'],
                                                    'reason': 'e2e owner read'})
            assert [v['value'] for v in revealed['values']] == [GITHUB], 'the owner read another value'
            assert revealed['granted'] == {'by': 'owner'}, revealed['granted']
            views = [json.loads(line) for line in (fake / 'calls.jsonl').read_text().splitlines()
                     if '"view"' in line]
            assert views[-1]['reason'] == 'e2e owner read', views[-1]
            hidden = owner.call('secret_reveal', {'references': ['pass://Personal/Bank'], 'any_vault': True})
            assert [v['value'] for v in hidden['values']] == [BANK] and hidden['granted'] == {'by': 'any_vault'}
            for reference, code in [('pass://Agents/Nothing', 'secrets_not_found'),
                                    ('pass://Agents/GitHub PAT/totp', 'secrets_no_field')]:
                error = owner.call('secret_reveal', {'references': [reference]}, error=True)
                assert error.startswith(code), error
                assert 'Nothing' not in error and 'totp' not in error, error
            audit = owner.call('secret_audit', {})['entries']
            assert any(e['action'] == 'reveal' and e['actor'] == {'kind': 'owner'} and e['outcome'] == 'ok'
                       for e in audit), audit
            print('PASS the owner\'s terminal reads at once, with its reason, and is audited')

            saved = owner.call('secret_save', {
                'scheme': 'pass', 'vault': 's-agents', 'title': 'e2e minted',
                'fields': {'password': SAVED}, 'reason': 'e2e save'})
            assert saved['item']['vault']['id'] == 's-agents' and saved['item']['title'] == 'e2e minted', saved
            assert saved['granted'] == {'by': 'owner'}, saved['granted']
            creates = [json.loads(line) for line in (fake / 'calls.jsonl').read_text().splitlines()
                       if '"create"' in line]
            assert len(creates) == 1 and creates[0]['reason'] == 'e2e save', creates
            back = owner.call('secret_reveal', {'references': [saved['reference']]})
            assert [v['value'] for v in back['values']] == [SAVED], 'the saved item reads back another value'
            print('PASS the owner saves a new item through Proton Pass and reads it back')
            owner.close()
        ntfy.server.shutdown()
        if agent:
            agent.stop()
        violations = fake / 'violations'
        assert not violations.exists(), violations.read_text()
        assert 'FAKE-STDERR-SENTINEL' not in log.read_text(errors='replace'), 'pass-cli\'s stderr reached the log'
        found = leaks([log, temp / 'state', temp / 'reader', fake / 'calls.jsonl'])
        assert not found, f'values in files: {found}'
        print('PASS no value or token in the worker\'s log, its state, or pass-cli\'s arguments')


if __name__ == '__main__':
    main()
