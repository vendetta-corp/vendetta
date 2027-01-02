#!/usr/bin/env python3
"""The fleet's proxies (#53), on owned processes, a synthetic Claude login
and git token, a loopback stand-in API, and a stand-in git host only: never the
owner's logins. An owned computer lends the real logins' proxies to the fleet
(`vendetta-shared-logins`, `vendetta-git-proxy`); an owned worker with other logins joins.
Checks: the worker's status names the proxies and it serves `claude.sock`,
`git.sock`, and a `gitconfig` under `coordinator/proxies`, private; a request
through its `claude.sock` reaches the API with the coordinator's token; real git
clones and pushes through its `gitconfig` the way a host agent's environment
includes it; many connections at once, and bodies far past a pipe's window;
the coordinator down, the worker's own login serving behind the same sockets, and
the relink giving them back; leaving taking the sockets away; and no
synthetic token in the worker's state or any log. Prints the worker's and the
coordinator's CPU and memory, idle and under load.

The worker keeps proxy tables of its own, on other synthetic logins (#54):
alone it runs them; joined, git's waits in standby and Claude's login is the reserve, and its people's sandboxes
(ana and bo, added by the real `vendetta people add`) take the coordinator's
proxies through the folders the worker mirrors: ana's Claude and git with the
coordinator's logins, bo, whose Git is off, Claude only. Left, the worker's
own proxies serve ana's sandbox again.

Each target's login has a source (`claude@own`, `claude@coordinator`, else the
worker's `[claude] login`): ana's Claude set to this worker's while joined
gives her sandbox alone the worker's login, bo's staying the
coordinator's; `vendetta claude-proxy status` names each one's source. The
coordinator down and the worker without a login, bo's sandbox and the host's agents
get an API error saying what to do; and, left, the host's agents set to the
coordinator's get one saying this worker is not joined.

Joined, `launch_options` offers a new Claude agent the models the coordinator's login lists,
a model the login gains later on an ask after its renewal, with no model run for it, and the last ones at once
while the coordinator is down."""
import contextlib
import http.client
import http.server
import json
import os
from pathlib import Path
import stat
import subprocess
import sys
import tempfile
import threading
import time

import owned_worker
import coordinator as base
from people import People, short_runtime
import claude_proxy as proxy
import git_proxy as forge
from fixtures import build, git_env, waiting  # noqa: E402

BINARY = build.BIN / 'vendetta'
PLUGINS = [build.BIN / name for name in ('vendetta-claude-proxy', 'vendetta-shared-logins', 'vendetta-git-proxy')]
CLAUDE_TOKEN = 'sk-ant-oat01-SYNTHETIC-coordinator-' + 'a' * 40
GIT_TOKEN = forge.TOKENS[0]
# The worker's own logins, which its people's sandboxes never take while joined.
WORKER_CLAUDE_TOKEN = 'sk-ant-oat01-SYNTHETIC-worker-' + 'w' * 40
WORKER_GIT_TOKEN = 'SYNTHETIC-worker-git-token-' + 'w' * 30
HOST = forge.HOST
TICKS = os.sysconf('SC_CLK_TCK')


class Server(http.server.ThreadingHTTPServer):
    """A stand-in that takes many connections at once: the default backlog of 5 resets some."""
    request_queue_size = 256
    daemon_threads = True


class Upstream(proxy.Upstream):
    """The stand-in API, and a streamed answer whose rest waits for the client's first byte:
    `/v1/messages?first_byte=1` times only the first byte's way back."""
    held = threading.Event()
    # The models the login lists, newest first.
    models = [('claude-opus-5-5', 'opus', 'Claude Opus 5.5', '2026-09-21T16:24:00Z')]
    # The tokens it was asked for them with, apart from `seen`: it is asked at any time.
    asked = []

    def do_GET(self):
        if not self.path.startswith('/v1/models'):
            return super().do_GET()
        Upstream.asked.append(self.headers.get('authorization'))
        self.reply('application/json', json.dumps({'has_more': False, 'data': [
            {'type': 'model', 'id': model, 'line': line, 'display_name': name, 'created_at': created,
             'lifecycle': 'active'} for model, line, name, created in Upstream.models]}).encode())

    def do_POST(self):
        if 'first_byte=1' not in self.path:
            return super().do_POST()
        self.rfile.read(int(self.headers.get('content-length', 0)))
        self.note()
        first = proxy.event('message_start', {'type': 'message_start', 'message': {'id': 'msg_first'}})
        rest = proxy.event('message_stop', {'type': 'message_stop'})
        self.send_response(200)
        self.send_header('content-type', 'text/event-stream')
        self.send_header('content-length', str(len(first) + len(rest)))
        self.end_headers()
        self.wfile.write(first)
        self.wfile.flush()
        Upstream.held.wait(30)
        self.wfile.write(rest)


def percentiles(times):
    """p50 and p99 in ms."""
    times = sorted(times)
    return 1000 * times[len(times) // 2], 1000 * times[min(len(times) - 1, len(times) * 99 // 100)]


def first_byte(socket):
    """Seconds from a streamed request to its answer's first byte; the rest follows."""
    Upstream.held.clear()
    connection = proxy.UnixConnection(socket)
    try:
        started = time.monotonic()
        connection.request('POST', '/v1/messages?beta=true&first_byte=1', b'{"stream":true}',
                           {'authorization': 'Bearer ssh-placeholder', 'anthropic-beta': 'claude-code-20250219',
                            'content-type': 'application/json'})
        response = connection.getresponse()
        assert response.status == 200, response.status
        assert response.read(1) == b'e'
        took = time.monotonic() - started
        Upstream.held.set()
        response.read()
        return took
    finally:
        Upstream.held.set()
        connection.close()


def count_tokens(socket, body=b'{}'):
    return proxy.call(socket, 'POST', '/v1/messages/count_tokens?beta=true', body,
                      {'authorization': 'Bearer ssh-placeholder', 'anthropic-beta': 'claude-code-20250219',
                       'content-type': 'application/json'})


def answers(socket):
    """count_tokens's status, or None while the connection ends unanswered."""
    try:
        return count_tokens(socket)[0]
    except (OSError, http.client.HTTPException):
        return None


def refused(socket):
    """The API error message a refused request gets, or None when it is answered otherwise."""
    try:
        code, body = count_tokens(socket)
    except (OSError, http.client.HTTPException):
        return None
    if code != 503:
        return None
    return json.loads(body)['error']['message']


def tree(pid):
    """`pid` and its descendants."""
    found, queue = [], [pid]
    while queue:
        current = queue.pop()
        found.append(current)
        try:
            tasks = list(Path(f'/proc/{current}/task').iterdir())
        except OSError:
            continue  # It exited since its parent named it.
        for task in tasks:
            # A thread may end while its siblings are read.
            with contextlib.suppress(OSError):
                queue.extend(int(child) for child in (task / 'children').read_text().split())
    return found


def usage(pid):
    """CPU seconds, RSS in MiB, and threads of `pid`'s tree."""
    cpu = rss = threads = 0
    for each in tree(pid):
        with contextlib.suppress(OSError):
            fields = Path(f'/proc/{each}/stat').read_text().rsplit(')', 1)[1].split()
            cpu += (int(fields[11]) + int(fields[12])) / TICKS
            status = Path(f'/proc/{each}/status').read_text()
            rss += int(next(line.split()[1] for line in status.splitlines() if line.startswith('VmRSS'))) / 1024
            threads += int(fields[17])
    return cpu, rss, threads


def children(pid):
    """The names of `pid`'s child processes, cut at 15 characters."""
    names = []
    for task in Path(f'/proc/{pid}/task').iterdir():
        # A thread may end while its siblings are read.
        try:
            listed = (task / 'children').read_text().split()
        except FileNotFoundError:
            continue
        for child in listed:
            with contextlib.suppress(OSError):
                names.append(Path(f'/proc/{child}/comm').read_text().strip())
    return names


def own_proxies(pid):
    return [name for name in children(pid) if name in ('vendetta-claude', 'vendetta-git-pr')]


def measure(label, pids, work=None, seconds=1.0):
    before = {name: usage(pid) for name, pid in pids.items()}
    peak = {name: 0 for name in pids}
    done = threading.Event()

    def sample():
        # The most threads each tree had while the work ran: its pipes' end with it.
        while not done.wait(0.02):
            for name, pid in pids.items():
                peak[name] = max(peak[name], usage(pid)[2])
    sampler = threading.Thread(target=sample)
    sampler.start()
    started = time.monotonic()
    if work:
        work()
    else:
        time.sleep(seconds)  # sleep-ok: the idle window measured
    elapsed = time.monotonic() - started
    done.set()
    sampler.join()
    for name, pid in pids.items():
        cpu, rss, threads = usage(pid)
        anon, pss = memory(pid)
        print(f'MEASURE {label}: {name} cpu {100 * (cpu - before[name][0]) / elapsed:.1f}% '
              f'over {elapsed:.1f} s, rss {rss:.1f} MiB, anon {anon:.1f} MiB, pss {pss:.1f} MiB, '
              f'threads {threads}, at most {peak[name]}')


def memory(pid):
    """RssAnon and PSS in MiB of `pid` alone, its own memory without its children's."""
    anon = pss = 0
    with contextlib.suppress(OSError, StopIteration):
        status = Path(f'/proc/{pid}/status').read_text()
        anon = int(next(line.split()[1] for line in status.splitlines() if line.startswith('RssAnon'))) / 1024
        rollup = Path(f'/proc/{pid}/smaps_rollup').read_text()
        pss = int(next(line.split()[1] for line in rollup.splitlines() if line.startswith('Pss:'))) / 1024
    return anon, pss


def main():
    for binary in (BINARY, *PLUGINS):
        assert binary.exists(), f'Build first: cargo build --profile itest --locked ({binary.name})'
    upstream = Server(('127.0.0.1', 0), Upstream)
    threading.Thread(target=upstream.serve_forever, daemon=True).start()
    git_host = Server(('127.0.0.1', 0), forge.Forge)
    threading.Thread(target=git_host.serve_forever, daemon=True).start()
    with tempfile.TemporaryDirectory(prefix='vcp-') as temporary, \
            contextlib.ExitStack() as stack:
        temp = Path(temporary)

        def logs_on_failure(kind, *_):
            if kind is not None:
                for log in sorted(temp.glob('*.log')):
                    print(f'--- {log.name}\n' + log.read_text(errors='replace')[-3000:], file=sys.stderr)
        stack.push(logs_on_failure)
        stack.callback(upstream.shutdown)
        stack.callback(git_host.shutdown)
        environ = {key: value for key, value in os.environ.items()
                   if not key.startswith(('CLAUDE', 'ANTHROPIC', 'TMUX', 'GIT_'))}
        told_ms = 2000
        # Nothing is granted until a TTL after the coordinator starts.
        timers = {'VENDETTA_TEST_LEASE_TTL_MS': '10000',
                  'VENDETTA_TEST_COORDINATOR_POLL_MS': '200', 'VENDETTA_TEST_CLAUDE_SOURCES_MS': '300',
                  'VENDETTA_TEST_PROXY_TOLD_MS': str(told_ms), 'VENDETTA_TEST_MODELS_FRESH_MS': '1000',
                  'VENDETTA_TEST_MODELS_KEPT_MS': '100', 'VENDETTA_TEST_MODELS_RETRY_MS': '100'}

        def environment(name):
            env = {**environ, **timers, 'XDG_STATE_HOME': str(temp / name / 'state'),
                   'XDG_CONFIG_HOME': str(temp / name / 'config'), 'DISABLE_AUTOUPDATER': '1'}
            (temp / name / 'config/vendetta').mkdir(parents=True)
            return env

        # The coordinator's logins: a synthetic Claude login and git token, its HOME its own.
        login = temp / 'coordinator/claude/.credentials.json'
        login.parent.mkdir(parents=True)
        proxy.credentials(login, CLAUDE_TOKEN, int(time.time() * 1000) + 8 * 3600 * 1000)
        no_refresh = temp / 'coordinator/claude-stand-in'
        no_refresh.write_text('#!/bin/sh\nexit 1\n')
        no_refresh.chmod(0o755)
        token_command = temp / 'coordinator/token'
        token_command.write_text(f'#!/bin/sh\necho {GIT_TOKEN}\n')
        token_command.chmod(0o700)
        forge.forge['root'] = temp / 'forge'
        quiet = {'GIT_CONFIG_NOSYSTEM': '1', 'GIT_CONFIG_GLOBAL': '/dev/null', 'GIT_TERMINAL_PROMPT': '0',
                 'PATH': os.environ['PATH'], 'LANG': 'C.UTF-8'}
        bare = forge.forge['root'] / 'owner/app.git'
        subprocess.run(['git', 'init', '-q', '--bare', '-b', 'main', str(bare)], check=True, env=git_env.clean(quiet))
        seed = temp / 'seed'
        subprocess.run(['git', 'init', '-q', '-b', 'main', str(seed)], check=True, env=git_env.clean(quiet))
        subprocess.run(['git', '-C', str(seed), '-c', 'user.name=o', '-c', 'user.email=o@x', 'commit', '-q',
                        '--allow-empty', '-m', 'first'], check=True, env=git_env.clean(quiet))
        subprocess.run(['git', '-C', str(seed), 'push', '-q', str(bare), 'main'], check=True, env=git_env.clean(quiet))

        coordinator_env = environment('coordinator')
        coordinator_env['HOME'] = str(temp / 'coordinator/home')
        (temp / 'coordinator/home').mkdir()
        port = waiting.free_port()
        url = f'http://127.0.0.1:{port}'
        (temp / 'coordinator/config/vendetta/coordinator.toml').write_text(f'''[coordinator]
listen = "127.0.0.1:{port}"
''')
        lends = f'''
[plugins.shared-logins]
credentials = "{login}"
claude = "{no_refresh}"
upstream = "http://127.0.0.1:{upstream.server_address[1]}"

[plugins.git-proxy.hosts."{HOST}"]
username = "owner"
token = {{ command = ["{token_command}"] }}
upstream = "http://127.0.0.1:{git_host.server_address[1]}"
'''
        running = {}

        def start_coordinator():
            log = open(temp / 'coordinator.log', 'ab')
            process = subprocess.Popen([str(BINARY), 'coordinator', 'run'], env=owned_worker.guarded(coordinator_env),
                                       stdout=log, stderr=log)
            running['coordinator'] = process
            # Its socket may still be the last one's, until it binds its own.
            waiting.wait(lambda: 'Coordinator running' in (temp / 'coordinator.log').read_text()
                         .split('Coordinator: stopping')[-1], 'the coordinator did not start', 30)
            return process

        def stop_coordinator():
            process = running.pop('coordinator', None)
            if process and process.poll() is None:
                process.terminate()
                process.wait(timeout=30)
        stack.callback(stop_coordinator)
        coordinator = start_coordinator()

        # The computer that serves the fleet's logins and git, holding both grants
        # before the worker joins, whose own git proxy would ask for one too.
        holder_env = {**environment('holder'), 'HOME': coordinator_env['HOME']}
        holder_runtime = short_runtime('vhd-')
        stack.callback(lambda: subprocess.run(['rm', '-rf', str(holder_runtime)]))
        holder_env['XDG_RUNTIME_DIR'] = str(holder_runtime)
        lender, _ = stack.enter_context(
            owned_worker.holder(BINARY, temp / 'holder', coordinator_env, url, lends, holder_env))

        def lent():
            proxies = lender.call('coordinator_status').get('proxies') or {}
            return proxies.get('claude') and proxies.get('git')
        waiting.wait(lent, lambda: 'the holder was not granted the fleet\'s logins and git'
                     + owned_worker.logs(temp / 'coordinator.log', temp / 'holder/worker.log'), 30)

        env = environment('worker')
        runtime = short_runtime('vcp-')
        stack.callback(lambda: subprocess.run(['rm', '-rf', str(runtime)]))
        env['XDG_RUNTIME_DIR'] = str(runtime)
        env['VENDETTA_TEST_PEER_RELOAD_MS'] = '250'
        tmux = str(temp / 'worker/tmux.sock')
        config = temp / 'worker/worker.toml'
        worker_login = temp / 'worker/claude/.credentials.json'
        worker_login.parent.mkdir(parents=True)
        proxy.credentials(worker_login, WORKER_CLAUDE_TOKEN, int(time.time() * 1000) + 8 * 3600 * 1000)
        worker_token = temp / 'worker/token'
        worker_token.write_text(f'#!/bin/sh\necho {WORKER_GIT_TOKEN}\n')
        worker_token.chmod(0o700)
        config.write_text(owned_worker.tmux_table(tmux) + f'''
[harnesses.claude]
command = ["{no_refresh}"]
[plugins.claude-proxy]
credentials = "{worker_login}"
claude = "{no_refresh}"
upstream = "http://127.0.0.1:{upstream.server_address[1]}"

[plugins.git-proxy.hosts."{HOST}"]
username = "owner"
token = {{ command = ["{worker_token}"] }}
upstream = "http://127.0.0.1:{git_host.server_address[1]}"
''')
        people = People(temp / 'people', BINARY, env, config)
        log = temp / 'worker.log'
        worker = stack.enter_context(owned_worker.worker(BINARY, tmux, config, env, log))
        stack.callback(people.stop)
        waiting.wait(lambda: len(own_proxies(worker.pid)) == 2,
                     lambda: f'alone, the worker does not run its own proxies: {children(worker.pid)}', 30)
        control = owned_worker.Control(env, 'test-worker')
        proxies = temp / 'worker/state/vendetta/coordinator/proxies'
        claude_socket, git_socket, gitconfig = (proxies / name for name in ('claude.sock', 'git.sock', 'gitconfig'))
        # The coordinator's plugins start with the first link: before it, neither runs.
        measure('alone, idle', {'worker': worker.pid, 'coordinator': coordinator.pid})

        invited = subprocess.run([str(BINARY), 'coordinator', 'invite'], env=coordinator_env,
                                 capture_output=True, text=True, timeout=30)
        joined = base.cli(env, config, 'coordinator', 'join', url, invited.stdout.strip(), '--name', 'w')
        assert joined.returncode == 0, joined
        waiting.wait(lambda: control.call('coordinator_status')['state'] == 'linked', 'the worker did not link', 30)
        status = control.call('coordinator_status')
        assert status.get('proxies') == {'claude': True, 'git': [HOST], 'tools': True}, status
        text = base.cli(env, config, 'coordinator', 'status').stdout
        assert f'proxies    Claude, git ({HOST}) from the coordinator' in text, text
        waiting.wait(lambda: claude_socket.exists() and git_socket.exists() and gitconfig.exists(),
                     lambda: f'no proxy sockets: {sorted(p.name for p in proxies.glob("*"))}', 30)
        assert stat.S_IMODE(proxies.stat().st_mode) == 0o700
        for path in (claude_socket, git_socket, gitconfig):
            assert stat.S_IMODE(path.stat().st_mode) == 0o600, path
        assert f'socks5h://localhost{git_socket}' in gitconfig.read_text(), gitconfig.read_text()
        waiting.wait(lambda: own_proxies(worker.pid) == ['vendetta-claude'],
                     lambda: f'joined, the worker runs more than its reserve: {children(worker.pid)}', 30)

        def reserve():
            return (control.call('claude_login').get('reserve') or {}).get('state')
        waiting.wait(lambda: reserve() == 'ready', lambda: f'its own login is no reserve: {reserve()}', 30)
        print('PASS joined, the worker serves the coordinator\'s Claude and git sockets, private, '
              'its own git proxy in standby and its own Claude login a ready reserve')

        # The coordinator's plugins start once a worker links; its target comes on their next read.
        waiting.wait(lambda: answers(claude_socket) == 200,
                     lambda: f'no answer through the worker\'s claude.sock: {answers(claude_socket)}', 30)
        assert proxy.seen[-1]['authorization'] == f'Bearer {CLAUDE_TOKEN}', proxy.seen[-1:]
        print('PASS a request through the worker reaches the API with the coordinator\'s token')

        # What a new Claude agent is offered: the models of the login it takes, renewed behind an ask for the next.
        def offered():
            started = time.monotonic()
            providers = control.call('launch_options')['providers']
            assert time.monotonic() - started < told_ms / 1000, 'the options waited for the login'
            return next([model['name'] for model in provider['models']]
                        for provider in providers if provider['provider'] == 'claude')

        waiting.wait(lambda: offered() == ['Opus 5.5'], lambda: f'not the login\'s models: {offered()}', 30)
        Upstream.models = [('claude-opus-5-6', 'opus', 'Claude Opus 5.6', '2026-12-21T00:00:00Z'), *Upstream.models]
        waiting.wait(lambda: offered() == ['Opus 5.6'], lambda: f'a new model never came: {offered()}', 30)
        assert set(Upstream.asked) == {f'Bearer {CLAUDE_TOKEN}'}, set(Upstream.asked)
        assert not any(request['path'].startswith('/v1/messages?') or request['path'] == '/v1/messages'
                       for request in proxy.seen), 'a model ran'
        print('PASS a new agent is offered its login\'s models, a new one as it comes, and no model ran for it')

        # Git as a host agent's launch environment has it: the worker's gitconfig, included.
        git = git_env.clean({**quiet, 'GIT_CONFIG_COUNT': '1', 'GIT_CONFIG_KEY_0': 'include.path',
                             'GIT_CONFIG_VALUE_0': str(gitconfig)})
        clone = temp / 'clone'
        cloned = subprocess.run(['git', 'clone', '-q', f'https://{HOST}/owner/app.git', str(clone)],
                                env=git, capture_output=True, text=True, timeout=60)
        assert cloned.returncode == 0, cloned
        subprocess.run(['git', '-C', str(clone), '-c', 'user.name=o', '-c', 'user.email=o@x', 'commit', '-q',
                        '--allow-empty', '-m', 'from the worker'], check=True, env=git)
        pushed = subprocess.run(['git', '-C', str(clone), 'push', '-q', 'origin', 'main'],
                                env=git, capture_output=True, text=True, timeout=60)
        assert pushed.returncode == 0, pushed
        log_of = subprocess.run(['git', '--git-dir', str(bare), 'log', '--format=%s', '-1'],
                                env=git_env.clean(quiet), capture_output=True, text=True)
        assert log_of.stdout.strip() == 'from the worker', log_of
        assert forge.seen and all(seen['ok'] for seen in forge.seen[-2:]), forge.seen[-2:]
        print('PASS git clones and pushes through the worker\'s gitconfig with the coordinator\'s token')

        # Its people's sandboxes: the coordinator's proxies, as the worker's resolver gives them.
        ana = owned_worker.Control(people.add('ana', 'Ana'), 'test-ana')
        bo = owned_worker.Control(people.add('bo', 'Bo', without=('git',)), 'test-bo')
        shop, shop_git = people.root('ana') / 'targets/sandboxes/shop', people.root('ana') / 'targets/git/shop'
        asked = waiting.wait(lambda: (lambda frame: frame.get('result'))(
            ana.receive(ana.send('proxy_target', {'sandbox': 'shop'}))), 'ana\'s worker got no target', 60)
        assert asked == {'claude': str(shop), 'git': str(shop_git), 'git_served': True,
                         'claude_login': True}, asked
        bo_asked = waiting.wait(lambda: (lambda frame: frame.get('result'))(
            bo.receive(bo.send('proxy_target', {'sandbox': 'shop'}))), 'bo\'s worker got no target', 60)
        bo_shop, bo_git = people.root('bo') / 'targets/sandboxes/shop', people.root('bo') / 'targets/git/shop'
        waiting.wait(lambda: (shop / 'claude.sock').exists() and (shop_git / 'git.sock').exists()
                     and (shop_git / 'gitconfig').exists() and (bo_shop / 'claude.sock').exists(),
                     lambda: f'their sandboxes\' sockets: {sorted(str(p) for p in people.root("ana").rglob("*"))}',
                     30)
        for path in (shop, shop / 'claude.sock', shop_git, shop_git / 'git.sock', shop_git / 'gitconfig'):
            assert stat.S_IMODE(path.stat().st_mode) in (0o700, 0o600), (path, oct(path.stat().st_mode))
        assert bo_asked['git_served'] is True and not (bo_git / 'git.sock').exists(), 'bo got git with Git off'
        before = len(proxy.seen)
        waiting.wait(lambda: answers(shop / 'claude.sock') == 200, 'no answer through ana\'s claude.sock', 30)
        assert proxy.seen[-1]['authorization'] == f'Bearer {CLAUDE_TOKEN}', proxy.seen[before:]
        assert answers(bo_shop / 'claude.sock') == 200
        assert proxy.seen[-1]['authorization'] == f'Bearer {CLAUDE_TOKEN}', proxy.seen[-1:]
        # Her sandbox's git, its gitconfig naming the socket where her sandbox's link serves it.
        inside = (shop_git / 'gitconfig').read_text()
        assert 'socks5h://localhost/run/vendetta-link/git/git.sock' in inside, inside
        host_side = temp / 'ana-gitconfig'
        host_side.write_text(inside.replace('/run/vendetta-link/git', str(shop_git)))
        theirs = git_env.clean({**quiet, 'GIT_CONFIG_COUNT': '1', 'GIT_CONFIG_KEY_0': 'include.path',
                                'GIT_CONFIG_VALUE_0': str(host_side)})
        cloned = subprocess.run(['git', 'clone', '-q', f'https://{HOST}/owner/app.git', str(temp / 'ana-clone')],
                                env=theirs, capture_output=True, text=True, timeout=60)
        assert cloned.returncode == 0, cloned
        assert forge.seen[-1]['ok'], forge.seen[-1:]
        ids = lambda: {t['id'] for t in control.call('claude_login')['targets']}
        waiting.wait(lambda: {'host', 'instance:ana/sandbox:shop', 'instance:bo/sandbox:shop'} <= ids(),
                     lambda: f'the worker\'s status lacks its targets: {ids()}', 30)
        git_ids = {t['id'] for t in control.call('git_login')['targets']}
        assert 'instance:ana/sandbox:shop' in git_ids and 'instance:bo/sandbox:shop' not in git_ids, git_ids
        print('PASS its people\'s sandboxes take the coordinator\'s Claude and git through the worker\'s mirrored '
              'folders, as its sharing gives them: ana both, bo with Git off Claude only')

        # Ana's Claude from this worker's own login while joined; bo's stays the coordinator's.
        shared = base.cli(env, config, 'share', 'person:ana', '--claude-login', 'own')
        assert shared.returncode == 0 and 'from this worker' in shared.stdout, shared
        waiting.wait(lambda: 'vendetta-claude' in own_proxies(worker.pid),
                     lambda: f'a target on this worker\'s login did not start its proxy: {children(worker.pid)}', 30)
        assert 'vendetta-git-pr' not in own_proxies(worker.pid), children(worker.pid)
        before = len(proxy.seen)
        waiting.wait(lambda: answers(shop / 'claude.sock') == 200 and len(proxy.seen) > before
                     and proxy.seen[-1]['authorization'] == f'Bearer {WORKER_CLAUDE_TOKEN}',
                     lambda: f'ana\'s sandbox is not on the worker\'s own login: {proxy.seen[before:][-1:]}', 30)
        assert answers(bo_shop / 'claude.sock') == 200
        assert proxy.seen[-1]['authorization'] == f'Bearer {CLAUDE_TOKEN}', proxy.seen[-1:]
        assert answers(claude_socket) == 200
        assert proxy.seen[-1]['authorization'] == f'Bearer {CLAUDE_TOKEN}', proxy.seen[-1:]

        def sources():
            return {t['id']: t.get('login') for t in control.call('claude_login')['targets']}
        waiting.wait(lambda: sources().get('instance:ana/sandbox:shop') == 'own'
                     and sources().get('instance:bo/sandbox:shop') == 'coordinator'
                     and sources().get('host') == 'coordinator',
                     lambda: f'claude_login names the wrong sources: {sources()}', 30)
        status = base.cli(env, config, 'claude-proxy', 'status')
        assert status.returncode == 0, status
        lines = {line.split()[0]: line.split()[1] for line in status.stdout.splitlines()
                 if line.startswith('  ')}
        assert lines.get('instance:ana/sandbox:shop') == 'own', status.stdout
        assert lines.get('instance:bo/sandbox:shop') == 'coordinator', status.stdout
        assert 'Default source: auto (the coordinator)' in status.stdout, status.stdout
        print('PASS ana\'s Claude from this worker\'s login while joined, its own proxy running for her alone; '
              'bo\'s and the host\'s from the coordinator; the status names each source')

        coordinator_pid = coordinator.pid

        def load():
            results = []

            def one(n):
                # Bodies past a pipe's window and its chunks, many at once.
                body = b'{"pad":"' + b'x' * (300 * 1024 + n * 4099) + b'"}'
                try:
                    results.append(count_tokens(claude_socket, body)[0])
                except (OSError, http.client.HTTPException) as error:
                    results.append(repr(error))
            for _ in range(5):
                threads = [threading.Thread(target=one, args=(n,)) for n in range(24)]
                for thread in threads:
                    thread.start()
                for thread in threads:
                    thread.join()
            assert results == [200] * 120, results
        for size in (0, 64 * 1024, 300 * 1024, 4 * 1024 * 1024, 32 * 1024 * 1024):
            body = b'{"pad":"' + b'x' * size + b'"}'
            started = time.monotonic()
            code, _ = count_tokens(claude_socket, body)
            assert code == 200, code
            took = time.monotonic() - started
            print(f'MEASURE one request of {size // 1024} KiB: {1000 * took:.0f} ms'
                  + (f', {size / took / 2**20:.0f} MiB/s' if size >= 2**20 else ''))

        for size, count in ((1024, 200), (64 * 1024, 200), (4 * 1024 * 1024, 20)):
            body = b'{"pad":"' + b'x' * size + b'"}'
            times = []
            for _ in range(count):
                started = time.monotonic()
                code, _ = count_tokens(claude_socket, body)
                assert code == 200, code
                times.append(time.monotonic() - started)
            p50, p99 = percentiles(times)
            print(f'MEASURE {count} requests of {size // 1024} KiB one at a time: p50 {p50:.2f} ms, p99 {p99:.2f} ms')
        p50, p99 = percentiles([first_byte(claude_socket) for _ in range(50)])
        print(f'MEASURE 50 streamed answers, first byte: p50 {p50:.2f} ms, p99 {p99:.2f} ms')

        def large():
            results = []
            body = b'{"pad":"' + b'x' * (4 * 1024 * 1024) + b'"}'

            def one():
                try:
                    results.append(count_tokens(claude_socket, body)[0])
                except (OSError, http.client.HTTPException) as error:
                    results.append(repr(error))
            started = time.monotonic()
            threads = [threading.Thread(target=one) for _ in range(24)]
            for thread in threads:
                thread.start()
            for thread in threads:
                thread.join()
            took = time.monotonic() - started
            assert results == [200] * 24, results
            print(f'MEASURE 24 requests of 4 MiB at once: {1000 * took:.0f} ms, {24 * 4 / took:.0f} MiB/s')
        measure('joined, 24 requests of 4 MiB at once', {'worker': worker.pid, 'coordinator': coordinator_pid},
                work=large)
        measure('joined, idle', {'worker': worker.pid, 'coordinator': coordinator_pid})
        for pid in tree(coordinator_pid)[1:]:
            with contextlib.suppress(OSError):
                name = Path(f'/proc/{pid}/comm').read_text().strip()
                rss = next(int(line.split()[1]) for line in Path(f'/proc/{pid}/status').read_text().splitlines()
                           if line.startswith('VmRSS')) / 1024
                print(f'MEASURE joined, idle: the coordinator\'s {name} rss {rss:.1f} MiB')
        measure('joined, 120 requests of 300+ KiB, 24 at once', {'worker': worker.pid, 'coordinator': coordinator_pid},
                work=load)
        print('PASS 120 requests, 24 at once, each past a pipe\'s window')

        # The coordinator down: this worker's own login takes over behind the same sockets, the first
        # request after a moment's wait and the next at once. Without one, a connection waits PROXY_TOLD
        # for the coordinator to come back, then is refused saying why.
        stop_coordinator()
        waiting.wait(lambda: control.call('coordinator_status')['state'] != 'linked', 'still linked', 30)
        assert claude_socket.exists() and git_socket.exists()
        before = len(proxy.seen)
        for path, most in ((claude_socket, 5), (claude_socket, 1), (bo_shop / 'claude.sock', 1)):
            started = time.monotonic()
            code = answers(path)
            took = time.monotonic() - started
            assert code == 200 and took < most, (path, code, took)
        assert {request['authorization'] for request in proxy.seen[before:]} == {f'Bearer {WORKER_CLAUDE_TOKEN}'}, \
            proxy.seen[before:]
        assert reserve() == 'in_use', reserve()
        print('PASS the coordinator down, its targets go on with this worker\'s own login behind the same sockets')

        worker_login.unlink()
        waiting.wait(lambda: reserve() == 'missing', lambda: f'a login gone is still a reserve: {reserve()}', 60)
        started = time.monotonic()
        code = answers(claude_socket)
        took = time.monotonic() - started
        assert code == 503 and told_ms / 1000 - 0.2 <= took < told_ms / 1000 + 3, (code, took)
        assert 'unreachable' in (refused(claude_socket) or ''), refused(claude_socket)
        assert 'run claude, then /login' in (refused(bo_shop / 'claude.sock') or ''), refused(bo_shop / 'claude.sock')
        assert offered() == ['Opus 5.6'], f'the last models went with the coordinator: {offered()}'
        print('PASS with no login of its own, they get an API error saying what to do after PROXY_TOLD, the sockets stay')
        proxy.credentials(worker_login, WORKER_CLAUDE_TOKEN, int(time.time() * 1000) + 8 * 3600 * 1000)
        before = len(proxy.seen)
        waiting.wait(lambda: answers(shop / 'claude.sock') == 200, 'ana\'s own login did not come back', 60)
        assert proxy.seen[-1]['authorization'] == f'Bearer {WORKER_CLAUDE_TOKEN}', proxy.seen[before:]

        coordinator = start_coordinator()
        waiting.wait(lambda: control.call('coordinator_status')['state'] == 'linked', 'did not relink', 60)
        before = len(proxy.seen)
        waiting.wait(lambda: answers(claude_socket) == 200
                     and proxy.seen[-1]['authorization'] == f'Bearer {CLAUDE_TOKEN}',
                     lambda: f'not back on the coordinator\'s login: {proxy.seen[before:]}', 30)
        print('PASS relinked, the same sockets carry connections again')

        # Back on the default: the coordinator's for ana too.
        shared = base.cli(env, config, 'share', 'person:ana', '--claude-login', 'default')
        assert shared.returncode == 0, shared
        before = len(proxy.seen)
        waiting.wait(lambda: answers(shop / 'claude.sock') == 200 and len(proxy.seen) > before
                     and proxy.seen[-1]['authorization'] == f'Bearer {CLAUDE_TOKEN}',
                     'ana\'s sandbox is not back on the coordinator\'s login', 30)
        print('PASS ana back on the default takes the coordinator\'s login')

        left = base.cli(env, config, 'coordinator', 'leave')
        assert left.returncode == 0, left
        waiting.wait(lambda: not claude_socket.exists() and not git_socket.exists() and not gitconfig.exists(),
                     'the sockets stayed after leaving', 30)
        assert 'proxies' not in control.call('coordinator_status')
        waiting.wait(lambda: len(own_proxies(worker.pid)) == 2,
                     lambda: f'left, the worker does not run its own proxies again: {children(worker.pid)}', 30)
        before = len(proxy.seen)
        waiting.wait(lambda: answers(shop / 'claude.sock') == 200 and len(proxy.seen) > before
                     and proxy.seen[-1]['authorization'] == f'Bearer {WORKER_CLAUDE_TOKEN}',
                     'ana\'s sandbox is not served by the worker\'s own proxy again', 30)
        print('PASS left, the worker serves no proxy of the coordinator\'s, and its own serve ana\'s sandbox again')

        # Left, the host's agents set to the coordinator's login: refused, saying why.
        shared = base.cli(env, config, 'share', 'host', '--claude-login', 'coordinator')
        assert shared.returncode == 0, shared
        waiting.wait(lambda: 'not joined' in (refused(claude_socket) or ''),
                     lambda: f'no refusal for a coordinator login while not joined: {refused(claude_socket)}', 30)
        shared = base.cli(env, config, 'share', 'host', '--claude-login', 'default')
        assert shared.returncode == 0, shared
        waiting.wait(lambda: not claude_socket.exists(), 'the host\'s socket stayed on its own login', 30)
        print('PASS not joined, a target set to the coordinator\'s login gets an API error saying so')

        for token in (CLAUDE_TOKEN, GIT_TOKEN, WORKER_GIT_TOKEN):
            held = [str(path) for path in (temp / 'worker').rglob('*') if path.is_file()
                    and path != worker_token
                    and not path.is_symlink() and token.encode() in path.read_bytes()]
            assert held == [], held
            for path in temp.glob('*.log'):
                assert token not in path.read_text(errors='replace'), path
        print('PASS no synthetic token in the worker\'s state or any log')


if __name__ == '__main__':
    sys.exit(main())
