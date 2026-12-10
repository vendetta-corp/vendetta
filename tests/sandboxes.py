#!/usr/bin/env python3
"""Project sandboxes on a real runtime: what only an image and a container show.

An owned host worker on an owned tmux server links an owned sandbox
(`vendetta-test-*` container, volumes, and image) whose Claude talks to a
synthetic loopback model on the host through the owned worker's Claude proxy,
on synthetic credentials. Checks: the image build and its Claude proxy check, the
image's environment and git config, instructions read-only, the link through the
runtime with its image current, the runtime's stats, an agent on the image's Claude,
root's programs and a reporter agents cannot write to, the memory limit, no host
loopback port reachable, Ctrl+P through the attach pane's runtime, recreate checking
the image first, refresh, and remove --purge. Everything it creates is removed by
exact name; nothing is pruned. What sandboxes do with their link (agents, teams,
schedules, history, project files, proxies) is tests/sandbox_logic.py's, on the fake
provisioner.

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
import contextlib
import json
import os
from pathlib import Path
import shutil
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


def sandbox_agents(control):
    return [agent for agent in control.call('list_agents')['agents'] if agent.get('sandbox')]


# A sandbox project's file: a lead with a member, a schedule for the lead,
# and a reusing one.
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
    env.update(XDG_STATE_HOME=str(scratch / 'state'), XDG_CONFIG_HOME=str(scratch / 'config'),
               XDG_RUNTIME_DIR=str(runtime_dir), VENDETTA_TEST_FAST_RESTARTS='1')
    tmux_socket = runtime_dir / 'tmux.sock'
    repo = scratch / name
    relay_socket = runtime_dir / 'relay.sock'
    (scratch / 'relay.py').write_text(RELAY)
    model, proxy_table = proxy_fixture(scratch)
    config = scratch / 'config.toml'
    config.write_text(owned_worker.tmux_table(tmux_socket) + proxy_table + f'''
[sandboxes]
runtime = "{runtime}"
image = "{prefix}sandbox"
registry = ""
prefix = "{prefix}"
memory = "1g"
instructions = "Pull before you start."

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
        assert run([*inside, 'cat', '/etc/claude-code/CLAUDE.md']).stdout == 'Pull before you start.\n'
        assert run([runtime, 'exec', '-u', 'agent', container, 'sh', '-c',
                    'echo x > /etc/claude-code/CLAUDE.md'], check=False).returncode != 0
        print('PASS the image runs Claude on the proxy\'s socket with no login; instructions reach it read-only')
        # Git to the admin's git hosts and the person's providers goes through their proxies' folders.
        includes = run([*inside, 'git', 'config', '--system', '--get-all', 'include.path']).stdout
        assert includes.split() == ['/run/vendetta-git/gitconfig', '/run/vendetta-providers/gitconfig'], includes
        print('PASS the image\'s git includes the git proxy\'s and providers\' config')

        run(['tmux', '-S', str(tmux_socket), '-f', '/dev/null', 'new-session', '-d', '-s', name,
             '-x', '160', '-y', '45', '-c', str(scratch)], env=env)
        with owned_worker.worker(BINARY, tmux_socket, config, env, scratch / 'worker.log'):
            owner = Owner(relay_socket)
            sandboxes = wait(lambda: [m for m in owner.call('list_sandboxes')['sandboxes']
                                     if m['state'] == 'running'], 'the sandbox to link')
            assert sandboxes[0]['name'] == name and sandboxes[0]['image_current'], sandboxes
            # Its runtime describes it, once asked: every sandbox is Linux.
            assert sandboxes[0]['os'] == 'linux' and sandboxes[0]['tags'] == [], sandboxes
            print('PASS the worker links the running sandbox through the runtime, its image current')
            # The Resources page's figures: the runtime's CPU and memory, and the layer's size.
            stats = owner.call('sandbox_stats', {'disk': True})['sandboxes']
            assert [m['name'] for m in stats] == [name] and stats[0]['state'] == 'running', stats
            assert 0 <= stats[0]['cpu'] <= 1 and 0 < stats[0]['memory'] <= stats[0]['memory_limit'], stats
            assert stats[0]['disk'] >= 0, stats
            assert 'disk' not in owner.call('sandbox_stats', {})['sandboxes'][0]
            print('PASS sandbox_stats reads the running sandbox\'s CPU, memory and its limit, and its disk when asked')

            owner.call('create_agent', {'project': name, 'provider': 'claude', 'cwd': str(repo)}, timeout=240)
            agent = wait(lambda: next((a for a in sandbox_agents(owner) if a['state'] == 'idle'), None),
                         'the sandbox agent to idle', timeout=120)
            # The container's processes never show as the host's own agents.
            assert all(a.get('sandbox') for a in owner.call('list_agents')['agents']
                       if a['provider'] == 'claude'), 'a container process was listed as a host agent'
            print('PASS an agent starts in the image\'s Claude on the proxy; the container\'s processes are not '
                  'the host\'s')
            focus = owner.call('focus_sandbox_agent', {'process_key': agent['process_key']})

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
