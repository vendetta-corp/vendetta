#!/usr/bin/env python3
"""What a busy worker's processor time goes to in a fleet, on owned processes only:
an owned coordinator, worker A with many stand-in agents whose status records change
as agents' at work do, and worker B, whose client reads A's agents through the
coordinator, as its app does while they write. On A, subscribed clients list its
agents and history after each change, and one agent asks who it is, as every
agent's tools do.

Prints A's processor time over the window (user and system), what its `Load over`
line says each control method took, and how long B's and A's reads take.

Usage, after cargo build --profile itest --locked:
    python3 tests/fleet_reads_bench.py [BINARY_DIR] [--agents N] [--running N] [--seconds S]
                                       [--reads HZ] [--changes HZ] [--listers N] [--callers HZ]
Run it under `tests/slot --integration`, before and after a change, the two interleaved.
"""
import argparse
import collections
import contextlib
import json
import os
from pathlib import Path
import re
import statistics
import subprocess
import sys
import tempfile
import threading
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
import owned_worker  # noqa: E402
from fixtures import build, waiting  # noqa: E402
from list_order_burst import kill, write_history  # noqa: E402

TICKS = os.sysconf('SC_CLK_TCK')

# A stand-in Codex: named `codex`, in a terminal of its own and no child of the bench's,
# whose own terminal may be tmux's, with a status record the bench rewrites. Given a pace, it asks the worker which agent it is that often, from its own process.
AGENT = r'''
import ctypes, fcntl, json, os, pathlib, sys, termios, time
ready, tests, env, pace = sys.argv[1:]
ctypes.CDLL(None).prctl(15, b"codex", 0, 0, 0)
if os.fork():
    os._exit(0)
os.setsid()
terminal, inside = os.openpty()
fcntl.ioctl(inside, termios.TIOCSCTTY, 0)
me = os.getpid()
start = pathlib.Path(f"/proc/{me}/stat").read_text().rsplit(")", 1)[1].split()[19]
pathlib.Path(ready).write_text(json.dumps(dict(pid=me, start=start)))
if float(pace):
    sys.path.insert(0, tests)
    import owned_worker
    while not pathlib.Path(ready + ".go").exists():
        time.sleep(.1)  # sleep-ok: the bench says when
    control = owned_worker.Control(json.loads(env), "caller")
    while True:
        control.call("secret_caller")
        time.sleep(1 / float(pace))  # sleep-ok: the bench's pace
while True:
    time.sleep(3600)  # sleep-ok: the stand-in agent idles until killed
'''


def cpu(pid):
    """User and system seconds of `pid`."""
    fields = Path(f'/proc/{pid}/stat').read_text().rsplit(')', 1)[1].split()
    return int(fields[11]) / TICKS, int(fields[12]) / TICKS


def loads(text):
    """Every `Load over` line's served methods, summed: calls and CPU seconds."""
    served = collections.defaultdict(lambda: [0, 0.0])
    counts = collections.Counter()
    for line in text.splitlines():
        found = re.search(r'Load over ([\d.]+) s: (.*)', line)
        if not found:
            continue
        seconds = float(found[1])
        for label, n, share in re.findall(r'(?:^|, )([a-z][\w -]*?) (\d+) \([\d.]+/s(?:, ([\d.]+)% CPU)?\)', found[2]):
            if share:
                served[label][0] += int(n)
                served[label][1] += float(share) / 100 * seconds
            else:
                counts[label] += int(n)
    return served, counts


def main():
    parser = argparse.ArgumentParser(description=__doc__.split('\n\n')[0])
    parser.add_argument('bin', type=Path, nargs='?', default=build.BIN)
    parser.add_argument('--agents', type=int, default=65)
    parser.add_argument('--running', type=int, default=25)
    parser.add_argument('--history', type=int, default=600)
    parser.add_argument('--seconds', type=float, default=30)
    parser.add_argument('--reads', type=float, default=5, metavar='HZ', help="B's reads of A's agents")
    parser.add_argument('--changes', type=float, default=1, metavar='HZ', help="status changes of A's running agents")
    parser.add_argument('--listers', type=int, default=6, help="A's subscribed clients")
    parser.add_argument('--callers', type=float, default=1.5, metavar='HZ', help='agents asking who they are')
    args = parser.parse_args()
    binary = (args.bin / 'vendetta').resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix='vt-') as temporary, contextlib.ExitStack() as stack:
        temp = Path(temporary)
        base = {key: value for key, value in os.environ.items() if key not in ('TMUX', 'TMUX_PANE')}

        def environment(name):
            env = {**base, **{variable: str(temp / name / folder) for variable, folder in (
                ('XDG_STATE_HOME', 'state'), ('XDG_CONFIG_HOME', 'config'), ('XDG_DATA_HOME', 'data'))},
                'VENDETTA_TEST_COORDINATOR_POLL_MS': '200', 'VENDETTA_TEST_LOAD_LOG_MS': '5000'}
            (temp / name / 'config/vendetta').mkdir(parents=True)
            return env

        hub = environment('coordinator')
        port = waiting.free_port()
        (temp / 'coordinator/config/vendetta/coordinator.toml').write_text(
            f'[coordinator]\nlisten = "127.0.0.1:{port}"\n')
        log = stack.enter_context(open(temp / 'coordinator.log', 'ab'))
        coordinator = subprocess.Popen([str(binary), 'coordinator', 'run'], env=owned_worker.guarded(hub),
                                       stdout=log, stderr=log)
        stack.callback(lambda: (coordinator.terminate(), coordinator.wait(timeout=30)))
        envs, controls, processes = {}, {}, {}
        for name in ('a', 'b'):
            env = envs[name] = environment(name)
            (temp / name / 'project').mkdir()
            subprocess.run(['git', 'init', '-q', str(temp / name / 'project')], check=True)
            config = temp / name / 'worker.toml'
            config.write_text(f'icons = "text"\n[plugins.terminal-tmux]\nsocket = {str(temp / name / "no-tmux")!r}\n')
            if name == 'a':
                write_history(env, temp / name, args.history)
            processes[name] = stack.enter_context(owned_worker.worker(
                binary, str(temp / name / 'no-tmux'), config, env, temp / f'{name}.log'))
            controls[name] = owned_worker.Control(env, f'bench-{name}')
            invited = waiting.wait(lambda: (lambda done: done if done.returncode == 0 else None)(subprocess.run(
                [str(binary), 'coordinator', 'invite'], env=hub, capture_output=True, text=True, timeout=30)),
                'The coordinator gave no invite', 30)
            subprocess.run([str(binary), '--config', str(config), 'coordinator', 'join', f'http://127.0.0.1:{port}',
                            invited.stdout.strip(), '--name', name], env=env, check=True, capture_output=True, timeout=30)
        for name, control in controls.items():
            waiting.wait(lambda: control.call('coordinator_status')['state'] == 'linked', f'{name} did not link', 30)

        launcher = temp / 'agent.py'
        launcher.write_text(AGENT)
        caller = {key: value for key, value in envs['a'].items() if key.startswith('XDG_')}
        agents = []
        for n in range(args.agents):
            ready = temp / f'ready-{n}'
            subprocess.run(
                [sys.executable, str(launcher), str(ready), str(Path(__file__).parent), json.dumps(caller),
                 str(args.callers if n == 0 else 0)], cwd=temp / 'a/project', env=envs['a'], check=True,
                stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=log)
            agents.append(ready)
        for n, ready in enumerate(agents):
            agents[n] = json.loads(waiting.wait(lambda: ready.exists() and ready.read_text(),
                                                'An agent never started', 60))
            stack.callback(kill, agents[n]['pid'])

        def report(n, turn):
            agent = agents[n]
            record = temp / 'a/state/vendetta' / f'{agent["pid"]}.json'
            record.with_suffix('.tmp').write_text(json.dumps(dict(
                provider='codex', pid=agent['pid'], process_start=agent['start'], session_id=f'bench-{n}',
                state='running' if n < args.running else 'idle', detail=f'Step {turn}',
                updated_ms=int(time.time() * 1000))))
            record.with_suffix('.tmp').replace(record)
        for n in range(args.agents):
            report(n, 0)

        def fleet():
            listed = controls['b'].call('list_agents')['agents']
            return listed if len(listed) >= args.agents else None
        theirs = waiting.wait(fleet, lambda: "B never listed A's agents: B lists "
                              f'{len(controls["b"].call("list_agents")["agents"])}, A '
                              f'{len(controls["a"].call("list_agents")["agents"])}', 30)
        (temp / 'ready-0.go').touch()

        stop = threading.Event()
        took = collections.defaultdict(list)
        failed = []

        def client(name, run):
            def main():
                try:
                    run(owned_worker.Control(envs[name], f'bench-{run.__name__}'))
                except BaseException as error:  # noqa: BLE001 - told below
                    if not stop.is_set():
                        failed.append(f'{run.__name__}: {error!r}')
            thread = threading.Thread(target=main, daemon=True)
            thread.start()
            return thread

        def timed(control, label, method, params=None):
            started = time.perf_counter()
            answer = control.frame(method, params)
            took[label].append(1000 * (time.perf_counter() - started))
            return answer

        def lister(control):
            """Lists after each change, as each app and plugin does."""
            control.call('subscribe', {'topics': ['agents', 'history']})
            seen = 0
            while not stop.is_set():
                if changes[0] == seen:
                    stop.wait(.05)
                    continue
                seen = changes[0]
                stop.wait(.1)  # The event of the change is out.
                timed(control, 'A list_agents', 'list_agents')
                timed(control, 'A list_history', 'list_history', {'limit': 2000})

        def reader(control):
            """Reads one of A's agents after another, as a chat's app does."""
            ids = [agent['id'] for agent in control.call('list_agents')['agents']][:args.running]
            n = 0
            while not stop.wait(1 / args.reads):
                timed(control, "B reads A's agent", 'read_agent_progress', {'id': ids[n % len(ids)]})
                n += 1

        changes = [0]
        clients = [client('a', lister) for _ in range(args.listers)]
        if args.reads:
            clients.append(client('b', reader))

        def window(seconds):
            end = time.monotonic() + seconds
            while time.monotonic() < end:
                report(changes[0] % args.running, changes[0] + 1)
                changes[0] += 1
                stop.wait(1 / args.changes)
        window(5)  # Everything is read once before it is measured.
        took.clear()
        pid = processes['a'].pid
        mark = (temp / 'a.log').stat().st_size
        before, hub_before, started = cpu(pid), cpu(coordinator.pid), time.monotonic()
        window(args.seconds)
        after, hub_after, elapsed = cpu(pid), cpu(coordinator.pid), time.monotonic() - started
        time.sleep(5.5)  # sleep-ok: the last load line covers the window's end
        stop.set()
        for thread in clients:
            thread.join(timeout=30)
        assert not failed, failed
        with (temp / 'a.log').open(errors='replace') as file:
            file.seek(mark)
            served, counts = loads(file.read())
        user, system = ((after[i] - before[i]) / elapsed * 100 for i in (0, 1))
        print(f'agents {len(theirs)}  running {args.running}  window {elapsed:.0f} s')
        print(f'worker CPU {user + system:.1f}% of a core  user {user:.1f}%  system {system:.1f}%')
        print(f'coordinator CPU {(sum(hub_after) - sum(hub_before)) / elapsed * 100:.1f}% of a core')
        for label, (n, seconds) in sorted(served.items(), key=lambda item: -item[1][1]):
            print(f'  {label:44} {n:5} calls  {seconds / (elapsed + 5.5) * 100:5.1f}% CPU  {1000 * seconds / n:6.2f} ms each')
        print('  ' + ', '.join(f'{label} {n}' for label, n in sorted(counts.items())))
        for label, times in sorted(took.items()):
            print(f'{label:20} median {statistics.median(times):6.1f} ms  max {max(times):6.1f} ms  of {len(times)}')


if __name__ == '__main__':
    main()
