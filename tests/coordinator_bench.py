#!/usr/bin/env python3
"""What a coordinator costs a linked worker's reads, on owned processes only:
an owned coordinator and one owned worker that joins it, alone in its fleet,
as most owners' are. Times the worker's reads the fleet routes (listings,
overview, alerts) as a client of its control socket does.

Usage, after cargo build --profile itest --locked:
    python3 tests/coordinator_bench.py [BINARY_DIR] [--calls N]
Run it under `tests/slot --integration`, before and after a change.
"""
import argparse
import contextlib
import json
import os
from pathlib import Path
import statistics
import subprocess
import sys
import tempfile
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
import owned_worker  # noqa: E402
from fixtures import build, waiting  # noqa: E402


def main():
    parser = argparse.ArgumentParser(description=__doc__.split('\n\n')[0])
    parser.add_argument('bin', type=Path, nargs='?', default=build.BIN)
    parser.add_argument('--calls', type=int, default=20)
    args = parser.parse_args()
    binary = (args.bin / 'vendetta').resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix='vendetta-coordinator-bench-') as temporary, \
            contextlib.ExitStack() as stack:
        temp = Path(temporary)
        base = {key: value for key, value in os.environ.items() if key not in ('TMUX', 'TMUX_PANE')}

        def environment(name):
            env = {**base, 'XDG_STATE_HOME': str(temp / name / 'state'),
                   'XDG_CONFIG_HOME': str(temp / name / 'config')}
            (temp / name / 'config/vendetta').mkdir(parents=True)
            return env
        coordinator_env = environment('coordinator')
        port = waiting.free_port()
        (temp / 'coordinator/config/vendetta/coordinator.toml').write_text(
            f'[coordinator]\nlisten = "127.0.0.1:{port}"\n')
        log = open(temp / 'coordinator.log', 'ab')
        coordinator = subprocess.Popen([str(binary), 'coordinator', 'run'], env=coordinator_env,
                                       stdout=log, stderr=log)
        stack.callback(lambda: (coordinator.terminate(), coordinator.wait(timeout=30)))
        env = environment('a')
        config = temp / 'a/worker.toml'
        config.write_text(f'icons = "text"\n[plugins.host-tmux]\nsocket = {str(temp / "a/tmux.sock")!r}\n')
        stack.enter_context(owned_worker.worker(binary, str(temp / 'a/tmux.sock'), config, env, temp / 'a.log'))
        control = owned_worker.Control(env, 'coordinator-bench')
        # The coordinator's socket may not be up at once.
        invited = waiting.wait(lambda: (lambda done: done if done.returncode == 0 else None)(subprocess.run(
            [str(binary), 'coordinator', 'invite'], env=coordinator_env, capture_output=True, text=True,
            timeout=30)), 'The coordinator gave no invite', 30)
        joined = subprocess.run([str(binary), '--config', str(config), 'coordinator', 'join',
                                 f'http://127.0.0.1:{port}', invited.stdout.strip(), '--name', 'a'],
                                env=env, capture_output=True, text=True, timeout=60)
        assert joined.returncode == 0, joined
        waiting.wait(lambda: control.call('coordinator_status')['state'] == 'linked',
                     lambda: 'The worker did not link: ' + (temp / 'a.log').read_text(errors='replace')[-2000:], 60)
        for method in ('list_agents', 'list_history', 'list_projects', 'alerts', 'live'):
            control.call(method)
            times = []
            for _ in range(args.calls):
                started = time.perf_counter()
                result = control.call(method)
                times.append(1000 * (time.perf_counter() - started))
            times.sort()
            print(f'{method:14} median {statistics.median(times):7.1f} ms  min {times[0]:6.1f}  '
                  f'max {times[-1]:7.1f}  bytes {len(json.dumps(result))}')


if __name__ == '__main__':
    main()
