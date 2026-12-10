#!/usr/bin/env python3
"""The chooser lists, previews, renames, and launches an agent in a plain terminal,
with no tmux server running. The worker's side: world::plain_terminal."""
import contextlib
import json
import os
from pathlib import Path
import signal
import subprocess
import sys
import tempfile
import time

import owned_worker
from fixtures import build, waiting  # noqa: E402


BINARY = build.BIN / 'vendetta'
TUI = BINARY.with_name('vendetta-tui')

# Detach twice so no tmux server is an ancestor, then hold a pty for the agent.
LAUNCHER = r'''
import ctypes, json, os, pathlib, pty, select, sys, time
state, ready, received = sys.argv[1:]
if os.fork():
    os._exit(0)
os.setsid()
pid, master = pty.fork()
if pid == 0:
    ctypes.CDLL(None).prctl(15, b"codex", 0, 0, 0)
    me = os.getpid()
    start = pathlib.Path(f"/proc/{me}/stat").read_text().rsplit(")", 1)[1].split()[19]
    hook = dict(provider="codex", pid=me, process_start=start, session_id="hostless-" + str(me),
                state="idle", detail="Fixture ready", updated_ms=int(time.time() * 1000))
    path = pathlib.Path(state) / (str(me) + ".json")
    path.with_suffix(".tmp").write_text(json.dumps(hook))
    path.with_suffix(".tmp").replace(path)
    pathlib.Path(ready).write_text(str(me))
    with open(received, "ab", buffering=0) as log:
        while True:
            data = os.read(0, 4096)
            if not data:
                break
            log.write(data)
    os._exit(0)
while True:
    try:
        if select.select([master], [], [], 1)[0] and not os.read(master, 4096):
            break
    except OSError:
        break
'''


def wait_for(predicate, message, timeout=10):
    return waiting.wait(predicate, message, timeout, every=.05)


def main():
    assert BINARY.is_file(), f'Build the test binary first: {BINARY}'
    env = {**os.environ}
    for key in ('TMUX', 'TMUX_PANE'):
        env.pop(key, None)
    with tempfile.TemporaryDirectory(prefix='vt-h-') as temporary:
        temp = Path(temporary)
        state = temp / 'state'
        hooks = state / 'vendetta'
        hooks.mkdir(parents=True, mode=0o700)
        env['XDG_STATE_HOME'] = str(state)
        # Owned fakes stand in for the terminal and the provider; nothing real starts.
        fake_bin = temp / 'bin'
        fake_bin.mkdir()
        (fake_bin / 'codex').write_text('#!/bin/sh\nexit 0\n')
        (fake_bin / 'codex').chmod(0o755)
        terminal_log = temp / 'terminal.json'
        fake_terminal = temp / 'terminal'
        fake_terminal.write_text(f'#!{sys.executable}\nimport json, os, sys\n'
                                 f'open({str(terminal_log)!r}, "w").write(json.dumps(dict(argv=sys.argv[1:], '
                                 'cwd=os.getcwd(), tmux=os.environ.get("TMUX"), pane=os.environ.get("TMUX_PANE"))))\n')
        fake_terminal.chmod(0o755)
        env['PATH'] = str(fake_bin) + os.pathsep + env['PATH']
        config = temp / 'config.toml'
        # Claude's workspace trust stays in the test's own config.
        env['CLAUDE_CONFIG_DIR'] = str(temp / 'claude-config')
        config.write_text('icons = "text"\ntui.focus = "tree"\n[harnesses]\ndefault = "codex"\n[launch]\n'
                          f'window = [{json.dumps(str(fake_terminal))}, "--directory", "{{cwd}}", "--"]\n'
                          + owned_worker.TREE_LAYOUT)
        socket = str(temp / 'tmux.sock')
        project = temp / 'plain-project'
        (project / '.git').mkdir(parents=True)
        workdir = project / 'src'
        workdir.mkdir()
        ready = temp / 'ready'
        received = temp / 'received'
        launcher = temp / 'launcher.py'
        launcher.write_text(LAUNCHER)
        pid = None
        rpc = None
        screen = ['tmux', '-S', str(temp / 'screen.sock')]
        stack = contextlib.ExitStack()
        try:
            subprocess.run([sys.executable, str(launcher), str(hooks), str(ready), str(received)],
                           cwd=workdir, env=env, check=True, timeout=10)
            pid = int(wait_for(lambda: ready.exists() and ready.read_text(), 'fixture did not start'))
            # An owned worker for a tmux server that is not running, which it
            # never starts, with the settings the chooser uses, as one config does.
            worker_config = temp / 'worker.toml'
            worker_config.write_text(config.read_text() + f'[plugins.terminal-tmux]\nsocket = {socket!r}\n')
            stack.enter_context(owned_worker.worker(BINARY, socket, worker_config, env, temp / 'worker.log'))
            rpc = owned_worker.Control(env)
            agent = wait_for(lambda: next((agent for agent in rpc.call('list_agents')['agents']
                                           if agent['pid'] == pid), None),
                             'agent outside tmux was not listed')
            assert agent['provider'] == 'codex' and agent['state'] == 'idle', agent
            assert agent['project'] == 'plain-project' and agent['cwd'] == str(workdir), agent
            assert agent['pane'] == '' and agent['tmux_session_id'] == '' and agent['sessions'] == [], agent
            assert agent['session_id'] == f'hostless-{pid}' and agent['process_key'], agent
            print('PASS agents outside every tmux server are listed under their git project')

            named = lambda title: next((agent for agent in rpc.call('list_agents')['agents']
                                        if agent['pid'] == pid and agent['title'] == title), None)
            # The chooser renders in an owned tmux used only as a screen; its
            # own --socket names a server that is not running. It lists agents
            # through the owned worker for that socket, which starts no server.
            subprocess.run([*screen, '-f', '/dev/null', 'new-session', '-d', '-x', '160', '-y', '40', '-e',
                            f'XDG_STATE_HOME={state}', '-e', f'PATH={env["PATH"]}',
                            '-e', f'CLAUDE_CONFIG_DIR={env["CLAUDE_CONFIG_DIR"]}',
                            'env', '-u', 'TMUX', '-u', 'TMUX_PANE', str(TUI), '--socket', socket,
                            '--config', str(config)], env=env, check=True, timeout=10)
            capture = lambda: subprocess.check_output([*screen, 'capture-pane', '-p', '-t', '=0:'], env=env,
                                                      text=True)
            wait_for(lambda: 'plain-project' in capture() and 'Codex' in capture(),
                     'chooser did not list the agent outside tmux:\n' + capture())
            wait_for(lambda: 'plain-project / plain-project' in capture(),
                     'history did not list the live agent outside tmux:\n' + capture())
            assert '(exited)' not in capture(), capture()
            subprocess.run([*screen, 'send-keys', '-t', '=0:', 'Down'], env=env, check=True)
            # In no pane, the preview is its chat, saying why.
            wait_for(lambda: f'Runs outside tmux · pid {pid}' in capture(),
                     lambda: 'chooser preview did not describe the agent outside tmux:\n' + capture())
            # R on the agent's row names its conversation through the worker.
            keys = lambda *names: subprocess.run([*screen, 'send-keys', '-t', '=0:', *names], env=env, check=True)
            keys('R')
            wait_for(lambda: 'Rename agent' in capture(), 'rename dialog missing:\n' + capture())
            keys('C-u')
            keys('-l', 'Chooser named')
            keys('Enter')
            wait_for(lambda: named('Chooser named'), 'the chooser rename did not reach the worker')
            # On the agent's own row in the tree, not the dialog that typed it.
            row = lambda: next((line for line in capture().splitlines() if '└ Codex' in line), '')
            wait_for(lambda: 'Chooser named' in row(),
                     lambda: 'the chooser did not show the name on the agent\'s row:\n' + capture())
            keys('R')
            wait_for(lambda: 'Rename agent' in capture() and 'Chooser named█' in capture(),
                     'rename dialog did not start from the name:\n' + capture())
            keys('C-u')
            keys('Enter')
            wait_for(lambda: named(agent['title']), 'an empty chooser name did not restore the title')
            # Started outside tmux, a new agent opens in the configured terminal.
            subprocess.run([*screen, 'send-keys', '-t', '=0:', 'n'], env=env, check=True)
            wait_for(lambda: 'plain-project · new terminal window' in capture(),
                     'new-agent dialog did not target a terminal:\n' + capture())
            subprocess.run([*screen, 'send-keys', '-t', '=0:', 'Enter'], env=env, check=True)
            wait_for(lambda: 'Launch this agent?' in capture(), 'launch review missing:\n' + capture())
            subprocess.run([*screen, 'send-keys', '-t', '=0:', 'Enter'], env=env, check=True)
            record = json.loads(wait_for(lambda: terminal_log.exists() and terminal_log.read_text(),
                                         'chooser launch did not start a terminal:\n' + capture()))
            assert record['cwd'] == str(workdir) and record['tmux'] is None, record
            terminal_log.unlink()
            subprocess.run([*screen, 'send-keys', '-t', '=0:', 'q'], env=env, check=True)
            print('PASS the chooser lists, previews, records, renames, and launches agents outside tmux with no tmux server')

        finally:
            subprocess.run([*screen, 'kill-server'], env=env, capture_output=True, timeout=10)
            stack.close()
            if rpc is not None:
                rpc.close()
            if pid is not None:
                try:
                    os.kill(pid, signal.SIGKILL)
                except ProcessLookupError:
                    pass
            assert not Path(socket).exists(), 'Vendetta started a tmux server'


if __name__ == '__main__':
    main()
