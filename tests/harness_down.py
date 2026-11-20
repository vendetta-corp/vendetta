#!/usr/bin/env python3
"""A harness plugin going down on an owned worker and tmux server: its agent stays
listed with its status, which its records keep updating while the plugin is down,
and the harness runs again once the supervisor restarts it.

After cargo build --profile itest --locked:
    python3 tests/harness_down.py
The plugin is found among the owned worker's descendants by its binary and this
test's state directory, never by name alone: the owner's own plugins share the
machine.
"""
import json
import os
from pathlib import Path
import signal
import subprocess
import tempfile
import time

import owned_worker
from fixtures import build  # noqa: E402

BINARY = build.BIN / 'vendetta'
HARNESS = 'gemini'
PLUGIN = f'vendetta-harness-{HARNESS}'
SERVER = f'vendetta-harness-down-{os.getpid()}'
ENV = {**os.environ, 'TERM': 'xterm-256color', 'VENDETTA_TEST_AGENT_SCAN_MS': '200'}
for key in ('TMUX', 'TMUX_PANE', 'NO_COLOR'):
    ENV.pop(key, None)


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
    fixture = temp / 'agent.py'
    fixture.write_text('''import ctypes, sys, time
ctypes.CDLL(None).prctl(15, sys.argv[1].encode(), 0, 0, 0)
while True:
    time.sleep(.05)
''')
    pane = tmux('-f', '/dev/null', 'new-session', '-d', '-s', 'down', '-x', '120', '-y', '30',
                '-P', '-F', '#{pane_id}', 'python3', str(fixture), HARNESS)
    socket = tmux('display-message', '-p', '#{socket_path}')
    config = temp / 'worker.toml'
    config.write_text(f'[plugins.host-tmux]\nsocket = "{socket}"\n')
    records = temp / 'state/vendetta'
    records.mkdir(parents=True, exist_ok=True)
    pid = int(tmux('display-message', '-p', '-t', pane, '#{pane_pid}'))
    start = Path(f'/proc/{pid}/stat').read_text().rsplit(')', 1)[1].split()[19]

    def record(state, detail):
        path = records / f'{HARNESS}-fixture.json'
        scratch = path.with_suffix('.tmp')
        scratch.write_text(json.dumps(dict(provider=HARNESS, pid=pid, process_start=start,
                                           session_id='fixture-session', state=state, detail=detail,
                                           updated_ms=int(time.time() * 1000))))
        scratch.replace(path)

    try:
        with owned_worker.worker(BINARY, socket, config, ENV, temp / 'worker.log') as worker:
            control = owned_worker.Control(ENV)

            def harness():
                return next((listed for listed in control.call('harnesses')['harnesses']
                             if listed['id'] == HARNESS), None)

            def agent():
                return next((listed for listed in control.call('list_agents')['agents']
                             if listed['pid'] == pid), None)

            wait_for(lambda: (harness() or {}).get('running'), f'{PLUGIN} did not declare {HARNESS}')
            record('approval', 'Permission needed')
            wait_for(lambda: (agent() or {}).get('state') == 'approval', 'its record did not reach the agent')
            assert agent()['provider'] == HARNESS and agent()['source'] == 'hook', agent()
            print(f'PASS the {HARNESS} agent is listed with the status its records give')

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
            down = agent()
            assert down is not None and down['state'] == 'approval', down
            record('running', 'Working')
            wait_for(lambda: (agent() or {}).get('state') == 'running', 'a record while it was down did not show')
            assert not harness()['running'] and owned_plugin(worker) is None, 'it came back too soon to tell'
            print('PASS while its plugin is down the agent stays listed, and its records still update it')

            wait_for(lambda: (harness() or {}).get('running'), f'{PLUGIN} did not come back')
            assert owned_plugin(worker) not in (None, plugin)
            assert agent()['state'] == 'running', agent()
            record('input', 'Turn complete')
            wait_for(lambda: (agent() or {}).get('state') == 'input', 'its records stopped after the restart')
            print('PASS the supervisor restarts the plugin, which declares its harness again')
            control.close()
    finally:
        subprocess.run(['tmux', '-L', SERVER, 'kill-server'], env=ENV, capture_output=True, timeout=5)
