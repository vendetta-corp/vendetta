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
    physical_socket = os.environ['TMUX'].rsplit(',', 2)[0]
    rpc = Rpc(physical_socket, os.environ.copy(), subprocess.DEVNULL, lambda: None, root / 'config.toml')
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
            f'[plugins.host-tmux]\nsocket = {json.dumps(socket)}\n'
            '[master]\nproject = "hub-master"\n'
            '[personal_hub]\nenabled = true\n'
            f'executable = {json.dumps(str(backend))}\nvault = {json.dumps(str(vault))}\n'
        )
        (root / 'bin').mkdir()
        launcher = root / 'bin/omp'
        launcher.write_text('#!/bin/sh\nexec ' + shlex.join([
            sys.executable, str(script), '--agent', str(root), 'master', socket, str(binary)]) + '\n')
        launcher.chmod(0o700)
        env = {**os.environ, 'XDG_STATE_HOME': str(root / 'state'), 'TERM': 'xterm-256color'}
        env['PATH'] = str(root / 'bin') + os.pathsep + env['PATH']
        for key in ('TMUX', 'TMUX_PANE'):
            env.pop(key, None)
        prefix = ['tmux', '-S', socket, '-f', '/dev/null']
        def tmux(*args):
            return subprocess.check_output([*prefix, *args], env=env, text=True, stderr=subprocess.PIPE).strip()
        def public_processes():
            panes = tmux('list-panes', '-a', '-F',
                         '#{pane_id} #{pane_pid} #{pane_current_command}')
            details = [panes]
            for pane in panes.splitlines():
                pid = pane.split()[1]
                for selector in ('-p', '--ppid'):
                    result = subprocess.run(
                        ['ps', selector, pid, '-o', 'pid,ppid,comm,args'],
                        capture_output=True, text=True, check=False)
                    details.append(result.stdout.strip())
            return '\n'.join(details)
        def launch(role, project, window=False):
            command = shlex.join([sys.executable, str(script), '--agent', str(root), role, socket, str(binary)])
            if window:
                tmux('new-window', '-d', '-t', project, '-c', str(root), command)
            else:
                tmux('new-session', '-d', '-s', project, '-c', str(root), command)
            wait_for(lambda: (root / role / 'ready').exists(), f'{role} ready')
        sequence = 0
        control = None
        def call(role):
            nonlocal sequence
            sequence += 1
            directory = root / role
            atomic_json(directory / f'request-{sequence}.json', {'name': 'hub_snapshot', 'arguments': {}})
            response = directory / f'response-{sequence}.json'
            wait_for(response.exists, f'{role} Hub response')
            return json.loads(response.read_text())
        try:
            # Multiple argv bypasses default-shell -c: fish otherwise remains
            # the pane root with sh as its child, correctly failing the guard.
            tmux('new-session', '-d', '-s', 'hub-master', '-c', str(root), '/bin/sh', '-i')
            tmux_mcp.BINARY = binary
            control = Rpc(socket, env, subprocess.DEVNULL, lambda: None, root / 'config.toml')
            control.initialize()
            receipt = control.request('tools/call', {'name': 'create_agent', 'arguments': {
                'provider': 'omp', 'cwd': str(root), 'project': 'hub-master'}})
            assert not receipt.get('isError'), receipt
            placement = receipt['structuredContent']
            assert tmux_mcp.physical_tmux(placement)[-1] == socket
            assert tmux('display-message', '-p', '-t', placement['pane'], '#{session_name}:#{window_index}') == 'hub-master:0'
            wait_for(lambda: (root / 'master/ready').exists(), 'native Master ready')
            agents = control.request('tools/call', {'name': 'list_agents', 'arguments': {}})['structuredContent']['agents']
            assert len(agents) == 1 and agents[0]['server_key'] == placement['server_key'], agents
            assert agents[0]['project'] == 'hub-master', agents
            # The MCP is a real descendant of Master. Its completed ps child is
            # present in the process snapshot but cannot be read from /proc.
            result = call('master')
            assert not result.get('isError'), (result, public_processes())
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
            if control:
                control.close()
            tmux_mcp.cleanup_servers(socket, env)


if __name__ == '__main__':
    if len(sys.argv) > 1 and sys.argv[1] == '--agent':
        agent(Path(sys.argv[2]), sys.argv[3], sys.argv[4], Path(sys.argv[5]))
    else:
        main()
