#!/usr/bin/env python3
"""A machine with no tmux: no program, no server, and no folder for its socket."""
import json
import os
from pathlib import Path
import shutil
import socket as sockets
import subprocess
import tempfile

import owned_worker
from hostless_mcp import BINARY, wait_for


def call(path, method, params=None):
    """One request on a fresh control connection, after its hello."""
    with sockets.socket(sockets.AF_UNIX) as stream:
        stream.settimeout(10)
        stream.connect(str(path))
        lines = stream.makefile('rw')
        for number, (name, arguments) in enumerate((('hello', {'plugin': 'no-tmux', 'protocol': 1}),
                                                    (method, params or {})), 1):
            lines.write(json.dumps({'type': 'request', 'id': number, 'method': name, 'params': arguments}) + '\n')
            lines.flush()
            answer = lines.readline()
            assert answer, f'The worker closed the connection after {name}'
            answer = json.loads(answer)
            assert 'error' not in answer, answer
        return answer['result']


def main():
    assert BINARY.is_file(), f'Build the release binary first: {BINARY}'
    with tempfile.TemporaryDirectory(prefix='muxscope-no-tmux-') as temporary:
        temp = Path(temporary)
        # Only the core: no tmux on the PATH and no host program beside it.
        alone = temp / 'bin'
        alone.mkdir()
        binary = alone / 'muxscope'
        shutil.copy(BINARY, binary)
        (temp / 'state/muxscope').mkdir(parents=True, mode=0o700)
        env = {key: value for key, value in os.environ.items() if key not in ('TMUX', 'TMUX_PANE')}
        env.update(XDG_STATE_HOME=str(temp / 'state'), PATH=str(alone))
        socket = temp / 'never-ran/default'
        config = temp / 'config.toml'
        config.write_text(f'icons = "text"\n[master]\nsocket = {json.dumps(str(socket))}\n')
        control = owned_worker.control_socket(env)
        with owned_worker.worker(binary, socket, config, env, temp / 'worker.log'):
            wait_for(control.exists, 'The worker never served its socket')
            assert 'agents' in call(control, 'list_agents')
            print('PASS the worker answers with tmux absent and its socket folder missing')
            shown = subprocess.run([str(binary), '--socket', str(socket), '--config', str(config), 'snapshot'],
                                   env=env, capture_output=True, text=True, timeout=30)
            assert shown.returncode == 0 and json.loads(shown.stdout) == [], (shown.stdout, shown.stderr)
            print('PASS no host means no panes, not an error')
        assert not socket.parent.exists(), 'Muxscope created tmux\'s socket folder'


if __name__ == '__main__':
    main()
