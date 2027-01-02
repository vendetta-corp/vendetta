#!/usr/bin/env python3
"""End-to-end test of the coordinator's own worker on owned directories (no real
service, no key): a plugin named in coordinator.toml has the running coordinator join
this computer's worker by itself, no agent starts there until `agents = true`, one
joined elsewhere is left alone, `config show` names coordinator.toml, it is reread
live."""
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
            VENDETTA_TEST_OWN_WORKER_MS='200',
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

        events_log = temp / 'plugin-events.log'
        plugin = temp / 'plugin.py'
        plugin.write_text(f'''#!/usr/bin/env python3
import signal, sys, time
stopping = False
def on_term(*_):
    global stopping
    stopping = True
signal.signal(signal.SIGTERM, on_term)
def note(word):
    with open({str(events_log)!r}, 'a') as log:
        log.write(word + '\\n')
note('start')
while not stopping:
    time.sleep(0.05)
note('stop')
''')

        coord_toml = temp / 'hc/vendetta/coordinator.toml'
        coord_toml.parent.mkdir(parents=True)
        def write_config(plugin='', agents=''):
            coord_toml.write_text(f'[coordinator]\nlisten = "127.0.0.1:{port}"\n{agents}\n{plugin}')

        # 1. Naming no plugin, the coordinator has no worker join.
        table = (f'[plugins.slow-forges]\n'
                 f'runs = "once"\n'
                 f'command = ["{sys.executable}", "{plugin}"]\n')
        write_config()
        coord_log = temp / 'host-coord.log'
        coord_proc = subprocess.Popen(
            [str(BINARY), 'coordinator', 'run'],
            env=owned_worker.guarded(host_env),
            stdout=open(coord_log, 'ab'),
            stderr=subprocess.STDOUT,
        )
        stack.callback(lambda: (coord_proc.terminate(), coord_proc.wait(timeout=30)))
        said = lambda: coord_log.read_text(errors='replace')
        coordinator = Coordinator(host_env, 'local-worker-test')
        workers = lambda: coordinator.call('list_workers')['workers']
        assert workers() == [], workers()

        def events():
            return events_log.read_text().split() if events_log.exists() else []

        # 3. The plugin named, and nothing else done: this computer's worker joins over loopback,
        #    and with no service manager here the log names the one command that starts it.
        assert workers() == [], workers()
        write_config(table)
        waiting.wait(lambda: "this computer's worker joined" in said(), 'the worker did not join by itself', 20)
        waiting.wait(lambda: 'vendetta notify start' in said(), 'nothing says how to start it', 10)
        host_config = temp / 'hc/vendetta/config.toml'
        assert f'url = "http://127.0.0.1:{port}"' in host_config.read_text(), host_config.read_text()
        waiting.wait(lambda: len(workers()) == 1, 'the worker is not listed', 10)
        own = workers()[0]
        assert own.get('no_agents') is True, own
        print('PASS a plugin in coordinator.toml has the coordinator join its own worker by itself')

        # A worker joined to another coordinator is left as it is, and that is said once.
        other_port = waiting.free_port()
        elsewhere_env = dict(
            host_env,
            XDG_CONFIG_HOME=str(temp / 'ec'),
            XDG_STATE_HOME=str(temp / 'es'),
        )
        elsewhere_dir = temp / 'ec/vendetta'
        elsewhere_dir.mkdir(parents=True)
        (elsewhere_dir / 'coordinator.toml').write_text(
            f'[coordinator]\nlisten = "127.0.0.1:{other_port}"\nagents = true\n')
        (elsewhere_dir / 'config.toml').write_text('[coordinator]\nurl = "https://other.example"\n')
        elsewhere_log = temp / 'elsewhere.log'
        elsewhere_proc = subprocess.Popen(
            [str(BINARY), 'coordinator', 'run'],
            env=owned_worker.guarded(elsewhere_env),
            stdout=open(elsewhere_log, 'ab'),
            stderr=subprocess.STDOUT,
        )
        stack.callback(lambda: (elsewhere_proc.terminate(), elsewhere_proc.wait(timeout=30)))
        left = 'joined to another coordinator (https://other.example)'
        waiting.wait(lambda: left in elsewhere_log.read_text(), 'nothing says it is joined elsewhere', 15)

        # 4. `config show` names `coordinator.toml` for the worker plugin table.
        shown = run_cli(host_env, 'config', 'show', 'plugins.slow-forges').stdout
        assert '# coordinator.toml' in shown, shown
        print('PASS `config show` names coordinator.toml')

        # 5. Its worker, started, is granted the plugin and runs it.
        local_proc = subprocess.Popen(
            [str(BINARY), 'notify', 'run'],
            env=owned_worker.guarded(host_env),
            stdout=open(temp / 'local-worker.log', 'ab'),
            stderr=subprocess.STDOUT,
        )
        stack.callback(lambda: (local_proc.terminate(), local_proc.wait(timeout=30)))
        waiting.wait(lambda: 'start' in events(), 'the worker did not start the plugin', 25)
        granted = json.loads(run_cli(host_env, 'coordinator', 'status', '--json').stdout)['leases']
        assert [lease['job'] for lease in granted] == ['slow-forges'], granted
        print("PASS the coordinator's own worker is granted its plugin")

        # No agent starts there, and it says what allows them; `agents = true` does at once.
        control = owned_worker.Control(host_env, 'local-worker-test')

        def start():
            """Why no agent may start on it; None once one may."""
            error = control.frame('create_agent', {'provider': 'claude', 'project_id': 'chats', 'place': 'host',
                                                   'check_only': True}).get('error')
            return error if 'harness_denied' in str(error) else None

        refused = waiting.wait(start, 'an agent may start on the coordinator\'s computer', 15)
        assert '[coordinator] agents = true' in str(refused), refused
        write_config(table, 'agents = true')
        waiting.wait(lambda: start() is None, '`agents = true` did not open it live', 15)
        assert not any(worker.get('no_agents') for worker in workers()), workers()
        write_config(table)
        waiting.wait(start, 'taking it out did not close it live', 15)
        assert elsewhere_log.read_text().count(left) == 1, elsewhere_log.read_text()
        assert 'https://other.example' in (elsewhere_dir / 'config.toml').read_text()
        assert said().count('vendetta notify start') == 1, said()
        print('PASS agents are refused there until `agents = true`, live; a worker joined elsewhere is left alone')

        # 6. Live reload of coordinator.toml without restart: disabling the plugin stops it.
        write_config(table + 'enabled = false\n')
        waiting.wait(lambda: 'stop' in events(), 'disabling it in coordinator.toml did not stop it', 20)
        print('PASS editing coordinator.toml applies live on the worker without a restart')


if __name__ == '__main__':
    sys.exit(main())
