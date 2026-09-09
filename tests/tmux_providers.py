#!/usr/bin/env python3
"""Provider discovery, identity isolation, filters, and labels on an owned tmux server."""
import json
import os
from pathlib import Path
import subprocess
import tempfile
import time

BINARY = Path(__file__).resolve().parents[1] / 'target/release/muxscope'
SERVER = f'muxscope-providers-{os.getpid()}'
ENV = {**os.environ, 'TERM': 'xterm-256color'}
for key in ('TMUX', 'TMUX_PANE', 'NO_COLOR'):
    ENV.pop(key, None)


def tmux(*args):
    return subprocess.check_output(['tmux', '-L', SERVER, *args], env=ENV, text=True, timeout=5).rstrip('\n')


def wait_for(fn, message):
    deadline = time.monotonic() + 10
    while time.monotonic() < deadline:
        if result := fn():
            return result
        time.sleep(.08)
    raise AssertionError(message)


with tempfile.TemporaryDirectory(prefix='muxscope-providers-') as temporary:
    temp = Path(temporary)
    ENV.update(XDG_STATE_HOME=str(temp / 'state'), XDG_RUNTIME_DIR=str(temp / 'runtime'))
    config = temp / 'config.toml'
    config.write_text('icons = "text"\nview = "agents"\nrefresh_ms = 250\n'
                      'large_openai_icon = false\nlarge_pi_icon = false\n'
                      '[preview]\nenabled = false\n[tabs]\nrefresh_ms = 250\n')
    fixture = temp / 'agent.py'
    fixture.write_text('''import ctypes, os, pathlib, subprocess, sys, time
ctypes.CDLL(None).prctl(15, sys.argv[1].encode(), 0, 0, 0)
print("\\x1b]2;" + sys.argv[2] + "\\x07", flush=True)
while True:
    if sys.argv[1] == 'claude':
        event = pathlib.Path(sys.argv[4])
        if event.exists():
            raw = event.read_text()
            event.unlink()
            result = subprocess.run([sys.argv[3], 'hook', '--provider', 'claude'], input=raw, text=True, capture_output=True, env={**os.environ, 'CODEX_THREAD_ID': 'unrelated-codex-session'})
            event.with_suffix('.result').write_text(str(result.returncode) + ':' + result.stdout)
    time.sleep(.05)
''')
    providers = ('codex', 'omp', 'claude', 'opencode', 'gemini', 'aider')
    panes = {}
    tab_command = None
    try:
        for provider in providers:
            args = ('-f', '/dev/null', 'new-session', '-d', '-s', 'providers', '-x', '160', '-y', '45') if not panes else ('new-window', '-d', '-t', 'providers:')
            panes[provider] = tmux(*args, '-n', provider, '-P', '-F', '#{pane_id}',
                                   'python3', str(fixture), provider, f'{provider}-task', str(BINARY), str(temp / 'event.json'))
        socket = tmux('display-message', '-p', '#{socket_path}')
        base = [str(BINARY), '--socket', socket, '--config', str(config)]
        hook_dir = temp / 'state/muxscope'
        hook_dir.mkdir(parents=True, exist_ok=True)

        def snapshot():
            return json.loads(subprocess.check_output([*base, 'snapshot'], env=ENV, text=True, timeout=5))

        def agents():
            return {agent['provider']: agent for pane in snapshot() for agent in pane['agents']}

        wait_for(lambda: set(agents()) == set(providers), 'native provider detection failed')
        assert all(agent['state'] == 'unknown' and agent['source'] == 'process' for agent in agents().values())
        print('PASS native Claude/OpenCode/Gemini/Aider detection without guessed activity')

        def record(provider, state, *, claimed=None, stale=False, updated_ms=None):
            pid = int(tmux('display-message', '-p', '-t', panes[provider], '#{pane_pid}'))
            start = Path(f'/proc/{pid}/stat').read_text().rsplit(')', 1)[1].split()[19]
            signal = dict(provider=claimed or provider, pid=pid, process_start='0' if stale else start,
                          session_id=f'fixture-{provider}', state=state, detail='Working',
                          updated_ms=int(time.time() * 1000) if updated_ms is None else updated_ms)
            path = hook_dir / f'{provider}.json'
            scratch = path.with_suffix('.tmp')
            scratch.write_text(json.dumps(signal))
            scratch.replace(path)

        record('claude', 'approval', claimed='omp')
        assert agents()['claude']['state'] == 'unknown', 'cross-provider status leaked'
        record('claude', 'approval', stale=True)
        assert agents()['claude']['state'] == 'unknown', 'reused PID accepted'
        record('claude', 'approval')
        # Age alone must never turn a quiet running agent idle.
        record('opencode', 'running', updated_ms=1)
        current = agents()
        assert current['claude']['state'] == 'approval' and current['claude']['source'] == 'hook'
        assert current['opencode']['state'] == 'running' and current['opencode']['source'] == 'plugin'
        print('PASS provider/start-time isolation and hook/plugin status attribution')

        def emit(event, **extra):
            destination = temp / 'event.json'
            result = destination.with_suffix('.result')
            result.unlink(missing_ok=True)
            raw = dict(session_id='fixture-claude', hook_event_name=event, **extra)
            scratch = destination.with_suffix('.tmp')
            scratch.write_text(json.dumps(raw))
            scratch.replace(destination)
            wait_for(result.exists, 'Claude hook did not exit')
            assert result.read_text() == '0:', 'observer returned a decision or failed'

        for event, extra, expected in [
            ('UserPromptSubmit', {'prompt': 'PRIVATE PROMPT'}, 'running'),
            ('PreToolUse', {'tool_name': 'AskUserQuestion', 'tool_input': {'question': 'PRIVATE QUESTION'}}, 'input'),
            ('PostToolUse', {'tool_name': 'AskUserQuestion'}, 'running'),
            ('PermissionRequest', {'tool_name': 'Bash', 'tool_input': {'command': 'PRIVATE COMMAND'}}, 'approval'),
            ('Stop', {}, 'input'),
        ]:
            emit(event, **extra)
            assert agents()['claude']['state'] == expected, (event, agents()['claude'])
        emit('PreToolUse', agent_id='child', tool_name='Bash')
        assert agents()['claude']['state'] == 'input', 'subagent overwrote root status'
        for saved in hook_dir.rglob('*.json'):
            assert 'PRIVATE' not in saved.read_text(), 'private hook content persisted'
        print('PASS real Claude hook lifecycle, observer silence, child isolation, and privacy')

        # Real Node entry points: process names alone are insufficient.
        gemini = temp / 'node_modules/@google/gemini-cli/dist/index.js'
        gemini.parent.mkdir(parents=True)
        gemini.write_text('process.stdout.write("\\x1b]2;runtime-gemini\\x07"); setInterval(() => {}, 1000);')
        runtime_pane = tmux('new-window', '-d', '-t', 'providers:', '-P', '-F', '#{pane_id}', 'node', str(gemini))
        ordinary = temp / 'ordinary.js'
        ordinary.write_text('setInterval(() => {}, 1000);')
        ordinary_pane = tmux('new-window', '-d', '-t', 'providers:', '-P', '-F', '#{pane_id}', 'node', str(ordinary), 'claude', 'gemini')
        wait_for(lambda: any(a['provider'] == 'gemini' and a['title'] == 'runtime-gemini' for p in snapshot() for a in p['agents']), 'Node Gemini entry point not detected')
        assert not next(p for p in snapshot() if p['id'] == ordinary_pane)['agents']
        tmux('kill-pane', '-t', runtime_pane)
        tmux('kill-pane', '-t', ordinary_pane)
        print('PASS runtime entry point detection and prompt-argument false-positive exclusion')

        chooser = tmux('new-window', '-d', '-t', 'providers:', '-n', 'chooser', '-P', '-F', '#{pane_id}', *base)

        def screen():
            return tmux('capture-pane', '-p', '-t', chooser)

        wait_for(lambda: all(f'{provider}-task' in screen() for provider in providers), 'provider titles missing from chooser')
        print('Rendered chooser:\n' + screen())
        # Default agents -> codex -> omp -> claude -> opencode -> gemini -> aider.
        for provider in providers:
            tmux('send-keys', '-t', chooser, 'c')
            wait_for(lambda: f'{provider}-task' in screen() and all(f'{other}-task' not in screen() for other in providers if other != provider), f'{provider} filter leaked tree/history entries')
        print('PASS provider filter cycle in rendered tree and history')
        tmux('send-keys', '-t', chooser, 'q')
        wait_for(lambda: chooser not in tmux('list-panes', '-a', '-F', '#{pane_id}').splitlines(), 'chooser did not close')

        tab_command = [*base, 'tabs']
        subprocess.check_call([*tab_command, 'start'], env=ENV)
        for provider, badge in (('claude', 'Claude'), ('opencode', 'OpenCode'), ('gemini', 'Gemini'), ('aider', 'Aider')):
            wait_for(lambda: badge in tmux('display-message', '-p', '-t', panes[provider], '#{@muxscope-tab-label}') and f'{provider}-task' in tmux('display-message', '-p', '-t', panes[provider], '#{@muxscope-tab-label}'), f'{provider} tab mislabeled')
        tmux('respawn-pane', '-k', '-t', panes['claude'], 'sleep', '300')
        wait_for(lambda: 'claude' not in agents(), 'closed Claude remained live')
        wait_for(lambda: not tmux('display-message', '-p', '-t', panes['claude'], '#{@muxscope-tab-label}'), 'stale Claude tab label')
        print('PASS all new provider tab badges and closed-process cleanup')
    finally:
        if tab_command:
            subprocess.run([*tab_command, 'stop'], env=ENV, capture_output=True, timeout=5)
        subprocess.run(['tmux', '-L', SERVER, 'detach-client', '-a'], env=ENV, capture_output=True, timeout=5)
        subprocess.run(['tmux', '-L', SERVER, 'kill-server'], env=ENV, capture_output=True, timeout=5)
