#!/usr/bin/env python3
"""The coordinator's proxies (#53), on owned processes, a synthetic Claude login
and git token, a loopback stand-in API, and a stand-in git host only: never the
owner's logins. An owned coordinator runs the real `vendetta-claude-proxy` and
`vendetta-git-proxy`; an owned worker with neither, and no login, joins it.
Checks: the worker's status names the proxies and it serves `claude.sock`,
`git.sock`, and a `gitconfig` under `coordinator/proxies`, private; a request
through its `claude.sock` reaches the API with the coordinator's token; real git
clones and pushes through its `gitconfig` the way a host agent's environment
includes it; many connections at once, and bodies far past a pipe's window;
the coordinator down ending connections at once while the sockets stay, and
the relink carrying them again; leaving taking the sockets away; and no
synthetic token in the worker's state or any log. Prints the worker's and the
coordinator's CPU and memory, idle and under load."""
import contextlib
import http.client
import http.server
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
import claude_proxy as proxy
import git_proxy as forge
from fixtures import build, git_env, waiting  # noqa: E402

BINARY = build.BIN / 'vendetta'
PLUGINS = [build.BIN / 'vendetta-claude-proxy', build.BIN / 'vendetta-git-proxy']
CLAUDE_TOKEN = 'sk-ant-oat01-SYNTHETIC-coordinator-' + 'a' * 40
GIT_TOKEN = forge.TOKENS[0]
HOST = forge.HOST
TICKS = os.sysconf('SC_CLK_TCK')


class Server(http.server.ThreadingHTTPServer):
    """A stand-in that takes many connections at once: the default backlog of 5 resets some."""
    request_queue_size = 256
    daemon_threads = True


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


def tree(pid):
    """`pid` and its descendants."""
    found, queue = [], [pid]
    while queue:
        current = queue.pop()
        found.append(current)
        with contextlib.suppress(OSError):
            for task in Path(f'/proc/{current}/task').iterdir():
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


def measure(label, pids, work=None, seconds=3.0):
    before = {name: usage(pid) for name, pid in pids.items()}
    started = time.monotonic()
    if work:
        work()
    else:
        time.sleep(seconds)
    elapsed = time.monotonic() - started
    for name, pid in pids.items():
        cpu, rss, threads = usage(pid)
        print(f'MEASURE {label}: {name} cpu {100 * (cpu - before[name][0]) / elapsed:.1f}% '
              f'over {elapsed:.1f} s, rss {rss:.1f} MiB, threads {threads}')


def main():
    for binary in (BINARY, *PLUGINS):
        assert binary.exists(), f'Build first: cargo build --profile itest --locked ({binary.name})'
    upstream = Server(('127.0.0.1', 0), proxy.Upstream)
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
        timers = {'VENDETTA_TEST_COORDINATOR_POLL_MS': '200'}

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

[plugins.claude-proxy]
credentials = "{login}"
claude = "{no_refresh}"
upstream = "http://127.0.0.1:{upstream.server_address[1]}"

[plugins.git-proxy]

[plugins.git-proxy.hosts."{HOST}"]
username = "owner"
token = {{ command = ["{token_command}"] }}
upstream = "http://127.0.0.1:{git_host.server_address[1]}"
''')
        running = {}

        def start_coordinator():
            log = open(temp / 'coordinator.log', 'ab')
            process = subprocess.Popen([str(BINARY), 'coordinator', 'run'], env=coordinator_env,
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

        env = environment('worker')
        tmux = str(temp / 'worker/tmux.sock')
        config = temp / 'worker/worker.toml'
        config.write_text(owned_worker.tmux_table(tmux))
        log = temp / 'worker.log'
        worker = stack.enter_context(owned_worker.worker(BINARY, tmux, config, env, log))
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
        assert status.get('proxies') == {'claude': True, 'git': [HOST]}, status
        text = base.cli(env, config, 'coordinator', 'status').stdout
        assert f'proxies    Claude, git ({HOST}) from the coordinator' in text, text
        waiting.wait(lambda: claude_socket.exists() and git_socket.exists() and gitconfig.exists(),
                     lambda: f'no proxy sockets: {sorted(p.name for p in proxies.glob("*"))}', 30)
        assert stat.S_IMODE(proxies.stat().st_mode) == 0o700
        for path in (claude_socket, git_socket, gitconfig):
            assert stat.S_IMODE(path.stat().st_mode) == 0o600, path
        assert f'socks5h://localhost{git_socket}' in gitconfig.read_text(), gitconfig.read_text()
        print('PASS joined, the worker serves the coordinator\'s Claude and git sockets, private')

        # The coordinator's plugins start once a worker links; its target comes on their next read.
        waiting.wait(lambda: answers(claude_socket) == 200,
                     lambda: f'no answer through the worker\'s claude.sock: {answers(claude_socket)}', 30)
        assert proxy.seen[-1]['authorization'] == f'Bearer {CLAUDE_TOKEN}', proxy.seen[-1:]
        print('PASS a request through the worker reaches the API with the coordinator\'s token')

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
        for size in (0, 64 * 1024, 300 * 1024, 4 * 1024 * 1024):
            body = b'{"pad":"' + b'x' * size + b'"}'
            started = time.monotonic()
            code, _ = count_tokens(claude_socket, body)
            assert code == 200, code
            print(f'MEASURE one request of {size // 1024} KiB: {1000 * (time.monotonic() - started):.0f} ms')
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

        # The coordinator down: connections end at once, the sockets stay.
        stop_coordinator()
        waiting.wait(lambda: control.call('coordinator_status')['state'] != 'linked', 'still linked', 30)
        assert claude_socket.exists() and git_socket.exists()
        started = time.monotonic()
        code = answers(claude_socket)
        assert code != 200 and time.monotonic() - started < 5, code
        print('PASS the coordinator down, a connection ends at once and the sockets stay')

        coordinator = start_coordinator()
        waiting.wait(lambda: control.call('coordinator_status')['state'] == 'linked', 'did not relink', 60)
        waiting.wait(lambda: answers(claude_socket) == 200, 'no answer after the relink', 30)
        print('PASS relinked, the same sockets carry connections again')

        left = base.cli(env, config, 'coordinator', 'leave')
        assert left.returncode == 0, left
        waiting.wait(lambda: not claude_socket.exists() and not git_socket.exists() and not gitconfig.exists(),
                     'the sockets stayed after leaving', 30)
        assert 'proxies' not in control.call('coordinator_status')
        print('PASS left, the worker serves no proxy of the coordinator\'s')

        for token in (CLAUDE_TOKEN, GIT_TOKEN):
            held = [str(path) for path in (temp / 'worker').rglob('*') if path.is_file()
                    and not path.is_symlink() and token.encode() in path.read_bytes()]
            assert held == [], held
            for path in temp.glob('*.log'):
                assert token not in path.read_text(errors='replace'), path
        print('PASS no synthetic token in the worker\'s state or any log')


if __name__ == '__main__':
    sys.exit(main())
