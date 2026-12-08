#!/usr/bin/env python3
"""Programs reporting OSC 7501 in panes of an owned tmux server, through an owned worker.

- The tmux host pipes each pane's output to itself, and a program no harness knows
  that reports its status is listed as an agent with that state, title, and line.
- A blocked question reads as a question; `clear` and the program's exit end it.
- A pane the owner already pipes keeps its own pipe and is not read.
- Killed, the host's next run replaces the pipes it left; ended, its pipes close.

After cargo build --profile itest --locked:
    python3 tests/program_status.py
"""
import base64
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
SERVER = f'vendetta-program-status-{os.getpid()}'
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


def b64(text):
    return base64.b64encode(text.encode()).decode()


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


def owned_host(worker):
    """The owned worker's tmux host: its binary, run with this test's state."""
    state = f'XDG_STATE_HOME={ENV["XDG_STATE_HOME"]}'.encode()
    for pid in descendants(worker.pid):
        try:
            arguments = Path(f'/proc/{pid}/cmdline').read_bytes().split(b'\0')
            environment = Path(f'/proc/{pid}/environ').read_bytes().split(b'\0')
        except OSError:
            continue
        if arguments[0] == str(BINARY.parent / 'vendetta-terminal-tmux').encode() and state in environment:
            return pid
    return None


def piped(pane):
    return tmux('display-message', '-p', '-t', pane, '#{pane_pipe}') == '1'


with tempfile.TemporaryDirectory(prefix='vt-ps-', dir='/tmp') as temporary:
    temp = Path(temporary)
    ENV.update(XDG_STATE_HOME=str(temp / 'state'), XDG_RUNTIME_DIR=str(temp / 'runtime'))
    (temp / 'runtime').mkdir(mode=0o700)
    # The program: reports each line of its FIFO as OSC 7501, `exit` ends it.
    fifo = temp / 'reports'
    os.mkfifo(fifo)
    pid_file = temp / 'program.pid'
    program = temp / 'program.py'
    program.write_text(f'#!{sys.executable}\n'
                       'import ctypes, os, sys\n'
                       'ctypes.CDLL(None).prctl(15, b"demo-tool", 0, 0, 0)\n'
                       f'open({str(pid_file)!r}, "w").write(str(os.getpid()))\n'
                       'while True:\n'
                       f'    for line in open({str(fifo)!r}):\n'
                       '        line = line.strip()\n'
                       '        if line == "exit":\n'
                       '            sys.exit(0)\n'
                       '        sys.stdout.write(f"\\x1b]7501;{line}\\x1b\\\\")\n'
                       '        sys.stdout.flush()\n')
    program.chmod(0o755)
    owners_log = temp / 'owners-pipe.log'
    tmux('-f', '/dev/null', 'new-session', '-d', '-s', 'programs', '-x', '120', '-y', '30',
         'bash', '--norc', '--noprofile')
    tmux('new-window', '-d', '-t', 'programs', 'bash', '--norc', '--noprofile')
    shell, owned = tmux('list-panes', '-s', '-t', 'programs', '-F', '#{pane_id}').split('\n')
    tmux('pipe-pane', '-O', '-t', owned, f'cat >> {owners_log}')
    socket = tmux('display-message', '-p', '#{socket_path}')
    config = temp / 'worker.toml'
    config.write_text(f'[plugins.terminal-tmux]\nsocket = "{socket}"\n')

    def report(line):
        with open(fifo, 'w') as writer:
            writer.write(line + '\n')

    try:
        with owned_worker.worker(BINARY, socket, config, ENV, temp / 'worker.log') as worker:
            control = owned_worker.Control(ENV)

            def agent(pid):
                return next((listed for listed in control.call('list_agents')['agents']
                             if listed['pid'] == pid), None)

            wait_for(lambda: piped(shell), 'the tmux host did not pipe the shell pane')
            tmux('send-keys', '-t', shell, '-l', f'{program}\n')
            pid = int(wait_for(lambda: pid_file.exists() and pid_file.read_text(), 'the program did not start'))
            report(f'state=working:app=demo:title={b64("Nightly sync")}:msg={b64("Fetching")}:progress=40')
            listed = wait_for(lambda: (agent(pid) or {}).get('state') == 'running' and agent(pid),
                              'the reporting program is not listed as running')
            assert listed['provider'] == 'program', listed
            assert listed['title'] == 'Nightly sync', listed
            assert listed['detail'] == '40% · Fetching', listed
            assert listed['source'] == 'osc7501', listed
            print('PASS a program reporting OSC 7501 is listed with its state, title, and line')

            report(f'id=job:state=blocked:kind=question:app=demo:msg={b64("Overwrite?")}')
            asked = wait_for(lambda: (agent(pid) or {}).get('state') == 'input' and agent(pid),
                             'a blocked question did not show')
            assert asked['question_pending'] and asked['detail'] == 'Overwrite?', asked
            report('state=clear')
            wait_for(lambda: agent(pid) is None, 'a cleared program is still listed')
            print('PASS a blocked question reads as a question, and clear ends it')

            host = wait_for(lambda: owned_host(worker), 'the tmux host is not among the worker\'s descendants')
            killed_at = time.time()
            os.kill(host, signal.SIGKILL)
            wait_for(lambda: owned_host(worker) not in (None, host), 'the tmux host did not come back')
            # tmux keeps the killed host's pipe until the pane writes: the new host replaces it.
            pipes = temp / 'state/vendetta/tmux/program-pipes.json'
            wait_for(lambda: owned_host(worker) and pipes.exists() and shell in pipes.read_text()
                     and pipes.stat().st_mtime > killed_at,
                     'the new host did not take over the pipe the killed one left')
            report('state=working:app=demo')
            wait_for(lambda: agent(pid), 'after a host restart the program is not listed')
            print('PASS a restarted host replaces the pipes the killed one left, and reads on')
            report('exit')
            wait_for(lambda: agent(pid) is None, 'an exited program is still listed')
            print('PASS a program that exits leaves the list')

            tmux('send-keys', '-t', owned, '-l', "printf '\\033]7501;state=working:app=owned\\033\\\\'\n")
            wait_for(lambda: owners_log.exists() and b'app=owned' in owners_log.read_bytes(),
                     "the owner's pipe did not get the pane's output")
            assert piped(owned)
            assert not any(listed['provider'] == 'program'
                           for listed in control.call('list_agents')['agents']), 'the owned pane was read'
            print("PASS a pane the owner pipes keeps its own pipe")

            # The server pipes a new pane itself, from the host's hooks: well
            # before the host would list the panes again on its own.
            split = tmux('split-window', '-d', '-P', '-F', '#{pane_id}', '-t', shell,
                         'bash', '--norc', '--noprofile')
            wait_for(lambda: piped(split), 'the hooks did not pipe a new pane', timeout=5)
            tmux('kill-pane', '-t', split)
            print('PASS a new pane is piped as the server makes it')
            control.close()
        wait_for(lambda: not piped(shell), 'the host left its pipe open after it ended')
        assert not [line for line in tmux('show-hooks', '-g').splitlines() if '[112]' in line], \
            "the host's hooks stayed after it ended"
        assert piped(owned), "the owner's pipe closed with the host"
        print("PASS the host's pipes and hooks close with it")
    finally:
        subprocess.run(['tmux', '-L', SERVER, 'kill-server'], env=ENV, capture_output=True, timeout=5)
