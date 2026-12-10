#!/usr/bin/env python3
"""Provider discovery, identity isolation, filters, and labels on an owned tmux server."""
import json
import os
import shutil
from pathlib import Path
import subprocess
import tempfile
import time

import owned_worker
from fixtures import build  # noqa: E402

BINARY = build.BIN / 'vendetta'
SERVER = f'vendetta-providers-{os.getpid()}'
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


with tempfile.TemporaryDirectory(prefix='vt-p-') as temporary:
    temp = Path(temporary)
    ENV.update(XDG_STATE_HOME=str(temp / 'state'), XDG_RUNTIME_DIR=str(temp / 'runtime'))
    config = temp / 'config.toml'
    config.write_text('icons = "text"\ntui.view = "agents"\ntui.refresh_ms = 250\n'
                      'tui.large_icons = false\n'
                      '[tui.preview]\nenabled = false\n' + owned_worker.TREE_LAYOUT)
    fixture = temp / 'agent.py'
    fixture.write_text('''import ctypes, sys, time
ctypes.CDLL(None).prctl(15, sys.argv[1].encode(), 0, 0, 0)
print("\\x1b]2;" + sys.argv[2] + "\\x07", flush=True)
while True:
    time.sleep(.05)
''')
    providers = ('codex', 'omp', 'claude', 'opencode', 'agy')
    # A harness plugin runs only while its program is on PATH: one this
    # computer lacks stands in, never launched.
    stand_ins = temp / 'bin'
    stand_ins.mkdir()
    for provider in providers:
        if not shutil.which(provider, path=ENV['PATH']):
            (stand_ins / provider).write_text('#!/bin/sh\nexit 1\n')
            (stand_ins / provider).chmod(0o755)
    ENV['PATH'] = f"{ENV['PATH']}{os.pathsep}{stand_ins}"
    panes = {}
    worker = listing = None
    try:
        for provider in providers:
            args = ('-f', '/dev/null', 'new-session', '-d', '-s', 'providers', '-x', '160', '-y', '45') if not panes else ('new-window', '-d', '-t', 'providers:')
            panes[provider] = tmux(*args, '-n', provider, '-P', '-F', '#{pane_id}',
                                   'python3', str(fixture), provider, f'{provider}-task', str(BINARY), str(temp / 'event.json'))
        socket = tmux('display-message', '-p', '#{socket_path}')
        base = [str(BINARY), '--socket', socket, '--config', str(config)]
        # Vendetta reads tmux, and the chooser lists agents, through an owned worker.
        chooser_worker = temp / 'chooser-worker.toml'
        chooser_worker.write_text(f'[plugins.terminal-tmux]\nsocket = "{socket}"\n')
        listing = owned_worker.worker(BINARY, socket, chooser_worker, ENV, temp / 'chooser-worker.log')
        listing.__enter__()
        hook_dir = temp / 'state/vendetta'
        hook_dir.mkdir(parents=True, exist_ok=True)

        def snapshot():
            return json.loads(subprocess.check_output([*base, 'snapshot'], env=ENV, text=True, timeout=5))

        def agents():
            return {agent['provider']: agent for pane in snapshot() for agent in pane['agents']}

        wait_for(lambda: set(agents()) == set(providers), 'native provider detection failed')
        listed = agents()
        assert all(agent['source'] == 'process' for agent in listed.values()), listed
        # agy and Codex run their first hook with their first prompt: until then they wait for one.
        assert all(agent['state'] == ('idle' if provider in ('agy', 'codex') else 'unknown')
                   for provider, agent in listed.items()), listed
        assert listed['agy']['detail'] == listed['codex']['detail'] == 'Ready for a prompt', listed
        print('PASS native Claude/OpenCode/Antigravity detection without guessed activity; agy and Codex wait for their first prompt')
        elsewhere = [str(BINARY), '--socket', str(temp / 'other-server'), '--config', str(config), 'snapshot']
        assert json.loads(subprocess.check_output(elsewhere, env=ENV, text=True, timeout=5)) == [], \
            'A process naming another tmux server reached this one'
        print('PASS a process naming another tmux server uses no tmux host')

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

        record('agy', 'approval', claimed='omp')
        assert agents()['agy']['state'] == 'idle', 'cross-provider status leaked'
        record('agy', 'approval', stale=True)
        assert agents()['agy']['state'] == 'idle', 'reused PID accepted'
        record('agy', 'approval')
        # Claude status comes only from its native helper, never classic hook records.
        record('claude', 'approval')
        # Age alone must never turn a quiet running agent idle.
        record('opencode', 'running', updated_ms=1)
        current = agents()
        assert current['agy']['state'] == 'approval' and current['agy']['source'] == 'hook'
        assert current['claude']['state'] == 'unknown' and current['claude']['source'] == 'process'
        assert current['opencode']['state'] == 'running' and current['opencode']['source'] == 'plugin'
        print('PASS provider/start-time isolation, hook/plugin attribution, native-only Claude status')

        # Real Node entry points: process names alone are insufficient.
        script = temp / 'node_modules/@anthropic-ai/claude-code/cli.js'
        script.parent.mkdir(parents=True)
        script.write_text('process.stdout.write("\\x1b]2;runtime-claude\\x07"); setInterval(() => {}, 1000);')
        runtime_pane = tmux('new-window', '-d', '-t', 'providers:', '-P', '-F', '#{pane_id}', 'node', str(script))
        ordinary = temp / 'ordinary.js'
        ordinary.write_text('setInterval(() => {}, 1000);')
        ordinary_pane = tmux('new-window', '-d', '-t', 'providers:', '-P', '-F', '#{pane_id}', 'node', str(ordinary), 'claude', 'agy')
        wait_for(lambda: any(a['provider'] == 'claude' and a['title'] == 'runtime-claude' for p in snapshot() for a in p['agents']), 'Node Claude entry point not detected')
        assert not next(p for p in snapshot() if p['id'] == ordinary_pane)['agents']
        tmux('kill-pane', '-t', runtime_pane)
        tmux('kill-pane', '-t', ordinary_pane)
        print('PASS runtime entry point detection and prompt-argument false-positive exclusion')

        chooser = tmux('new-window', '-d', '-t', 'providers:', '-n', 'chooser', '-P', '-F', '#{pane_id}',
                       str(BINARY.with_name('vendetta-tui')), *base[1:])

        def screen():
            return tmux('capture-pane', '-p', '-t', chooser).replace('\u00a0', ' ')

        wait_for(lambda: all(f'{provider}-task' in screen() for provider in providers), 'provider titles missing from chooser')
        print('Rendered chooser:\n' + screen())
        # Default agents, then each harness in the order the worker lists them.
        control = owned_worker.Control(ENV)
        listed = [harness['id'] for harness in control.call('harnesses')['harnesses']]
        control.close()
        order = [harness for harness in listed if harness in providers]
        assert sorted(order) == sorted(providers), order
        for harness in listed:
            tmux('send-keys', '-t', chooser, 'c')
            if harness not in providers:
                # Built in, such as programs reporting OSC 7501: none run here.
                wait_for(lambda: all(f'{other}-task' not in screen() for other in providers),
                         f'the {harness} filter shows provider entries')
                continue
            provider = harness
            wait_for(lambda: f'{provider}-task' in screen() and all(f'{other}-task' not in screen() for other in providers if other != provider), f'{provider} filter leaked tree/history entries')
        print('PASS provider filter cycle in rendered tree and history')
        tmux('send-keys', '-t', chooser, 'q')
        wait_for(lambda: chooser not in tmux('list-panes', '-a', '-F', '#{pane_id}').splitlines(), 'chooser did not close')
        listing.__exit__(None, None, None)
        listing = None

        with config.open('a') as handle:
            handle.write(f'[plugins.terminal-tmux]\nsocket = "{socket}"\ntab_labels = true\n')
        notify = [*base, 'notify']
        with (temp / 'worker.log').open('w') as log:
            worker = subprocess.Popen([*notify, 'run'], env=ENV, stdout=log, stderr=log)
        wait_for(lambda: 'terminal-tmux=running' in subprocess.run([*notify, 'status'], env=ENV, capture_output=True, text=True).stdout, 'tmux host did not start')
        for provider, badge in (('claude', 'Claude'), ('opencode', 'OpenCode'), ('agy', 'Antigravity')):
            wait_for(lambda: badge in tmux('display-message', '-p', '-t', panes[provider], '#{@vendetta-tab-label}') and f'{provider}-task' in tmux('display-message', '-p', '-t', panes[provider], '#{@vendetta-tab-label}'), f'{provider} tab mislabeled')
        tmux('respawn-pane', '-k', '-t', panes['claude'], 'sleep', '300')
        wait_for(lambda: 'claude' not in agents(), 'closed Claude remained live')
        wait_for(lambda: not tmux('display-message', '-p', '-t', panes['claude'], '#{@vendetta-tab-label}'), 'stale Claude tab label')
        print('PASS all new provider tab badges and closed-process cleanup')
    finally:
        if listing:
            listing.__exit__(None, None, None)
        if worker:
            subprocess.run([*base, 'notify', 'stop'], env=ENV, capture_output=True, timeout=45)
            worker.wait(timeout=10)
        subprocess.run(['tmux', '-L', SERVER, 'detach-client', '-a'], env=ENV, capture_output=True, timeout=5)
        subprocess.run(['tmux', '-L', SERVER, 'kill-server'], env=ENV, capture_output=True, timeout=5)
