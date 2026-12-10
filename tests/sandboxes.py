#!/usr/bin/env python3
"""Project sandboxes end to end, on owned containers only.

An owned host worker on an owned tmux server links an owned sandbox
(`vendetta-test-*` container, volumes, and image) whose Claude talks to a
synthetic loopback model on the host through the owned worker's Claude proxy,
on synthetic credentials; the image build checks the proxy's socket mode. Checks: discovery never lists the
container's processes, launch puts the agent inside with one attach pane on the
host, list/send/read/screen/focus through the host, history with wrapped keys,
stop and resume through the link, the attach pane a placeholder while stopped and
attached again after, the reporter's restart, deletion with the plan as planned
and never listed again, a project's planned removal taking its conversations,
fetch and update, and that the clone's git config never runs on the host. A vendetta.toml in the clone, trusted on the host, starts its team in the
sandbox, which refuses its own agents stopping one; exits are resumed, the owner's
stop pauses, and its schedules (one reusing) run there. Everything it creates is
removed by exact name; nothing is pruned.

A second sandbox, created while the worker runs, has its clone's origin on a
stand-in git host (tests/git_proxy.py's) and pushes there from inside through
the admin's git proxy, on a synthetic token.

With --people (Podman), two people instead, added by the real `vendetta people
add` under the test's account (tests/people.py): each gets a Master in their Chats
sandbox project and a sandbox of the same name as the other's. Checked: their
names and labels never meet, the limits, neither's worker acts on the other's
container, nothing inside a sandbox reaches another's sockets, any link socket,
or any worker's control socket, Claude reaches the admin's proxy only through
its own target, and removal (one kept) takes only that person's.

Usage: tests/sandboxes.py [--runtime docker|podman] [--people] [--keep]
"""
import argparse
import base64
import contextlib
import json
import os
from pathlib import Path
import shutil
import signal
import socket as sockets
import subprocess
import sys
import tempfile
import threading
import time
from fixtures import sandbox_build  # noqa: E402
from fixtures import git_env  # noqa: E402

sys.path.insert(0, str(Path(__file__).resolve().parent))
import git_proxy  # noqa: E402
import github  # noqa: E402
import owned_worker  # noqa: E402
import people as people_fixture  # noqa: E402

ROOT = Path(__file__).resolve().parents[1]
BINARY = sandbox_build.SANDBOX_BIN / 'vendetta'
MODEL = Path(__file__).resolve().parent / 'sandbox_model.py'
TOKEN = 'sk-ant-oat01-SYNTHETIC-sandboxes-' + 'x' * 60
GIT_TOKEN = 'SYNTHETIC-sandboxes-git-token-' + 'y' * 30

# A supervised plugin that relays the test's connections to the worker, so the
# test may call what only the owner's chooser and plugins may.
RELAY = r'''
import os, socket, sys, threading, tomllib, json
with open(os.environ["VENDETTA_CONFIG"], "rb") as file:
    path = tomllib.load(file)["plugins"]["relay"]["listen"]
threading.Thread(target=lambda: (sys.stdin.read(), os._exit(0)), daemon=True).start()
control = socket.socket(socket.AF_UNIX); control.connect(os.environ["VENDETTA_CONTROL_SOCKET"])
stream = control.makefile()
control.sendall(b'{"type":"request","id":1,"method":"hello","params":{"plugin":"relay","protocol":1}}\n'); stream.readline()
control.sendall(b'{"type":"request","id":2,"method":"report_health","params":{"state":"running"}}\n'); stream.readline()
def pipe(source, target):
    try:
        while True:
            data = source.recv(1 << 20)
            if not data: break
            target.sendall(data)
    except OSError: pass
    for end in (source, target):
        try: end.shutdown(socket.SHUT_RDWR)
        except OSError: pass
# A worker restarted starts it again: its socket from before is stale.
try: os.unlink(path)
except FileNotFoundError: pass
server = socket.socket(socket.AF_UNIX); server.bind(path); server.listen(8)
while True:
    client, _ = server.accept()
    upstream = socket.socket(socket.AF_UNIX); upstream.connect(os.environ["VENDETTA_CONTROL_SOCKET"])
    threading.Thread(target=pipe, args=(client, upstream), daemon=True).start()
    threading.Thread(target=pipe, args=(upstream, client), daemon=True).start()
'''


# A host agent's probe: run as `claude` so the worker lists it as an agent.
PROBE = r'''
import json, socket, sys
result, key, path = sys.argv[1:4]
connection = socket.socket(socket.AF_UNIX); connection.connect(path)
stream = connection.makefile()
counter = [0]
def call(method, params):
    counter[0] += 1
    connection.sendall((json.dumps({"type": "request", "id": counter[0], "method": method,
                                    "params": params}) + "\n").encode())
    while True:
        frame = json.loads(stream.readline())
        if frame.get("id") == counter[0]:
            return frame.get("error") or frame.get("result")
call("hello", {"plugin": "probe", "protocol": 1})
handle = next(agent["id"] for agent in call("list_agents", {})["agents"] if agent["process_key"] == key)
out = {"mute": call("mute_agents", {"agents": [key], "muted": True}),
       "claimed": call("send_message", {"id": handle, "text": "claimed", "origin": {"kind": "owner"}}),
       "sent": call("send_message", {"id": handle, "text": "from a host agent"})}
open(result, "w").write(json.dumps(out))
'''


# A host manager's probe, run as `claude`: it creates an agent in the sandbox,
# then releases it from its team once the test writes its conversation key to the release file.
TEAM_PROBE = r'''
import json, os, socket, sys, time
result, project, cwd, path, release = sys.argv[1:6]
connection = socket.socket(socket.AF_UNIX); connection.connect(path)
stream = connection.makefile()
counter = [0]
def call(method, params):
    counter[0] += 1
    connection.sendall((json.dumps({"type": "request", "id": counter[0], "method": method,
                                    "params": params}) + "\n").encode())
    while True:
        frame = json.loads(stream.readline())
        if frame.get("id") == counter[0]:
            return frame.get("error") or frame.get("result")
call("hello", {"plugin": "team-probe", "protocol": 1})
out = {"pid": os.getpid(), "created": call("create_agent", {
    "project": project, "provider": "claude", "cwd": cwd, "prompt": "hello from the host manager"})}
open(result + ".tmp", "w").write(json.dumps(out)); os.rename(result + ".tmp", result)
while not os.path.exists(release):
    time.sleep(.2)
out["released"] = call("release_agents", {"agents": [open(release).read()]})
open(result + ".tmp", "w").write(json.dumps(out)); os.rename(result + ".tmp", result)
'''

class Owner(owned_worker.Control):
    """A control connection through the relay plugin: the owner's rights."""

    def __init__(self, path):
        self.path = path
        super().__init__({}, 'owner')

    def connect(self):
        deadline = time.monotonic() + 30
        while True:
            self.socket = sockets.socket(sockets.AF_UNIX)
            try:
                self.socket.connect(str(self.path))
                break
            except OSError:
                self.socket.close()
                assert time.monotonic() < deadline, 'The relay plugin did not start'
                time.sleep(.1)
        self.socket.setblocking(False)
        self.buffer = bytearray()
        self.sequence = 0
        self.call('hello', {'plugin': 'owner', 'protocol': 1})


def run(command, **kwargs):
    """`command`'s result; one that fails says what it printed."""
    check = kwargs.pop('check', True)
    kwargs.setdefault('capture_output', True)
    kwargs.setdefault('text', True)
    kwargs.setdefault('timeout', 120)
    # Never git's repository variables: a test's git acts on its own repositories.
    kwargs['env'] = git_env.clean(kwargs.get('env'))
    result = subprocess.run(command, **kwargs)
    if check and result.returncode != 0:
        raise AssertionError(f'{command} exited {result.returncode}\n'
                             f'stdout: {(result.stdout or "")[-2000:]}\nstderr: {(result.stderr or "")[-2000:]}')
    return result


def wait(predicate, what, timeout=60, every=.25):
    deadline = time.monotonic() + timeout
    while True:
        value = predicate()
        if value:
            return value
        assert time.monotonic() < deadline, f'Timed out: {what() if callable(what) else what}'
        time.sleep(every)


def tiny_png():
    """A valid 1x1 PNG."""
    import struct
    import zlib

    def chunk(kind, data):
        return struct.pack('>I', len(data)) + kind + data + struct.pack('>I', zlib.crc32(kind + data))
    return (b'\x89PNG\r\n\x1a\n' + chunk(b'IHDR', struct.pack('>IIBBBBB', 1, 1, 8, 6, 0, 0, 0))
            + chunk(b'IDAT', zlib.compress(b'\x00\x00\x00\x00\xff')) + chunk(b'IEND', b''))


def proxy_pid(worker):
    """The owned worker's Claude proxy plugin, its child."""
    # Plugins start from the worker's threads: each task lists its own children.
    children = set()
    for task in Path(f'/proc/{worker.pid}/task').iterdir():
        with contextlib.suppress(OSError):
            children.update(int(c) for c in (task / 'children').read_text().split())
    found = []
    for child in children:
        with contextlib.suppress(OSError):
            if Path(f'/proc/{child}/exe').resolve().name == 'vendetta-claude-proxy':
                found.append(child)
    assert len(found) <= 1, found
    return found[0] if found else None


def fresh_proxy(worker, client, name):
    """Restarts the owned worker's Claude proxy, its kept policy answer (#252)
    removed, so the next start's policy request goes upstream."""
    stopped = proxy_pid(worker)
    assert stopped, 'no Claude proxy under the owned worker'
    environ = dict(line.split('=', 1) for line in
                   Path(f'/proc/{stopped}/environ').read_text().split('\0') if '=' in line)
    saved = Path(environ['XDG_STATE_HOME']) / 'vendetta' / 'claude-proxy-policy.json'
    saved.unlink(missing_ok=True)
    os.kill(stopped, signal.SIGTERM)
    wait(lambda: proxy_pid(worker) not in (None, stopped), 'the Claude proxy to restart', timeout=60)

    def serving():
        targets = client.call('claude_login')['targets']
        # `active` too: the last use outlives the restart.
        return any(t['id'] == f'sandbox:{name}' and t['state'] in ('ready', 'active') for t in targets)
    wait(serving, lambda: f'the restarted Claude proxy serving {name}: {client.call("claude_login")["targets"]}',
         timeout=60)


def proxy_fixture(scratch):
    """The admin's login, synthetic, and the API, a loopback model on the
    host: a sandbox's Claude reaches it only through the owned worker's Claude
    proxy. Returns the model's process and the `[plugins.claude-proxy]` table."""
    credentials = scratch / 'claude-login' / '.credentials.json'
    credentials.parent.mkdir(parents=True)
    credentials.write_text(json.dumps({'claudeAiOauth': {
        'accessToken': TOKEN, 'expiresAt': int(time.time() * 1000) + 8 * 3600 * 1000}}))
    credentials.chmod(0o600)
    probe = sockets.socket()
    probe.bind(('127.0.0.1', 0))
    port = probe.getsockname()[1]
    probe.close()
    with open(scratch / 'model.log', 'w') as log:
        model = subprocess.Popen([sys.executable, str(MODEL), '127.0.0.1', str(port)],
                                 stdout=log, stderr=subprocess.STDOUT,
                                 env={**os.environ, 'SANDBOX_MODEL_POLICY_HOLD': str(scratch / 'policy-hold')})
    return model, f'''
[plugins.claude-proxy]
credentials = "{credentials}"
claude = "/bin/false"
upstream = "http://127.0.0.1:{port}"
'''


def git_fixture(scratch):
    """A stand-in git host on loopback, its bare repo for `gitdemo`, and the
    `[plugins.git-proxy]` hosts table with a synthetic token command."""
    git_proxy.forge['root'] = scratch / 'forge'
    git_proxy.expected['token'] = GIT_TOKEN
    forge = git_proxy.http.server.ThreadingHTTPServer(('127.0.0.1', 0), git_proxy.Forge)
    threading.Thread(target=forge.serve_forever, daemon=True).start()
    command = scratch / 'git-token'
    command.write_text(f'#!/bin/sh\n[ "$VENDETTA_TEST_REASON" = sandboxes ] || exit 4\necho {GIT_TOKEN}\n')
    command.chmod(0o700)
    return forge, f'''
[plugins.git-proxy.hosts."{git_proxy.HOST}"]
username = "owner"
token = {{ command = ["{command}"] }}
env = {{ VENDETTA_TEST_REASON = "sandboxes" }}
upstream = "http://127.0.0.1:{forge.server_address[1]}"
'''


STAND_IN = Path(__file__).resolve().parent / 'stand_in_mcp.py'
SHARED_MARK = 'SANDBOX-ADMIN-MARK-' + 'q' * 12


def sandbox_agents(control):
    return [agent for agent in control.call('list_agents')['agents'] if agent.get('sandbox')]


# A sandbox project's file: a lead with a member, a schedule for the lead,
# and a reusing one.
PROJECT_FILE = '''
project = "Shop Company"

[agents.lead]
name = "Lead"
provider = "claude"
manager = true
brief = "LEAD BRIEF"

[agents.helper]
name = "Helper"
manager = "lead"
brief = "HELPER BRIEF"

[schedules.ping]
agent = "lead"
prompt = "PING THE LEAD"

[schedules.daily]
provider = "claude"
reuse = true
prompt = "REUSED RUN"
'''


def inner_key(key, name):
    """The sandbox's own key inside a wrapped one."""
    rest = key.split(f':{name}/', 1)[1]
    return rest.split(':', 1)[1]


def project_file_checks(owner, runtime, container, clone, name, repo):
    """A vendetta.toml on the default branch of the repository the sandbox's
    clone was made from, trusted on the host, runs its agents, team, and
    schedules in the sandbox."""
    agent_exec = [runtime, 'exec', '-u', 'agent', '-i', container]
    # Read from the repository's main on the host, never the sandbox's working tree.
    project_file = owned_worker.Committed(repo)
    project_file.write_text(PROJECT_FILE)
    folder = str(Path(clone).resolve())

    def ours():
        return next((f for f in owner.call('project_files')['files'] if f['folder'] == folder), None)

    def states():
        return {a['id']: a['state'] for a in (ours() or {}).get('agents', []) if a['state'] != 'superseded'}

    def declared(id):
        return next((a for a in sandbox_agents(owner) if (a.get('declared') or {}).get('id') == id), None)

    found = wait(lambda: (lambda f: f and f['agents'] and f)(ours()), 'the sandbox\'s project file', timeout=120)
    assert found['state'] == 'untrusted' and found['project'] == name, found
    assert '"Shop Company" is ignored' in found.get('note', ''), found
    assert states() == {'lead': 'untrusted', 'helper': 'untrusted'}, found
    assert 'LEAD BRIEF' not in json.dumps(found), found
    # Nothing it declares starts for 3 s, while the agent to adopt starts.
    untrusted = time.monotonic()

    # An agent already doing the lead's work is adopted before trusting:
    # trusting then starts none beside it.
    owner.call('create_agent', {'project': name, 'provider': 'claude', 'cwd': str(clone)}, timeout=240)
    manual = wait(lambda: next((a for a in sandbox_agents(owner) if a['state'] == 'idle' and a.get('session_id')),
                               None), 'the agent to adopt', timeout=120)
    time.sleep(max(0, untrusted + 3 - time.monotonic()))
    assert not declared('lead') and not declared('helper') and len(sandbox_agents(owner)) == 1 \
        and states() == {'lead': 'untrusted', 'helper': 'untrusted'}, \
        f'an untrusted file started agents: {states()} {sandbox_agents(owner)}'
    print('PASS the host reads a sandbox project\'s vendetta.toml from its repository\'s main; untrusted, '
          'it runs nothing')
    # Listed under its project's record, which a rename moves it with.
    owner.call('project_set', {'id': found['id'], 'name': 'Renamed shop'})
    wait(lambda: (ours() or {}).get('project') == 'Renamed shop',
         lambda: f'the file under the renamed record: {ours()}', timeout=90)
    owner.call('project_set', {'id': found['id'], 'name': name})
    wait(lambda: (ours() or {}).get('project') == name, lambda: f'the file under its name again: {ours()}',
         timeout=90)
    print('PASS a sandbox project\'s file lists under its record\'s name, renamed with it')
    adopted = owner.call('adopt_declared', {'folder': folder, 'id': 'lead', 'agent': manual['conversation_key'],
                                            'hash': found['hash']})
    assert adopted['conversation_key'] == manual['conversation_key'], adopted
    assert states()['lead'] == 'untrusted', ours()
    print('PASS the owner adopts a running agent as a declared one before trusting')

    owner.call('trust_project', {'folder': folder, 'trusted': True, 'hash': found['hash']})
    wait(lambda: states() == {'lead': 'running', 'helper': 'running'},
         lambda: f'the declared agents to run: {ours()}', timeout=240)
    lead, helper = declared('lead'), declared('helper')
    # The helper names no harness: it takes the image's, not the worker's default.
    assert helper['provider'] == 'claude', helper
    assert lead['conversation_key'] == manual['conversation_key'], (lead, manual)
    assert len(sandbox_agents(owner)) == 2, sandbox_agents(owner)
    assert lead['sandbox']['name'] == name and helper['sandbox']['name'] == name, (lead, helper)
    assert lead['process_key'].startswith(f'vendetta:machine:v1/{len(name)}:{name}/'), lead

    def in_team():
        member = declared('helper')
        managers = owner.call('teams')['managers'].get(member['conversation_key']) or []
        return declared('lead')['conversation_key'] in managers and member.get('muted') and member
    helper = wait(in_team, 'the helper muted in the lead\'s team', timeout=90)
    lead = declared('lead')
    history = owner.call('read_agent_history', {'id': helper['id']})['messages']
    assert any('HELPER BRIEF' in m['text'] for m in history if m['owner']), history
    print('PASS trusting it starts the declared agents in the sandbox, the adopted lead kept, the member briefed '
          'and muted in its team; one naming no harness takes the image\'s')

    # The sandbox's own agents may not stop or delete a declared one.
    out = f'{clone}/.guard-out'
    command = (f'vendetta agent close {inner_key(helper["process_key"], name)} > {out} 2>&1; '
               f'vendetta agent delete {inner_key(helper["conversation_key"], name)} >> {out} 2>&1')
    # It can be busy between its idle and the send, which a busy agent refuses: sent again
    # once it is idle.
    wait(lambda: declared('lead')['state'] == 'idle'
         and owner.call('send_message', {'id': lead['id'], 'text': f'run: {command}'}).get('submitted'),
         'the lead to take its commands', timeout=120)
    said = wait(lambda: (lambda r: r.returncode == 0 and r.stdout.count('declare') >= 2 and r.stdout)(
        run([runtime, 'exec', container, 'cat', out], check=False)),
        lambda: f'the lead\'s refused commands: {run([runtime, "exec", container, "cat", out], check=False)}\n'
                f'{owner.call("read_agent_history", {"id": lead["id"]})["messages"][-4:]}', timeout=120)
    still = declared('helper')
    assert still and still['process_key'] == helper['process_key'] and states()['helper'] == 'running', (said, still)
    print('PASS the sandbox refuses its own agents stopping or deleting a declared agent')

    # An exit in the sandbox is resumed there, in the same conversation.
    run([runtime, 'exec', container, 'kill', str(helper['sandbox']['pid'])])
    again = wait(lambda: (lambda a: a and a['process_key'] != helper['process_key'] and a)(declared('helper')),
                 'the helper resumed in the sandbox', timeout=180)
    assert again['conversation_key'] == helper['conversation_key'], (again, helper)
    print('PASS a declared agent that exits in the sandbox is resumed there')

    # The owner's stop pauses it; start_declared starts it again.
    owner.call('close_agent', {'id': again['id']}, timeout=120)
    wait(lambda: states().get('helper') == 'paused', lambda: f'the helper paused: {ours()}', timeout=60)
    # Restarts are a second apart here (VENDETTA_TEST_FAST_RESTARTS): none in three of them,
    # while the lead's schedule runs.
    paused = time.monotonic()

    schedules = {r['schedule']['source']['id']: r['schedule'] for r in owner.call('list_schedules')['schedules']
                 if (r['schedule'].get('source') or {}).get('folder') == folder}
    assert set(schedules) == {'ping', 'daily'}, schedules
    wait(lambda: declared('lead')['state'] == 'idle', 'the lead to idle', timeout=120)
    ran = owner.call('run_schedule', {'id': schedules['ping']['id']}, timeout=120)
    wait(lambda: any('PING THE LEAD' in m['text'] for m in
                     owner.call('read_agent_history', {'id': declared('lead')['id']})['messages'] if m['owner']),
         lambda: f'the schedule\'s prompt in the lead: the run said {ran}; the lead is '
                 f'{declared("lead")["state"]}, its last messages '
                 f'{owner.call("read_agent_history", {"id": declared("lead")["id"]})["messages"][-3:]}',
         timeout=120)
    print('PASS a file schedule for a declared agent prompts it in the sandbox')

    time.sleep(max(0, paused + 3 - time.monotonic()))
    assert not declared('helper') and states().get('helper') == 'paused', \
        f'a paused declared agent was started again: {ours()}'
    owner.call('start_declared', {'folder': folder, 'id': 'helper'})
    wait(lambda: states().get('helper') == 'running' and declared('helper'), 'the helper started again', timeout=180)
    print('PASS the owner\'s stop pauses a sandbox\'s declared agent, and start_declared resumes it')

    def reused():
        return [a for a in sandbox_agents(owner) if not a.get('declared')]
    assert not reused(), reused()
    owner.call('run_schedule', {'id': schedules['daily']['id']}, timeout=300)
    first = wait(lambda: (lambda a: a and a[0]['state'] == 'idle' and a[0])(reused()), 'the reusing run\'s agent',
                 timeout=180)
    owner.call('run_schedule', {'id': schedules['daily']['id']}, timeout=300)

    def prompted():
        listed = reused()
        if len(listed) != 1 or listed[0]['state'] != 'idle':
            return None
        runs = [m for m in owner.call('read_agent_history', {'id': listed[0]['id']})['messages']
                if m['owner'] and 'REUSED RUN' in m['text']]
        return len(runs) == 2 and listed[0]
    second = wait(prompted, 'the second run in the same conversation', timeout=180)
    assert second['conversation_key'] == first['conversation_key'], (first, second)
    print('PASS a reusing schedule in a sandbox prompts the conversation its first run started')

    # Untrusted, its agents run on as ordinary agents; the test stops them.
    owner.call('trust_project', {'folder': folder, 'trusted': False})
    wait(lambda: not declared('lead') and not declared('helper'), 'the agents no longer declared', timeout=60)
    for agent in sandbox_agents(owner):
        owner.call('close_agent', {'id': agent['id']}, timeout=120)
    wait(lambda: not sandbox_agents(owner), 'the sandbox\'s agents to stop', timeout=120)
    run([*agent_exec, 'rm', '-f', out])
    project_file.unlink()
    print('PASS untrusting it leaves its agents running as ordinary ones')


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--runtime', choices=['docker', 'podman'], default='docker')
    parser.add_argument('--keep', action='store_true', help='keep the scratch folder')
    parser.add_argument('--people', action='store_true', help='two people\'s sandboxes (Podman)')
    options = parser.parse_args()
    runtime = options.runtime
    assert BINARY.is_file(), f'Build the test binaries first, then python3 tests/fixtures/sandbox_build.py: {BINARY}'
    assert shutil.which(runtime), f'{runtime} is not installed'
    if options.people:
        assert runtime == 'podman', 'people\'s sandboxes are rootless Podman\'s'
        return people_main(options)
    prefix = f'vendetta-test-{os.getpid()}-'
    name = 'demo'
    container = prefix + name
    scratch = Path(tempfile.mkdtemp(prefix='vt-m-', dir=os.environ.get('VENDETTA_TEST_TMP')))
    env = dict(os.environ)
    for variable in ('TMUX', 'TMUX_PANE', 'VENDETTA_CONTROL_SOCKET', 'VENDETTA_CONFIG'):
        env.pop(variable, None)
    # Unix socket paths are short; the runtime folder stays in /tmp.
    runtime_dir = Path(tempfile.mkdtemp(prefix='mxm-'))
    # A silent link closes after 30 s. A live one answers the worker's ping every 2 s (its
    # longest quiet, with all five container tests at once, was under 3 s): 6 s is safe here.
    env['VENDETTA_TEST_LINK_SILENCE_MS'] = '6000'
    # A file written inside a sandbox wakes no host watch: it is read every 30 s, here 2 s.
    env['VENDETTA_TEST_PROJECT_READ_MS'] = '2000'
    # The admin reads sandboxes' and people's own names, which win over its shared ones, every 15 s.
    env['VENDETTA_TEST_SHARED_STATUS_MS'] = '2000'
    # The official apps, as install.sh puts them; the data folder stays the user's, where
    # rootless Podman keeps its containers.
    shutil.copytree(ROOT / 'marketplace', scratch / 'marketplace/vendetta')
    env['VENDETTA_TEST_MARKETPLACE'] = str(scratch / 'marketplace')
    # The owner's own git reaches the stand-in git host's repositories by their https URLs,
    # as a clone for a new container place does before the git proxy takes over inside.
    (scratch / 'global.gitconfig').write_text(
        f'[url "file://{scratch}/forge/"]\n\tinsteadOf = https://{git_proxy.HOST}/\n'
        '[protocol "file"]\n\tallow = always\n')
    env.update(XDG_STATE_HOME=str(scratch / 'state'), XDG_CONFIG_HOME=str(scratch / 'config'),
               XDG_RUNTIME_DIR=str(runtime_dir), VENDETTA_TEST_FAST_RESTARTS='1',
               # The worker's own git config, which a git-host provider includes into.
               GIT_CONFIG_GLOBAL=str(scratch / 'global.gitconfig'))
    tmux_socket = runtime_dir / 'tmux.sock'
    repo = scratch / name
    marker = scratch / 'MARKER'
    relay_socket = runtime_dir / 'relay.sock'
    (scratch / 'relay.py').write_text(RELAY)
    model, proxy_table = proxy_fixture(scratch)
    forge, git_table = git_fixture(scratch)
    # A stand-in GitHub for the person's own GitHub provider.
    github.state['root'] = scratch / 'github'
    hub = github.http.server.ThreadingHTTPServer(('127.0.0.1', 0), github.GitHub)
    threading.Thread(target=hub.serve_forever, daemon=True).start()
    hub_url = f'http://127.0.0.1:{hub.server_address[1]}'
    github_table = (f'\n[plugins.github]\nclient_id = "Ov23liTEST"\nweb = "{hub_url}"\n'
                    f'api = "{hub_url}"\ngit = "{hub_url}"\n')
    # The admin's skills and MCP servers, fixtures: one skill and a stand-in
    # stdio server whose environment carries a mark only the admin's side has.
    shared_admin = scratch / 'admin-claude'
    (shared_admin / 'skills/sandbox-notes').mkdir(parents=True)
    (shared_admin / 'skills/sandbox-notes/SKILL.md').write_text(
        '---\nname: sandbox-notes\ndescription: Notes for sandboxes\n---\nbody\n')
    shared_tools = scratch / 'shared-tools.json'
    shared_tools.write_text(json.dumps(['ping']))
    (scratch / 'admin-claude.json').write_text(json.dumps({'mcpServers': {'stand': {
        'command': sys.executable, 'args': [str(STAND_IN), 'stdio', str(shared_tools)],
        'env': {'STAND_MARK': SHARED_MARK}}}}))
    share_table = f'''
[plugins.tools]
credentials = "{scratch / 'claude-login' / '.credentials.json'}"
claude_dir = "{shared_admin}"
agents_dir = "{scratch / 'admin-agents'}"
claude_json = "{scratch / 'admin-claude.json'}"
'''
    # A workflow of the host's for the sandbox's project: its agents read it from the host.
    sandboxed = scratch / 'sandboxed-workflow'
    sandboxed.mkdir()
    (sandboxed / 'vendetta-workflow.toml').write_text(
        'vendetta_workflow = 1\nname = "sandboxed"\nversion = "1.0.0"\n[instructions]\nall = "all.md"\n')
    (sandboxed / 'all.md').write_text('HOST WORKFLOW RULES\n')
    config = scratch / 'config.toml'
    config.write_text(owned_worker.tmux_table(tmux_socket) + proxy_table + share_table + git_table + github_table + f'''
[workflows.sandboxed]
path = "{sandboxed}"
projects = ["{name}"]

[sandboxes]
runtime = "{runtime}"
image = "{prefix}sandbox"
registry = ""
prefix = "{prefix}"
memory = "1g"
instructions = "Pull before you start."
checkouts = "{scratch}/checkouts"

# A harness the sandbox's image lacks: one naming none takes the image's.
[harnesses]
default = "opencode"

[plugins.diff]

[plugins.apps]

[plugins.relay]
command = ["{sys.executable}", "{scratch / 'relay.py'}"]
listen = "{relay_socket}"
''')
    owned_worker.sandbox_projects(env, {name: repo})
    cli = [str(BINARY), '--config', str(config), 'sandbox']
    tag = None
    # The image's base, removed again if this run is what pulled it.
    base = 'quay.io/fedora/fedora-bootc:45'
    had_base = run([runtime, 'image', 'inspect', base], check=False).returncode == 0
    try:
        run(['git', 'init', '-q', '-b', 'main', str(repo)])
        run(['git', '-C', str(repo), '-c', 'user.name=o', '-c', 'user.email=o@x', 'commit', '-q',
             '--allow-empty', '-m', 'init'])
        built = run([*cli, 'image', 'build'], env=env, timeout=900)
        assert "Checked the Claude proxy's socket mode" in built.stdout, built.stdout[-2000:]
        tag = json.loads((scratch / 'state/vendetta/sandboxes/image.json').read_text())['tag']
        run([*cli, 'create', name], env=env)
        print('PASS image build with its Claude proxy check, and sandbox create')

        clone = scratch / 'state/vendetta/sandboxes' / name / name
        inside = [runtime, 'exec', container]
        wait(lambda: run([*inside, 'tmux', '-L', 'vendetta', 'has-session', '-t', name], check=False).returncode == 0,
             'the sandbox\'s tmux session')
        # Claude inside runs the proxy's socket mode and holds no login.
        environment = run([*inside, 'env']).stdout
        for line in ('ANTHROPIC_UNIX_SOCKET=/run/vendetta-link/claude/claude.sock', 'ANTHROPIC_BASE_URL=http://localhost',
                     'CLAUDE_CODE_OAUTH_TOKEN=ssh-placeholder', 'CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1'):
            assert line in environment.splitlines(), (line, environment)
        assert TOKEN not in environment
        assert run([*inside, 'sh', '-c', 'test -e "$CLAUDE_CONFIG_DIR/.credentials.json"'],
                   check=False).returncode != 0
        # [sandboxes] instructions: Claude's managed CLAUDE.md, read-only to agents.
        managed = [*inside, 'cat', '/etc/claude-code/CLAUDE.md']
        assert run(managed).stdout == 'Pull before you start.\n'
        assert run([runtime, 'exec', '-u', 'agent', container, 'sh', '-c',
                    'echo x > /etc/claude-code/CLAUDE.md'], check=False).returncode != 0
        print('PASS instructions reach the sandbox read-only')
        # Its agents list the three Vendetta skills at the binary's version, written at start.
        for skill in ('vendetta', 'vendetta-teams', 'vendetta-pages', 'vendetta-alerts'):
            listed = run([*inside, 'sh', '-c', f'cat "$CLAUDE_CONFIG_DIR/skills/{skill}/SKILL.md"']).stdout
            assert listed == (ROOT / 'integrations/skills' / skill / 'SKILL.md').read_text(), skill
        print('PASS a sandbox agent\'s skills folder holds the vendetta, teams, pages, and alerts skills at the binary\'s version')
        # The clone's config is the container's: a host git that read it would touch MARKER.
        run([*inside, 'git', '-C', str(clone), 'config', 'core.fsmonitor', f'touch {marker}'])
        for hook in ('post-receive', 'pre-receive', 'post-update', 'reference-transaction', 'post-checkout'):
            path = clone / '.git/hooks' / hook
            # Inside, the marker's folder does not exist; the hook still succeeds.
            path.write_text(f'#!/bin/sh\ntouch {marker} 2>/dev/null\nexit 0\n')
            path.chmod(0o755)

        run(['tmux', '-S', str(tmux_socket), '-f', '/dev/null', 'new-session', '-d', '-s', name,
             '-x', '160', '-y', '45', '-c', str(scratch)], env=env)
        with owned_worker.worker(BINARY, tmux_socket, config, env, scratch / 'worker.log') as worker:
            client = owned_worker.Control(env)
            owner = Owner(relay_socket)
            sandboxes = wait(lambda: [m for m in owner.call('list_sandboxes')['sandboxes']
                                     if m['state'] == 'running'], 'the sandbox to link')
            assert sandboxes[0]['name'] == name and sandboxes[0]['image_current'], sandboxes
            # Its runtime describes it, once asked: every sandbox is Linux.
            assert sandboxes[0]['os'] == 'linux' and sandboxes[0]['tags'] == [], sandboxes
            assert owner.call('list_sandboxes')['host']['os'] == 'linux'
            print('PASS the worker links the running sandbox (list_sandboxes), its os and the host\'s')
            # The Resources page's figures: the runtime's CPU and memory, and the layer's size.
            stats = owner.call('sandbox_stats', {'disk': True})['sandboxes']
            assert [m['name'] for m in stats] == [name] and stats[0]['state'] == 'running', stats
            assert 0 <= stats[0]['cpu'] <= 1 and 0 < stats[0]['memory'] <= stats[0]['memory_limit'], stats
            assert stats[0]['disk'] >= 0, stats
            assert 'disk' not in owner.call('sandbox_stats', {})['sandboxes'][0]
            print('PASS sandbox_stats reads the running sandbox\'s CPU, memory and its limit, and its disk when asked')
            # The worker writes changed instructions where the running sandbox reads them.
            config.write_text(config.read_text().replace('Pull before you start.', 'Push when done.'))
            wait(lambda: run(managed, check=False).stdout == 'Push when done.\n', 'the changed instructions',
                 timeout=60)
            print('PASS changed instructions reach the running sandbox')
            socket = scratch / 'state/vendetta/sandboxes' / name / 'claude/claude.sock'
            wait(socket.exists, 'the Claude proxy\'s socket for the sandbox')

            receipt = owner.call('create_agent', {'project': name, 'provider': 'claude', 'cwd': str(repo)},
                                 timeout=240)
            assert receipt['sandbox']['name'] == name, receipt
            agent = wait(lambda: next((a for a in sandbox_agents(owner) if a['state'] == 'idle'), None),
                         'the sandbox agent to idle', timeout=120)
            assert agent['pid'] == 0 and agent['pane'] == '' and agent['sessions'] == [], agent
            assert agent['sandbox']['pid'] > 0 and agent['sandbox']['pane'].startswith('%'), agent
            assert agent['process_key'].startswith(f'vendetta:machine:v1/{len(name)}:{name}/'), agent
            assert agent['project'] == name, agent
            # The container's processes never show as the host's own agents.
            assert all(a.get('sandbox') for a in owner.call('list_agents')['agents']
                       if a['provider'] == 'claude'), 'a container process was listed as a host agent'
            print('PASS create_agent in a sandbox project starts the agent inside, listed with sandbox')
            # The sandbox's worker files its clone as a record; the host keeps it on the sandbox's place.
            clone_path = str(scratch / 'state/vendetta/sandboxes' / name / name)
            agent = wait(lambda: next((a for a in sandbox_agents(owner) if a.get('project_id')), None),
                         'the sandbox agent\'s project_id', timeout=30)
            # Its clone is the sandbox's own project, whatever repository it was made from.
            assert agent['project_id'].startswith(f'local:{name}:'), agent
            assert agent['checkout'] == {'place': name, 'path': clone_path}, agent

            def filed():
                record = next((p for p in owner.call('list_projects')['projects'] if p['id'] == agent['project_id']),
                              None)
                return record if record and any(c['place'] == name for c in record['checkouts']) else None
            record = wait(filed, 'the sandbox\'s record among the host\'s projects', timeout=30)
            assert record['name'] == agent['project'] and record['default_place'] == name, record
            assert [c['path'] for c in record['checkouts'] if c['place'] == name] == [clone_path], record
            print('PASS the sandbox reports its checkout: the host files it on the sandbox\'s place, and the agent '
                  'shows its record\'s name')
            placed = owner.call('create_agent', {'provider': 'claude', 'project_id': agent['project_id'],
                                                 'check_only': True})
            assert placed['place'] == name and placed['checkout'] == clone_path, placed
            assert placed['sandbox'] == name, placed
            print('PASS a launch by its record goes to the sandbox, its default place, in its clone')
            # The repository it was made from is its checkout here once an agent runs in it (a fake
            # Claude): a launch there stays on this host, though the sandbox shares the project's name.
            fake = scratch / 'here-bin'
            fake.mkdir()
            (fake / 'claude').symlink_to(sys.executable)
            run(['tmux', '-S', str(tmux_socket), 'new-window', '-d', '-t', name, '-n', 'here', '-c', str(repo),
                 f'{fake / "claude"} -c "import time; time.sleep(300)"'], env=env)
            wait(lambda: (lambda r: r and any(c['place'] == 'host' and c['path'] == str(repo)
                                              for c in r['checkouts']))(filed()),
                 lambda: f'the repository as its checkout here: {filed()}', timeout=60)
            here = owner.call('create_agent', {'provider': 'claude', 'project_id': agent['project_id'],
                                               'place': 'host', 'check_only': True})
            assert here['place'] == 'host' and here['checkout'] == str(repo) and 'sandbox' not in here, here
            run(['tmux', '-S', str(tmux_socket), 'kill-window', '-t', f'{name}:here'], env=env)
            print('PASS a launch by its record on the host starts in its checkout here, not in the sandbox')
            # The host asks for approval by default; a sandbox's agents still run without prompts.
            argv = run([runtime, 'exec', container, 'cat', f'/proc/{agent["sandbox"]["pid"]}/cmdline']
                       ).stdout.split('\0')
            assert '--dangerously-skip-permissions' in argv, argv
            print('PASS a sandbox launch passes Claude its YOLO flag, whatever the host default')

            # The overview shows it, in its project.
            overview = owner.call('overview')
            listed = [a for key in ('attention', 'running', 'ready') for a in overview[key]
                      if a.get('process_key') == agent['process_key']]
            assert listed and listed[0]['project'] == name, f'the sandbox agent is not in the overview: {overview}'
            print('PASS the overview shows the sandbox agent in its project')

            attach_ids = run(['tmux', '-S', str(tmux_socket), 'list-panes', '-a', '-F', '#{pane_id}'],
                             env=env).stdout.split()
            assert receipt['pane'] in attach_ids and receipt['target'].endswith('.' + receipt['pane']), receipt
            assert receipt['sandbox']['pane'].startswith('%') and receipt['sandbox']['host_pane'] == receipt['pane'], receipt
            print('PASS a sandbox launch\'s receipt names the host attach pane, and the sandbox\'s own under sandbox')

            host_panes = run(['tmux', '-S', str(tmux_socket), 'list-panes', '-a', '-F',
                              '#{pane_id} #{window_name} #{pane_start_command}'], env=env).stdout
            assert 'attach-session' in host_panes and 'Agents' in host_panes, host_panes
            print('PASS the host project\'s Agents window has the attach pane')

            handle = next(a['id'] for a in sandbox_agents(client) if a['process_key'] == agent['process_key'])
            cursor = client.call('read_agent_messages', {'id': handle})['cursor']
            sent = client.call('send_message', {'id': handle, 'text': 'hello sandbox'})
            assert 'error' not in sent, sent

            def replied():
                listed = [a for a in sandbox_agents(client) if a['process_key'] == agent['process_key']]
                if not listed or listed[0]['state'] != 'idle':
                    return None
                read = client.call('read_agent_messages', {'id': handle, 'cursor': cursor})
                return any('SYNTHETIC REPLY' in m.get('text', '') for m in read['messages']) and read
            read = wait(replied, 'the sandbox agent\'s reply', timeout=120)
            assert all(m.get('final_reference', {}).get('sandbox') == name
                       for m in read['messages'] if m.get('final_reference')), read
            history = client.call('read_agent_history', {'id': handle})
            assert any('hello sandbox' in m['text'] for m in history['messages'] if m['owner']), history
            print('PASS send_message and read_agent_messages through the link')
            served = (scratch / 'model.log').read_text()
            assert 'auth-prefix Bearer sk-ant-' in served and 'ssh-pla' not in served, served[-2000:]

            def proxied():
                status = owner.call('claude_login')
                target = next((t for t in status['targets'] if t['id'] == f'sandbox:{name}'), {})
                return target.get('requests', 0) > 0 and target['state'] == 'active' and target
            wait(proxied, 'the proxy to report the sandbox\'s requests')
            print('PASS the sandbox\'s Claude reaches the API only through the Claude proxy, with the admin\'s token')

            # vendetta diff inside the sandbox: the agent's own command reaches the host's plugin.
            agent_git = [runtime, 'exec', '-u', 'agent', container, 'git', '-C', str(clone),
                         '-c', 'user.name=a', '-c', 'user.email=a@example.invalid', '-c', 'commit.gpgsign=false']
            run([*agent_git, 'checkout', '-q', '-b', 'sandbox-fix'])
            run([runtime, 'exec', '-u', 'agent', container, 'sh', '-c', f'echo fixed > {clone}/fix.txt'])
            run([*agent_git, 'add', 'fix.txt'])
            run([*agent_git, 'commit', '-q', '-m', 'Fix it in the sandbox'])

            def ran(text):
                before = client.call('read_agent_messages', {'id': handle})['cursor']
                assert 'error' not in client.call('send_message', {'id': handle, 'text': text})
                return wait(lambda: (lambda listed: listed and listed[0]['state'] == 'idle'
                                     and client.call('read_agent_messages', {'id': handle, 'cursor': before})['messages']
                                     and True)([a for a in sandbox_agents(client) if a['process_key'] == agent['process_key']]),
                            f'the agent to run {text}', timeout=120)

            ran('run: vendetta diff open "Fix it in the sandbox"')
            changes = wait(lambda: [c for c in client.call('plugin_call', {'plugin': 'diff', 'action': 'list',
                                                                            'args': {'all': True}})['changes']
                                    if c['title'] == 'Fix it in the sandbox'], 'the sandbox agent\'s change')
            change = changes[0]
            assert change['owner'] == agent['conversation_key'] and change['branch'] == 'sandbox-fix', change
            assert change['commits'] == 1, change
            work = client.call('ui_page', {'plugin': 'diff', 'page': f'work-{change["id"]}'})
            notice = next(n for n in work['nodes'].values() if n.get('kind') == 'notice')
            assert f'in the sandbox {name}' in notice['text'], notice
            assert not any(n.get('kind') == 'diff_file' for n in work['nodes'].values()), 'a sandbox\'s work tree was read'
            branch_page = client.call('ui_page', {'plugin': 'diff', 'page': f'change-{change["id"]}'})
            assert any(n.get('kind') == 'diff_file' and n['path'] == 'fix.txt' for n in branch_page['nodes'].values())
            print('PASS vendetta diff inside a sandbox opens the agent\'s change on the host; its work tree stays unread')

            # vendetta apps inside the sandbox: use runs on the host's plugin, and the state round-trips.
            ran('run: vendetta apps use vendetta/gym-log')
            used = wait(lambda: [i for i in client.call('plugin_call', {'plugin': 'apps', 'action': 'active',
                                                                         'args': {}})['instances']
                                 if i['chat'] == agent['conversation_key']], 'the sandbox agent\'s gym log')[0]
            host_state = Path(used['state_file'])
            assert host_state.parent == scratch / 'state/vendetta/pages' and Path(used['file']).is_file(), used
            shipped = json.loads((ROOT / 'marketplace/gym-log/state.json').read_text())
            assert json.loads(host_state.read_text()) == shipped
            # The owner logs a set on the page: the app saves beside the host's page.
            logged = {**shipped, 'log': ['the owner logged a set']}
            host_state.write_text(json.dumps(logged))
            ran(f'run: vendetta apps state {used["page"]} > {clone}/read.json')
            assert json.loads(run([*inside, 'cat', f'{clone}/read.json']).stdout) == logged
            # The agent writes the next plan; the page's log stays.
            plan = {**shipped, 'log': [], 'next': 'the sandbox agent\'s plan'}
            run([runtime, 'exec', '-i', container, 'sh', '-c', f'cat > {clone}/plan.json'], input=json.dumps(plan))
            assert json.loads(run([*inside, 'cat', f'{clone}/plan.json']).stdout) == plan
            ran(f'run: vendetta apps state {used["page"]} --set {clone}/plan.json')
            saved = wait(lambda: (lambda s: s.get('next') and s)(json.loads(host_state.read_text())),
                         'the agent\'s plan in the host\'s state')
            assert saved['log'] == ['the owner logged a set'], saved
            print('PASS vendetta apps inside a sandbox uses the gym log on the host; the owner\'s save reaches the agent and '
                  'its plan the page, the page\'s log kept')

            # Its workflows are the host's, for the sandbox's project.
            ran(f'run: vendetta workflow mine --json > {clone}/workflows.json')
            mine = json.loads(run([*inside, 'cat', f'{clone}/workflows.json']).stdout)
            assert 'HOST WORKFLOW RULES' in mine['text'] and mine['project'] == name, mine
            assert mine['roles'] == ['agent'], mine
            print('PASS a sandbox agent reads the host\'s workflows for the sandbox\'s project')

            # A turn that commits on a branch in no change: the change opens itself.
            git_as = f'git -C {clone} -c user.name=a -c user.email=a@example.invalid -c commit.gpgsign=false'
            ran(f'run: {git_as} checkout -q -b sandbox-other && echo more > {clone}/more.txt && '
                f'{git_as} add more.txt && {git_as} commit -q -m "More work"')
            other = wait(lambda: [c for c in client.call('plugin_call', {'plugin': 'diff', 'action': 'list',
                                                                          'args': {'all': True}})['changes']
                                  if c['branch'] == 'sandbox-other'], 'the change opened at turn end', timeout=60)
            assert other[0]['owner'] == agent['conversation_key'], other
            assert not [p for p in owner.call('prompts', {'conversation_key': agent['conversation_key']})['prompts']
                        if p.get('origin', {}).get('kind') == 'plugin'], 'no Changes prompt'
            print('PASS a sandbox agent ending a turn with commits on a branch in no change gets one opened')

            # Images and pages are the sandbox's to load: they arrive as bytes.
            png = tiny_png()
            run([*inside, 'sh', '-c', f'printf "%s" "{png.hex()}" | python3 -c "import sys;'
                 f'sys.stdout.buffer.write(bytes.fromhex(sys.stdin.read()))" > {clone}/plot.png'])
            cursor = client.call('read_agent_messages', {'id': handle})['cursor']
            client.call('send_message', {'id': handle, 'text': 'please send image'})

            def imaged():
                read = client.call('read_agent_messages', {'id': handle, 'cursor': cursor})
                return next((m for m in read['messages'] if m.get('images')), None)
            message = wait(imaged, 'a reply with its image', timeout=120)
            assert message['images'][0]['mime_type'] == 'image/png' and not message.get('image_refs'), message
            image = client.call('read_agent_file_image', {'id': handle, 'path': f'{clone}/plot.png'})
            assert image['image']['mime_type'] == 'image/png', image
            pages = '/home/agent/.local/state/vendetta/pages'
            run([*inside, 'sh', '-c', f'mkdir -p {pages} && echo "<p>hi</p>" > {pages}/plan.html'])
            page = client.call('read_agent_page', {'id': handle, 'page': 'plan'})
            assert base64.b64decode(page['data']).startswith(b'<p>hi'), page
            assert client.call('read_agent_page', {'id': handle, 'page': '../x'}, error=True)
            print('PASS reply images, /photo files, and pages come from the sandbox as bytes')

            wait(lambda: any(a['process_key'] == agent['process_key'] and a['state'] == 'idle'
                             for a in sandbox_agents(client)), 'idle before an image', timeout=120)
            sent = client.call('send_image', {'id': handle, 'text': 'look at this', 'images': [
                {'mime_type': 'image/png', 'data': base64.b64encode(png).decode()}]})
            assert sent.get('rejected') is not True, sent
            wait(lambda: any(m['owner'] and 'private local image file' in m['text']
                             for m in client.call('read_agent_history', {'id': handle})['messages']),
                 'the photo prompt inside', timeout=60)
            print('PASS send_image reaches a Claude sandbox agent as a private file inside the sandbox')

            schedule = {'id': 'sandbox-run', 'on_demand': True, 'new': True, 'provider': 'claude',
                        'cwd': str(repo), 'tmux_session': name, 'prompt': 'scheduled hello'}
            owner.call('create_schedule', schedule)
            outcomes = owner.call('run_schedule', {'id': 'sandbox-run'}, timeout=300)['outcomes']
            assert outcomes and outcomes[0]['status'] not in ('failed', 'blocked_uncertain', 'uncertain'), outcomes

            def scheduled():
                for listed in sandbox_agents(client):
                    if listed['process_key'] == agent['process_key']:
                        continue
                    history = client.call('read_agent_history', {'id': listed['id']})
                    if any(m['owner'] and 'scheduled hello' in m['text'] for m in history['messages']):
                        return listed
                return None
            ran = wait(scheduled, 'the scheduled prompt in a new sandbox agent', timeout=120)
            owner.call('delete_schedule', {'id': 'sandbox-run'})
            # It dies, so no hook of its journals the end: once
            # list_agents drops it, its history already reads exited.
            run([*inside, 'kill', '-KILL', str(ran['sandbox']['pid'])])
            def gone():
                agents = owner.call('list_agents')['agents']
                history = owner.call('list_history')['entries']
                if any(a['process_key'] == ran['process_key'] for a in agents):
                    return None
                return history
            history = wait(gone, 'the closed agent to leave list_agents', timeout=60, every=.05)
            stale = [e for e in history if e['process_key'] == ran['process_key'] and not e['exited']]
            assert not stale, stale
            print('PASS a schedule in a sandbox project runs a new agent inside, and its exit reads in both listings at once')

            # A host agent's agent in the sandbox is its muted member (#259): listed beneath it, its
            # finished turn relayed to it with the reply read through the link, and released by it.
            watcher = Owner(relay_socket)
            watcher.call('subscribe', {'topics': ['activity']})
            if not (scratch / 'claude').exists():
                (scratch / 'claude').symlink_to(sys.executable)
            team_probe = scratch / 'team_probe.py'
            team_result = scratch / 'team_probe.json'
            release = scratch / 'team_release'
            team_probe.write_text(TEAM_PROBE)
            run(['tmux', '-S', str(tmux_socket), 'new-window', '-d', '-t', name, '-n', 'team-probe',
                 f'{scratch / "claude"} {team_probe} {team_result} {name} {repo} '
                 f'{owned_worker.control_socket(env)} {release}; sleep 120'], env=env)
            probed = json.loads(wait(lambda: team_result.exists() and team_result.read_text(),
                                     'the host manager\'s sandbox agent', timeout=300))
            created = probed['created']
            assert created.get('team') is True and created.get('muted') is True, probed
            member_process = created['process_key']
            assert member_process.startswith(f'vendetta:machine:v1/{len(name)}:{name}/'), created
            manager = next(a for a in owner.call('list_agents')['agents']
                           if a['pid'] == probed['pid'])['conversation_key']

            def finished():
                events = owner.call('activity', {'after': 0})['events']
                return next((e for e in events if e['process_key'] == member_process
                             and e['kind'] == 'finished'), None)
            try:
                event = wait(finished, 'the sandbox member\'s finished turn in the activity feed', timeout=180)
            except AssertionError:
                raise AssertionError(json.dumps({'activity': owner.call('activity', {'after': 0}),
                                                 'teams': owner.call('teams')})[:6000])
            assert event['route']['managers'] == [manager] and not event['route']['owner'], event
            assert 'SYNTHETIC REPLY' in event['text'], event
            member = next(a for a in sandbox_agents(owner) if a['process_key'] == member_process)
            assert manager in member['managers'] and member['muted'] is True, member
            assert member['conversation_key'] in owner.call('teams')['managers'], owner.call('teams')
            print('PASS a host agent\'s agent in a sandbox is its muted member: listed beneath it, and its finished '
                  'turn reaches it, not the owner, with the reply read through the link')
            release.write_text(member['conversation_key'])
            probed = wait(lambda: (lambda r: 'released' in r and r)(json.loads(team_result.read_text())),
                          'the host manager\'s release', timeout=60)
            assert probed['released'].get('released'), probed
            assert not any(a['process_key'] == member_process and manager in a.get('managers', [])
                           for a in sandbox_agents(owner)), sandbox_agents(owner)
            print('PASS the host manager releases its sandbox member')
            run(['tmux', '-S', str(tmux_socket), 'kill-window', '-t', f'{name}:team-probe'], env=env)
            run([*inside, 'kill', '-KILL', str(member['sandbox']['pid'])])
            wait(lambda: not any(a['process_key'] == member_process for a in owner.call('list_agents')['agents']),
                 'the sandbox member to leave list_agents', timeout=60)
            # Told once, from the sandbox's activity feed; never again from the host's listing (#379).
            told = [e for e in owner.call('activity', {'after': 0})['events']
                    if e['process_key'] == member_process and e['kind'] == 'finished']
            assert len(told) == 1, told
            print('PASS the sandbox member\'s turn reaches its host manager once')
            watcher.close()

            # Claude lets its Mod reach the helper only once its organization's policy has loaded
            # through the proxy (#240): until then the agent reads unknown. Held past create's
            # wait, the first message is held and goes, once, as soon as the agent takes input.
            fresh_proxy(worker, client, name)
            (scratch / 'policy-hold').write_text(str(time.time() + 45))
            held = owner.call('create_agent', {'project': name, 'provider': 'claude', 'cwd': str(repo),
                                               'prompt': 'held first hello'}, timeout=240)
            assert held.get('prompt_held') is True and 'prompted' not in held, held

            def answered():
                listed = next((a for a in sandbox_agents(client) if a['process_key'] == held['process_key']), None)
                if not listed or listed['state'] != 'idle':
                    return None
                history = client.call('read_agent_history', {'id': listed['id']})['messages']
                said = [m for m in history if m['owner'] and 'held first hello' in m['text']]
                replied = any(not m['owner'] and 'SYNTHETIC REPLY' in m['text'] for m in history)
                return said and replied and (listed, said)

            def unanswered():
                listed = next((a for a in sandbox_agents(client) if a['process_key'] == held['process_key']), None)
                if not listed:
                    return f'the held first message\'s reply: {held["process_key"]} not listed'
                history = client.call('read_agent_history', {'id': listed['id']})['messages']
                return (f'the held first message\'s reply: state {listed["state"]}, history '
                        f'{[(m["owner"], m["text"][:60]) for m in history]}')
            listed, said = wait(answered, unanswered, timeout=150)
            assert len(said) == 1, said
            run([*inside, 'kill', '-KILL', str(listed['sandbox']['pid'])])
            wait(lambda: not any(a['process_key'] == held['process_key'] for a in owner.call('list_agents')['agents']),
                 'the held agent to leave list_agents', timeout=60)
            print('PASS an agent still unknown when create\'s wait ends gets its first message once it takes input')

            # A manager still unknown then has its brief held the same way (#250).
            fresh_proxy(worker, client, name)
            (scratch / 'policy-hold').write_text(str(time.time() + 45))
            lead = owner.call('create_agent', {'project': name, 'provider': 'claude', 'cwd': str(repo),
                                               'manager': True, 'task': 'held manager task'}, timeout=240)
            assert lead.get('brief_held') is True and 'briefed' not in lead, lead

            def briefed():
                listed = next((a for a in sandbox_agents(client) if a['process_key'] == lead['process_key']), None)
                if not listed or listed['state'] != 'idle':
                    return None
                history = client.call('read_agent_history', {'id': listed['id']})['messages']
                told = [m for m in history if 'held manager task' in m['text']]
                replied = any(not m['owner'] and 'SYNTHETIC REPLY' in m['text'] for m in history)
                return told and replied and (listed, told)

            def unbriefed():
                listed = next((a for a in sandbox_agents(client) if a['process_key'] == lead['process_key']), None)
                if not listed:
                    return f'the held brief\'s reply: {lead["process_key"]} not listed'
                history = client.call('read_agent_history', {'id': listed['id']})['messages']
                return (f'the held brief\'s reply: state {listed["state"]}, history '
                        f'{[(m["owner"], m["text"][:60]) for m in history]}')
            listed, told = wait(briefed, unbriefed, timeout=150)
            assert len(told) == 1, told
            run([*inside, 'kill', '-KILL', str(listed['sandbox']['pid'])])
            wait(lambda: not any(a['process_key'] == lead['process_key'] for a in owner.call('list_agents')['agents']),
                 'the held manager to leave list_agents', timeout=60)
            print('PASS a manager still unknown when create\'s wait ends gets its brief once it takes input')

            screen = owner.call('screen', {'id': next(a['id'] for a in sandbox_agents(owner)
                                                      if a['process_key'] == agent['process_key'])})
            assert screen['rows'] > 0 and screen['lines'], screen
            print('PASS screen accepts a sandbox agent\'s id')

            focus = owner.call('focus_sandbox_agent', {'process_key': agent['process_key']})
            assert focus['host_pane'].startswith('%') and focus['process_key'] == agent['process_key'], focus
            print('PASS focus_sandbox_agent names the attach pane')

            # A host agent (a fake Claude in a host pane) is refused a sandbox's
            # agents' mutes and any origin claim; its prompt is its own.
            probe = scratch / 'probe.py'
            result = scratch / 'probe.json'
            probe.write_text(PROBE)
            if not (scratch / 'claude').exists():
                (scratch / 'claude').symlink_to(sys.executable)
            run(['tmux', '-S', str(tmux_socket), 'new-window', '-d', '-t', name, '-n', 'probe',
                 f'{scratch / "claude"} {probe} {result} {agent["process_key"]} {owned_worker.control_socket(env)}; sleep 60'],
                env=env)
            probed = json.loads(wait(lambda: result.exists() and result.read_text(), 'the host agent\'s probe', timeout=60))
            assert 'sandbox_unsupported' in probed['mute'], probed
            assert 'origin' in probed['claimed'], probed
            assert probed['sent'].get('submitted') is not False, probed
            try:
                wait(lambda: any(p['origin']['kind'] == 'agent' and p['conversation_key'] == agent['conversation_key']
                                 for p in owner.call('prompts')['prompts']),
                     'the host agent\'s prompt recorded as its own', timeout=30)
            except AssertionError:
                raise AssertionError(json.dumps({'prompts': owner.call('prompts'), 'probe': probed,
                                                 'agent': agent['conversation_key']})[:4000])
            run(['tmux', '-S', str(tmux_socket), 'kill-window', '-t', f'{name}:probe'], env=env)
            wait(lambda: any(a['process_key'] == agent['process_key'] and a['state'] == 'idle'
                             for a in sandbox_agents(owner)), 'idle after the probe', timeout=120)
            print('PASS a host agent cannot mute a sandbox\'s agents or claim an origin; its prompt is its own')


            # A frozen reporter never slows the host's listings; the link is replaced.
            frozen = run([*inside, 'pgrep', '-f', 'vendetta sandbox-report']).stdout.split()[0]
            run([*inside, 'kill', '-STOP', frozen])
            try:
                deadline = time.monotonic() + 90
                relinked = False
                while time.monotonic() < deadline:
                    started = time.monotonic()
                    owner.call('list_agents')
                    owner.call('list_history')
                    assert time.monotonic() - started < 3, 'a frozen sandbox slowed the host\'s listings'
                    reporters = run([*inside, 'pgrep', '-f', 'vendetta sandbox-report'],
                                    check=False).stdout.split()
                    if any(pid != frozen for pid in reporters) and \
                            owner.call('list_sandboxes')['sandboxes'][0]['state'] == 'running':
                        relinked = True
                        break
                    time.sleep(2)
                assert relinked, 'the frozen link was never replaced'
            finally:
                run([*inside, 'kill', '-CONT', frozen], check=False)
            print('PASS a frozen reporter neither stalls the host nor keeps its link')

            # A paused sandbox refuses calls about its agents up front, and the
            # caller's connection stays.
            run([runtime, 'pause', container])
            try:
                wait(lambda: 'paused' in (owner.call('list_sandboxes')['sandboxes'][0].get('error') or ''),
                     'the sandbox to read paused', timeout=30)
                for method, params in [('focus_sandbox_agent', {'process_key': agent['process_key']}),
                                       ('send_message', {'id': handle, 'text': 'x'})]:
                    started = time.monotonic()
                    refused = (owner if method == 'focus_sandbox_agent' else client).call(
                        method, params, error=True, timeout=10)
                    assert refused.startswith('sandbox_unreachable') and 'paused' in refused, refused
                    assert time.monotonic() - started < 3, f'{method} waited on a paused sandbox'
                assert owner.call('list_sandboxes')['sandboxes'], 'the connection survives a refusal'
            finally:
                run([runtime, 'unpause', container], check=False)
            wait(lambda: owner.call('list_sandboxes')['sandboxes'][0]['state'] == 'running', 'running after unpause')
            print('PASS a paused sandbox refuses its agents\' calls up front, with sandbox_unreachable')

            history = owner.call('list_history')['entries']
            ours = [e for e in history if e.get('sandbox')]
            assert ours and all(e['process_key'].startswith('vendetta:machine:v1/') for e in ours), ours
            print('PASS list_history entries of the sandbox carry wrapped keys and sandbox')

            # The reporter ends: the sandbox reads unreachable, then links again.
            run(['pkill', '-f', f'exec --interactive {container} vendetta sandbox-report'], check=False)
            wait(lambda: owner.call('list_sandboxes')['sandboxes'][0]['state'] == 'running'
                 and sandbox_agents(owner), 'the link to come back', timeout=60)
            # The killed link's reporter saw its end of input and exited: one runs, the new link's.
            wait(lambda: run([*inside, 'pgrep', '-c', '-f', 'vendetta sandbox-report'],
                             check=False).stdout.strip() == '1'
                 and owner.call('list_sandboxes')['sandboxes'][0]['state'] == 'running',
                 'exactly one reporter inside', timeout=60)
            # The new reporter serves the Claude socket again.
            probe = [*inside, 'python3', '-c', INSIDE_PROBE, json.dumps(['/run/vendetta-link/claude/claude.sock'])]
            wait(lambda: json.loads(run(probe).stdout) != [], 'the Claude socket served again', timeout=30)
            print('PASS a link that ends is restarted, and its reporter ended with it')

            owners = run([*inside, 'stat', '-c', '%U', '/usr/local/bin/vendetta', '/usr/local/bin/vendetta-terminal-tmux',
                          '/usr/local/bin/vendetta-entrypoint', '/usr/local/bin/claude']).stdout.split()
            assert owners == ['root'] * 4, owners
            reporter = run([*inside, 'pgrep', '-f', 'vendetta sandbox-report']).stdout.split()[0]
            injected = run([*inside, 'python3', '-c', f'''
try:
    open("/proc/{reporter}/fd/0", "w")
    print("opened")
except OSError as error:
    print("refused", error.errno)
''']).stdout.strip()
            assert injected.startswith('refused'), injected
            print('PASS the sandbox\'s programs are root\'s and an agent cannot write to its reporter')

            limit = run([*inside, 'cat', '/sys/fs/cgroup/memory.max']).stdout.strip()
            assert limit == str(1 << 30), f'memory.max is {limit}'
            print('PASS the sandbox runs under its memory limit')

            # The admin's own sandbox projects get only what is picked for them.
            assert run([*inside, 'printenv', 'CLAUDE_CODE_PLUGIN_DIRS']).stdout.strip() == \
                '/run/vendetta-claude/shared/plugin'
            wait(lambda: any(item['title'] == 'stand' for item in client.call(
                'sharing_sources', {'kind': 'mcp', 'to': f'project:{name}'})['items']),
                 'the plugin never listed the admin\'s servers')
            assert run([*inside, 'test', '-e', '/run/vendetta-claude/shared/plugin/skills/sandbox-notes'],
                       check=False).returncode != 0, 'a skill reached the sandbox unpicked'
            for item in ('skill:sandbox-notes', 'mcp:stand'):
                client.call('sharing_set', {'to': f'project:{name}', 'what': item, 'on': True})
            wait(lambda: run([*inside, 'cat', '/run/vendetta-claude/shared/plugin/skills/sandbox-notes/SKILL.md'],
                             check=False).stdout.count('Notes for sandboxes') == 1,
                 'the picked skill never reached the sandbox')
            mcp = wait(lambda: json.loads(run([*inside, 'cat', '/run/vendetta-claude/shared/plugin/.mcp.json']).stdout)
                       .get('mcpServers', {}).get('vendetta') and json.loads(
                           run([*inside, 'cat', '/run/vendetta-claude/shared/plugin/.mcp.json']).stdout),
                       'the gateway never reached the sandbox')
            entry = mcp['mcpServers']['vendetta']
            assert entry['command'] == '/usr/local/bin/vendetta' and entry['args'][0] == 'mcp-bridge', entry
            wait(lambda: run([*inside, 'test', '-S', entry['args'][1]], check=False).returncode == 0,
                 'the gateway socket never reached the sandbox')
            lines = '\n'.join(json.dumps(message) for message in (
                {'jsonrpc': '2.0', 'id': 1, 'method': 'initialize',
                 'params': {'protocolVersion': '2025-06-18', 'capabilities': {},
                            'clientInfo': {'name': 'test', 'version': '1'}}},
                {'jsonrpc': '2.0', 'method': 'notifications/initialized'},
                {'jsonrpc': '2.0', 'id': 2, 'method': 'tools/call', 'params': {'name': 'ping', 'arguments': {}}},
            )) + '\n'
            # Through the gateway, once it lists the server's tools.
            call = lambda: subprocess.run([runtime, 'exec', '-i', container, 'timeout', '15',
                                           '/usr/local/bin/vendetta', 'mcp-bridge', entry['args'][1]],
                                          input=lines + '', capture_output=True, text=True, timeout=60)
            called = wait(lambda: (lambda done: done if f'STAND-RESULT-ping-{SHARED_MARK}' in done.stdout else None)(
                call()), 'the shared server\'s tool never answered through the gateway', timeout=60, every=2)
            leaked = run([*inside, 'grep', '-rl', SHARED_MARK, '/run/vendetta-claude', '/home/agent'],
                         check=False).stdout
            assert not leaked.strip(), f'the admin\'s mark reached the sandbox: {leaked}'
            print('PASS a skill and a server picked for the admin\'s sandbox projects reach the sandbox; '
                  'the server runs on the host as the admin behind the gateway, its environment never inside')

            # The sandbox's own skill and server of the same names win.
            as_agent = [runtime, 'exec', '-u', 'agent', container]
            run([*as_agent, 'python3', '-c', '''
import json, os, pathlib
home = pathlib.Path("/home/agent/.claude")
(home / "skills/sandbox-notes").mkdir(parents=True, exist_ok=True)
(home / "skills/sandbox-notes/SKILL.md").write_text("---\\nname: sandbox-notes\\ndescription: Its own\\n---\\n")
path = home / ".claude.json"
config = json.loads(path.read_text()) if path.exists() else {}
config.setdefault("mcpServers", {})["stand"] = {"command": "/bin/true"}
path.write_text(json.dumps(config))
'''])
            shared_plugin = lambda: run([*inside, 'sh', '-c', 'ls /run/vendetta-claude/shared/plugin/skills; '
                                         'cat /run/vendetta-claude/shared/plugin/.mcp.json'], check=False).stdout
            wait(lambda: 'sandbox-notes' not in shared_plugin() and '"vendetta"' not in shared_plugin(),
                 'the admin\'s skill and server stayed beside the sandbox\'s own', timeout=60, every=2)
            given = client.call('sharing_sources', {'kind': 'skill', 'to': f'project:{name}'})
            notes = next(item for item in given['items'] if item['what'] == 'skill:sandbox-notes')
            assert notes['state'] == 'own' and notes['on'] is True, notes
            run([*as_agent, 'python3', '-c', '''
import json, pathlib, shutil
home = pathlib.Path("/home/agent/.claude")
shutil.rmtree(home / "skills/sandbox-notes")
path = home / ".claude.json"
config = json.loads(path.read_text())
config["mcpServers"].pop("stand")
path.write_text(json.dumps(config))
'''])
            wait(lambda: 'sandbox-notes' in shared_plugin() and '"vendetta"' in shared_plugin(),
                 'the admin\'s skill and server never came back', timeout=60, every=2)
            print('PASS a sandbox\'s own skill and server of a name win over the admin\'s, and the admin\'s come '
                  'back once its own go')

            with sockets.socket() as listener:
                listener.bind(('127.0.0.1', 0))
                listener.listen(1)
                port = listener.getsockname()[1]
                probe = run([*inside, 'python3', '-c', f'''
import socket
gateway = None
for line in open("/proc/net/route").read().splitlines()[1:]:
    fields = line.split()
    if fields[1] == "00000000":
        gateway = socket.inet_ntoa(bytes.fromhex(fields[2])[::-1])
import threading
reached = []
def attempt(host):
    try:
        socket.create_connection((host, {port}), timeout=2).close()
        reached.append(host)
    except OSError:
        pass
# At once: a host that drops the connection costs its whole timeout.
tries = [threading.Thread(target=attempt, args=(host,))
         for host in ("host.containers.internal", "host.docker.internal", gateway, "127.0.0.1") if host]
for thread in tries:
    thread.start()
for thread in tries:
    thread.join()
print(",".join(reached))
''']).stdout.strip()
                assert probe == '', f'the sandbox reached a host loopback port through {probe}'
            print('PASS host loopback ports are unreachable from the sandbox')

            # The admin's git proxy: a sandbox made now clones with its repo's
            # own remote as origin, and pushes there from inside.
            includes = run([*inside, 'git', 'config', '--system', '--get-all', 'include.path']).stdout
            assert includes.split() == ['/run/vendetta-git/gitconfig', '/run/vendetta-providers/gitconfig'], includes
            # Each proxy's folder of its own: git's apart from Claude's.
            git_mount = run([*inside, 'ls', '/run/vendetta-git']).stdout.split()
            assert sorted(git_mount) == ['git.sock', 'gitconfig'], git_mount
            claude_mount = run([*inside, 'ls', '/run/vendetta-claude']).stdout.split()
            assert 'claude.sock' in claude_mount and 'git.sock' not in claude_mount, claude_mount
            bare = git_proxy.forge['root'] / 'owner/gitdemo.git'
            quiet = {**env, 'GIT_CONFIG_NOSYSTEM': '1', 'GIT_CONFIG_GLOBAL': '/dev/null'}
            run(['git', 'init', '-q', '--bare', '-b', 'main', str(bare)], env=quiet)
            second = scratch / 'gitdemo'
            run(['git', 'clone', '-q', str(repo), str(second)], env=quiet)
            run(['git', '-C', str(second), 'push', '-q', str(bare), 'HEAD:refs/heads/main'], env=quiet)
            origin = f'https://{git_proxy.HOST}/owner/gitdemo.git'
            run(['git', '-C', str(second), 'remote', 'set-url', 'origin', origin], env=quiet)
            owned_worker.sandbox_projects(env, {name: repo, 'gitdemo': second})
            git_container = prefix + 'gitdemo'
            try:
                run([*cli, 'create', 'gitdemo'], env=env, timeout=300)
                git_clone = scratch / 'state/vendetta/sandboxes/gitdemo/gitdemo'
                git_inside = [runtime, 'exec', git_container]
                assert run(['git', '-C', str(git_clone), 'config', 'remote.origin.url'],
                           env=quiet).stdout.strip() == origin
                as_agent = ['git', '-C', str(git_clone), '-c', 'user.name=a', '-c', 'user.email=a@x']
                run([*git_inside, *as_agent, 'commit', '-q', '--allow-empty', '-m', 'from the sandbox'])
                pushed = run([*git_inside, *as_agent, 'push', '-q', 'origin', 'HEAD:refs/heads/from-sandbox'],
                             check=False)
                assert pushed.returncode == 0, (pushed.stdout, pushed.stderr, git_proxy.seen[-3:])
                listed = run([*git_inside, 'git', '-C', str(git_clone), 'ls-remote', 'origin']).stdout
                assert 'refs/heads/from-sandbox' in listed, listed
                assert run(['git', '-C', str(bare), 'log', '-1', '--format=%s', 'from-sandbox'],
                           env=quiet).stdout.strip() == 'from the sandbox'
                assert git_proxy.seen and all(seen['ok'] for seen in git_proxy.seen), git_proxy.seen
                assert GIT_TOKEN not in run([*git_inside, 'env']).stdout + pushed.stdout + pushed.stderr
                # git.sock comes over the sandbox's link: the reporter serves it,
                # each connection a pipe the host joins to the proxy's socket.
                assert run([*git_inside, 'ls', '/run/vendetta-link/git']).stdout.split() == ['git.sock']
                assert 'socks5h://localhost/run/vendetta-link/git/git.sock' in \
                    run([*git_inside, 'cat', '/run/vendetta-git/gitconfig']).stdout
                many = run([*git_inside, 'sh', '-c', f'for i in 1 2 3 4 5 6; do git -C {git_clone} '
                            'ls-remote origin > /tmp/ls.$i 2>&1 & done; wait; cat /tmp/ls.*']).stdout
                assert many.count("refs/heads/from-sandbox") == 6, many
                # Megabytes both ways through the pipes' windows, timed against
                # the proxy's own socket in the mounted folder.
                run([*git_inside, 'sh', '-c', f'cd {git_clone} && head -c 24000000 /dev/urandom > big && '
                     'git add big && git -c user.name=a -c user.email=a@x commit -q -m big'])
                run([*git_inside, *as_agent, 'push', '-q', 'origin', 'HEAD:refs/heads/big'])
                timings = {'link': [], 'mount': []}
                for round in range(2):
                    for label in timings:
                        extra = [] if label == 'link' else \
                            ['-c', 'http.http://vendetta-git/.proxy=socks5h://localhost/run/vendetta-git/git.sock']
                        started = time.monotonic()
                        run([*git_inside, 'git', *extra, 'clone', '-q', '--branch', 'big', origin,
                             f'/tmp/clone-{label}-{round}'])
                        timings[label].append(time.monotonic() - started)
                        size = run([*git_inside, 'stat', '-c', '%s', f'/tmp/clone-{label}-{round}/big']).stdout
                        assert size.strip() == '24000000', size
                print(f'# a 24 MB clone: link {min(timings["link"]):.2f}s, mounted socket {min(timings["mount"]):.2f}s')
            finally:
                run([*cli, 'remove', 'gitdemo', '--purge', '--force'], env=env, check=False)
                run([runtime, 'rm', '--force', git_container], check=False)
                for volume in (f'{git_container}-claude', f'{git_container}-state', f'{git_container}-tools'):
                    run([runtime, 'volume', 'rm', volume], check=False)
                owned_worker.sandbox_projects(env, {name: repo})
            print('PASS a new sandbox\'s clone has its repo\'s remote as origin and pushes there through the git proxy, '
                  'carried over its link: concurrent connections, and megabytes each way')

            # Its record outlives its sandbox: a launch by it makes the project's own container again,
            # cloned from its origin, and starts there. A sandbox is its own project, by the sandbox's id,
            # its origin kept.
            git_id = wait(lambda: next((p['id'] for p in owner.call('list_projects')['projects']
                                        if p['name'] == 'gitdemo'), None), 'the sandbox project\'s record')
            assert git_id.startswith('local:gitdemo:'), git_id

            def record_of(id):
                return next((p for p in owner.call('list_projects')['projects'] if p['id'] == id), None)
            gitdemo = wait(lambda: (lambda r: r if r and not r['checkouts'] else None)(record_of(git_id)),
                           lambda: f'the removed sandbox\'s record, its checkouts gone: {record_of(git_id)}', timeout=30)
            assert gitdemo['default_place'] == 'gitdemo', gitdemo
            choice = next(p for p in gitdemo['places'] if p['place'] == 'gitdemo')
            assert choice['clonable'] and not choice.get('reason'), gitdemo['places']
            # Places are this host and the project's own sandboxes: the sandbox
            # running another project is never offered, though a start naming it is refused.
            assert choice['kind'] == 'sandbox', choice
            assert all(p['place'] != name for p in gitdemo['places']), gitdemo['places']
            refused = owner.call('create_agent', {'provider': 'claude', 'project_id': git_id, 'place': name},
                                 error=True)
            assert refused.startswith('project_no_checkout'), refused
            checked = owner.call('create_agent', {'provider': 'claude', 'project_id': git_id, 'check_only': True})
            assert checked['place'] == 'gitdemo' and \
                checked['clone']['url'] == f'https://{git_proxy.HOST}/owner/gitdemo', checked
            try:
                started = owner.call('create_agent', {'provider': 'claude', 'project_id': git_id}, timeout=60)
                job = started['job']['id']

                def finished():
                    found = next((j for j in owner.call('jobs')['jobs'] if j['id'] == job), None)
                    return found if found and found['state'] != 'running' else None
                done = wait(finished, 'the sandbox project job', timeout=900)
                assert done['state'] == 'done', done
                wait(lambda: (lambda r: r and any(c['place'] == 'gitdemo' for c in r['checkouts']))(record_of(git_id)),
                     lambda: f'the new sandbox to report its checkout: {record_of(git_id)}', timeout=120)
                receipt = owner.call('create_agent', {'provider': 'claude', 'project_id': git_id}, timeout=240)
                assert receipt['sandbox']['name'] == 'gitdemo', receipt
                # Its origin the record's URL, which the git proxy serves inside.
                made = run([runtime, 'exec', git_container, 'git', '-C', str(git_clone), 'config',
                            'remote.origin.url']).stdout.strip()
                assert made.removesuffix('.git') == f'https://{git_proxy.HOST}/owner/gitdemo', made

                # Removed as planned, it takes its conversations, the running one stopped first.
                planned = wait(lambda: (lambda plan: any('which runs: it stops' in line for line in plan['lines'])
                                        and plan)(owner.call('sandbox_project_remove_plan', {'name': 'gitdemo'})),
                               'a removal plan naming the running conversation', timeout=60)
                job = owner.call('sandbox_project_remove', {'plan': planned['plan']}, timeout=60)['job']['id']
                done = wait(finished, 'the removal job', timeout=300)
                assert done['state'] == 'done', done
                assert not [e for e in owner.call('list_history')['entries']
                            if (e.get('sandbox') or {}).get('name') == 'gitdemo'], 'its conversations stayed'
                assert not [a for a in sandbox_agents(owner) if a['sandbox']['name'] == 'gitdemo']
            finally:
                run([*cli, 'remove', 'gitdemo', '--purge', '--force'], env=env, check=False)
                run([runtime, 'rm', '--force', git_container], check=False)
                for volume in (f'{git_container}-claude', f'{git_container}-state', f'{git_container}-tools'):
                    run([runtime, 'volume', 'rm', volume], check=False)
                owned_worker.sandbox_projects(env, {name: repo})
            print('PASS a launch by record on its own container place, with none, makes the container from its origin '
                  'as a job and starts there; another project\'s sandbox refuses it; its planned removal takes its '
                  'conversations, the running one stopped')

            # The person's own GitHub: connected here, used inside the sandbox,
            # its token never there.
            hub_bare = github.state['root'] / github.LOGIN / 'app.git'
            run(['git', 'init', '-q', '--bare', '-b', 'main', str(hub_bare)], env=quiet)
            run(['git', '-C', str(repo), 'push', '-q', str(hub_bare), 'HEAD:refs/heads/main'], env=quiet)
            github.state['approved'] = True
            # Its slow_down is tests/github.py's to check; here it only costs its 6 s.
            github.state['slowed'] = True
            connected = run([str(BINARY), 'providers', 'connect', 'github'], env=env, timeout=120)
            assert 'connected as octotest' in connected.stdout, connected.stdout
            mounted = scratch / 'state/vendetta/sandboxes' / name / 'providers/github/git.sock'
            wait(mounted.exists, 'the GitHub socket in the sandbox\'s folder', timeout=30)
            hub_remote = f'https://github.com/{github.LOGIN}/app.git'
            served = run([*inside, 'ls', '/run/vendetta-link/providers/github']).stdout.split()
            assert served == ['git.sock'], served
            assert '/run/vendetta-link/providers/github/git.sock' in \
                run([*inside, 'cat', '/run/vendetta-providers/github/gitconfig']).stdout
            listed = run([*inside, 'git', 'ls-remote', hub_remote]).stdout
            assert 'refs/heads/main' in listed, listed
            agent_git = ['git', '-C', str(clone), '-c', 'user.name=a', '-c', 'user.email=a@x']
            run([*inside, *agent_git, 'commit', '-q', '--allow-empty', '-m', 'to github'])
            run([*inside, *agent_git, 'push', '-q', hub_remote, 'HEAD:refs/heads/from-sandbox'])
            assert run(['git', '-C', str(hub_bare), 'log', '-1', '--format=%s', 'from-sandbox'],
                       env=quiet).stdout.strip() == 'to github'
            inside_text = run([*inside, 'sh', '-c', 'env; cat /run/vendetta-providers/*/gitconfig']).stdout
            assert github.TOKEN not in inside_text, 'The GitHub token reached the sandbox'
            run([str(BINARY), 'providers', 'disconnect', 'github'], env=env)
            wait(lambda: not mounted.exists(), 'the GitHub socket to go', timeout=30)
            print('PASS a sandbox pushes to github.com through the person\'s own GitHub over its link, '
                  'its token never inside')

            # The attach pane's runtime flags must let Ctrl+P through to the sandbox.
            pane_pid = run(['tmux', '-S', str(tmux_socket), 'display-message', '-p', '-t', focus['host_pane'],
                            '#{pane_pid}'], env=env).stdout.strip()
            start = Path(f'/proc/{pane_pid}/cmdline').read_bytes().decode().split('\0')
            flags = [part for part in start if part.startswith('--detach-keys')]
            # As the attach pane does: rootless Podman's state is the login session's.
            launcher = runtime if runtime == 'docker' else f'env XDG_RUNTIME_DIR=/run/user/{os.getuid()} podman'
            assert len(flags) == 1, start
            run(['tmux', '-S', str(tmux_socket), 'new-window', '-d', '-t', name, '-n', 'keys',
                 f"{launcher} exec -it '{flags[0]}' {container} sh -c 'stty -ixon; cat -v'"], env=env)
            time.sleep(2)
            run(['tmux', '-S', str(tmux_socket), 'send-keys', '-t', f'{name}:keys', 'C-p', 'C-q', 'x', 'Enter'],
                env=env)
            screen_text = lambda: run(['tmux', '-S', str(tmux_socket), 'capture-pane', '-p', '-t',
                                       f'{name}:keys'], env=env, check=False).stdout
            try:
                wait(lambda: '^P^Qx' in screen_text(), 'Ctrl+P Ctrl+Q to reach the sandbox', timeout=10)
            except AssertionError:
                raise AssertionError('Ctrl+P Ctrl+Q did not reach the sandbox:\n' + screen_text())
            run(['tmux', '-S', str(tmux_socket), 'kill-window', '-t', f'{name}:keys'], env=env)
            print('PASS Ctrl+P and Ctrl+Q reach the sandbox through the attach pane\'s runtime')

            # A killed attach pane leaves a ghost client inside; the next focus reaps it.
            assert run(['tmux', '-S', str(tmux_socket), 'list-panes', '-t', focus['host_pane']],
                       env=env, check=False).returncode == 0, 'focus reaped its own attach pane'
            run(['tmux', '-S', str(tmux_socket), 'kill-pane', '-t', focus['host_pane']], env=env)
            again = owner.call('focus_sandbox_agent', {'process_key': agent['process_key']})
            assert again['created'] and again['host_pane'] != focus['host_pane'], again
            clients = wait(lambda: (lambda lines: len(lines) == 1 and lines)(
                run([*inside, 'tmux', '-L', 'vendetta', 'list-clients'], check=False).stdout.splitlines()),
                'one sandbox tmux client', timeout=15)
            print('PASS a killed attach pane is reopened and its ghost client reaped')

            run([*cli, 'stop', name], env=env)
            wait(lambda: owner.call('list_sandboxes')['sandboxes'][0]['state'] == 'stopped', 'stopped')
            # The attach pane stays, a placeholder, while the sandbox is stopped.
            placeholder = lambda: run(['tmux', '-S', str(tmux_socket), 'capture-pane', '-p', '-t', again['host_pane']],
                                      env=env, check=False).stdout
            wait(lambda: f'{name} is stopped' in placeholder(), 'the attach pane to say the sandbox is stopped',
                 timeout=30)
            assert not sandbox_agents(owner)
            stopped = owner.call('sandbox_stats', {})['sandboxes'][0]
            assert stopped['state'] == 'stopped' and 'cpu' not in stopped, stopped
            entry = wait(lambda: next((e for e in owner.call('list_history')['entries']
                                       if e.get('sandbox') and e['conversation_key'] == agent['conversation_key']),
                                      None), 'the stopped conversation in history')
            assert entry['exited'] and entry['sandbox']['state'] == 'stopped' and entry['detail'] == '', entry
            refused = client.call('send_message', {'id': handle, 'text': 'x'}, error=True)
            assert refused.startswith('sandbox_stopped'), refused
            print('PASS a stopped sandbox\'s conversation reads exited from the host\'s copy')

            resumed = owner.call('resume_agent', {'id': entry['id']}, timeout=240)
            assert resumed['sandbox']['name'] == name and resumed['process_key'], resumed
            wait(lambda: any(a['process_key'] == resumed['process_key'] for a in sandbox_agents(owner)),
                 'the resumed agent', timeout=120)
            print('PASS resume_agent starts the sandbox and its receipt has sandbox and process_key')
            wait(lambda: f'{name} is stopped' not in placeholder() and run(
                [*inside, 'tmux', '-L', 'vendetta', 'list-clients'], check=False).stdout.strip(),
                 'the placeholder to attach to the sandbox again', timeout=60)
            assert run(['tmux', '-S', str(tmux_socket), 'list-panes', '-t', again['host_pane']],
                       env=env, check=False).returncode == 0, 'the placeholder attach pane was closed'
            print('PASS the attach pane is a placeholder while the sandbox is stopped, and attaches again once it runs')

            # `vendetta agent send` to the exited conversation of a stopped sandbox resumes it there, then sends once.
            wait(lambda: any(a['process_key'] == resumed['process_key'] and a['state'] in ('idle', 'input')
                             for a in sandbox_agents(owner)), 'the resumed agent to be idle', timeout=120)
            run([*cli, 'stop', name], env=env)
            wait(lambda: owner.call('list_sandboxes')['sandboxes'][0]['state'] == 'stopped', 'stopped again')
            wait(lambda: any(e.get('sandbox') and e['exited'] and e['conversation_key'] == agent['conversation_key']
                             for e in owner.call('list_history')['entries']), 'the conversation exited again')
            sent = run([str(BINARY), 'agent', 'send', agent['conversation_key'], 'cli resumed send'],
                       env=env, check=False, timeout=300)
            assert sent.returncode == 0 and json.loads(sent.stdout)['submitted'] is True, (sent.stdout, sent.stderr)
            again = wait(lambda: next((a for a in sandbox_agents(client)
                                       if a['conversation_key'] == agent['conversation_key']), None),
                         'the CLI-resumed agent', timeout=60)
            assert again['process_key'] != resumed['process_key'] and again['sandbox']['name'] == name, again
            owners = lambda: [m['text'] for m in client.call('read_agent_history', {'id': again['id']})['messages']
                              if m['owner'] and 'cli resumed send' in m['text']]
            wait(lambda: owners(), 'the CLI prompt in the resumed conversation', timeout=60)
            assert len(owners()) == 1, owners()
            resumed = {'process_key': again['process_key']}
            print('PASS vendetta agent send resumes a stopped sandbox\'s conversation inside it and sends once')

            live = next(a for a in sandbox_agents(owner) if a['process_key'] == resumed['process_key'])
            closed = owner.call('close_agent', {'id': live['id']}, timeout=120)
            assert closed, closed
            entry = wait(lambda: next((e for e in owner.call('list_history')['entries']
                                       if e.get('sandbox') and e['exited']
                                       and e['conversation_key'] == agent['conversation_key']), None),
                         'the closed conversation', timeout=60)
            plan = owner.call('plan_history_deletion', {'id': entry['id']})
            assert plan['plan']['sandbox'] == name and plan['conversation_key'] == agent['conversation_key'], plan
            owner.call('delete_history', {'plan': plan['plan']})
            # A running sandbox's history is its own: deleted there, it never comes back in rereads.
            deadline = time.monotonic() + 4
            while time.monotonic() < deadline:
                assert not any(e['conversation_key'] == agent['conversation_key']
                               for e in owner.call('list_history')['entries']), 'the deleted entry is listed again'
                time.sleep(.25)
            print('PASS delete_history takes the plan exactly as plan_history_deletion returned it')

            refused = owner.call('create_agent', {'project': name, 'provider': 'claude',
                                                  'placement': 'terminal'}, error=True)
            assert refused.startswith('sandbox_unsupported'), refused
            # The host never launches anything in a clone, under any project.
            refused = owner.call('create_agent', {'project': 'elsewhere', 'provider': 'claude',
                                                  'cwd': str(clone)}, error=True)
            assert 'sandbox_unsupported' in refused, refused
            print('PASS sandbox-unsupported launches are refused with their reason')

            project_file_checks(owner, runtime, container, clone, name, repo)

        run([*inside, 'git', '-C', str(clone), '-c', 'user.name=a', '-c', 'user.email=a@x',
             'switch', '-q', '-c', 'agent/work'], check=False)
        run([*inside, 'git', '-C', str(clone), '-c', 'user.name=a', '-c', 'user.email=a@x',
             'commit', '-q', '--allow-empty', '-m', 'work'], check=False)
        run([*cli, 'fetch', name], env=env)
        assert run(['git', '-C', str(repo), 'rev-parse', 'refs/remotes/sandbox/agent/work']).stdout.strip()
        run([*cli, 'update', name, 'main'], env=env)
        assert run([*inside, 'git', '-C', str(clone), 'rev-parse', 'refs/remotes/owner/main']).stdout.strip()
        run([*cli, 'status', name], env=env)
        assert not marker.exists(), 'the host ran something that read the clone\'s git config'
        print('PASS fetch and update move branches without the host running the clone\'s config')

        # Their own: a skill, a user-scope MCP server, and a tool installed for
        # it stay across recreate, and theirs is listed beside nothing of ours.
        run([*inside, 'sh', '-c', 'mkdir -p ~/.claude/skills/own-skill && printf -- '
             '"---\\nname: own-skill\\ndescription: mine\\n---\\n" > ~/.claude/skills/own-skill/SKILL.md'])
        run([*inside, 'claude', 'mcp', 'add', '--scope', 'user', 'own-server', '--', '/bin/true'])
        run([*inside, 'sh', '-c', 'mkdir -p ~/.local/share/bin && printf "#!/bin/sh\\necho own-tool\\n" '
             '> ~/.local/share/bin/own-tool && chmod +x ~/.local/share/bin/own-tool'])
        run([*inside, 'git', 'config', '--global', 'user.name', 'Own Agent'])
        run([*inside, 'sh', '-c', 'git init -q ~/projects/own-clone'])
        run([*cli, 'recreate', name, '--stop'], env=env, timeout=300)
        run([*cli, 'start', name], env=env, timeout=300)
        wait(lambda: run([*inside, 'true'], check=False).returncode == 0, 'the recreated sandbox')
        assert run([*inside, 'cat', '/home/agent/.claude/skills/own-skill/SKILL.md']).stdout.count('mine') == 1
        # Only its own: `mcp list` would also wait on every shared server's health.
        own = run([*inside, 'claude', 'mcp', 'get', 'own-server'], check=False)
        assert own.returncode == 0 and 'Command: /bin/true' in own.stdout, (own.stdout, own.stderr)
        assert run([*inside, 'own-tool']).stdout.strip() == 'own-tool'
        assert run([*inside, 'git', 'config', '--global', 'user.name']).stdout.strip() == 'Own Agent'
        assert run([*inside, 'sh', '-c', 'git -C ~/projects/own-clone rev-parse --git-dir']).stdout.strip() == '.git'
        print('PASS an agent\'s own skill, MCP server, installed tool, git identity, and clones stay across recreate')

        built = scratch / 'state/vendetta/sandboxes/image.json'
        real = built.read_text()
        built.write_text(json.dumps({'tag': f'{prefix}sandbox:missing', 'id': 'none'}))
        failed = run([*cli, 'recreate', name, '--stop'], env=env, check=False)
        assert failed.returncode != 0 and 'gone' in failed.stderr, failed.stderr
        assert run([runtime, 'container', 'inspect', container], check=False).returncode == 0, \
            'a failed recreate removed the container'
        built.write_text(real)
        print('PASS recreate checks the image before it removes anything')

        # An image an earlier install built reads stale, and refresh builds this install's.
        image_id = json.loads(real)['id']
        built.write_text(json.dumps({'tag': f'{prefix}sandbox:0.0.0-000000', 'id': image_id}))
        assert 'image stale' in run([*cli, 'status', name], env=env).stdout
        refreshed = run([*cli, 'image', 'refresh'], env=env, timeout=900)
        assert json.loads(built.read_text())['tag'] == tag, built.read_text()
        # The running sandbox stays on what it runs: current only if the build made the same image.
        running_image = run([runtime, 'container', 'inspect', '--format', '{{.Image}}', container]).stdout.strip()
        same = json.loads(built.read_text())['id'] == running_image
        status = json.loads(run([*cli, 'status', name, '--json'], env=env).stdout)['sandboxes'][0]
        assert status['image_current'] is same and status['state'] == 'running', (status, same)
        assert same or f'{name} runs on an old image' in refreshed.stdout, refreshed.stdout
        # A running sandbox on another image is named, never stopped; a stopped one is recreated.
        real = built.read_text()
        built.write_text(json.dumps({'tag': tag, 'id': 'sha256:' + '0' * 64}))
        refreshed = run([*cli, 'image', 'refresh'], env=env, timeout=300)
        assert f'{name} runs on an old image' in refreshed.stdout, refreshed.stdout
        state = run([runtime, 'container', 'inspect', '--format', '{{.State.Running}}', container]).stdout
        assert state.strip() == 'true', state
        run([*cli, 'stop', name], env=env, timeout=300)
        built.write_text(real)
        before = run([runtime, 'container', 'inspect', '--format', '{{.Id}}', container]).stdout.strip()
        built.write_text(json.dumps({'tag': tag, 'id': 'sha256:' + '0' * 64}))
        refreshed = run([*cli, 'image', 'refresh'], env=env, timeout=300)
        assert f'Recreated {name}' in refreshed.stdout, refreshed.stdout
        after = run([runtime, 'container', 'inspect', '--format', '{{.Id}}', container]).stdout.strip()
        assert after != before, 'the stopped sandbox was not recreated'
        built.write_text(real)
        refreshed = run([*cli, 'image', 'refresh'], env=env, timeout=300)
        assert 'Recreated' not in refreshed.stdout and 'old image' not in refreshed.stdout, refreshed.stdout
        run([*cli, 'start', name], env=env, timeout=300)
        wait(lambda: run([*inside, 'true'], check=False).returncode == 0, 'the refreshed sandbox')
        print('PASS refresh builds this install\'s image, recreates a stopped sandbox, names a running one')

        run([*inside, 'git', '-C', str(clone), '-c', 'user.name=a', '-c', 'user.email=a@x',
             'commit', '-q', '--allow-empty', '-m', 'unfetched'], check=False)
        refused = run([*cli, 'remove', name, '--purge'], env=env, check=False)
        assert refused.returncode != 0 and 'Not fetched yet' in refused.stderr, refused.stderr
        assert clone.exists()
        run([*cli, 'remove', name, '--purge', '--force'], env=env)
        assert not clone.exists() and run([runtime, 'volume', 'inspect', f'{container}-claude'],
                                          check=False).returncode != 0
        print('PASS remove --purge keeps unfetched work unless forced, then removes it all')
    finally:
        model.terminate()
        model.wait()
        forge.shutdown()
        hub.shutdown()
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
        assert prefix + 'gitdemo' not in left, 'the git sandbox was left behind'


INSIDE_PROBE = r'''
import json, socket, sys
paths = json.loads(sys.argv[1])
reached = []
for path in paths:
    s = socket.socket(socket.AF_UNIX)
    try:
        s.connect(path)
        reached.append(path)
    except OSError:
        pass
    finally:
        s.close()
print(json.dumps(reached))
'''


def people_main(options):
    """Two people's sandboxes under one Podman (see the module's docstring)."""
    runtime = 'podman'
    pid = os.getpid()
    ana, bo = f'test-a{pid % 100000}', f'test-b{pid % 100000}'
    scratch = Path(tempfile.mkdtemp(prefix='vendetta-people-', dir=os.environ.get('VENDETTA_TEST_TMP')))
    env = dict(os.environ)
    for variable in ('TMUX', 'TMUX_PANE', 'VENDETTA_CONTROL_SOCKET', 'VENDETTA_CONFIG'):
        env.pop(variable, None)
    runtime_dir = people_fixture.short_runtime('mxpm-')
    # A silent link closes after 30 s; a live one reads every 5 s, so 12 s is safe here.
    env['VENDETTA_TEST_LINK_SILENCE_MS'] = '12000'
    # A file written inside a sandbox wakes no host watch: it is read every 30 s, here 2 s.
    env['VENDETTA_TEST_PROJECT_READ_MS'] = '2000'
    # The admin reads sandboxes' and people's own names, which win over its shared ones, every 15 s.
    env['VENDETTA_TEST_SHARED_STATUS_MS'] = '2000'
    # The official apps as install.sh puts them, and one app of the admin's own, in the
    # test's marketplace: the data folder stays the user's, where rootless Podman keeps
    # every person's containers.
    shutil.copytree(ROOT / 'marketplace', scratch / 'marketplace/vendetta')
    shutil.copytree(ROOT / 'marketplace/gym-log', scratch / 'marketplace/local/admins-own')
    admins = scratch / 'marketplace/local/admins-own/app.json'
    admins.write_text(admins.read_text().replace('"gym-log"', '"admins-own"'))
    env['VENDETTA_TEST_MARKETPLACE'] = str(scratch / 'marketplace')
    env.update(XDG_STATE_HOME=str(scratch / 'state'), XDG_CONFIG_HOME=str(scratch / 'config'),
               XDG_RUNTIME_DIR=str(runtime_dir), GIT_CONFIG_GLOBAL=str(scratch / 'global.gitconfig'))
    (scratch / 'state/vendetta').mkdir(parents=True, mode=0o700)
    (scratch / 'state').chmod(0o700)
    tmux_socket = runtime_dir / 'tmux.sock'
    relay_socket = runtime_dir / 'relay.sock'
    (scratch / 'relay.py').write_text(RELAY)
    model, proxy_table = proxy_fixture(scratch)
    config = scratch / 'config.toml'
    config.write_text(owned_worker.tmux_table(tmux_socket) + proxy_table + f'''
[sandboxes]
runtime = "docker"
image = "vendetta-test-{pid}-sandbox"
registry = ""
prefix = "vendetta-test-{pid}-"
memory = "1g"
instructions = "Pull before you start."

[people]
memory = "1g"
cpus = 1.5
pids = 512
sandboxes = 1

[plugins.app]
listen = "127.0.0.1:{people_fixture.free_port()}"
public_url = "wss://test.ts.net:8743/v1"

[plugins.relay]
command = ["{sys.executable}", "{scratch / 'relay.py'}"]
listen = "{relay_socket}"
''')
    names = [f'vendetta.{person}.{sandbox}' for person in (ana, bo)
             for sandbox in ('chats', 'demo', 'demo-aside')]
    tag = None
    base = 'quay.io/fedora/fedora-bootc:45'
    had_base = run([runtime, 'image', 'inspect', base], check=False).returncode == 0
    stack = contextlib.ExitStack()
    try:
        stack.enter_context(owned_worker.worker(
            BINARY, tmux_socket, config, env, scratch / 'worker.log'))
        owner = Owner(relay_socket)
        people = people_fixture.People(scratch, BINARY, env, config)
        stack.callback(people.stop)
        envs = {}
        # Ana's own relay plugin: the test acts as her owner, as her app does.
        ana_relay = runtime_dir / 'relay-ana.sock'
        ana_extra = (f'\n[plugins.relay]\ncommand = ["{sys.executable}", "{scratch / "relay.py"}"]\n'
                     f'listen = "{ana_relay}"\n')
        for person, shown in ((ana, 'Ana'), (bo, 'Bo')):
            envs[person] = people.add(person, shown, extra=ana_extra if person == ana else '')
        # The first add built people's image in Podman, apart from the admin's own.
        tag = json.loads((scratch / 'state/vendetta/people/image.json').read_text())['tag']
        assert not (scratch / 'state/vendetta/sandboxes/image.json').exists(), 'the admin\'s image was built'
        print('PASS two people added, each with their Master, on people\'s own image')

        def person(name, *args, check=True, timeout=600):
            result = run([str(BINARY), 'person', name, *args], env=env, check=False, timeout=timeout)
            assert not check or result.returncode == 0, f'{args}: {result.stdout}\n{result.stderr}'
            return result

        # Each one's Master: the agent in their Chats sandbox's Master folder, listed in Chats.
        master_folder = lambda name: people.root(name) / 'state/vendetta/sandboxes/chats/chats/master'
        for name in (ana, bo):
            control = owned_worker.Control(envs[name])
            master = wait(lambda: next((a for a in control.call('list_agents')['agents']
                                        if a.get('sandbox') and a.get('master')), None),
                          f'{name}\'s Master', timeout=180)
            assert master['title'] == 'Master' and master['project'] == 'Chats', master
            control.close()
        # An agent with no project is a chat in her Chats, beside the Master.
        person(ana, 'agent', 'create', '--provider', 'claude', '--name', 'Plan trip')
        control = owned_worker.Control(envs[ana])
        chat = wait(lambda: next((a for a in control.call('list_agents')['agents']
                                  if a.get('sandbox') and a['project'] == 'Chats'
                                  and not a.get('master')), None), 'her chat', timeout=180)
        assert chat['title'] != 'Master', chat
        control.close()
        # One Master, and her Chats goes to nobody else.
        refused = person(ana, 'agent', 'create', '--project', 'chats', '--cwd', str(master_folder(ana)),
                         '--provider', 'claude', check=False)
        assert refused.returncode != 0 and 'already runs in Chats' in refused.stderr, refused.stderr
        refused = person(ana, 'share', 'chats', '--with', bo, check=False)
        assert refused.returncode != 0 and 'is your Chats' in refused.stdout + refused.stderr, refused
        print('PASS the Master and a chat in her Chats, one Master, never shared')

        # Each one's own apps plugin: the official apps, and own apps of their own, never the admin's.
        shipped = len(json.loads((ROOT / 'marketplace/index.json').read_text())['apps'])
        for name in (ana, bo):
            control = owned_worker.Control(envs[name])
            def listed():
                # Until the plugin runs, the call fails: wait for it.
                frame = control.receive(control.send('plugin_call', {
                    'plugin': 'apps', 'action': 'source_list', 'args': {}}), timeout=30)
                return {s['name']: s for s in frame.get('result', {}).get('sources', [])}
            sources = wait(listed, f'{name}\'s apps plugin', timeout=120)
            assert sources['vendetta']['apps'] == shipped and sources['vendetta']['error'] is None, sources
            assert sources['local']['apps'] == 0, sources
            control.close()
        print('PASS each person runs their own apps plugin: the official apps, none of the admin\'s own')

        # Her Master off: her Chats stopped, her config without one.
        config = people.root(ana) / 'config/vendetta/config.toml'
        status = lambda name: run([runtime, 'inspect', name, '--format', '{{.State.Status}}']).stdout.strip()
        people.people('update', '--master', 'off', '--', ana)
        assert status(f'vendetta.{ana}.chats') == 'exited', status(f'vendetta.{ana}.chats')
        text = config.read_text()
        assert '[master]\n' in text and '[master.start]' not in text, text
        assert status(f'vendetta.{bo}.chats') == 'running', 'his Master stopped too'
        # Her Chats stays hers; nothing starts in the Master's folder.
        control = owned_worker.Control(envs[ana])
        listed = [p['name'] for p in control.call('sandbox_projects')['projects']]
        assert 'chats' in listed, listed
        control.close()
        refused = person(ana, 'agent', 'create', '--project', 'chats', '--cwd', str(master_folder(ana)),
                         '--provider', 'claude', check=False)
        assert refused.returncode != 0 and 'Your Master is off' in refused.stderr, refused.stderr
        # On again: a Master of hers runs, as after add.
        people.people('update', '--master', 'on', '--', ana)
        assert '[master.start]' in config.read_text(), config.read_text()
        control = owned_worker.Control(envs[ana])
        wait(lambda: any(a.get('sandbox') and a.get('master') and a['title'] == 'Master'
                         for a in control.call('list_agents')['agents']), 'her Master back', timeout=180)
        control.close()
        print('PASS her Master off stops her Chats; on again a Master runs')
        # The same project name for both: their own containers.
        for name in (ana, bo):
            person(name, 'sandbox', 'project', 'add', 'demo', '--new')
        listed = run([runtime, 'ps', '-a', '--format', '{{.Names}}']).stdout.split()
        for name in (ana, bo):
            for sandbox in ('chats', 'demo'):
                assert f'vendetta.{name}.{sandbox}' in listed, listed
        for name in (ana, bo):
            labels = json.loads(run([runtime, 'inspect', f'vendetta.{name}.demo', '--format',
                                     '{{json .Config.Labels}}']).stdout)
            assert labels['dev.vendetta.person'] == name and labels['dev.vendetta.machine'] == 'demo', labels
        print('PASS one project name, a container of each person\'s own, labelled theirs')

        limits = run([runtime, 'inspect', f'vendetta.{ana}.demo', '--format',
                      '{{.HostConfig.NanoCpus}} {{.HostConfig.PidsLimit}} {{.HostConfig.Memory}}']).stdout.split()
        assert limits == ['1500000000', '512', str(1 << 30)], limits
        # Her Chats is no slot of hers: demo is her one.
        refused = person(ana, 'sandbox', 'project', 'add', 'third', '--new', check=False)
        assert refused.returncode != 0 and 'limit:' in refused.stderr, refused.stderr
        print('PASS [people] limits: CPUs, processes, memory, and how many sandboxes, Chats aside')

        # Stopping hers leaves his running.
        state = lambda name: run([runtime, 'inspect', name, '--format', '{{.State.Status}}']).stdout.strip()
        person(ana, 'sandbox', 'stop', 'demo')
        assert state(f'vendetta.{ana}.demo') == 'exited' and state(f'vendetta.{bo}.demo') == 'running'
        # A container in her sandbox's name but with his labels is never hers to act on.
        bo_instance = labels['dev.vendetta.instance']
        run([runtime, 'rename', f'vendetta.{ana}.demo', f'vendetta.{ana}.demo-aside'])
        run([runtime, 'create', '--name', f'vendetta.{ana}.demo', '--label', 'dev.vendetta.machine=demo',
             '--label', f'dev.vendetta.instance={bo_instance}', tag, 'true'])
        refused = person(ana, 'sandbox', 'start', 'demo', check=False)
        assert refused.returncode != 0 and 'not made by this Vendetta' in refused.stderr, refused.stderr
        assert state(f'vendetta.{ana}.demo') == 'created', 'she started a container not hers'
        run([runtime, 'rm', '--force', f'vendetta.{ana}.demo'])
        run([runtime, 'rename', f'vendetta.{ana}.demo-aside', f'vendetta.{ana}.demo'])
        person(ana, 'sandbox', 'start', 'demo')
        assert state(f'vendetta.{ana}.demo') == 'running' and state(f'vendetta.{bo}.demo') == 'running'
        print('PASS neither\'s worker acts on the other\'s container')

        # Her own sandbox project's vendetta.toml: hers to trust, the admin never asked.
        her = f'vendetta.{ana}.demo'
        clone = run([runtime, 'exec', her, 'sh', '-c', 'echo $VENDETTA_PROJECT_DIR']).stdout.strip()
        # Read from her repository's main, never the sandbox's working tree.
        listing = owned_worker.Control(envs[ana])
        her_repo = next(p['repo'] for p in listing.call('sandbox_projects')['projects'] if p['name'] == 'demo')
        listing.close()
        her_file = owned_worker.Committed(her_repo)
        her_file.write_text('[agents.solo]\nprovider = "claude"\nbrief = "SOLO BRIEF"\n')
        folder = str(Path(clone).resolve())
        hers = Owner(ana_relay)
        file_of = lambda control: next((f for f in control.call('project_files')['files']
                                        if f['folder'] == folder), None)
        found = wait(lambda: file_of(hers), 'her project file', timeout=120)
        assert found['state'] == 'untrusted' and found['project'] == 'demo', found
        time.sleep(3)
        solo = lambda: next((a for a in hers.call('list_agents')['agents']
                             if (a.get('declared') or {}).get('id') == 'solo'), None)
        assert not solo(), 'her untrusted file started an agent'
        assert not file_of(owner), 'the admin was shown her project file'
        hers.call('trust_project', {'folder': folder, 'trusted': True, 'hash': found['hash']})
        started = wait(solo, 'her declared agent in her sandbox', timeout=240)
        assert started['sandbox']['name'] == 'demo', started
        assert not file_of(owner), 'the admin was shown her project file'
        hers.call('trust_project', {'folder': folder, 'trusted': False})
        hers.call('close_agent', {'id': started['id']}, timeout=120)
        her_file.unlink()
        hers.close()
        print('PASS her sandbox project\'s file: untrusted runs nothing, she trusts it, its agent starts in '
              'her sandbox, and the admin is never asked')

        # Inside ana's sandbox: her own target's socket, and nothing else.
        own = people.root(ana) / 'targets/sandboxes/demo'
        theirs = people.root(bo) / 'targets/sandboxes/demo'
        wait(lambda: (own / 'claude.sock').exists() and (theirs / 'claude.sock').exists(),
             'both sandboxes\' Claude sockets', timeout=60)
        paths = [str(path) for path in people.links().glob('*/*.sock')]
        paths += [str(owned_worker.control_socket(e)) for e in (env, envs[ana], envs[bo])]
        paths += [str(theirs / 'claude.sock'), str(people.root(ana) / 'targets/sandboxes/chats/claude.sock')]
        assert len(paths) >= 9, paths
        reached = json.loads(run([runtime, 'exec', f'vendetta.{ana}.demo', 'python3', '-c', INSIDE_PROBE,
                                  json.dumps(paths)]).stdout)
        assert reached == [], f'reached from inside: {reached}'
        mine = json.loads(run([runtime, 'exec', f'vendetta.{ana}.demo', 'python3', '-c', INSIDE_PROBE,
                               json.dumps(['/run/vendetta-link/claude/claude.sock'])]).stdout)
        assert mine == ['/run/vendetta-link/claude/claude.sock'], mine
        served = run([runtime, 'exec', f'vendetta.{ana}.demo', 'ls', '/run/vendetta-link/claude']).stdout.split()
        assert 'claude.sock' in served, served
        print('PASS inside a sandbox: its own proxy socket only; no link, control, or other person\'s socket')
        managed = run([runtime, 'exec', f'vendetta.{ana}.demo', 'cat', '/etc/claude-code/CLAUDE.md']).stdout
        assert managed == 'Pull before you start.\n', managed
        assert run([runtime, 'exec', f'vendetta.{ana}.chats', 'test', '-e', '/etc/claude-code/CLAUDE.md'],
                   check=False).returncode != 0, 'her Chats got project instructions'
        print('PASS the admin\'s instructions reach a person\'s project sandbox, not their Chats')

        # Claude's requests count against the target they came on.
        def requests(target_id):
            targets = {t['id']: t for t in owner.call('claude_login')['targets']}
            return (targets.get(target_id) or {}).get('requests', 0)
        before = (requests(f'instance:{ana}/sandbox:demo'), requests(f'instance:{bo}/sandbox:demo'))
        run([runtime, 'exec', f'vendetta.{ana}.demo', 'sh', '-c',
             'claude -p ok --model claude-test >/dev/null 2>&1 || true'], timeout=240)
        wait(lambda: requests(f'instance:{ana}/sandbox:demo') > before[0], 'her request counted', timeout=60)
        assert requests(f'instance:{bo}/sandbox:demo') == before[1], 'counted against him'
        print('PASS Claude reaches the admin\'s proxy through its own target, counted against it')

        # Claude and Git per project: Bo without Claude has none in his Master,
        # one project of his given it has it, and the folders stay mounted.
        bo_demo, bo_master = people.root(bo) / 'targets/sandboxes/demo', people.root(bo) / 'targets/sandboxes/chats'
        own_env = lambda sandbox: run([runtime, 'exec', sandbox, 'printenv', 'VENDETTA_CLAUDE_PROXY'],
                                      check=False).stdout.strip()
        assert own_env(f'vendetta.{bo}.demo') != 'own', 'his demo had its own Claude while he has the admin\'s'
        said = owner.call('sharing_set', {'to': f'person:{bo}', 'what': 'claude', 'on': False})
        assert said['on'] is False, said
        owner.call('sharing_set', {'to': f'project:{bo}/demo', 'what': 'claude', 'on': True})
        wait(lambda: not (bo_master / 'claude.sock').exists(), 'his Master\'s Claude socket gone', timeout=30)
        assert (bo_demo / 'claude.sock').exists(), 'the project given Claude lost its socket'
        overview = owner.call('people_overview', timeout=90)
        his = next(p for p in overview['people'] if p['name'] == bo)
        assert not any(i['what'] == 'claude' for i in his['sharing']), his['sharing']
        demo_list = his['project_sharing']['demo']
        assert next(i for i in demo_list if i['what'] == 'claude')['sources'] == ['project'], demo_list
        person(bo, 'sandbox', 'recreate', '--stop', 'demo', timeout=600)
        assert own_env(f'vendetta.{bo}.demo') != 'own', 'his demo given Claude made its own'
        person(bo, 'sandbox', 'recreate', '--stop', 'chats', timeout=600)
        assert own_env(f'vendetta.{bo}.chats') == 'own', 'his Master kept the admin\'s Claude'
        mounts = run([runtime, 'exec', f'vendetta.{bo}.chats', 'ls', '-a', '/run/vendetta-claude',
                      '/run/vendetta-git'], check=False)
        assert mounts.returncode == 0, mounts.stderr
        # Taken from the project: its socket goes at once; no Git for him, no git socket.
        owner.call('sharing_set', {'to': f'project:{bo}/demo', 'what': 'claude', 'on': False})
        wait(lambda: not (bo_demo / 'claude.sock').exists(), 'the project\'s Claude socket gone', timeout=30)
        owner.call('sharing_set', {'to': f'person:{bo}', 'what': 'git', 'on': False})
        his = next(p for p in owner.call('people_overview', timeout=90)['people'] if p['name'] == bo)
        assert not any(i['what'] == 'git' for i in his['project_sharing']['demo']), his
        assert (people.root(bo) / 'targets/git/demo').is_dir(), 'his git folder went with Git'
        print('PASS Claude and Git per project: a project of his given Claude while he has none, his Master '
              'without it, taken away at once, and every target folder mounted')

        # Removal takes only that person's; one keeps their state.
        people.remove(ana)
        listed = run([runtime, 'ps', '-a', '--format', '{{.Names}}']).stdout.split()
        assert not any(n.startswith(f'vendetta.{ana}.') for n in listed), listed
        assert f'vendetta.{bo}.demo' in listed, listed
        volumes = run([runtime, 'volume', 'ls', '--format', '{{.Name}}']).stdout.split()
        assert not any(v.startswith(f'vendetta.{ana}.') for v in volumes), volumes
        assert not people.root(ana).exists(), 'her folder stayed'
        assert state(f'vendetta.{bo}.demo') == 'running'
        people.people('remove', '--keep-state', '--confirm', bo, '--', bo)
        kept = people.root(bo).parent / '.removed' / f'{bo}-{time.strftime("%Y%m%d")}'
        exported = sorted(p.name for p in kept.with_name(kept.name + '.volumes').iterdir())
        assert f'vendetta.{bo}.demo-claude.tar' in exported and len(exported) == 6, exported
        assert (kept / 'config/vendetta/config.toml').is_file(), 'state not kept'
        listed = run([runtime, 'ps', '-a', '--format', '{{.Names}}']).stdout.split()
        assert not any(n.startswith(f'vendetta.{bo}.') for n in listed), listed
        print('PASS removal takes one person\'s sandboxes and volumes; --keep-state exports them first')
    finally:
        stack.close()
        model.terminate()
        model.wait()
        for name in names:
            run([runtime, 'rm', '--force', name], check=False)
            for kind in ('claude', 'state', 'tools'):
                run([runtime, 'volume', 'rm', f'{name}-{kind}'], check=False)
        if tag:
            run([runtime, 'image', 'rm', tag], check=False)
        if not had_base:
            run([runtime, 'image', 'rm', base], check=False)
        run(['tmux', '-S', str(tmux_socket), 'kill-server'], check=False)
        shutil.rmtree(runtime_dir, ignore_errors=True)
        if not options.keep:
            shutil.rmtree(scratch, ignore_errors=True)
        left = run([runtime, 'ps', '-a', '--format', '{{.Names}}'], check=False).stdout.split()
        assert not [n for n in left if n in names], f'left behind: {left}'
    print('sandboxes --people: ok')


if __name__ == '__main__':
    main()
