#!/usr/bin/env python3
"""The resources plugin end to end, on owned processes only: an owned worker
publishes the Resources page with this host's figures, its nav entry with a
live status and key, the `resources` service's summary, and the Overview's Hosts
row; with systemd's user manager, a fixture agent moved into its scope shows in
the Agents table. Then an owned coordinator links three owned workers: A's page
lists B with its figures and C, which runs no resources plugin, as off; B stopped
reads as unreachable.

Run after the itest build: python3 tests/resources.py"""
import contextlib
import json
import os
from pathlib import Path
import socket as sockets
import subprocess
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
from fixtures import build, waiting  # noqa: E402
import agent_scopes  # noqa: E402
import coordinator  # noqa: E402
import owned_worker  # noqa: E402

BINARY = build.BIN / 'vendetta'
HOST = sockets.gethostname().split('.')[0]


def page(control):
    with contextlib.suppress(Exception):
        return control.call('ui_page', {'plugin': 'resources', 'page': 'resources'})
    return None


def nodes(control):
    shown = page(control)
    return shown['nodes'] if shown else {}


def nav(control):
    return next((c for c in control.call('ui_contributions')['contributions']
                 if c['plugin'] == 'resources' and c['id'] == 'resources'), None)


def systemd():
    return subprocess.run(['systemctl', '--user', 'show-environment'], capture_output=True).returncode == 0


def main():
    for program in ('vendetta', 'vendetta-resources', 'vendetta-dashboard'):
        assert (build.BIN / program).is_file(), f'Build the test binaries first: {build.BIN / program}'
    with tempfile.TemporaryDirectory(prefix='vt-r-') as temporary, contextlib.ExitStack() as stack:
        temp = Path(temporary)
        base = {key: value for key, value in os.environ.items() if key not in ('TMUX', 'TMUX_PANE')}

        def environment(name):
            env = {**base, 'XDG_STATE_HOME': str(temp / name / 'state'),
                   'XDG_CONFIG_HOME': str(temp / name / 'config'), 'TERM': 'xterm-256color',
                   'VENDETTA_TEST_RESOURCES_SLOW_MS': '500', 'VENDETTA_TEST_DASHBOARD_RESOURCES_MS': '500', 'VENDETTA_TEST_COORDINATOR_POLL_MS': '200'}
            (temp / name / 'config/vendetta').mkdir(parents=True)
            return env

        # Worker A: the plugin, the Overview, scopes, and a fixture agent's launcher.
        env = environment('a')
        hooks = temp / 'a/state/vendetta'
        (hooks / 'history').mkdir(parents=True)
        hooks.chmod(0o700)
        (hooks / 'history').chmod(0o700)
        bin_dir = temp / 'bin'
        bin_dir.mkdir()
        fake = bin_dir / 'omp'
        fake.write_text(agent_scopes.FAKE.format(python=sys.executable, temp=str(temp), hooks=str(hooks)))
        fake.chmod(0o755)
        env['PATH'] = str(bin_dir) + os.pathsep + env['PATH']
        work = temp / 'work'
        work.mkdir()
        socket = str(temp / 'a/tmux.sock')
        tmux = ['tmux', '-S', socket]
        scoped = systemd()
        config_a = temp / 'a/worker.toml'
        config_a.write_text(owned_worker.tmux_table(socket) + '[plugins.resources]\n[plugins.dashboard]\n'
                            + ('[plugins.scopes]\n' if scoped else ''))
        subprocess.run([*tmux, '-f', '/dev/null', 'new-session', '-d', '-s', 'work', '-x', '160', '-y', '40',
                        '-c', str(work), 'sleep 900'], env=env, check=True)
        stack.callback(lambda: subprocess.run([*tmux, 'kill-server'], env=env, capture_output=True, timeout=10))
        log_a = temp / 'a.log'
        stack.enter_context(owned_worker.worker(BINARY, socket, config_a, env, log_a))
        a = owned_worker.Control(env, 'resources-a')

        def tail(log=log_a):
            return log.read_text(errors='replace')[-3000:]

        host = f'host:{HOST}'
        shown = waiting.wait(lambda: (lambda n: n if n.get(host, {}).get('trailing') else None)(nodes(a)),
                             lambda: f'No measured host on the page: {nodes(a).get(host)}\n{tail()}', 30)
        section = shown[host]
        assert section['title'] == HOST and 'cores · up ' in section['subtitle'], section
        assert 'collapsed' not in section, 'one host is open'
        assert section['trailing'] == [f'g:{HOST}:cpu', f'g:{HOST}:mem', f'g:{HOST}:disk'], section
        for gauge in section['trailing']:
            meter = shown[gauge]
            assert meter['kind'] == 'meter' and meter['style'] == 'compact' and 0 <= meter['value'] <= 1, meter
            assert meter['text'].endswith('%'), meter
        assert section['children'][:3] == [f'meters:{HOST}', f'history:{HOST}', f'cores:{HOST}'], section
        disks = [shown[key] for key in shown[f'meters:{HOST}']['children'] if ':disk:' in key]
        assert any(d['title'] == '/' and d['text'].endswith(' free') for d in disks), disks
        assert shown[f'cores:{HOST}']['style'] == 'bars', shown[f'cores:{HOST}']
        assert shown['head']['title'] == 'Resources' and shown['head']['subtitle'].startswith('1 host'), shown['head']
        procs = waiting.wait(lambda: nodes(a)[f'procs:{HOST}']['rows'], 'No process rows', 30)
        assert all(len(row['cells']) == 3 for row in procs), procs
        print('PASS the page shows this host, open, with its gauges, meters, disks, history, cores, and processes')

        entry = waiting.wait(lambda: (lambda c: c if c and c.get('status') else None)(nav(a)),
                             lambda: f'No nav status: {nav(a)}', 30)
        assert entry['slot'] == 'nav' and entry['label'] == 'Resources' and entry['key'] == 'f', entry
        assert entry['icon'] == {'symbol': 'chart'} and entry['on'] == {'page': 'resources'}, entry
        assert entry['status']['text'].endswith('%') and len(entry['status']['text']) <= 12, entry
        summary = a.call('service_call', {'service': 'resources', 'method': 'summary'})
        assert summary['hosts'][0]['name'] == HOST and summary['hosts'][0]['state'] == 'live', summary
        assert 0 <= summary['hosts'][0]['cpu'] <= 1, summary
        assert a.call('sandbox_stats', {}) == {'sandboxes': []}
        assert a.call('fleet_resources') == {'workers': []}
        overview = waiting.wait(
            lambda: (lambda n: n if 'strip:resources' in n else None)(
                a.call('ui_page', {'plugin': 'dashboard', 'page': 'overview'})['nodes']),
            lambda: f'No Hosts row on the Overview\n{tail()}', 30)
        row = overview['strip:resources']
        assert row['kicker'] == 'Hosts' and row['spans'][0]['text'] == HOST, row
        assert row['on'] == {'navigate': {'plugin_page': {'plugin': 'resources', 'page': 'resources'}}}, row
        assert 'strip:resources' in overview['strip']['children'], overview['strip']
        print('PASS the nav entry has its status and key, the summary its host, and the Overview its Hosts row')

        if scoped:
            receipt = a.call('create_agent', {'provider': 'omp', 'cwd': str(work), 'project': 'work'}, timeout=90)
            marker = temp / f'pid-{receipt["pane"]}'
            pid = int(waiting.wait(lambda: marker.exists() and marker.read_text(), 'The fixture agent did not start', 60))
            stack.callback(lambda: (temp / f'exit-{pid}').write_text(''))
            rows = waiting.wait(
                lambda: [r for r in nodes(a).get(f'agents:{HOST}', {}).get('rows', [])
                         if r['cells'][3] != '0 KiB'],
                lambda: f'The scoped agent is not listed: {nodes(a).get(f"agents:{HOST}")}\n{tail()}', 60)
            assert rows[0]['cells'][2].endswith('%') and rows[0]['cells'][3].endswith('B'), rows
            print('PASS a fixture agent in its scope shows in the Agents table with its CPU and memory')
        else:
            print('SKIP agents by scope: no systemd user manager')

        # The fleet: an owned coordinator; A, B with the plugin, C without.
        coordinator_env = environment('co')
        port = waiting.free_port()
        (temp / 'co/config/vendetta/coordinator.toml').write_text(
            f'[coordinator]\nlisten = "127.0.0.1:{port}"\n')
        log = open(temp / 'coordinator.log', 'ab')
        process = subprocess.Popen([str(BINARY), 'coordinator', 'run'], env=coordinator_env, stdout=log, stderr=log)
        stack.callback(lambda: (process.terminate(), process.wait(timeout=30)))
        coordinator.Coordinator(coordinator_env, 'resources-coordinator').call('list_workers')
        workers = {'a': dict(env=env, config=config_a, control=a)}
        stops = {}
        for name, table in (('b', '[plugins.resources]\n'), ('c', '')):
            wenv = environment(name)
            config = temp / name / 'worker.toml'
            config.write_text(f'[plugins.terminal-tmux]\nsocket = {str(temp / name / "tmux.sock")!r}\n' + table)
            stops[name] = contextlib.ExitStack()
            stack.callback(stops[name].close)
            stops[name].enter_context(owned_worker.worker(
                BINARY, str(temp / name / 'tmux.sock'), config, wenv, temp / f'{name}.log'))
            workers[name] = dict(env=wenv, config=config, control=owned_worker.Control(wenv, f'resources-{name}'))
        url = f'http://127.0.0.1:{port}'
        for name in ('a', 'b', 'c'):
            invited = subprocess.run([str(BINARY), 'coordinator', 'invite'], env=coordinator_env,
                                     capture_output=True, text=True, timeout=30)
            assert invited.returncode == 0, invited
            joined = coordinator.cli(workers[name]['env'], workers[name]['config'], 'coordinator', 'join', url,
                                     invited.stdout.strip(), '--name', name)
            assert joined.returncode == 0, joined
        fleet = waiting.wait(
            lambda: (lambda n: n if n.get('host:b', {}).get('trailing') and 'host:c' in n else None)(nodes(a)),
            lambda: f'A does not list B and C: {sorted(k for k in nodes(a) if k.startswith("host:"))}\n{tail()}', 60)
        assert fleet['hosts']['children'] == [host, 'host:b', 'host:c'], fleet['hosts']
        assert fleet[host]['collapsed'] is True and fleet['host:b']['collapsed'] is True
        assert fleet['host:c']['subtitle'] == 'Resources off' and fleet['host:c']['tone'] == 'muted', fleet['host:c']
        assert fleet['host:c']['children'] == [], fleet['host:c']
        assert fleet['head']['subtitle'].startswith('3 hosts'), fleet['head']
        print('PASS through the coordinator A lists B with its figures and C, without the plugin, as off')

        stops['b'].close()
        gone = waiting.wait(lambda: (lambda n: n.get('host:b') if n.get('host:b', {}).get('subtitle', '')
                                     .startswith('Unreachable since ') else None)(nodes(a)),
                            lambda: f'B is not unreachable: {nodes(a).get("host:b")}\n{tail()}', 60)
        assert gone['tone'] == 'muted' and gone['children'] == [] and 'trailing' not in gone, gone
        print('PASS a worker that leaves the fleet reads unreachable since it went')
        logged = log_a.read_text(errors='replace')
        assert 'panicked' not in logged, logged[-3000:]


if __name__ == '__main__':
    main()
