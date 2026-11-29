#!/usr/bin/env python3
"""A harness run through `[harnesses.ID] command` on an owned worker and tmux server.

- A command whose program is not found leaves the harness unlaunchable, in
  `harnesses` and `launch_options`; once a reload names one that is, it launches.
- A launch runs the configured program, a stand-in named other than the
  harness, with its leading arguments first; the agent is listed as Codex's,
  and the status its hooks report through Codex's plugin reaches it.
- A plain `codex` Vendetta did not start is still Codex's agent.

After cargo build --profile itest --locked:
    python3 tests/harness_command.py
`codex-b` and `codex` are harmless stand-ins on PATH; nothing reaches a real Codex.
"""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time

import owned_worker
from fixtures import build  # noqa: E402

BINARY = build.BIN / 'vendetta'
HOOK = build.BIN / 'vendetta-harness-codex'
HARNESS = 'codex'
SERVER = f'vendetta-harness-command-{os.getpid()}'
ENV = {**os.environ, 'TERM': 'xterm-256color', 'VENDETTA_TEST_AGENT_SCAN_MS': '200'}
for key in ('TMUX', 'TMUX_PANE', 'NO_COLOR', 'CODEX_HOME', 'CODEX_THREAD_ID'):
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


def stand_in(path, launches, session):
    """An agent that logs its argv, reports a permission request through
    Codex's hook as its child, as Codex runs its hooks, and stays."""
    event = json.dumps({'session_id': session, 'hook_event_name': 'PermissionRequest',
                        'tool_name': 'shell'})
    path.write_text(f'#!{sys.executable}\n'
                    'import json, os, subprocess, sys, time\n'
                    f'with open({str(launches)!r}, "a") as log:\n'
                    '    log.write(json.dumps(dict(pid=os.getpid(), argv=sys.argv[1:])) + "\\n")\n'
                    f'subprocess.run([{str(HOOK)!r}, "hook"], input={event!r}, text=True, timeout=30)\n'
                    'while True:\n'
                    '    time.sleep(.05)\n')
    path.chmod(0o755)


with tempfile.TemporaryDirectory(prefix='vendetta-harness-command-', dir='/tmp') as temporary:
    temp = Path(temporary)
    ENV.update(XDG_STATE_HOME=str(temp / 'state'), XDG_RUNTIME_DIR=str(temp / 'runtime'))
    (temp / 'runtime').mkdir(mode=0o700)
    project = temp / 'project'
    project.mkdir()
    launches = temp / 'launches.jsonl'
    fake_bin = temp / 'bin'
    fake_bin.mkdir()
    stand_in(fake_bin / 'codex-b', launches, 'launched-session')
    ENV['PATH'] = f'{fake_bin}{os.pathsep}{ENV["PATH"]}'
    tmux('-f', '/dev/null', 'new-session', '-d', '-s', 'command', '-x', '120', '-y', '30', 'sleep', '600')
    socket = tmux('display-message', '-p', '#{socket_path}')
    config = temp / 'worker.toml'
    base = f'[plugins.host-tmux]\nsocket = "{socket}"\n'
    config.write_text(base + '[harnesses.codex]\ncommand = ["vendetta-no-such-codex"]\n')

    def reload():
        subprocess.run([str(BINARY), '--socket', socket, '--config', str(config), 'config', 'reload'],
                       env=ENV, check=True, capture_output=True, timeout=30)

    def launched():
        return [json.loads(line) for line in launches.read_text().splitlines()] if launches.exists() else []

    try:
        with owned_worker.worker(BINARY, socket, config, ENV, temp / 'worker.log'):
            control = owned_worker.Control(ENV)

            def harness():
                return next((listed for listed in control.call('harnesses')['harnesses']
                             if listed['id'] == HARNESS), None)

            def offered():
                return [option['provider'] for option in control.call('launch_options')['providers']]

            def agent(pid):
                return next((listed for listed in control.call('list_agents')['agents']
                             if listed['pid'] == pid), None)

            wait_for(lambda: (harness() or {}).get('running'), f'the {HARNESS} plugin did not declare itself')
            assert not harness()['launchable'], harness()
            assert HARNESS not in offered(), offered()
            print('PASS a command whose program is not found leaves the harness unlaunchable')

            config.write_text(base + '[harnesses.codex]\ncommand = ["codex-b", "--lead"]\n')
            reload()
            wait_for(lambda: (harness() or {}).get('launchable'), 'a found program did not make it launchable')
            assert HARNESS in offered(), offered()
            frame = control.receive(control.send('create_agent', {
                'provider': HARNESS, 'cwd': str(project), 'project': 'command'}))
            assert frame.get('error') is None, frame
            pid = wait_for(lambda: launched() and launched()[-1]['pid'], 'the launch did not start codex-b')
            assert launched()[-1]['argv'][:1] == ['--lead'], launched()
            found = wait_for(lambda: agent(pid), 'the agent codex-b runs is not listed')
            assert found['provider'] == HARNESS, found
            print('PASS a launch runs the configured program with its leading arguments, listed as Codex')

            listed = wait_for(lambda: (agent(pid) or {}).get('state') == 'approval' and agent(pid),
                              'the status its hook reported did not reach it')
            assert listed['provider'] == HARNESS, listed
            print("PASS its hooks find it as Codex's agent and its status shows")

            plain = fake_bin / 'codex'
            stand_in(plain, launches, 'plain-session')
            tmux('new-window', '-d', '-t', 'command', '-c', str(project), str(plain))
            other = wait_for(lambda: len(launched()) > 1 and launched()[-1]['pid'],
                             'the plain codex did not start')
            outside = wait_for(lambda: (agent(other) or {}).get('state') == 'approval' and agent(other),
                               'a plain codex is not listed with its status')
            assert outside['provider'] == HARNESS, outside
            print("PASS a plain codex Vendetta did not start is still Codex's agent")
            control.close()
    finally:
        subprocess.run(['tmux', '-L', SERVER, 'kill-server'], env=ENV, capture_output=True, timeout=5)
