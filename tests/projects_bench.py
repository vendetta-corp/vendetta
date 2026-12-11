#!/usr/bin/env python3
"""How long `list_projects` takes on a large state, beside `list_agents`, against an
owned worker (Forgejo #46).

    python3 tests/projects_bench.py [BINARY] [--repos N] [--sessions N] [--records FILE]
                                    [--load N] [--calls N] [--gap-ms MS] [--max-ms MS]

It makes N git repositories (a third with a linked worktree), opens a terminal session
in each of `--sessions` of them (list_projects files every session's folder), and
calls list_projects and list_agents in turn, `--calls` times each, printing their
median and 95th percentile. `--records FILE` starts from a copy of a saved projects.json,
such as the owner's: read only, its checkouts' folders and git files are only read.
`--load N` runs N busy processes at the lowest priority meanwhile, as a loaded host
does. With `--max-ms`, a list_projects median above it fails: the regression check.
"""
import argparse
import json
import os
from pathlib import Path
import shutil
import statistics
import subprocess
import sys
import tempfile
import time

import owned_worker
import tmux_control
from fixtures import git_env

QUIET = {'GIT_CONFIG_NOSYSTEM': '1', 'GIT_CONFIG_GLOBAL': '/dev/null'}


def git(cwd, *args):
    subprocess.run(['git', '-c', 'init.defaultBranch=main', '-c', 'user.name=t', '-c', 'user.email=t@t',
                    *args], cwd=cwd, env={**git_env.clean(), **QUIET}, check=True, capture_output=True)


def repos(root, count):
    made = []
    for index in range(count):
        repo = root / f'org{index % 7}' / f'repo{index}'
        repo.mkdir(parents=True)
        git(repo, 'init', '-q')
        git(repo, 'remote', 'add', 'origin', f'git@git.example.dev:org{index % 7}/repo{index}.git')
        git(repo, 'commit', '-q', '--allow-empty', '-m', 'one')
        made.append(repo)
        if index % 3 == 0:
            side = root / f'org{index % 7}' / f'repo{index}-side'
            git(repo, 'worktree', 'add', '-q', '-b', 'side', str(side))
            made.append(side)
    return made


def timed(rpc, method, calls, gap=0):
    times = []
    for _ in range(calls):
        time.sleep(gap / 1000)  # sleep-ok: the gap between the bench's calls
        start = time.perf_counter()
        rpc.call(method)
        times.append((time.perf_counter() - start) * 1000)
    times.sort()
    return statistics.median(times), times[max(0, int(len(times) * .95) - 1)]


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument('binary', type=Path, nargs='?', default=tmux_control.BINARY)
    parser.add_argument('--repos', type=int, default=60)
    parser.add_argument('--sessions', type=int, default=30)
    parser.add_argument('--records', type=Path, help='a saved projects.json to start from (copied)')
    parser.add_argument('--load', type=int, default=0)
    parser.add_argument('--calls', type=int, default=40)
    parser.add_argument('--gap-ms', type=int, default=0,
                        help='wait this long before each call: past a scan\'s reuse, each call scans')
    parser.add_argument('--max-ms', type=float)
    args = parser.parse_args()
    binary = args.binary.resolve()
    assert binary.is_file(), f'Build the test binary first: {binary}'
    load = []
    with tempfile.TemporaryDirectory(prefix='vt-pb-', ignore_cleanup_errors=True) as temporary:
        temp = Path(temporary).resolve()
        socket = str(temp / 'tmux.sock')
        state = temp / 'state'
        (state / 'vendetta').mkdir(parents=True)
        (state / 'vendetta').chmod(0o700)
        if args.records:
            shutil.copyfile(args.records, state / 'vendetta/projects.json')
            (state / 'vendetta/projects.json').chmod(0o600)
        folders = repos(temp / 'src', args.repos)
        env = {key: value for key, value in os.environ.items() if not key.startswith(('TMUX', 'VENDETTA'))}
        env.update({'TERM': 'xterm-256color', 'XDG_STATE_HOME': str(state),
                    'XDG_CONFIG_HOME': str(temp / 'config'), 'XDG_DATA_HOME': str(temp / 'data'),
                    'CLAUDE_CONFIG_DIR': str(temp / 'claude'), 'PI_CODING_AGENT_DIR': str(temp / 'omp'),
                    'GIT_CONFIG_NOSYSTEM': '1', 'GIT_CONFIG_GLOBAL': '/dev/null'})
        config = temp / 'config.toml'
        config.write_text(owned_worker.tmux_table(socket) + f'[sandboxes]\ncheckouts = "{temp}/projects"\n')
        env['VENDETTA_CONFIG'] = str(config)
        tmux = ['tmux', '-S', socket]
        log = Path(os.environ.get("BENCH_LOG", temp / "worker.log"))
        try:
            for index, folder in enumerate(folders[:args.sessions]):
                subprocess.run([*tmux, '-f', '/dev/null', 'new-session', '-d', '-s', f's{index}', '-c', str(folder)],
                               env=env, check=True)
            with owned_worker.worker(binary, socket, config, env, log):
                rpc = owned_worker.Control(env, 'projects-bench')
                listed = rpc.call('list_projects')['projects']
                checkouts = sum(len(project.get('checkouts', project.get('record', {}).get('checkouts', []))) for project in listed)
                for _ in range(args.load):
                    load.append(subprocess.Popen(['nice', '-n', '19', sys.executable, '-c', 'while True: pass']))
                timed(rpc, 'list_projects', 3)
                projects = timed(rpc, 'list_projects', args.calls, args.gap_ms)
                agents = timed(rpc, 'list_agents', args.calls, args.gap_ms)
                print(f'{len(listed)} records, {checkouts} checkouts, {args.sessions} sessions, load {args.load}')
                print(f'list_projects median {projects[0]:.1f} ms, p95 {projects[1]:.1f} ms')
                print(f'list_agents   median {agents[0]:.1f} ms, p95 {agents[1]:.1f} ms')
                if args.max_ms is not None:
                    assert projects[0] <= args.max_ms, f'list_projects median {projects[0]:.1f} ms > {args.max_ms} ms'
                    print(f'PASS list_projects stays under {args.max_ms} ms')
        finally:
            for process in load:
                process.kill()
                process.wait()
            subprocess.run([*tmux, 'kill-server'], env=env, capture_output=True)


if __name__ == '__main__':
    main()
