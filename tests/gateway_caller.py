#!/usr/bin/env python3
"""A sandboxed agent's `type_secret` through the tools gateway (issue #58): the
caller the browser's MCP server hears is that agent, signed by the host.

An owned host worker shares a stand-in browser MCP server (HTTP on loopback,
`type_secret` alone) with an owned sandbox's sandbox project. The stand-in
runs in a transient systemd user unit of this test's own, named in
`[secrets] fillers`, as brave-mcp does: on each call it takes the
`X-Vendetta-Caller` header and asks the worker's `secret_fill` for the value,
keeping only its digest. The admin's own headers carry an `X-Vendetta-Caller`
of their own, which must never reach it.

- The sandbox's Claude agent runs `vendetta mcp-bridge` on its gateway and
  calls `type_secret`: the server hears a header the host signed, naming the
  agent's sandbox-wrapped key; the owner's card names that agent and
  `type_secret https://github.com`; once allowed, the value reaches the server
  alone, and the audit has the fill with the sandbox and the page.
- The same agent connects to its gateway itself and names itself with a
  forged token, then with a host-signed one naming no agent of its sandbox:
  the gateway refuses both, and the server hears no header at all.

Everything it creates is removed by exact name; nothing is pruned.

Usage: tests/gateway_caller.py [--runtime docker|podman] [--keep]
"""
import argparse
import base64
import hashlib
import hmac
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import uuid

sys.path.insert(0, str(Path(__file__).resolve().parent))
import owned_worker  # noqa: E402
import stand_in_secrets as fake  # noqa: E402
from sandboxes import BINARY, RELAY, Owner, sandbox_agents, proxy_fixture, run, wait  # noqa: E402

GITHUB = 'test://Agents/GitHub PAT'
UNIT = f'vendetta-test-browser-{uuid.uuid4().hex[:12]}.service'
ADMIN_CALLER = 'vc1.YWRtaW4.admin-header'

# The stand-in browser MCP server: argv socket, port file, record file. Each
# `type_secret` call is recorded as {caller, sha256 | error}; never a value.
BROWSER = r'''
import hashlib, http.server, json, socket, sys
control, port_file, record = sys.argv[1:4]
GITHUB = "test://Agents/GitHub PAT"

def fill(caller):
    connection = socket.socket(socket.AF_UNIX)
    connection.connect(control)
    stream = connection.makefile("rb")
    calls = (("hello", {"plugin": "browser-test", "protocol": 1}),
             ("secret_fill", {"caller": caller, "reference": GITHUB, "origin": "https://github.com",
                              "reason": "sign in", "wait_ms": 120000}))
    for ident, (name, args) in enumerate(calls, 1):
        connection.sendall((json.dumps({"type": "request", "id": ident, "method": name,
                                        "params": args}) + "\n").encode())
        while True:
            frame = json.loads(stream.readline())
            if frame.get("type") == "response" and frame.get("id") == ident:
                break
    if frame.get("error"):
        return {"error": str(frame["error"].get("message", frame["error"]))}
    value = frame["result"].pop("value")
    return {"sha256": hashlib.sha256(value.encode()).hexdigest(), "granted": frame["result"]["granted"]}

class Handler(http.server.BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_POST(self):
        message = json.loads(self.rfile.read(int(self.headers["content-length"])))
        method, ident = message.get("method"), message.get("id")
        if ident is None:
            self.send_response(202)
            self.end_headers()
            return
        if method == "initialize":
            result = {"protocolVersion": "2025-06-18", "capabilities": {"tools": {}},
                      "serverInfo": {"name": "browser", "version": "1"}}
        elif method == "tools/list":
            result = {"tools": [{"name": "type_secret", "description": "Types a secret",
                                 "inputSchema": {"type": "object", "properties": {}}}]}
        elif method == "tools/call":
            caller = self.headers.get("X-Vendetta-Caller")
            seen = {"caller": caller, **(fill(caller) if caller else {"error": "no caller header"})}
            with open(record, "a") as file:
                file.write(json.dumps(seen) + "\n")
            text = "filled" if "sha256" in seen else "refused: " + seen["error"]
            result = {"content": [{"type": "text", "text": text}], "isError": "sha256" not in seen}
        else:
            result = {}
        body = json.dumps({"jsonrpc": "2.0", "id": ident, "result": result}).encode()
        self.send_response(200)
        self.send_header("content-type", "application/json")
        self.send_header("content-length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
with open(port_file + ".tmp", "w") as file:
    file.write(str(server.server_address[1]))
import os; os.replace(port_file + ".tmp", port_file)
server.serve_forever()
'''

# Inside the sandbox: one MCP session on the gateway, as Claude's bridge or
# straight on its socket naming a caller of its own. argv: mode (`bridge` or
# `forged`), the gateway socket, the forged tokens, then the out file.
SESSION = r'''
import json, socket, subprocess, sys
mode, path, forged, out = sys.argv[1], sys.argv[2], sys.argv[3:-1], sys.argv[-1]
initialize = {"jsonrpc": "2.0", "id": 1, "method": "initialize",
              "params": {"protocolVersion": "2025-06-18", "capabilities": {},
                         "clientInfo": {"name": "test", "version": "1"}}}
said = []
def call(ident):
    return {"jsonrpc": "2.0", "id": ident, "method": "tools/call",
            "params": {"name": "type_secret", "arguments": {}}}
if mode == "bridge":
    bridge = subprocess.Popen(["/usr/local/bin/vendetta", "mcp-bridge", path],
                              stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
    send = lambda message: (bridge.stdin.write(json.dumps(message) + "\n"), bridge.stdin.flush())
    lines = bridge.stdout
else:
    connection = socket.socket(socket.AF_UNIX)
    connection.connect(path)
    send = lambda message: connection.sendall((json.dumps(message) + "\n").encode())
    lines = connection.makefile("r")
def answer(ident):
    for line in lines:
        message = json.loads(line)
        if message.get("id") == ident:
            return message
send(initialize)
answer(1)
send({"jsonrpc": "2.0", "method": "notifications/initialized"})
if mode == "bridge":
    send(call(2))
    said.append(answer(2))
else:
    for ident, token in enumerate(forged, 2):
        send({"jsonrpc": "2.0", "method": "notifications/vendetta/caller", "params": {"token": token}})
        send(call(ident))
        said.append(answer(ident))
with open(out, "w") as file:
    for message in said:
        file.write(json.dumps(message.get("result", message)) + "\n")
    file.write("END\n")
'''


# tests/slot's slice, for the unit: in it, the check's CPU cap holds there too.
SLICE = [f'--slice={os.environ["VENDETTA_TEST_SLICE"]}'] if os.environ.get('VENDETTA_TEST_SLICE') else []


def user_manager():
    """The environment `systemd-run --user` needs: the real user manager's."""
    runtime = f'/run/user/{os.getuid()}'
    return {**os.environ, 'XDG_RUNTIME_DIR': runtime,
            'DBUS_SESSION_BUS_ADDRESS': f'unix:path={runtime}/bus'}


def b64(data):
    return base64.urlsafe_b64encode(data).rstrip(b'=').decode()


def unb64(text):
    return base64.urlsafe_b64decode(text + '=' * (-len(text) % 4))


def signed(key_file, named):
    """A token the host's caller key signs, naming `named`."""
    part = b64(named.encode())
    tag = hmac.new(key_file.read_bytes(), part.encode(), hashlib.sha256).digest()
    return f'vc1.{part}.{b64(tag)}'


def named_by(key_file, token):
    """The key a token names, if the host's caller key signed it."""
    prefix, part, tag = token.split('.')
    want = hmac.new(key_file.read_bytes(), part.encode(), hashlib.sha256).digest()
    if prefix != 'vc1' or not hmac.compare_digest(want, unb64(tag)):
        return None
    return unb64(part).decode()


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--runtime', default='podman' if shutil.which('podman') else 'docker')
    parser.add_argument('--keep', action='store_true', help='keep the scratch folder')
    options = parser.parse_args()
    runtime = options.runtime
    assert BINARY.is_file(), f'Build the test binaries first, then python3 tests/fixtures/sandbox_build.py: {BINARY}'
    assert shutil.which(runtime), f'{runtime} is not installed'
    if not shutil.which('systemd-run') or not Path(f'/run/user/{os.getuid()}/bus').exists():
        print('SKIP gateway_caller: no systemd user manager')
        return
    prefix = f'vendetta-test-{os.getpid()}-'
    name = 'browse'
    container = prefix + name
    scratch = Path(tempfile.mkdtemp(prefix='vt-gc-', dir=os.environ.get('VENDETTA_TEST_TMP')))
    env = {key: value for key, value in os.environ.items()
           if not key.startswith(('TMUX', 'VENDETTA', 'PROTON_PASS'))}
    runtime_dir = Path(tempfile.mkdtemp(prefix='mxg-'))
    env['VENDETTA_TEST_LINK_SILENCE_MS'] = '6000'
    env.update(XDG_STATE_HOME=str(scratch / 'state'), XDG_CONFIG_HOME=str(scratch / 'config'),
               XDG_RUNTIME_DIR=str(runtime_dir), VENDETTA_TEST_FAST_RESTARTS='1',
               VENDETTA_TEST_SHARE_REREAD_MS='500')
    tmux_socket = runtime_dir / 'tmux.sock'
    repo = scratch / name
    relay_socket = runtime_dir / 'relay.sock'
    (scratch / 'relay.py').write_text(RELAY)
    vault = scratch / 'vault-data'
    vault.mkdir()
    model, proxy_table = proxy_fixture(scratch)
    admin = scratch / 'admin-claude'
    (admin / 'skills').mkdir(parents=True)
    claude_json = scratch / 'admin-claude.json'
    claude_json.write_text('{}')
    config = scratch / 'config.toml'
    config.write_text(owned_worker.tmux_table(tmux_socket) + proxy_table + f'''
[plugins.tools]
credentials = "{scratch / 'claude-login' / '.credentials.json'}"
claude_dir = "{admin}"
agents_dir = "{scratch / 'admin-agents'}"
claude_json = "{claude_json}"

[sandboxes]
runtime = "{runtime}"
image = "{prefix}sandbox"
registry = ""
prefix = "{prefix}"
memory = "1g"

[plugins.relay]
command = ["{sys.executable}", "{scratch / 'relay.py'}"]
listen = "{relay_socket}"
''' + fake.table(vault) + f'\n[secrets]\nagent_vaults = ["test://Agents"]\nfillers = ["{UNIT}"]\n')
    owned_worker.sandbox_projects(env, {name: repo})
    cli = [str(BINARY), '--config', str(config), 'sandbox']
    tag = None
    base = 'docker.io/library/debian:trixie-slim'
    had_base = run([runtime, 'image', 'inspect', base], check=False).returncode == 0
    want = hashlib.sha256(fake.value(GITHUB).encode()).hexdigest()
    record = scratch / 'browser-calls.jsonl'
    port_file = scratch / 'browser.port'
    browser_started = False
    try:
        run(['git', 'init', '-q', '-b', 'main', str(repo)])
        run(['git', '-C', str(repo), '-c', 'user.name=o', '-c', 'user.email=o@x', 'commit', '-q',
             '--allow-empty', '-m', 'init'])
        run([*cli, 'image', 'build'], env=env, timeout=900)
        tag = json.loads((scratch / 'state/vendetta/sandboxes/image.json').read_text())['tag']
        run([*cli, 'create', name], env=env)
        inside = [runtime, 'exec', container]
        clone = scratch / 'state/vendetta/sandboxes' / name / name
        wait(lambda: run([*inside, 'tmux', '-L', 'vendetta', 'has-session', '-t', name],
                         check=False).returncode == 0, 'the sandbox\'s tmux session')
        run(['tmux', '-S', str(tmux_socket), '-f', '/dev/null', 'new-session', '-d', '-s', name,
             '-x', '160', '-y', '45', '-c', str(scratch)], env=env)
        log = scratch / 'worker.log'
        with owned_worker.worker(BINARY, tmux_socket, config, env, log):
            client = owned_worker.Control(env)
            owner = Owner(relay_socket)
            wait(lambda: (vault / 'ready').exists(), 'the stand-in started')
            pending = wait(lambda: client.call('secret_policy').get('config_pending'),
                           'the fillers wait for confirmation')
            client.call('secret_policy_confirm', {'hash': pending['hash']})

            # The browser's server, in the filler unit, reached by the admin's definition.
            (scratch / 'browser.py').write_text(BROWSER)
            started = subprocess.run(
                ['systemd-run', '--user', '--quiet', '--collect', *SLICE, f'--unit={UNIT}', sys.executable,
                 str(scratch / 'browser.py'), str(owned_worker.control_socket(env)), str(port_file),
                 str(record)], env=user_manager(), capture_output=True, text=True, timeout=60,
                stdin=subprocess.DEVNULL)
            assert started.returncode == 0, started.stderr
            browser_started = True
            port = wait(lambda: port_file.exists() and port_file.read_text(), 'the browser server\'s port')
            claude_json.write_text(json.dumps({'mcpServers': {'browser': {
                'type': 'http', 'url': f'http://127.0.0.1:{port}/mcp',
                'headers': {'Authorization': 'Bearer ADMIN', 'X-Vendetta-Caller': ADMIN_CALLER}}}}))

            wait(lambda: [m for m in owner.call('list_sandboxes')['sandboxes'] if m['state'] == 'running'],
                 'the sandbox to link')
            wait(lambda: any(item['title'] == 'browser' for item in client.call(
                'sharing_sources', {'kind': 'mcp', 'to': f'project:{name}'})['items']),
                 'the plugin never listed the admin\'s browser server')
            client.call('sharing_set', {'to': f'project:{name}', 'what': 'mcp:browser', 'on': True})
            plugin_mcp = '/run/vendetta-claude/shared/plugin/.mcp.json'
            entry = wait(lambda: json.loads(run([*inside, 'cat', plugin_mcp], check=False).stdout or '{}')
                         .get('mcpServers', {}).get('vendetta'), 'the gateway never reached the sandbox')
            gateway = entry['args'][1]
            wait(lambda: run([*inside, 'test', '-S', gateway], check=False).returncode == 0,
                 'the gateway socket never reached the sandbox')

            owner.call('create_agent', {'project': name, 'provider': 'claude', 'cwd': str(repo)}, timeout=240)
            agent = wait(lambda: next((a for a in sandbox_agents(owner) if a['state'] == 'idle'), None),
                         'the sandbox agent to idle', timeout=120)
            handle = next(a['id'] for a in sandbox_agents(client) if a['process_key'] == agent['process_key'])
            (clone / 'session.py').write_text(SESSION)
            print('PASS a sandbox agent runs, its gateway carrying the admin\'s browser server')

            def ran(arguments, out):
                """The agent runs session.py with `arguments`; its out file's results."""
                run([*inside, 'rm', '-f', out], check=False)
                wait(lambda: any(a['process_key'] == agent['process_key'] and a['state'] == 'idle'
                                 for a in sandbox_agents(client)), 'the agent idle', timeout=120)
                script = Path(out).stem + '.sh'
                (clone / script).write_text(f'python3 session.py {arguments} {out} > {out}.log 2>&1\n')
                sent = client.call('send_message', {'id': handle, 'text': f'run: sh {script} #'})
                assert 'error' not in sent, sent
                return out

            def results(out, what, timeout=180):
                text = wait(lambda: (lambda text: text.endswith('END\n') and text)(
                    run([*inside, 'cat', out], check=False).stdout) or None,
                    lambda: f'{what}; its log: {run([*inside, "cat", out + ".log"], check=False).stdout[-1500:]}',
                    timeout=timeout)
                return [json.loads(line) for line in text.splitlines()[:-1]]

            def calls():
                return [json.loads(line) for line in record.read_text().splitlines()] if record.exists() else []

            # The agent's own session through Claude's bridge: the owner's card first.
            out = ran(f'bridge {gateway}', f'{clone}/.bridge.out')
            request = wait(lambda: next((r for r in client.call('secret_requests')['requests']
                                         if r['requester'].get('sandbox') == name), None),
                           'the owner\'s card for the sandbox agent\'s fill', timeout=120)
            requester = request['requester']
            assert requester['conversation_key'] == agent['conversation_key'], (requester, agent)
            assert requester['project'] == name, requester
            assert request['command'] == 'type_secret https://github.com', request
            client.call('secret_decide', {'request': request['id'], 'allow': True, 'scope': 'once'})
            [said] = results(out, 'the bridge\'s call')
            assert said['content'][0]['text'] == 'filled', said
            [seen] = calls()
            key_file = scratch / 'state/vendetta/secrets/caller.key'
            named = named_by(key_file, seen['caller'])
            assert named in (agent['conversation_key'], agent['process_key']), (named, agent)
            assert named.startswith('vendetta:machine:'), named
            assert seen['caller'] != ADMIN_CALLER and seen.get('sha256') == want, seen
            print('PASS the browser server hears a host-signed caller naming the sandbox agent; the owner\'s '
                  'card names it and the page, and the value reaches the server alone')

            entries = client.call('secret_audit', {'limit': 20})['entries']
            assert any(e['action'] == 'reveal' and e['outcome'] == 'ok' and e.get('program') == 'type_secret'
                       and e.get('origin') == 'https://github.com' and e['actor'].get('sandbox') == name
                       for e in entries), entries
            print('PASS the host audits the fill with the sandbox and the page')

            # Forged: a tag the host never made, and a host-signed token naming no agent of this sandbox.
            forged = seen['caller'].rsplit('.', 1)[0] + '.' + b64(b'\0' * 32)
            stranger_key = agent['conversation_key'].replace(f'/{len(name)}:{name}/', '/5:other/', 1)
            assert stranger_key != agent['conversation_key'], stranger_key
            stranger = signed(key_file, stranger_key)
            out = ran(f'forged {gateway} {forged} {stranger}', f'{clone}/.forged.out')
            refused = results(out, 'the forged session\'s calls')
            assert len(refused) == 2, refused
            for said in refused:
                assert said['content'][0]['text'].startswith('refused: no caller header'), said
            later = calls()[1:]
            assert [call['caller'] for call in later] == [None, None], later
            assert f"sandbox:{name}: a session's caller token names no running agent of it" in log.read_text(), 'the gateway did not say it refused'
            assert not client.call('secret_requests')['requests'], 'a forged caller made a card'
            print('PASS a forged caller token from inside the sandbox is refused: no header reaches the server')

            leaked = run([*inside, 'grep', '-rlF', fake.value(GITHUB), '/home/agent', '/tmp', '/run'],
                         check=False).stdout.strip()
            assert not leaked, f'the value is in files inside: {leaked}'
            found = fake.leaks([log, scratch / 'state', record], fake.values())
            assert not found, f'values in host files: {found}'
            print('PASS the value is in no file inside the sandbox or on the host')
    finally:
        if browser_started:
            subprocess.run(['systemctl', '--user', 'stop', UNIT], env=user_manager(), check=False,
                           capture_output=True, timeout=60)
        model.terminate()
        model.wait()
        run([runtime, 'rm', '--force', container], check=False)
        for volume in (f'{container}-claude', f'{container}-state', f'{container}-tools'):
            run([runtime, 'volume', 'rm', volume], check=False)
        if tag:
            run([runtime, 'image', 'rm', tag], check=False)
        if not had_base:
            run([runtime, 'image', 'rm', base], check=False)
        run(['tmux', '-S', str(tmux_socket), 'kill-server'], check=False)
        shutil.rmtree(runtime_dir, ignore_errors=True)
        if not options.keep:
            shutil.rmtree(scratch, ignore_errors=True)
        left = run([runtime, 'ps', '-a', '--format', '{{.Names}}'], check=False).stdout.split()
        assert container not in left, f'{container} was left behind'
    print('gateway_caller: ok')


if __name__ == '__main__':
    main()
