#!/usr/bin/env python3
"""OpenCode's harness plugin going down on an owned worker and tmux server.

- A launch goes through the plugin, and the agent it starts is listed.
- Killed, the plugin leaves its agent listed with its status, which the agent's own
  records keep updating, until the supervisor restarts it.
- A launch while the plugin is starting waits for it, then fails as unavailable;
  once the plugin declares itself again, a launch starts.

After cargo build --profile itest --locked:
    python3 tests/harness_down.py
The plugin is found among the owned worker's descendants by its binary and this
test's state directory, never by name alone: the owner's own plugins share the
machine. `opencode` is a harmless fixture on PATH.
"""
import json
import os
from pathlib import Path
import signal
import subprocess
import sys
import tempfile
import time

import owned_worker
from fixtures import build  # noqa: E402

BINARY = build.BIN / 'vendetta'
HARNESS = 'opencode'
PLUGIN = f'vendetta-harness-{HARNESS}'
SERVER = f'vendetta-harness-down-{os.getpid()}'
ENV = {**os.environ, 'TERM': 'xterm-256color', 'VENDETTA_TEST_AGENT_SCAN_MS': '200'}
for key in ('TMUX', 'TMUX_PANE', 'NO_COLOR', 'OPENCODE_PERMISSION'):
    ENV.pop(key, None)
# How long a launch waits for a starting harness plugin.
HELD = 10


def tmux(*args):
    return subprocess.check_output(['tmux', '-L', SERVER, *args], env=ENV, text=True, timeout=5).rstrip('\n')


def wait_for(fn, message, timeout=20, every=.05):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if result := fn():
            return result
        time.sleep(every)
    raise AssertionError(message)


def descendants(pid):
    found, queue = [], [pid]
    while queue:
        for task in Path(f'/proc/{queue.pop()}/task').glob('*/children'):
            try:
                children = [int(child) for child in task.read_text().split()]
            except OSError:
                continue
            found.extend(children)
            queue.extend(children)
    return found


def owned_plugin(worker):
    """The owned worker's harness plugin: its binary, run with this test's state."""
    state = f'XDG_STATE_HOME={ENV["XDG_STATE_HOME"]}'.encode()
    for pid in descendants(worker.pid):
        try:
            arguments = Path(f'/proc/{pid}/cmdline').read_bytes().split(b'\0')
            environment = Path(f'/proc/{pid}/environ').read_bytes().split(b'\0')
        except OSError:
            continue
        if arguments[0] == str(BINARY.parent / PLUGIN).encode() and state in environment:
            return pid
    return None


with tempfile.TemporaryDirectory(prefix='vendetta-harness-down-', dir='/tmp') as temporary:
    temp = Path(temporary)
    ENV.update(XDG_STATE_HOME=str(temp / 'state'), XDG_RUNTIME_DIR=str(temp / 'runtime'))
    (temp / 'runtime').mkdir(mode=0o700)
    project = temp / 'project'
    project.mkdir()
    launches = temp / 'launches.jsonl'
    fake_bin = temp / 'bin'
    fake_bin.mkdir()
    fake = fake_bin / HARNESS
    fake.write_text(f'#!{sys.executable}\n'
                    'import ctypes, json, os, sys, time\n'
                    f'ctypes.CDLL(None).prctl(15, {HARNESS.encode()!r}, 0, 0, 0)\n'
                    f'with open({str(launches)!r}, "a") as log:\n'
                    '    log.write(json.dumps(dict(pid=os.getpid(), argv=sys.argv[1:])) + "\\n")\n'
                    'while True:\n'
                    '    time.sleep(.05)\n')
    fake.chmod(0o755)
    ENV['PATH'] = f'{fake_bin}{os.pathsep}{ENV["PATH"]}'
    # A plugin that never declares itself: its harness stays starting.
    silent = temp / 'silent.py'
    silent.write_text('import sys\nsys.stdin.read()\n')
    tmux('-f', '/dev/null', 'new-session', '-d', '-s', 'down', '-x', '120', '-y', '30', 'sleep', '600')
    socket = tmux('display-message', '-p', '#{socket_path}')
    config = temp / 'worker.toml'
    base = f'[plugins.host-tmux]\nsocket = "{socket}"\n'
    config.write_text(base)
    records = temp / 'state/vendetta'
    records.mkdir(parents=True, exist_ok=True)

    def reload():
        subprocess.run([str(BINARY), '--socket', socket, '--config', str(config), 'config', 'reload'],
                       env=ENV, check=True, capture_output=True, timeout=30)

    def launched():
        return [json.loads(line) for line in launches.read_text().splitlines()] if launches.exists() else []

    try:
        with owned_worker.worker(BINARY, socket, config, ENV, temp / 'worker.log') as worker:
            control = owned_worker.Control(ENV)

            def harness():
                return next((listed for listed in control.call('harnesses')['harnesses']
                             if listed['id'] == HARNESS), None)

            def agent(pid):
                return next((listed for listed in control.call('list_agents')['agents']
                             if listed['pid'] == pid), None)

            def create():
                return control.send('create_agent', {'provider': HARNESS, 'cwd': str(project),
                                                     'project': 'down'})

            wait_for(lambda: (harness() or {}).get('running'), f'{PLUGIN} did not declare {HARNESS}')
            assert harness()['launchable'], harness()
            frame = control.receive(create())
            assert frame.get('error') is None, frame
            pid = wait_for(lambda: launched() and launched()[-1]['pid'], 'the launch did not start opencode')
            wait_for(lambda: agent(pid), 'the launched agent is not listed')
            print(f'PASS a launch goes through the {HARNESS} plugin and its agent is listed')

            start = Path(f'/proc/{pid}/stat').read_text().rsplit(')', 1)[1].split()[19]

            def record(state, detail):
                path = records / f'{HARNESS}-fixture.json'
                scratch = path.with_suffix('.tmp')
                scratch.write_text(json.dumps(dict(provider=HARNESS, pid=pid, process_start=start,
                                                   session_id='ses_fixture', state=state, detail=detail,
                                                   updated_ms=int(time.time() * 1000))))
                scratch.replace(path)

            record('approval', 'Permission needed')
            wait_for(lambda: (agent(pid) or {}).get('state') == 'approval', 'its record did not reach the agent')
            assert agent(pid)['source'] == 'plugin', agent(pid)

            def kill():
                plugin = wait_for(lambda: owned_plugin(worker),
                                  f'{PLUGIN} is not among the owned worker\'s descendants')
                os.kill(plugin, signal.SIGKILL)
                wait_for(lambda: not (harness() or {'running': True})['running'],
                         'the harness still reads running', every=.01)
                return plugin

            # Each quick exit doubles the supervisor's wait: the third leaves it down 4 s.
            for _ in range(2):
                kill()
                wait_for(lambda: (harness() or {}).get('running'), f'{PLUGIN} did not come back')
            plugin = kill()
            down = agent(pid)
            assert down is not None and down['state'] == 'approval', down
            record('running', 'Working')
            wait_for(lambda: (agent(pid) or {}).get('state') == 'running',
                     'a record while it was down did not show')
            assert not harness()['running'] and owned_plugin(worker) is None, 'it came back too soon to tell'
            print('PASS while its plugin is down the agent stays listed, and its records still update it')

            wait_for(lambda: (harness() or {}).get('running'), f'{PLUGIN} did not come back', timeout=30)
            assert owned_plugin(worker) not in (None, plugin)
            record('input', 'Turn complete')
            wait_for(lambda: (agent(pid) or {}).get('state') == 'input', 'its records stopped after the restart')
            print('PASS the supervisor restarts the plugin, which declares its harness again')

            count = len(launched())
            config.write_text(base + f'[plugins.harness-{HARNESS}]\n'
                              f'command = {json.dumps([sys.executable, str(silent)])}\n')
            reload()
            wait_for(lambda: not (harness() or {'running': True})['running'], 'the silent plugin reads running')

            def silent_running():
                for pid in descendants(worker.pid):
                    try:
                        if str(silent).encode() in Path(f'/proc/{pid}/cmdline').read_bytes():
                            return pid
                    except OSError:
                        pass
                return None
            wait_for(silent_running, 'the silent plugin did not start')
            began = time.monotonic()
            frame = control.receive(create(), timeout=60)
            waited = time.monotonic() - began
            assert 'harness_unavailable' in (frame.get('error') or ''), frame
            assert HELD - .5 <= waited < HELD + 5, (waited, frame)
            assert len(launched()) == count, 'a launch started while its harness was unavailable'
            print(f'PASS a launch while its plugin starts waits {waited:.1f} s, then fails as unavailable')

            config.write_text(base)
            reload()
            wait_for(lambda: (harness() or {}).get('running'), f'{PLUGIN} did not come back', timeout=30)
            frame = control.receive(create())
            assert frame.get('error') is None, frame
            wait_for(lambda: len(launched()) == count + 1, 'the launch after the restart did not start')
            print('PASS once the plugin declares itself again, a launch starts')
            control.close()
    finally:
        subprocess.run(['tmux', '-L', SERVER, 'kill-server'], env=ENV, capture_output=True, timeout=5)
