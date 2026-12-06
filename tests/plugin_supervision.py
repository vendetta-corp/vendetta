#!/usr/bin/env python3
"""Exercise worker supervision of the real app, Telegram, HUD, and tab plugins on owned
state, of the example plugin in docs/plugin-authoring.md, which holds its only copy, and of harness
plugins (the harness-echo example of crates/harness).

After cargo build --profile itest --locked and
cargo build --profile itest --locked -p vendetta-harness --example harness-echo:
    python3 tests/plugin_supervision.py
No credentials, network, or tmux server are used: the app plugin has no device, the
Telegram plugin no token (it reports itself unavailable and serves its checkpoints
alone), and the HUD and tab plugins stay disabled, so they only connect, report
health, and wait. A killed Telegram plugin must leave the app plugin serving.
"""
import argparse
import os
from pathlib import Path
import re
import signal
import socket as sock
import subprocess
import sys
import tempfile
import time
import json
from fixtures import build, waiting  # noqa: E402

ROOT = Path(__file__).resolve().parents[1]
PLUGINS = ('alert-log', 'terminal-tmux', 'hud-kitty', 'app')


def wait_for(predicate, description, timeout=20):
    return waiting.wait(predicate, description, timeout, every=.05)


def children(pid):
    found = []
    for task in Path(f'/proc/{pid}/task').glob('*/children'):
        try:
            found.extend(int(child) for child in task.read_text().split())
        except OSError:
            pass
    return found


def plugin_of(worker, name='app'):
    program = 'alert-log.py' if name == 'alert-log' else f'vendetta-{name}'
    for child in children(worker):
        try:
            if program.encode() in Path(f'/proc/{child}/cmdline').read_bytes():
                return child
        except OSError:
            pass
    return None


def harness_plugin(worker, names):
    """The owned worker's harness-echo plugin that declares the agent executables `names`."""
    for child in children(worker):
        try:
            arguments = Path(f'/proc/{child}/cmdline').read_bytes().split(b'\0')
        except OSError:
            continue
        if any(argument.endswith(b'harness-echo') for argument in arguments) and names.encode() in arguments:
            return child
    return None


def control_call(env, method, params=None):
    """One call on the owned worker's control socket, as any client of it makes."""
    value = 0xcbf29ce484222325
    for byte in os.fsencode(str(Path(env['XDG_STATE_HOME']) / 'vendetta')):
        value = ((value ^ byte) * 0x100000001b3) & 0xFFFFFFFFFFFFFFFF
    path = Path(env['XDG_RUNTIME_DIR']) / 'vendetta/control' / f'{value:016x}.sock'
    with sock.socket(sock.AF_UNIX) as client:
        client.settimeout(10)
        client.connect(str(path))
        reader = client.makefile('rb')
        for id, (name, arguments) in enumerate((('hello', {'plugin': 'test', 'protocol': 1}),
                                                (method, params or {})), 1):
            client.sendall(json.dumps({'type': 'request', 'id': id, 'method': name,
                                       'params': arguments}).encode() + b'\n')
            while (frame := json.loads(reader.readline())).get('id') != id:
                pass
            assert frame.get('error') is None, frame
        return frame['result']


def listed_harness(env, id):
    """Harness `id` as the worker lists it, or None."""
    return next((harness for harness in control_call(env, 'harnesses')['harnesses']
                 if harness['id'] == id), None)


# An agent of a harness plugin: a process named `statusagent` in a terminal of
# its own, outside every tmux server, holding its transcript open.
STATUS_AGENT = r'''
import ctypes, os, pty, select, sys, time
transcript, ready = sys.argv[1:]
if os.fork():
    os._exit(0)
os.setsid()
pid, master = pty.fork()
if pid == 0:
    ctypes.CDLL(None).prctl(15, b"statusagent", 0, 0, 0)
    held = open(transcript, "rb")
    open(ready, "w").write(str(os.getpid()))
    while True:
        time.sleep(1)
while True:
    try:
        if select.select([master], [], [], 1)[0] and not os.read(master, 4096):
            break
    except OSError:
        break
'''


def harness_table(name, binary, id, names, report, enabled=True):
    return (f'[plugins.{name}]\ncommand = {json.dumps([str(binary), id, names, str(report)])}\n'
            f'harness = true\nenabled = {"true" if enabled else "false"}\n')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--binary', type=Path, default=build.BIN / 'vendetta')
    binary = parser.parse_args().binary.resolve(strict=True)
    for name in ('app', 'telegram', 'hud-kitty', 'terminal-tmux'):
        assert (binary.parent / f'vendetta-{name}').is_file(), f'Build vendetta-{name} beside vendetta'
    echo = binary.parent / 'examples/harness-echo'
    assert echo.is_file(), 'Build the harness-echo example: cargo build --profile itest -p vendetta-harness --example harness-echo'
    with tempfile.TemporaryDirectory(prefix='vt-ps-', dir='/tmp') as temporary:
        root = Path(temporary)
        env = dict(os.environ)
        for variable in ('XDG_STATE_HOME', 'XDG_CONFIG_HOME', 'XDG_CACHE_HOME',
                         'XDG_DATA_HOME', 'XDG_RUNTIME_DIR'):
            directory = root / variable.lower()
            directory.mkdir(mode=0o700)
            env[variable] = str(directory)
        (Path(env['XDG_CONFIG_HOME']) / 'vendetta').mkdir()
        socket = root / 'tmux.sock'
        with sock.socket() as probe:
            probe.bind(('127.0.0.1', 0))
            port = probe.getsockname()[1]
        example = root / 'alert-log.py'
        example.write_text(re.search(r'```python\n(.*?)```', (ROOT / 'docs/plugin-authoring.md').read_text(), re.S).group(1))
        alerts = root / 'alerts.log'
        reports = root / 'harness-reports.log'
        config_file = Path(env['XDG_CONFIG_HOME']) / 'vendetta/config.toml'
        base_config = (
            f'[plugins.terminal-tmux]\nsocket = "{socket}"\n[plugins.hud-kitty]\n'
            f'[plugins.app]\nlisten = "127.0.0.1:{port}"\npublic_url = "wss://127.0.0.1:{port}/v1"\n'
            '[plugins.telegram]\nowner_id = 1\ntoken = { env = "VENDETTA_TEST_TELEGRAM_TOKEN_UNSET" }\n'
            f'[plugins.alert-log]\ncommand = ["{sys.executable}", "{example}"]\npath = "{alerts}"\n'
            # A harness plugin whose agents' status is their transcripts', under
            # an id agents carry today, in place of the shipped one.
            '[plugins.harness-gemini]\nenabled = false\n'
            + harness_table('harness-status', echo, 'gemini', 'statusagent', reports))
        echo_table = harness_table('harness-echo', echo, 'echo', 'vendetta-echo-agent', reports)
        config_file.write_text(base_config + echo_table)
        kept = Path(env['XDG_STATE_HOME']) / 'vendetta/harnesses'

        def reported(line):
            return reports.exists() and reports.read_text().splitlines().count(line)

        def refused(id, words):
            return reports.exists() and any(
                line.startswith(f'{id} refused: ') and words in line
                for line in reports.read_text().splitlines())
        command = [str(binary), '--socket', str(socket), 'notify']
        log = (root / 'worker.log').open('w')

        def status():
            return subprocess.run(command + ['status'], env=env, capture_output=True,
                                  text=True, timeout=20).stdout

        def start():
            return subprocess.Popen(command + ['run'], env=env, stdin=subprocess.DEVNULL,
                                    stdout=log, stderr=subprocess.STDOUT)

        def running():
            return all(f'{name}=running' in status() for name in PLUGINS)

        def alert_test():
            subprocess.run(command + ['test'], env=env, capture_output=True, text=True,
                           timeout=20, check=True)

        def logged():
            return alerts.read_text().count('Vendetta test') if alerts.exists() else 0

        worker = start()
        try:
            wait_for(running, 'Plugin did not report running')
            first = wait_for(lambda: plugin_of(worker.pid), 'Plugin process not found')
            print('PASS worker supervises vendetta-app, vendetta-hud-kitty, vendetta-terminal-tmux, and the documented example and reports their health')

            alert_test()
            wait_for(lambda: logged() == 1, 'The documented plugin did not log the alert')
            documented = wait_for(lambda: plugin_of(worker.pid, 'alert-log'), 'Documented plugin process not found')
            os.kill(documented, signal.SIGKILL)
            wait_for(lambda: (p := plugin_of(worker.pid, 'alert-log')) and p != documented,
                     'The documented plugin was not restarted')
            wait_for(running, 'The restarted documented plugin did not report running')
            alert_test()
            wait_for(lambda: logged() >= 2, 'The restarted documented plugin did not log the next alert')
            lines = alerts.read_text().splitlines()
            assert len(set(lines)) == len(lines), f'The restarted documented plugin replayed an alert: {lines}'
            print('PASS the plugin in docs/plugin-authoring.md logs alerts and, restarted, logs only new ones')

            presenter = wait_for(lambda: plugin_of(worker.pid, 'hud-kitty'), 'HUD plugin process not found')
            os.kill(presenter, signal.SIGKILL)
            wait_for(lambda: (p := plugin_of(worker.pid, 'hud-kitty')) and p != presenter,
                     'HUD plugin was not restarted')
            wait_for(running, 'Restarted HUD plugin did not report running')
            print('PASS a killed presentation plugin is restarted without disturbing the others')

            os.kill(first, signal.SIGKILL)
            wait_for(lambda: 'app=unavailable' in status() or 'app=starting' in status(),
                     'Killed plugin was not reported')
            second = wait_for(lambda: (p := plugin_of(worker.pid)) and p != first and p,
                              'Plugin was not restarted')
            wait_for(running, 'Restarted plugin did not report running')
            print('PASS an exited plugin is reported unavailable, restarted with backoff, and trusted again')

            telegram = wait_for(lambda: plugin_of(worker.pid, 'telegram'), 'Telegram plugin process not found')
            os.kill(telegram, signal.SIGKILL)
            wait_for(lambda: (p := plugin_of(worker.pid, 'telegram')) and p != telegram,
                     'Telegram plugin was not restarted')
            assert plugin_of(worker.pid) == second, 'The app plugin restarted with Telegram'
            assert 'app=running' in status(), status()
            with sock.create_connection(('127.0.0.1', port), timeout=5):
                pass
            print('PASS a killed Telegram plugin is restarted alone; the app plugin keeps serving')

            wait_for(lambda: reported('echo accepted') == 1, 'The echo harness was not accepted')
            file = json.loads((kept / 'echo.json').read_text())
            assert file['v'] == 1 and file['plugin'] == 'harness-echo', file
            assert file['declaration']['detect']['names'] == ['vendetta-echo-agent'], file
            assert (kept / 'echo.json').stat().st_mode & 0o777 == 0o600
            listed = wait_for(lambda: (h := listed_harness(env, 'echo')) and h['running'] and h,
                              'The echo harness is not listed running')
            assert listed['name'] == 'Echo echo' and listed['icon']['fallback'] == 'Echo', listed
            assert not listed['launchable'], listed
            # A harness reports no health of its own: its accepted declaration is.
            wait_for(lambda: 'harness-echo=running' in status(),
                     lambda: f'An accepted harness plugin is not running: {status()}')
            print('PASS a harness plugin declares its harness, which the worker keeps on disk')

            config_file.write_text(
                base_config + echo_table
                + harness_table('harness-copy', echo, 'echo', 'vendetta-copy-agent', reports)
                + harness_table('harness-claim', echo, 'claim', 'vendetta-echo-agent', reports))
            wait_for(lambda: refused('echo', 'Another harness is serving'),
                     lambda: f'A second plugin serving echo was not refused: {reports.read_text()}')
            wait_for(lambda: refused('claim', 'the executable name vendetta-echo-agent is claimed by echo'),
                     lambda: f"A plugin claiming echo's executable was not refused: {reports.read_text()}")
            assert not (kept / 'claim.json').exists()
            assert json.loads((kept / 'echo.json').read_text())['plugin'] == 'harness-echo'
            print("PASS another plugin may neither serve a held id nor claim its executables")

            harness = wait_for(lambda: harness_plugin(worker.pid, 'vendetta-echo-agent'),
                               'The echo harness plugin was not found')
            os.kill(harness, signal.SIGKILL)
            wait_for(lambda: (h := listed_harness(env, 'echo')) and not h['running'],
                     'A killed harness plugin\'s harness is not listed down')
            wait_for(lambda: (p := harness_plugin(worker.pid, 'vendetta-echo-agent')) and p != harness,
                     'The echo harness plugin was not restarted')
            wait_for(lambda: reported('echo accepted') == 2, 'The restarted echo harness was not accepted')
            wait_for(lambda: listed_harness(env, 'echo')['running'],
                     'The restarted echo harness is not listed running')
            print('PASS a killed harness plugin\'s harness is listed down, then up once it declares again')

            transcript = root / 'echo-agent.jsonl'
            transcript.write_text(json.dumps({'session': 'status-session', 'state': 'running'}) + '\n')
            launcher = root / 'status-agent.py'
            launcher.write_text(STATUS_AGENT)
            ready = root / 'status-agent.ready'
            subprocess.run([sys.executable, str(launcher), str(transcript), str(ready)], env=env, check=True,
                           timeout=10)
            status_agent = int(wait_for(lambda: ready.exists() and ready.read_text(), 'The agent did not start'))

            def status_state():
                return next((agent['state'] for agent in control_call(env, 'list_agents')['agents']
                             if agent['pid'] == status_agent), None)

            try:
                wait_for(lambda: status_state() == 'running', lambda: f'The agent is not running: {status_state()}')
                print('PASS a harness plugin watches its agents\' transcripts and writes their status')
                status_plugin = wait_for(lambda: harness_plugin(worker.pid, 'statusagent'),
                                  'The status harness plugin was not found')
                watches = reports.read_text().count('gemini call watch')
                os.kill(status_plugin, signal.SIGKILL)
                # The agent's turn ends while its harness is down.
                with transcript.open('a') as file:
                    file.write(json.dumps({'session': 'status-session', 'state': 'input'}) + '\n')
                wait_for(lambda: reported('gemini accepted') == 2, 'The restarted status harness was not accepted')
                accepted = time.monotonic()
                wait_for(lambda: status_state() == 'input',
                         lambda: f'The restarted harness did not catch the status up: {status_state()}')
                after = reports.read_text().split('gemini accepted')[-1]
                assert after.lstrip('\n').startswith('gemini call watch'), after
                assert reports.read_text().count('gemini call watch') > watches
                print(f'PASS a restarted harness plugin is sent its watch set first and catches its agents\' '
                      f'status up from their transcripts ({time.monotonic() - accepted:.1f} s)')
            finally:
                os.killpg(os.getpgid(status_agent), signal.SIGKILL)

            documented = wait_for(lambda: plugin_of(worker.pid, 'alert-log'), 'Documented plugin process not found')
            stopped = subprocess.run(command + ['stop'], env=env, capture_output=True,
                                     text=True, timeout=45)
            assert stopped.returncode == 0, stopped.stderr
            assert worker.wait(timeout=10) == 0
            wait_for(lambda: not Path(f'/proc/{second}').exists(), 'Plugin outlived a clean stop')
            wait_for(lambda: not Path(f'/proc/{documented}').exists(), 'Documented plugin outlived a clean stop')
            print('PASS clean worker stop ends the plugin')

            config_file.write_text(base_config + harness_table(
                'harness-echo', echo, 'echo', 'vendetta-echo-agent', reports, enabled=False))
            worker = start()
            wait_for(running, 'Plugin did not report running')
            wait_for(lambda: not (kept / 'echo.json').exists(),
                     "A disabled harness plugin's kept declaration was not removed")
            assert listed_harness(env, 'echo') is None
            print("PASS a worker started with a harness plugin disabled forgets its declaration")
            orphan = wait_for(lambda: plugin_of(worker.pid), 'Plugin process not found')
            documented = wait_for(lambda: plugin_of(worker.pid, 'alert-log'), 'Documented plugin process not found')
            worker.kill()
            worker.wait()
            wait_for(lambda: not Path(f'/proc/{orphan}').exists(), 'Plugin outlived its crashed worker')
            wait_for(lambda: not Path(f'/proc/{documented}').exists(), 'Documented plugin outlived its crashed worker')
            print('PASS plugin exits when the worker dies (stdin closes)')
        finally:
            if worker.poll() is None:
                subprocess.run(command + ['stop'], env=env, capture_output=True, timeout=45, check=False)
                try:
                    worker.wait(timeout=10)
                except subprocess.TimeoutExpired:
                    worker.kill()
            log.close()


if __name__ == '__main__':
    main()
