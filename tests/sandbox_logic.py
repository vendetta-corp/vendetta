#!/usr/bin/env python3
"""Project sandboxes' logic, on the fake provisioner: no image runtime, no container.

`vendetta-provision-fake` runs each sandbox as a local process tree in its own
namespaces over this host's read-only root (plugins/provision-fake), the image
the build context's programs; so the link, the worker inside, and real Claude on a
synthetic model run as they do in a container, in seconds. tests/sandboxes.py keeps
what only a real runtime shows: the image, its network, ownership, and limits.

An owned host worker on an owned tmux server links an owned sandbox. Checks: discovery
never lists the sandbox's processes, launch puts the agent inside with one attach pane on
the host, list/send/read/screen/focus through the host, diff, apps, workflows, images and
pages as bytes, schedules, teams and mutes across the link, held first messages and briefs,
a frozen reporter, a paused sandbox refusing up front, history with wrapped keys, the
reporter's restart, shared skills and servers, the git proxy and the person's GitHub over
the link, a launch by record making its container as a job and its planned removal taking
its conversations, stop and resume through the link, the attach pane a placeholder while
stopped, deletion with the plan as planned and never listed again, fetch and update without the host running the
clone's config, what stays across recreate, and remove --purge. A sandbox project's
vendetta.toml is `world::sandbox_project_file`'s.

Usage: tests/sandbox_logic.py [--keep]
"""
import argparse
import base64
import builtins
import contextlib
import json
import os
from pathlib import Path
import shlex
import shutil
import signal
import subprocess
import sys
import tempfile
import threading
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
from fixtures import build  # noqa: E402
from fixtures.boxes import FAKE, Boxes  # noqa: E402
import codex_late_bridge  # noqa: E402
import git_proxy  # noqa: E402
import github  # noqa: E402
import owned_worker  # noqa: E402
from sandboxes import (GIT_TOKEN, INSIDE_PROBE, RELAY, ROOT, TOKEN, Owner, git_fixture,  # noqa: E402
                       proxy_fixture, run, sandbox_agents, tiny_png, wait)
import teams  # noqa: E402

BINARY = build.BIN / 'vendetta'
STARTED = time.monotonic()


def print(*args, **kwargs):  # noqa: A001
    """Each line with the seconds since the start, to show where the time goes."""
    builtins.print(f'[{time.monotonic() - STARTED:5.0f}s]', *args, flush=True, **kwargs)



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
# A slow turn (tests/sandbox_model.py): the sandbox's worker reads its agents' states each second,
# and a turn of some milliseconds could start and end between two reads, never told as finished.
out = {"pid": os.getpid(), "created": call("create_agent", {
    "project": project, "provider": "claude", "cwd": cwd, "prompt": "hello from the host manager, slow"})}
open(result + ".tmp", "w").write(json.dumps(out)); os.rename(result + ".tmp", result)
while not os.path.exists(release):
    time.sleep(.2)
out["released"] = call("release_agents", {"agents": [open(release).read()]})
open(result + ".tmp", "w").write(json.dumps(out)); os.rename(result + ".tmp", result)
'''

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
    state = Path(environ['XDG_STATE_HOME']) / 'vendetta'
    (state / 'claude-proxy-policy.json').unlink(missing_ok=True)
    # A SIGTERM its worker did not send leaves it serving its sockets until a successor takes
    # them (the handover); once it waits for one, a second SIGTERM ends it.
    os.kill(stopped, signal.SIGTERM)
    wait(lambda: (state / 'h-cp.sock').exists() or not Path(f'/proc/{stopped}').exists(),
         'the Claude proxy to wait for a successor', timeout=30)
    with contextlib.suppress(ProcessLookupError):
        os.kill(stopped, signal.SIGTERM)
    wait(lambda: proxy_pid(worker) not in (None, stopped), 'the Claude proxy to restart', timeout=60)

    def serving():
        targets = client.call('claude_login')['targets']
        # `active` too: the last use outlives the restart.
        return any(t['id'] == f'sandbox:{name}' and t['state'] in ('ready', 'active') for t in targets)
    wait(serving, lambda: f'the restarted Claude proxy serving {name}: {client.call("claude_login")["targets"]}',
         timeout=60)


CALL_SCRIPT = '''
import json, subprocess
bridge = subprocess.Popen(['vendetta', 'mcp-bridge', 'SOCKET'], stdin=subprocess.PIPE,
                          stdout=subprocess.PIPE, text=True)
def ask(id, method, params):
    bridge.stdin.write(json.dumps({'jsonrpc': '2.0', 'id': id, 'method': method, 'params': params}) + chr(10))
    bridge.stdin.flush()
    while True:
        reply = json.loads(bridge.stdout.readline())
        if reply.get('id') == id:
            return reply
ask(1, 'initialize', {'protocolVersion': '2025-06-18', 'capabilities': {}, 'clientInfo': {'name': 't', 'version': '1'}})
listed = ask(2, 'tools/list', {})
assert 'result' in listed, listed
names = sorted(tool['name'] for tool in listed['result']['tools'])
for number, name in enumerate(names, 3):
    ask(number, 'tools/call', {'name': name, 'arguments': {}})
json.dump(names, open('OUT', 'w'))
bridge.kill()
'''
LATE_TOKEN_SCRIPT = r'''
import json, os, select, subprocess, time
env = dict(os.environ,
           VENDETTA_TEST_BRIDGE_FIRST_MS='100',
           VENDETTA_TEST_BRIDGE_CALLER_DELAY_MS='1500')
bridge = subprocess.Popen(['vendetta', 'mcp-bridge', 'SOCKET'], stdin=subprocess.PIPE,
                          stdout=subprocess.PIPE, bufsize=0, env=env)
fd = bridge.stdout.fileno()
buf = bytearray()
seen = []
def read_line(timeout_s=15.0):
    deadline = time.monotonic() + timeout_s
    while b'\n' not in buf:
        left = deadline - time.monotonic()
        assert left > 0, f'timed out waiting for bridge output after {timeout_s}s; seen={seen}; buf={bytes(buf)!r}'
        ready, _, _ = select.select([fd], [], [], left)
        assert ready, f'timed out waiting for bridge output after {timeout_s}s; seen={seen}; buf={bytes(buf)!r}'
        chunk = os.read(fd, 4096)
        assert chunk, f'bridge exited early; seen={seen}; buf={bytes(buf)!r}'
        buf.extend(chunk)
    idx = buf.index(b'\n')
    line = bytes(buf[:idx])
    del buf[:idx + 1]
    return json.loads(line.decode('utf-8'))
bridge.stdin.write(''.join(json.dumps(m) + '\n' for m in (
    {'jsonrpc': '2.0', 'id': 1, 'method': 'initialize',
     'params': {'protocolVersion': '2025-06-18', 'capabilities': {}, 'clientInfo': {'name': 't', 'version': '1'}}},
    {'jsonrpc': '2.0', 'method': 'notifications/initialized'},
    {'jsonrpc': '2.0', 'id': 2, 'method': 'tools/list', 'params': {}},
)).encode('utf-8'))
bridge.stdin.flush()
deadline = time.monotonic() + 15.0
while len(seen) < 3:
    left = deadline - time.monotonic()
    assert left > 0, f'timed out waiting for [init, empty list, list_changed]; seen={seen}'
    seen.append(read_line(left))
assert seen[0].get('id') == 1, seen
assert seen[1].get('id') == 2, seen
assert seen[2].get('method') == 'notifications/tools/list_changed', seen
bridge.stdin.write((json.dumps({'jsonrpc': '2.0', 'id': 3, 'method': 'tools/list', 'params': {}}) + '\n').encode('utf-8'))
bridge.stdin.flush()
after = read_line(15.0)
assert after.get('id') == 3, (seen, after)
json.dump({
    'init': seen[0]['result']['serverInfo']['name'],
    'first': sorted(tool['name'] for tool in seen[1]['result']['tools']),
    'notified': seen[2]['method'],
    'after': sorted(tool['name'] for tool in after['result']['tools']),
}, open('OUT', 'w'))
bridge.kill()
'''
STAND_IN = Path(__file__).resolve().parent / 'stand_in_mcp.py'


# Calls on the sandbox's own worker, from inside: each method's result, for a failure's dump.
INNER_CALLS = r'''
import glob, json, os, socket, sys
paths = glob.glob(os.path.join(os.environ.get('XDG_RUNTIME_DIR', '/run'), 'vendetta/control/*.sock'))
paths += glob.glob('/run/user/*/vendetta/control/*.sock') + glob.glob('/tmp/*/vendetta/control/*.sock')
s = socket.socket(socket.AF_UNIX)
s.connect(paths[0])
f = s.makefile('rwb')
def call(i, method, params):
    f.write(json.dumps({'type': 'request', 'id': i, 'method': method, 'params': params}).encode() + b'\n')
    f.flush()
    while True:
        frame = json.loads(f.readline())
        if frame.get('type') == 'response' and frame.get('id') == i:
            return frame
call(1, 'hello', {'plugin': 'test-dump', 'protocol': 1})
for i, method in enumerate(json.loads(sys.argv[1]), 2):
    print(method, json.dumps(call(i, method, {}))[:3000])
'''


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--keep', action='store_true', help='keep the scratch folder')
    options = parser.parse_args()
    runtime = 'fake'
    assert BINARY.is_file() and FAKE.is_file(), f'Build the test binaries first: {BINARY}, {FAKE}'
    for program in ('bwrap', 'nsenter', 'claude'):
        assert shutil.which(program), f'{program} is not installed'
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
    # The image's Claude, omp, and Codex checks are tests/sandboxes.py's, sandbox_omp.py's, and sandbox_codex_agy.py's.
    env['VENDETTA_TEST_SKIP_IMAGE_CHECKS'] = '1'
    # The supervisor reads its sandboxes' containers every 2 s, and a quiet link its sandbox's
    # snapshot every 5 s: what each step here waits on after a container comes or goes.
    env['VENDETTA_TEST_SANDBOX_POLL_MS'] = '500'
    env['VENDETTA_TEST_LINK_REFRESH_MS'] = '1000'
    # The admin reads sandboxes' and people's own names, which win over its shared ones, every 15 s.
    # create_agent waits 30 s for a new agent to take input before it holds its first
    # message or brief; inside the sandbox too, whose worker the fake provisioner gives these.
    env['VENDETTA_TEST_FIRST_PROMPT_MS'] = '5000'
    env['VENDETTA_TEST_BRIEF_MS'] = '5000'
    # Claude's shared-tools reloader polls every 2 s and waits 3 s for an idle session to settle.
    env['VENDETTA_TEST_SHARED_TICK_MS'] = '250'
    env['VENDETTA_TEST_SHARED_SETTLED_MS'] = '300'
    # The fake provisioner's sandboxes, volumes, and images.
    boxes = Boxes('fake', scratch, env)
    enter = boxes.enter
    # The official apps, as install.sh puts them.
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
    # The owner's library: one skill from a git repository and a stand-in HTTP server,
    # added once the worker runs.
    notes_repo = scratch / 'notes-repo'
    (notes_repo / 'skills/sandbox-notes').mkdir(parents=True)
    (notes_repo / 'skills/sandbox-notes/SKILL.md').write_text(
        '---\nname: sandbox-notes\ndescription: Notes for sandboxes\n---\nbody\n')
    for words in (['init', '-q', '-b', 'main'], ['add', '.'],
                  ['-c', 'user.name=t', '-c', 'user.email=t@t', 'commit', '-q', '-m', 'one']):
        run(['git', '-C', str(notes_repo), *words])
    stand_port = scratch / 'stand-port'
    stand = subprocess.Popen([sys.executable, str(STAND_IN), 'http', str(stand_port), '-'])
    share_table = ''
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
    left_containers = []
    try:
        run(['git', 'init', '-q', '-b', 'main', str(repo)])
        run(['git', '-C', str(repo), '-c', 'user.name=o', '-c', 'user.email=o@x', 'commit', '-q',
             '--allow-empty', '-m', 'init'])
        run([*cli, 'image', 'build'], env=env, timeout=300)
        run([*cli, 'create', name], env=env)

        clone = scratch / 'state/vendetta/sandboxes' / name / name
        inside = enter(container)
        wait(lambda: run([*inside, 'tmux', '-L', 'vendetta', 'has-session', '-t', name], check=False).returncode == 0,
             lambda: f'the sandbox\'s tmux session; it is {boxes.state(container)!r}, its log ends:\n{boxes.logs(container)}')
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
        assert run([*inside, 'sh', '-c', 'echo x > /etc/claude-code/CLAUDE.md'], check=False).returncode != 0
        print('PASS instructions reach the sandbox read-only')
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
            argv = run([*enter(container), 'cat', f'/proc/{agent["sandbox"]["pid"]}/cmdline']
                       ).stdout.split('\0')
            assert '--dangerously-skip-permissions' in argv, argv
            print('PASS a sandbox launch passes Claude its YOLO flag, whatever the host default')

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
            # It commits in the same turn: a commit on a branch in no change after a turn ended
            # is that turn's, whose change opens itself under its title before this asks (#508).
            git_as = f'git -C {clone} -c user.name=a -c user.email=a@example.invalid -c commit.gpgsign=false'

            def ran(text):
                before = client.call('read_agent_messages', {'id': handle})['cursor']
                assert 'error' not in client.call('send_message', {'id': handle, 'text': text})
                return wait(lambda: (lambda listed: listed and listed[0]['state'] == 'idle'
                                     and client.call('read_agent_messages', {'id': handle, 'cursor': before})['messages']
                                     and True)([a for a in sandbox_agents(client) if a['process_key'] == agent['process_key']]),
                            f'the agent to run {text}', timeout=120)

            ran(f'run: {git_as} checkout -q -b sandbox-fix && echo fixed > {clone}/fix.txt && '
                f'{git_as} add fix.txt && {git_as} commit -q -m "Fix it in the sandbox" && '
                'vendetta diff open "Fix it in the sandbox"')
            changes = wait(lambda: [c for c in client.call('plugin_call', {'plugin': 'diff', 'action': 'list',
                                                                            'args': {'all': True}})['changes']
                                    if c['title'] == 'Fix it in the sandbox'],
                           lambda: 'the sandbox agent\'s change; the model saw:\n'
                           + '\n'.join((scratch / 'model.log').read_text().splitlines()[-30:])
                           + '\nits messages: ' + json.dumps(client.call('read_agent_history', {'id': handle}))[-3000:])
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
            run([*enter(container), 'sh', '-c', f'cat > {clone}/plan.json'], input=json.dumps(plan))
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
            # By name, as another worker's app asks for it.
            named = client.call('read_page', {'page': f'{name}--plan'})
            assert named == {'page': f'{name}--plan', 'sandbox': name, 'data': page['data']}, named
            assert client.call('read_page', {'page': f'{name}--none'}, error=True)
            # What it saved is beside it in the sandbox, where its agent reads and writes it.
            saved = client.call('save_page_state', {'page': f'{name}--plan', 'state': {'done': 1}})
            assert saved == {'page': f'{name}--plan', 'sandbox': name}, saved
            assert json.loads(run([*inside, 'cat', f'{pages}/plan.state.json']).stdout) == {'done': 1}
            run([*inside, 'sh', '-c', f'echo \'{{"done": 2}}\' > {pages}/plan.state.json'])
            state = client.call('page_state', {'page': f'{name}--plan'})
            assert (state['state'], state['sandbox']) == ({'done': 2}, name), state
            same = client.call('page_state', {'page': f'{name}--plan', 'etag': state['etag']})
            assert same['unchanged'] is True and same['state'] is None, same
            assert client.call('save_page_state', {'page': f'{name}--none', 'state': 1}, error=True)
            print('PASS reply images, /photo files, and pages come from the sandbox as bytes, with what pages saved')

            wait(lambda: any(a['process_key'] == agent['process_key'] and a['state'] == 'idle'
                             for a in sandbox_agents(client)), 'idle before an image', timeout=120)
            sent = client.call('send_image', {'id': handle, 'text': 'look at this', 'images': [
                {'mime_type': 'image/png', 'data': base64.b64encode(png).decode()}]})
            assert sent.get('rejected') is not True, sent
            wait(lambda: any(m['owner'] and 'private local image file' in m['text']
                             for m in client.call('read_agent_history', {'id': handle})['messages']),
                 'the photo prompt inside', timeout=60)
            print('PASS send_image reaches a Claude sandbox agent as a private file inside the sandbox')

            # A host agent's agent in the sandbox is its muted member (#259): listed beneath it, its
            # finished turn relayed to it, even once the sandbox's turns above spent its alert budget
            # (#413), with the reply read through the link, and released by it.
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
                members = [a for a in sandbox_agents(owner) if a['process_key'] == member_process]
                inner = run([*inside, 'python3', '-c', INNER_CALLS, json.dumps(['teams', 'list_agents'])],
                            check=False)
                raise AssertionError(json.dumps({
                    'inner': inner.stdout[-6000:] + inner.stderr[-1000:],
                    'activity': owner.call('activity', {'after': 0}), 'teams': owner.call('teams'),
                    'member': members, 'history': members and owner.call(
                        'read_agent_history', {'id': members[0]['id']})['messages'][-6:]})[:8000])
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
            # Held until create_agent has returned, then let go: the policy loads at once.
            (scratch / 'policy-hold').write_text(str(time.time() + 60))
            held = owner.call('create_agent', {'project': name, 'provider': 'claude', 'cwd': str(repo),
                                               'prompt': 'held first hello'}, timeout=240)
            (scratch / 'policy-hold').write_text('0')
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
            (scratch / 'policy-hold').write_text(str(time.time() + 60))
            lead = owner.call('create_agent', {'project': name, 'provider': 'claude', 'cwd': str(repo),
                                               'manager': True, 'task': 'held manager task'}, timeout=240)
            (scratch / 'policy-hold').write_text('0')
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

            focus = owner.call('focus_sandbox_agent', {'process_key': agent['process_key']})
            assert focus['host_pane'].startswith('%') and focus['process_key'] == agent['process_key'], focus
            print('PASS focus_sandbox_agent names the attach pane')

            # The reporter ends: the sandbox reads unreachable, then links again
            # (`world::sandbox_link` has its link's faults; here the Claude socket comes back).
            for pid in boxes.links(container):
                os.kill(pid, signal.SIGTERM)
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

            # The admin's own sandbox projects get only what is picked for them, in a folder
            # mounted read-only, which the sandbox's own harnesses register.
            wait(stand_port.exists, 'the stand-in server started')
            url = f'http://127.0.0.1:{stand_port.read_text()}/mcp'
            source = f'{notes_repo}//skills'
            reviewed = client.call('skill_review', {'source': source}, timeout=120)
            client.call('skill_install', {'source': source, 'commit': reviewed['commit'],
                                          'names': ['sandbox-notes']}, timeout=120)
            # The owner marks `stand` (loopback) to be sent the caller.
            client.call('mcp_add', {'name': 'stand', 'url': url, 'caller': True})
            tools = '/run/vendetta-tools'
            assert run([*inside, 'printenv', 'CLAUDE_CODE_PLUGIN_DIRS'], check=False).stdout.strip() == ''
            wait(lambda: run([*inside, 'test', '-f', f'{tools}/shared/.claude-plugin/plugin.json'],
                             check=False).returncode == 0, 'the folder never reached the sandbox')
            assert run([*inside, 'test', '-e', f'{tools}/shared/skills/sandbox-notes'],
                       check=False).returncode != 0, 'a skill reached the sandbox unpicked'
            written = run([*inside, 'sh', '-c', f'touch {tools}/x'], check=False)
            assert written.returncode != 0, 'the sandbox wrote into the shared folder'
            def pick(item):
                # The library plugin reports an install a moment after it.
                try:
                    client.call('sharing_set', {'to': f'project:{name}', 'what': item, 'on': True})
                    return True
                except AssertionError:
                    return False
            for item in ('skill:sandbox-notes', 'mcp:stand'):
                wait(lambda item=item: pick(item), f'{item} never became shareable', timeout=30, every=1)
            wait(lambda: run([*inside, 'cat', f'{tools}/shared/skills/sandbox-notes/SKILL.md'],
                             check=False).stdout.count('Notes for sandboxes') == 1,
                 'the picked skill never reached the sandbox')
            link = run([*inside, 'readlink', f'{tools}/shared/skills/sandbox-notes']).stdout.strip()
            assert link.startswith('../../store/sha256') or link.startswith('../../store/'), link
            mcp = wait(lambda: (lambda text: json.loads(text) if text.strip() else None)(
                run([*inside, 'cat', f'{tools}/shared/.mcp.json'], check=False).stdout)
                       if 'vendetta' in run([*inside, 'cat', f'{tools}/shared/.mcp.json'],
                                            check=False).stdout else None,
                       'the gateway never reached the sandbox')
            entry = mcp['mcpServers']['vendetta']
            assert entry['command'] == '/usr/local/bin/vendetta' and entry['args'][0] == 'mcp-bridge', entry
            assert entry['args'][1].startswith('/run/vendetta-link/tools/'), entry
            wait(lambda: run([*inside, 'test', '-S', entry['args'][1]], check=False).returncode == 0,
                 'the gateway socket never reached the sandbox')
            # The sandbox's own Claude plugin followed the revision and reloaded (or, with no Mod,
            # told) each session's chat. That note crosses the link as an event and shows on the
            # host under the chat's host-side key, never on a host chat.
            def reload_notes():
                keys = {agent['conversation_key'] for agent in sandbox_agents(owner)}
                return [note for note in owner.call('agent_notes')['notes']
                        if note['conversation_key'] in keys
                        and note['text'] in ('Reloaded to pick up new tools',
                                             'Restart this conversation to use the new tools')]
            def folder_revision():
                text = run([*inside, 'cat', f'{tools}/shared/state.json'], check=False).stdout
                return json.loads(text)['revision'] if text.strip() else 0
            # The first picks changed the folder's skills and gateway: its sessions reloaded, and the
            # note crossed the link.
            wait(reload_notes, 'the first reload\'s note never reached the host', timeout=90, every=2)
            # The sandbox's own harnesses registered exactly this target (the host reported it over
            # the link); a process no agent runs is given no tool through the gateway.
            def registered():
                status = json.loads(run([*inside, '/usr/local/bin/vendetta', 'tools', 'status', '--json'],
                                        check=False).stdout or '{}')
                return [row for row in status.get('status', {}).get('registrations', [])
                        if row['target'] == f'sandbox:{name}' and row['state'] == 'registered']
            wait(registered, lambda: 'the sandbox\'s harnesses never registered its target: '
                 + (lambda done: f'{done.returncode} {done.stdout[-1200:]} {done.stderr[-600:]}')(
                     run([*inside, '/usr/local/bin/vendetta', 'tools', 'status', '--json'], check=False)),
                 timeout=90, every=2)
            lines = '\n'.join(json.dumps(message) for message in (
                {'jsonrpc': '2.0', 'id': 1, 'method': 'initialize',
                 'params': {'protocolVersion': '2025-06-18', 'capabilities': {},
                            'clientInfo': {'name': 'test', 'version': '1'}}},
                {'jsonrpc': '2.0', 'id': 2, 'method': 'tools/call', 'params': {'name': 'web_tool', 'arguments': {}}},
            )) + '\n'
            unnamed = subprocess.run([*enter(container), 'timeout', '10', '/usr/local/bin/vendetta',
                                      'mcp-bridge', entry['args'][1]],
                                     input=lines, capture_output=True, text=True, timeout=60)
            assert 'web_tool' not in unnamed.stdout and 'STAND-RESULT' not in unnamed.stdout, unnamed.stdout
            leaked = run([*inside, 'grep', '-rl', url.split('//')[1].split('/')[0], tools, '/home/agent'],
                         check=False).stdout
            assert not leaked.strip(), f'the server\'s address reached the sandbox: {leaked}'
            # The sandbox's agent calls through the host's gateway: the server marked --caller is sent
            # the agent's token, signed by the host (arch's worker) for the agent's sandbox key and
            # verifying with the host's key (a server not marked is sent none: the gateway's unit test).
            script = clone / 'call.py'
            script.write_text(CALL_SCRIPT.replace('SOCKET', entry['args'][1]).replace('OUT', str(clone / 'called.json')))
            ran(f'run: python3 {script} 2> {clone}/call.err')
            called = wait(lambda: json.loads((clone / 'called.json').read_text())
                          if (clone / 'called.json').exists() else None, lambda: 'the agent\'s calls through the gateway: '
                          + ((clone / 'call.err').read_text()[-1500:] if (clone / 'call.err').exists() else 'no run'))
            assert called == ['web_tool'], called
            sent = Path(f'{stand_port}.callers').read_text().split()
            assert len(sent) == 1 and sent[0].startswith('vc1.'), sent
            import base64 as b64, hashlib as hl, hmac as hm
            _, named, tag = sent[0].split('.')
            pad = lambda text: text + '=' * (-len(text) % 4)
            key = next((scratch / 'state').rglob('caller.key')).read_bytes()
            assert hm.compare_digest(b64.urlsafe_b64decode(pad(tag)),
                                      hm.new(key, named.encode(), hl.sha256).digest()), 'not signed by the host'
            assert b64.urlsafe_b64decode(pad(named)).decode().startswith('vendetta:machine:'), 'not the sandbox agent\'s key'
            # When the token arrives after the first-request wait cap (100 ms cap
            # with a 1500 ms test-only caller delay), the bridge answers empty at
            # once, then sends list_changed once the host-signed token connects,
            # and the next tools/list returns the tools.
            late = clone / 'late.py'
            late.write_text(LATE_TOKEN_SCRIPT.replace('SOCKET', entry['args'][1]).replace('OUT', str(clone / 'late.json')))
            ran(f'run: python3 {late} 2> {clone}/late.err')
            late_result = wait(lambda: json.loads((clone / 'late.json').read_text())
                               if (clone / 'late.json').exists() else None, lambda: 'the late-token recovery: '
                               + ((clone / 'late.err').read_text()[-1500:] if (clone / 'late.err').exists() else 'no run'))
            assert late_result == {
                'init': 'vendetta-bridge',
                'first': [],
                'notified': 'notifications/tools/list_changed',
                'after': ['web_tool'],
            }, late_result
            # The start burst (#684): stand-ins of the sandbox's Claude that neither its worker's last
            # scan nor the host's copy of its agents names yet, each starting its bridge at once. The
            # host asks the sandbox once for each (`agent_known`): every first tools/list is complete,
            # none waits on list_changed, which Codex never acts on.
            burst = clone / '.burst'
            burst.mkdir()
            stand_in = burst / 'stand_in.py'
            stand_in.write_text(codex_late_bridge.CODEX)
            bridge = json.dumps(['/usr/local/bin/vendetta', 'mcp-bridge', entry['args'][1]])
            folders = [burst / f'b{index}' for index in range(codex_late_bridge.BURST)]
            for folder in folders:
                folder.mkdir()
            run([*inside, 'sh', '-c', ' '.join(
                f'python3 {shlex.quote(str(stand_in))} {shlex.quote(bridge)} {shlex.quote(str(folder))} claude - </dev/null >/dev/null 2>&1;'
                for folder in folders)])
            firsts = {folder.name: wait(lambda folder=folder: json.loads((folder / 'result').read_text())
                                        if (folder / 'result').exists() else None,
                                        f'{folder.name}\'s first tools/list in the sandbox', timeout=60)
                      for folder in folders}
            incomplete = {name: first for name, first in firsts.items() if first['tools'] != ['web_tool']}
            assert not incomplete, incomplete
            shutil.rmtree(burst)
            print('PASS a start burst in the sandbox lists every bridge\'s tools on its first tools/list')
            before = folder_revision()
            assert before > 0, 'the folder carries no revision'

            def folder_state():
                return json.loads(run([*inside, 'cat', f'{tools}/shared/state.json'], check=False).stdout or '{}')
            # A library change that is no pick of this sandbox moves the revision and nothing else:
            # the skills digest and the gateway stay, so nothing reloads.
            shown = folder_state()
            client.call('mcp_add', {'name': 'spare', 'url': url})
            moved = wait(lambda: (lambda now: now if now.get('revision') != shown['revision'] else None)(folder_state()),
                         lambda: f'the revision never moved for an unpicked server: {folder_state()}', timeout=60, every=1)
            assert moved['skills'] == shown['skills'] and moved['gateway'] == shown['gateway'], (shown, moved)
            before = folder_revision()
            # Subscribe to `notes` before unpicking so the reload's completion event is never missed.
            notes_watcher = Owner(relay_socket)
            notes_watcher.call('subscribe', {'topics': ['notes']})
            notes_events = teams.Events(notes_watcher)
            try:
                # Unpicked, the skill and the gateway entry go.
                for item in ('skill:sandbox-notes', 'mcp:stand'):
                    client.call('sharing_set', {'to': f'project:{name}', 'what': item, 'on': False})
                wait(lambda: run([*inside, 'test', '-e', f'{tools}/shared/skills/sandbox-notes'],
                                 check=False).returncode != 0
                     and 'vendetta' not in run([*inside, 'cat', f'{tools}/shared/.mcp.json'], check=False).stdout,
                     'an unpicked skill and the gateway stayed', timeout=60, every=2)
                # The change moves the folder's revision last, which the host reports over the link.
                wait(lambda: folder_revision() != before, 'the revision stayed with the folder changed')
                # Unpicking the skill changes the folder's skills and gateway: the sandbox's Claude plugin
                # reloads again, a session's reload kept for the new content (the sessions of this run
                # come and go, so which chat is noted is not asserted). Wait on the `notes` event that
                # signals the reload completed rather than polling.
                def reloaded_for_nothing():
                    text = run([*inside, 'cat', '/home/agent/.local/state/vendetta/harness-claude/shared-reload.json'],
                               check=False).stdout
                    kept = json.loads(text) if text.strip() else {}
                    empty = {'skills': 'sha256:e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855',
                             'gateway': False}
                    return kept.get('applied', {}).get(f'sandbox:{name}') == empty and empty in kept.get('loaded', {}).values()
                if not reloaded_for_nothing():
                    reloaded = False
                    for event in notes_events.frames(timeout=30):
                        if event.get('kind') in ('notes', 'resync') and reloaded_for_nothing():
                            reloaded = True
                            break
                    assert reloaded, (
                        'the unpicked skill never reloaded a session: '
                        + run([*inside, 'cat', '/home/agent/.local/state/vendetta/harness-claude/shared-reload.json'],
                              check=False).stdout
                    )
            finally:
                notes_watcher.close()
            host_keys = {agent['conversation_key'] for agent in owner.call('list_agents')['agents']
                         if not agent.get('sandbox')}
            assert not [note for note in owner.call('agent_notes')['notes']
                        if note['conversation_key'] in host_keys
                        and note['text'] in ('Reloaded to pick up new tools',
                                             'Restart this conversation to use the new tools')], \
                'a note landed on a host chat'
            print('PASS a skill and a server picked for the admin\'s sandbox projects reach the sandbox in a '
                  'read-only folder its harnesses register; the server\'s address never does, and unpicking takes both')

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
            # Written with user info, which stays in the repository here.
            written = origin.replace('https://', 'https://owner:SYNTHETIC-remote-password@')
            run(['git', '-C', str(second), 'remote', 'set-url', 'origin', written], env=quiet)
            owned_worker.sandbox_projects(env, {name: repo, 'gitdemo': second})
            git_container = prefix + 'gitdemo'
            try:
                run([*cli, 'create', 'gitdemo'], env=env, timeout=300)
                git_clone = scratch / 'state/vendetta/sandboxes/gitdemo/gitdemo'
                git_inside = enter(git_container)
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
                # Megabytes both ways through the pipes' windows (16 of crates/link's 256 KiB), timed against
                # the proxy's own socket in the mounted folder.
                run([*git_inside, 'sh', '-c', f'cd {git_clone} && head -c 4000000 /dev/urandom > big && '
                     'git add big && git -c user.name=a -c user.email=a@x commit -q -m big'])
                run([*git_inside, *as_agent, 'push', '-q', 'origin', 'HEAD:refs/heads/big'])
                timings = {'link': [], 'mount': []}
                for round in range(1):
                    for label in timings:
                        extra = [] if label == 'link' else \
                            ['-c', 'http.http://vendetta-git/.proxy=socks5h://localhost/run/vendetta-git/git.sock']
                        started = time.monotonic()
                        run([*git_inside, 'git', *extra, 'clone', '-q', '--branch', 'big', origin,
                             f'/tmp/clone-{label}-{round}'])
                        timings[label].append(time.monotonic() - started)
                        size = run([*git_inside, 'stat', '-c', '%s', f'/tmp/clone-{label}-{round}/big']).stdout
                        assert size.strip() == '4000000', size
                print(f'# a 4 MB clone: link {min(timings["link"]):.2f}s, mounted socket {min(timings["mount"]):.2f}s')
            finally:
                run([*cli, 'remove', 'gitdemo', '--purge', '--force'], env=env, check=False)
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
                made = run([*enter(git_container), 'git', '-C', str(git_clone), 'config',
                            'remote.origin.url']).stdout.strip()
                assert made.removesuffix('.git') == f'https://{git_proxy.HOST}/owner/gitdemo', made

                # Removed as planned, it takes its conversations, the running one stopped first.
                # A plan names a conversation by its process, so the title and session its first turn bring keep
                # the plan (#508); one that changed meanwhile is refused, and read again, as the app does.
                def removed():
                    plan = owner.call('sandbox_project_remove_plan', {'name': 'gitdemo'})
                    if not any('which runs: it stops' in line for line in plan['lines']):
                        return None
                    confirmed.append(plan['lines'])
                    frame = client.receive(client.send('sandbox_project_remove', {'plan': plan['plan']}), 60)
                    if 'The plan changed' in (frame.get('error') or ''):
                        return None
                    assert frame.get('error') is None, frame
                    return frame['result']
                confirmed = []
                job = wait(removed, 'a removal by a plan naming the running conversation', timeout=60)['job']['id']
                done = wait(finished, 'the removal job', timeout=300)
                assert done['state'] == 'done', (done, 'confirmed', confirmed[-1])
                assert not [e for e in owner.call('list_history')['entries']
                            if (e.get('sandbox') or {}).get('name') == 'gitdemo'], 'its conversations stayed'
                assert not [a for a in sandbox_agents(owner) if a['sandbox']['name'] == 'gitdemo']
            finally:
                run([*cli, 'remove', 'gitdemo', '--purge', '--force'], env=env, check=False)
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
            def placeholder():
                return run(['tmux', '-S', str(tmux_socket), 'capture-pane', '-p', '-t', again['host_pane']],
                           env=env, check=False).stdout
            wait(lambda: f'{name} is stopped' in placeholder(), 'the attach pane to say the sandbox is stopped',
                 timeout=30)
            entry = wait(lambda: next((e for e in owner.call('list_history')['entries']
                                       if e.get('sandbox') and e['conversation_key'] == agent['conversation_key']),
                                      None), 'the stopped conversation in history')

            resumed = owner.call('resume_agent', {'id': entry['id']}, timeout=240)
            wait(lambda: any(a['process_key'] == resumed['process_key'] for a in sandbox_agents(owner)),
                 'the resumed agent', timeout=120)
            wait(lambda: f'{name} is stopped' not in placeholder() and run(
                [*inside, 'tmux', '-L', 'vendetta', 'list-clients'], check=False).stdout.strip(),
                 'the placeholder to attach to the sandbox again', timeout=60)
            assert run(['tmux', '-S', str(tmux_socket), 'list-panes', '-t', again['host_pane']],
                       env=env, check=False).returncode == 0, 'the placeholder attach pane was closed'
            print('PASS the attach pane is a placeholder while the sandbox is stopped, and attaches again once it runs')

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

        run([*inside, 'git', '-C', str(clone), '-c', 'user.name=a', '-c', 'user.email=a@x',
             'commit', '-q', '--allow-empty', '-m', 'unfetched'], check=False)
        refused = run([*cli, 'remove', name, '--purge'], env=env, check=False)
        assert refused.returncode != 0 and 'not fetched (' in refused.stderr, refused.stderr
        assert clone.exists()
        run([*cli, 'remove', name, '--purge', '--force'], env=env)
        assert not clone.exists() and f'{container}-claude' not in boxes.volumes(), boxes.volumes()
        print('PASS remove --purge keeps unfetched work unless forced, then removes it all')
    finally:
        stand.terminate()
        model.terminate()
        model.wait()
        forge.shutdown()
        hub.shutdown()
        left_containers = boxes.containers()
        for left in left_containers:
            run([str(FAKE), 'call', json.dumps({'method': 'remove', 'params': {'name': left, 'force': True},
                                                'program': None, 'deadline_ms': 30000})], env=env, check=False)
        run(['tmux', '-S', str(tmux_socket), 'kill-server'], check=False)
        shutil.rmtree(runtime_dir, ignore_errors=True)
        if not options.keep:
            shutil.rmtree(scratch, ignore_errors=True)
        # Only a run that passed must have removed its own; a failed one's are removed above.
        if sys.exc_info()[0] is None:
            assert container not in left_containers, f'{container} was left behind'
            assert prefix + 'gitdemo' not in left_containers, 'the git sandbox was left behind'


if __name__ == '__main__':
    sys.exit(main())
