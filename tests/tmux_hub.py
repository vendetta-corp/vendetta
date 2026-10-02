#!/usr/bin/env python3
"""Exercise private Hub authorization from real MCP children in isolated tmux panes."""
import ctypes
import json
import os
from pathlib import Path
import shlex
import signal
import subprocess
import sys
import tempfile
import time

from tmux_mcp import Rpc, atomic_json, process_start
import tmux_mcp


def wait_for(check, description):
    deadline = time.monotonic() + 20
    while time.monotonic() < deadline:
        value = check()
        if value:
            return value
        time.sleep(.05)
    raise AssertionError(f'Timed out: {description}')


def agent(root, role, socket, binary):
    ctypes.CDLL(None).prctl(15, b'omp', 0, 0, 0)
    pid = os.getpid()
    directory = root / role
    directory.mkdir()
    session = directory / 'session.jsonl'
    session.write_text(json.dumps({'type': 'session', 'id': role, 'cwd': str(root)}) + '\n')
    atomic_json(root / 'state/muxscope' / f'{pid}.json', {
        'provider': 'omp', 'pid': pid, 'process_start': process_start(pid),
        'session_id': role, 'session_file': str(session), 'state': 'idle',
        'detail': 'Isolated Hub authorization fixture', 'updated_ms': int(time.time() * 1000),
    })
    tmux_mcp.BINARY = binary
    rpc = Rpc(socket, os.environ.copy(), subprocess.DEVNULL, lambda: None, root / 'config.toml')
    def stop(signum, frame):
        raise SystemExit(0)
    signal.signal(signal.SIGTERM, stop)
    signal.signal(signal.SIGHUP, stop)
    try:
        rpc.initialize()
        (directory / 'ready').touch()
        while True:
            for request in directory.glob('request-*.json'):
                response = directory / request.name.replace('request-', 'response-', 1)
                if response.exists():
                    continue
                args = json.loads(request.read_text())
                atomic_json(response, rpc.request('tools/call', args))
            time.sleep(.02)
    finally:
        rpc.close()


def main():
    binary = Path(sys.argv[1]).resolve() if len(sys.argv) > 1 else tmux_mcp.BINARY
    assert binary.is_file(), f'Build muxscope first: {binary}'
    script = Path(__file__).resolve()
    with tempfile.TemporaryDirectory(prefix='muxscope-hub-auth-') as temporary:
        root = Path(temporary)
        hooks = root / 'state/muxscope'
        hooks.mkdir(parents=True, mode=0o700)
        vault = root / 'vault'
        vault.mkdir()
        socket = str(root / 'tmux.sock')
        backend = root / 'hub-backend'
        backend.write_text(
            f'#!{sys.executable}\nimport json, pathlib, sys\n'
            f'path = pathlib.Path({str(root / "backend-calls")!r})\n'
            'with path.open("a") as log: log.write(sys.argv[-1] + "\\n")\n'
            'json.load(sys.stdin)\n'
            'print(json.dumps({"complete": True, "tasks": [{"id": "private-fixture-task"}]}))\n'
        )
        backend.chmod(0o700)
        (root / 'config.toml').write_text(
            '[messaging]\n'
            f'socket = {json.dumps(socket)}\nmaster_project = "hub-master"\n'
            '[personal_hub]\nenabled = true\n'
            f'executable = {json.dumps(str(backend))}\nvault = {json.dumps(str(vault))}\n'
        )
        env = {**os.environ, 'XDG_STATE_HOME': str(root / 'state'), 'TERM': 'xterm-256color'}
        for key in ('TMUX', 'TMUX_PANE'):
            env.pop(key, None)
        prefix = ['tmux', '-S', socket, '-f', '/dev/null']
        def tmux(*args):
            return subprocess.check_output([*prefix, *args], env=env, text=True, stderr=subprocess.PIPE).strip()
        def launch(role, project, window=False):
            command = shlex.join([sys.executable, str(script), '--agent', str(root), role, socket, str(binary)])
            if window:
                tmux('new-window', '-d', '-t', project, '-c', str(root), command)
            else:
                tmux('new-session', '-d', '-s', project, '-c', str(root), command)
            wait_for(lambda: (root / role / 'ready').exists(), f'{role} ready')
        sequence = 0
        def call(role):
            nonlocal sequence
            sequence += 1
            directory = root / role
            atomic_json(directory / f'request-{sequence}.json', {'name': 'hub_snapshot', 'arguments': {}})
            response = directory / f'response-{sequence}.json'
            wait_for(response.exists, f'{role} Hub response')
            return json.loads(response.read_text())
        try:
            launch('master', 'hub-master')
            # The MCP is a real descendant of Master. Its completed ps child is
            # present in the process snapshot but cannot be read from /proc.
            result = call('master')
            assert not result.get('isError'), result
            payload = json.loads(result['content'][0]['text'])
            assert payload['tasks'] == [{'id': 'private-fixture-task'}], payload
            launch('worker', 'hub-worker')
            denied = call('worker')
            assert denied.get('isError'), denied
            assert 'master process ancestry' in denied['content'][0]['text'].lower(), denied
            launch('duplicate', 'hub-master', window=True)
            ambiguous = call('master')
            assert ambiguous.get('isError'), ambiguous
            assert 'ambiguous' in ambiguous['content'][0]['text'].lower(), ambiguous
            assert (root / 'backend-calls').read_text().splitlines() == ['snapshot']
            print('PASS: Master-child Hub access; worker denied; duplicate Master denied; denied calls never reached backend')
        finally:
            subprocess.run([*prefix, 'kill-server'], env=env, capture_output=True, timeout=10)


if __name__ == '__main__':
    if len(sys.argv) > 1 and sys.argv[1] == '--agent':
        agent(Path(sys.argv[2]), sys.argv[3], sys.argv[4], Path(sys.argv[5]))
    else:
        main()
