#!/usr/bin/env python3
"""Who the owner is, on an owned worker and tmux server: a caller whose terminal
nobody sees (a detached window, `run-shell -b`, a double-forked process) is
refused owner methods and told why, and keeps reads; one in a window a client
shows, or in a popup over it, is the owner; a connection refused in a hidden
window is the owner once its window shows, and stays so once hidden again."""
import json
import os
from pathlib import Path
import shlex
import subprocess
import sys
import tempfile
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
import owned_worker  # noqa: E402
from fixtures import build  # noqa: E402

BINARY = build.BIN / 'vendetta'

# Calls `method` once per line written to `<results>/<name>.in` on one
# connection, each answer to `<name>.N.json`; double-forks itself first with
# `--detach`, leaving its session and terminal.
PROBE = r'''
import json, os, signal, socket, sys, time
detach = sys.argv[1] == "--detach"
if detach:
    sys.argv.pop(1)
    # The pane closes as the first parent exits; its hangup must not reach a
    # child still on the way out of its session, as nohup does.
    signal.signal(signal.SIGHUP, signal.SIG_IGN)
    if os.fork():
        os._exit(0)
    os.setsid()
    if os.fork():
        os._exit(0)
path, results, name = sys.argv[1:4]
connection = socket.socket(socket.AF_UNIX); connection.connect(path)
stream = connection.makefile()
def call(id, method, params):
    connection.sendall((json.dumps({"type": "request", "id": id, "method": method, "params": params}) + "\n").encode())
    while True:
        frame = json.loads(stream.readline())
        if frame.get("id") == id:
            return frame
call(0, "hello", {"plugin": "probe", "protocol": 1})
asked = os.path.join(results, name + ".in")
done = 0
deadline = time.time() + 120
# Outside the tmux server, the background and double-forked probes outlive its
# kill-server; they end with the test's folder.
while time.time() < deadline and os.path.isdir(results):
    lines = open(asked).read().splitlines() if os.path.exists(asked) else []
    for line in lines[done:]:
        method, params = line.split(" ", 1)
        answer = call(done + 1, method, json.loads(params))
        done += 1
        partial = os.path.join(results, f"{name}.{done}.tmp")
        open(partial, "w").write(json.dumps(answer))
        os.rename(partial, os.path.join(results, f"{name}.{done}.json"))
    time.sleep(0.05)
'''


def wait_for(check, message, timeout=20):
    deadline = time.time() + timeout
    while time.time() < deadline:
        value = check()
        if value:
            return value
        time.sleep(0.05)
    raise AssertionError(message() if callable(message) else message)


def main():
    assert BINARY.is_file(), f'Build the test binary first: {BINARY}'
    with tempfile.TemporaryDirectory(prefix='vendetta-owner-') as directory:
        temp = Path(directory)
        state, config_home, runtime = temp / 'state', temp / 'config', temp / 'run'
        for folder in (state, config_home / 'vendetta', runtime):
            folder.mkdir(parents=True)
        runtime.chmod(0o700)
        socket = temp / 'tmux.sock'
        config = config_home / 'vendetta/config.toml'
        config.write_text(owned_worker.tmux_table(socket))
        env = {**os.environ, 'TERM': 'xterm-256color', 'XDG_STATE_HOME': str(state),
               'XDG_CONFIG_HOME': str(config_home), 'XDG_RUNTIME_DIR': str(runtime)}
        env.pop('TMUX', None)
        env.pop('TMUX_PANE', None)
        tmux = ['tmux', '-S', str(socket)]
        results = temp / 'results'
        results.mkdir()
        (temp / 'probe.py').write_text(PROBE)
        subprocess.run([*tmux, '-f', '/dev/null', 'new-session', '-d', '-s', 'home', '-x', '160', '-y', '44'],
                       env=env, check=True)
        client = popup = None
        try:
            with owned_worker.worker(BINARY, socket, config, env, temp / 'worker.log'):
                control = owned_worker.control_socket(env)
                gone = str(temp / 'plain')
                (temp / 'plain').mkdir()
                strict = 'trust_project ' + json.dumps({'folder': gone, 'trusted': False})
                read = 'schedule_snapshot {}'

                def probe(name, *, detach=False):
                    return [sys.executable, str(temp / 'probe.py'), *(['--detach'] if detach else []),
                            str(control), str(results), name]

                def ask(name, line):
                    with open(results / f'{name}.in', 'a') as asked:
                        asked.write(line + '\n')
                    count = len((results / f'{name}.in').read_text().splitlines())
                    answer = results / f'{name}.{count}.json'
                    return json.loads(wait_for(lambda: answer.exists() and answer.read_text(),
                                               f'{name} did not answer {line}'))

                def refused(answer, why):
                    error = answer.get('error') or ''
                    assert 'owner_only' in error and why in error, answer

                def owner(answer):
                    assert answer.get('result') == {'folder': gone, 'trusted': False}, answer

                def window(name, *, detached):
                    command = shlex.join(probe(name))
                    subprocess.run([*tmux, 'new-window', *(['-d'] if detached else []), '-t', 'home:',
                                    '-n', name, command], env=env, check=True)

                # Nobody sees these.
                window('detached', detached=True)
                refused(ask('detached', strict), 'pane no client of yours shows')
                assert 'result' in ask('detached', read), 'A read was refused in a detached window'
                subprocess.run([*tmux, 'run-shell', '-b', shlex.join(probe('background'))], env=env, check=True)
                refused(ask('background', strict), 'has no terminal')
                assert 'result' in ask('background', read), 'A read was refused to run-shell -b'
                subprocess.run([*tmux, 'new-window', '-d', '-t', 'home:', shlex.join(probe('forked', detach=True))],
                               env=env, check=True)
                refused(ask('forked', strict), 'has no terminal')
                print('PASS a detached window, run-shell -b, and a double fork are refused, and say why')

                # A window no client shows, then shown, on the same connection.
                window('hidden', detached=True)
                refused(ask('hidden', strict), 'pane no client of yours shows')
                client = owned_worker.attach(socket, 'home', env)
                refused(ask('hidden', strict), 'pane no client of yours shows')
                subprocess.run([*tmux, 'select-window', '-t', 'home:hidden'], env=env, check=True)
                owner(ask('hidden', strict))
                print('PASS a refused connection is the owner once its window shows')

                # A visible pane, and a popup over the client.
                window('visible', detached=False)
                owner(ask('visible', strict))
                # The grant stays with the connection once its window hides again.
                subprocess.run([*tmux, 'select-window', '-t', 'home:0'], env=env, check=True)
                owner(ask('hidden', strict))
                owner(ask('visible', strict))
                refused(ask('detached', strict), 'pane no client of yours shows')
                # display-popup waits for the popup to close.
                popup = subprocess.Popen([*tmux, 'display-popup', '-c', client.name, '-E',
                                          shlex.join(probe('popup'))], env=env)
                owner(ask('popup', strict))
                print('PASS a pane a client shows and a popup over it are the owner; a grant stays')

                # With the client gone, a popup's server shows nothing.
                client.close()
                client = None
                window('alone', detached=True)
                refused(ask('alone', strict), 'pane no client of yours shows')
                print('PASS a window is no one\'s once its client detaches')
        finally:
            if popup:
                popup.kill()
                popup.wait()
            if client:
                client.close()
            subprocess.run([*tmux, 'kill-server'], env=env, capture_output=True)


if __name__ == '__main__':
    main()
