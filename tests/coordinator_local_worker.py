#!/usr/bin/env python3
"""End-to-end test of a coordinator's local worker on owned directories (no real
service, no key): warnings when coordinator.toml has worker plugins without a local
worker, `vendetta coordinator worker` over loopback (safe to run twice, elsewhere
left alone), `config show` naming coordinator.toml, live reload of coordinator.toml,
and graceful lease handover with a slow-exiting plugin (never two at once)."""
import contextlib
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

from coordinator import BINARY, Coordinator
import owned_worker
from fixtures import waiting


def main():
    assert BINARY.is_file(), f'Build the test binary first: {BINARY}'
    # Short temp path so XDG_STATE_HOME stays well under the 37-byte socket limit.
    with tempfile.TemporaryDirectory(prefix='vlw-', dir='/tmp') as temporary, \
            contextlib.ExitStack() as stack:
        temp = Path(temporary)
        port = waiting.free_port()
        runtime = temp / 'r'
        runtime.mkdir()
        runtime.chmod(0o700)
        # Failing stand-ins first on PATH so this test can never reach launchd or systemd.
        fake_bin = temp / 'fake-bin'
        fake_bin.mkdir()
        for tool in ('launchctl', 'systemctl'):
            stub = fake_bin / tool
            stub.write_text(f'#!/bin/sh\necho "TEST BUG: {tool} called: $*" >&2\nexit 99\n')
            stub.chmod(0o755)
        base_env = {k: v for k, v in os.environ.items() if k not in ('TMUX', 'TMUX_PANE')}
        base_env.update(
            PATH=f'{fake_bin}{os.pathsep}{base_env["PATH"]}',
            XDG_RUNTIME_DIR=str(runtime),
            VENDETTA_TEST_NO_SERVICE='1',
            VENDETTA_TEST_LEASE_TTL_MS='3000',
            VENDETTA_TEST_COORDINATOR_POLL_MS='200',
            VENDETTA_TEST_SETUP_WAIT_MS='5000',
        )

        # Coordinator + local worker share one computer's XDG_CONFIG_HOME / XDG_STATE_HOME.
        host_env = dict(
            base_env,
            XDG_CONFIG_HOME=str(temp / 'hc'),
            XDG_STATE_HOME=str(temp / 'hs'),
        )

        def run_cli(env, *args, check=True):
            res = subprocess.run(
                [str(BINARY), *args],
                env=env,
                capture_output=True,
                text=True,
                timeout=30,
                stdin=subprocess.DEVNULL,
            )
            if check:
                assert res.returncode == 0, f'{args}: {res.stdout}\n{res.stderr}'
            return res

        # Slow-exiting leased plugin script: records start/stop timestamps to events.log
        # and sleeps 1.2s on SIGTERM before exiting.
        events_log = temp / 'lease-events.log'
        slow_plugin = temp / 'slow-leased-plugin.py'
        slow_plugin.write_text(f'''#!/usr/bin/env python3
import os, signal, sys, time
who = sys.argv[1]
log = {str(events_log)!r}
stopping = False
def on_term(*_):
    global stopping
    stopping = True
signal.signal(signal.SIGTERM, on_term)
signal.signal(signal.SIGINT, on_term)
with open(log, 'a') as f:
    f.write(f'start {{who}} {{os.getpid()}} {{time.monotonic():.6f}}\\n')
    f.flush()
while not stopping:
    time.sleep(0.05)
time.sleep(1.2)
with open(log, 'a') as f:
    f.write(f'stop {{who}} {{os.getpid()}} {{time.monotonic():.6f}}\\n')
    f.flush()
''')
        slow_plugin.chmod(0o755)

        coord_toml = temp / 'hc/vendetta/coordinator.toml'
        coord_toml.parent.mkdir(parents=True)
        coord_toml.write_text(
            f'[coordinator]\nlisten = "127.0.0.1:{port}"\n\n'
            f'[plugins.slow-forges]\n'
            f'lease = "forges"\n'
            f'command = ["{sys.executable}", "{slow_plugin}", "local"]\n'
        )

        # 1. With a worker plugin in coordinator.toml and no local worker yet:
        #    config check, coordinator status, and coordinator's log all say so.
        chk = run_cli(host_env, 'config', 'check')
        assert 'vendetta coordinator worker' in chk.stderr, chk.stderr

        coord_log = temp / 'host-coord.log'
        coord_proc = subprocess.Popen(
            [str(BINARY), 'coordinator', 'run'],
            env=owned_worker.guarded(host_env),
            stdout=open(coord_log, 'ab'),
            stderr=subprocess.STDOUT,
        )
        stack.callback(lambda: (coord_proc.terminate(), coord_proc.wait(timeout=30)))
        waiting.wait(
            lambda: 'vendetta coordinator worker' in coord_log.read_text(errors='replace'),
            'coordinator log did not warn about missing local worker',
            15,
        )
        status_no_worker = run_cli(host_env, 'coordinator', 'status', check=False)
        assert 'vendetta coordinator worker' in status_no_worker.stderr, status_no_worker.stderr
        print('PASS config check, coordinator status, and coordinator log warn with `vendetta coordinator worker`')

        # 2. Remote worker B joins first and acquires the `forges` lease while local worker is away.
        remote_env = dict(
            base_env,
            XDG_CONFIG_HOME=str(temp / 'rc'),
            XDG_STATE_HOME=str(temp / 'rs'),
        )
        remote_cfg = temp / 'rc/vendetta/config.toml'
        remote_cfg.parent.mkdir(parents=True)
        remote_cfg.write_text(
            f'[plugins.slow-forges]\n'
            f'lease = "forges"\n'
            f'command = ["{sys.executable}", "{slow_plugin}", "remote"]\n'
        )
        invite = Coordinator(host_env, 'local-worker-test').call('coordinator_invite', {'name': 'remote'})
        run_cli(remote_env, 'coordinator', 'join', f'http://127.0.0.1:{port}', invite['code'], '--name', 'remote')
        remote_proc = subprocess.Popen(
            [str(BINARY), 'notify', 'run'],
            env=owned_worker.guarded(remote_env),
            stdout=open(temp / 'remote-worker.log', 'ab'),
            stderr=subprocess.STDOUT,
        )
        stack.callback(lambda: (remote_proc.terminate(), remote_proc.wait(timeout=30)))

        def events():
            if not events_log.exists():
                return []
            return [line.split() for line in events_log.read_text().splitlines() if line.strip()]

        waiting.wait(
            lambda: any(e[0] == 'start' and e[1] == 'remote' for e in events()),
            'remote worker did not start slow-forges under lease',
            20,
        )
        print('PASS remote worker holds leased plugin while coordinator worker is away')

        # 3. `vendetta coordinator worker` joins over loopback with no code, prints
        #    what the owner will see (apps' list + [[placement]]), and is safe to run twice.
        attached = run_cli(host_env, 'coordinator', 'worker')
        assert '[[placement]]' in attached.stdout and 'computer list' in attached.stdout, attached.stdout
        again = run_cli(host_env, 'coordinator', 'worker')
        assert 'already joined to this coordinator' in again.stdout, again.stdout
        print('PASS `vendetta coordinator worker` joins over loopback and is safe to run twice')

        # A worker already joined elsewhere is left as it is, and that is said.
        elsewhere_env = dict(
            host_env,
            XDG_CONFIG_HOME=str(temp / 'ec'),
            XDG_STATE_HOME=str(temp / 'es'),
        )
        elsewhere_dir = temp / 'ec/vendetta'
        elsewhere_dir.mkdir(parents=True)
        (elsewhere_dir / 'coordinator.toml').write_text(f'[coordinator]\nlisten = "127.0.0.1:{port}"\n')
        (elsewhere_dir / 'config.toml').write_text('[coordinator]\nurl = "https://other.example"\n')
        left_alone = run_cli(elsewhere_env, 'coordinator', 'worker')
        assert 'already joined to another coordinator' in left_alone.stdout, left_alone.stdout
        assert 'https://other.example' in (elsewhere_dir / 'config.toml').read_text()
        print('PASS worker joined elsewhere is left as it is')

        # 4. `config show` names `coordinator.toml` for the worker plugin table.
        shown = run_cli(host_env, 'config', 'show', 'plugins.slow-forges').stdout
        assert '# coordinator.toml' in shown, shown
        print('PASS `config show` names coordinator.toml')

        # 5. Start local worker: remote worker hands over `forges` to local worker,
        #    stopping its slow plugin completely BEFORE local worker starts (never two at once!).
        local_proc = subprocess.Popen(
            [str(BINARY), 'notify', 'run'],
            env=owned_worker.guarded(host_env),
            stdout=open(temp / 'local-worker.log', 'ab'),
            stderr=subprocess.STDOUT,
        )
        local_stopped = False

        def stop_local():
            if not local_stopped:
                local_proc.terminate()
                local_proc.wait(timeout=30)

        stack.callback(stop_local)

        waiting.wait(
            lambda: any(e[0] == 'start' and e[1] == 'local' for e in events()),
            'local worker did not receive handed-over lease',
            25,
        )
        ev = events()
        remote_stop = next(float(e[3]) for e in ev if e[0] == 'stop' and e[1] == 'remote')
        local_start = next(float(e[3]) for e in ev if e[0] == 'start' and e[1] == 'local')
        assert remote_stop < local_start, f'overlap during handover: {ev}'
        local_status = json.loads(run_cli(host_env, 'coordinator', 'status', '--json').stdout)
        forges_lease = next(l for l in local_status['leases'] if l['job'] == 'forges')
        assert forges_lease['epoch'] >= 2, forges_lease
        print('PASS lease handed over to coordinator worker at epoch >= 2 with zero overlap')

        # 6. Local worker goes away -> remote worker takes it back after TTL.
        local_proc.terminate()
        local_proc.wait(timeout=30)
        local_stopped = True
        starts_before = sum(1 for e in events() if e[0] == 'start' and e[1] == 'remote')
        waiting.wait(
            lambda: sum(1 for e in events() if e[0] == 'start' and e[1] == 'remote') > starts_before,
            'remote worker did not reclaim lease after local worker stopped',
            25,
        )
        print('PASS remote worker reclaims lease while coordinator worker is away')

        # 7. Local worker returns -> remote hands it back cleanly, again with zero overlap.
        local_starts_before = sum(1 for e in events() if e[0] == 'start' and e[1] == 'local')
        local_proc2 = subprocess.Popen(
            [str(BINARY), 'notify', 'run'],
            env=owned_worker.guarded(host_env),
            stdout=open(temp / 'local-worker2.log', 'ab'),
            stderr=subprocess.STDOUT,
        )
        stack.callback(lambda: (local_proc2.terminate(), local_proc2.wait(timeout=30)))
        waiting.wait(
            lambda: sum(1 for e in events() if e[0] == 'start' and e[1] == 'local') > local_starts_before,
            'local worker did not reclaim lease on return',
            25,
        )
        ev = events()
        remote_stops = [float(e[3]) for e in ev if e[0] == 'stop' and e[1] == 'remote']
        local_starts = [float(e[3]) for e in ev if e[0] == 'start' and e[1] == 'local']
        assert remote_stops[-1] < local_starts[-1], f'overlap on return handover: {ev}'
        print('PASS coordinator worker reclaims lease on return with zero overlap')

        # 8. Live reload of coordinator.toml without restart: disabling slow-forges stops it.
        local_stops_before = sum(1 for e in events() if e[0] == 'stop' and e[1] == 'local')
        coord_toml.write_text(
            f'[coordinator]\nlisten = "127.0.0.1:{port}"\n\n'
            f'[plugins.slow-forges]\n'
            f'enabled = false\n'
            f'lease = "forges"\n'
            f'command = ["{sys.executable}", "{slow_plugin}", "local"]\n'
        )
        waiting.wait(
            lambda: sum(1 for e in events() if e[0] == 'stop' and e[1] == 'local') > local_stops_before,
            'disabling plugin in coordinator.toml did not stop it live',
            20,
        )
        print('PASS editing coordinator.toml applies live on the worker without a restart')

        # 9. A leased plugin that exits immediately on the coordinator's worker backs off
        #    after 3 unstable starts, releasing the lease so the good remote worker keeps it.
        remote_starts_before = sum(1 for e in events() if e[0] == 'start' and e[1] == 'remote')
        waiting.wait(
            lambda: sum(1 for e in events() if e[0] == 'start' and e[1] == 'remote') > remote_starts_before,
            'remote worker did not acquire lease while local disabled it',
            20,
        )
        crash_log = temp / 'crash-count.log'
        coord_toml.write_text(
            f'[coordinator]\nlisten = "127.0.0.1:{port}"\n\n'
            f'[plugins.slow-forges]\n'
            f'lease = "forges"\n'
            f'command = ["/bin/sh", "-c", "echo x >> {crash_log}; exit 1"]\n'
        )
        waiting.wait(
            lambda: crash_log.exists() and len(crash_log.read_text().splitlines()) >= 3,
            'broken plugin on coordinator worker did not fail 3 times',
            25,
        )
        # After 3 failures, local releases the lease and backs off; remote reclaims and keeps it.
        waiting.wait(
            lambda: any(
                l['job'] == 'forges'
                for l in json.loads(run_cli(remote_env, 'coordinator', 'status', '--json').stdout)['leases']
            ),
            'remote worker did not reclaim lease after coordinator worker backed off',
            25,
        )
        # Across multiple renewal cycles (TTL=3s, renew=1s), remote keeps the lease without losing it again.
        import time
        crashes_then = len(crash_log.read_text().splitlines())
        remote_stops_then = sum(1 for e in events() if e[0] == 'stop' and e[1] == 'remote')
        # sleep-ok: verify remote keeps the lease across a full TTL window with no further handovers
        time.sleep(3.5)
        assert len(crash_log.read_text().splitlines()) == crashes_then <= 3, \
            f'broken plugin kept crashing after backoff: {crash_log.read_text()}'
        assert sum(1 for e in events() if e[0] == 'stop' and e[1] == 'remote') == remote_stops_then, \
            'remote worker lost the lease again after coordinator worker backed off'
        print('PASS failing leased plugin on coordinator worker backs off after 3 failures and remote keeps lease')


if __name__ == '__main__':
    sys.exit(main())
