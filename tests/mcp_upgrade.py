#!/usr/bin/env python3
"""Owned stdio upgrade smoke; build release first, then run with --binary PATH.

An initialized server replaces itself with the upgraded binary on the same
stdio connection, after finishing any partly received request. Clients such as
Claude Code do not restart stdio servers. No provider agents, prompts, profile
edits, or HOME/CODEX_HOME overrides.
"""
import argparse
import json
import os
from pathlib import Path
import select
import shutil
import subprocess
import tempfile
import time


class Connection:
    def __init__(self, binary, socket, config, env):
        self.process = subprocess.Popen(
            [str(binary), '--socket', str(socket), '--config', str(config), 'mcp'],
            stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
            env=env,
        )
        self.buffer = bytearray()
        self.sequence = 0

    def send(self, method, params=None, notification=False):
        message = {'jsonrpc': '2.0', 'method': method}
        if params is not None:
            message['params'] = params
        if not notification:
            self.sequence += 1
            message['id'] = self.sequence
        self.process.stdin.write(json.dumps(message).encode() + b'\n')
        self.process.stdin.flush()
        return message.get('id')

    def chunk(self, deadline):
        remaining = deadline - time.monotonic()
        assert remaining > 0, 'Timed out waiting for MCP output/EOF'
        assert select.select([self.process.stdout], [], [], remaining)[0], 'MCP did not respond/close'
        return os.read(self.process.stdout.fileno(), 65536)

    def receive(self, request_id, error=None):
        deadline = time.monotonic() + 5
        while b'\n' not in self.buffer:
            chunk = self.chunk(deadline)
            assert chunk, 'MCP closed before flushing the response'
            self.buffer.extend(chunk)
        line, _, rest = self.buffer.partition(b'\n')
        self.buffer = bytearray(rest)
        response = json.loads(line)
        assert response.get('jsonrpc') == '2.0', response
        assert response.get('id') == request_id, response
        if error is not None:
            assert response.get('error', {}).get('code') == error, response
            return response['error']
        assert 'error' not in response, response
        return response['result']

    def executable(self):
        return os.stat(f'/proc/{self.process.pid}/exe')

    def request(self, method, params=None):
        return self.receive(self.send(method, params))

    def initialize(self):
        result = self.request('initialize', {
            'protocolVersion': '2025-11-25', 'capabilities': {},
            'clientInfo': {'name': 'muxscope-upgrade-test', 'version': '1'},
        })
        assert result['protocolVersion'] == '2025-11-25', result
        assert 'tools' in result['capabilities'], result
        self.send('notifications/initialized', notification=True)
        self.request('ping')  # Barrier: initialization notification was handled.

    def expect_eof(self):
        assert not self.buffer, f'Unexpected queued response: {self.buffer!r}'
        chunk = self.chunk(time.monotonic() + 5)
        assert not chunk, f'Unadmitted frame produced output: {chunk!r}'
        assert self.process.wait(timeout=5) == 0, self.process.stderr.read().decode()

    def close(self):
        if self.process.poll() is None:
            self.process.stdin.close()
            try:
                self.process.wait(timeout=5)
            except subprocess.TimeoutExpired:
                self.process.terminate()
                try:
                    self.process.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    self.process.kill()
                    self.process.wait(timeout=5)
        for stream in (self.process.stdin, self.process.stdout, self.process.stderr):
            stream.close()


def replace(binary, source):
    temporary = binary.with_suffix('.next')
    shutil.copy2(source, temporary)
    temporary.chmod(0o700)
    previous = binary.stat()
    temporary.replace(binary)
    current = binary.stat()
    assert (previous.st_dev, previous.st_ino) != (current.st_dev, current.st_ino)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--binary', type=Path, default=Path(__file__).resolve().parents[1] / 'target/release/muxscope')
    args = parser.parse_args()
    source = args.binary.resolve(strict=True)
    assert source.is_file() and os.access(source, os.X_OK), f'Not executable: {source}'
    with tempfile.TemporaryDirectory(prefix='muxscope-upgrade-') as temporary:
        root = Path(temporary)
        binary = root / 'muxscope'
        shutil.copy2(source, binary)
        binary.chmod(0o700)
        socket = root / 'tmux.sock'
        config = root / 'config.toml'
        config.write_text('')
        env = {**os.environ, 'XDG_STATE_HOME': str(root / 'state')}
        for key in ('TMUX', 'TMUX_PANE'):
            env.pop(key, None)
        tmux = ['tmux', '-S', str(socket)]
        connections = []
        try:
            subprocess.run(tmux + ['-f', '/dev/null', 'new-session', '-d', '-s', 'upgrade', 'sleep 600'],
                           env=env, check=True, capture_output=True, timeout=10)
            # Before initialization nothing can resume: the server exits cleanly.
            early = Connection(binary, socket, config, env)
            connections.append(early)
            replace(binary, source)
            early.expect_eof()
            early.close()
            print('PASS uninitialized connection exits on replacement')

            for label, partial, rest, response_id, code in [
                ('idle', b'', b'', None, None),
                ('partial', b'{"jsonrpc":"2.0","id":50,', b'"method":"ping"}\n', 50, None),
                ('oversized', b' ' * (1024 * 1024 + 1), b'\n', None, -32600),
            ]:
                live = Connection(binary, socket, config, env)
                connections.append(live)
                live.initialize()
                agents = live.request('tools/call', {'name': 'list_agents', 'arguments': {}})
                assert agents['structuredContent']['agents'] == [], agents
                before = live.executable()
                if partial:
                    live.process.stdin.write(partial)
                    live.process.stdin.flush()
                replace(binary, source)
                time.sleep(1.2)  # Cross a polling interval with the request still open.
                if rest:
                    live.process.stdin.write(rest)
                    live.process.stdin.flush()
                    live.receive(response_id, error=code)
                # The same connection and process continue on the replacement.
                deadline = time.monotonic() + 5
                while (live.executable().st_dev, live.executable().st_ino) == (before.st_dev, before.st_ino):
                    assert time.monotonic() < deadline, 'server did not exec the replacement'
                    time.sleep(.05)
                assert live.process.poll() is None
                assert live.request('ping') == {}
                agents = live.request('tools/call', {'name': 'list_agents', 'arguments': {}})
                assert agents['structuredContent']['agents'] == [], agents
                live.process.stdin.close()
                live.expect_eof()
                live.close()
                print(f'PASS {label}: open request answered, same connection resumes on the replacement')

            healthy = Connection(binary, socket, config, env)
            connections.append(healthy)
            healthy.initialize()
            parked = root / 'parked-executable'
            binary.rename(parked)
            try:
                # Cross a full polling interval while the install path is absent.
                time.sleep(1.2)
                assert healthy.request('ping') == {}
            finally:
                parked.rename(binary)
            healthy.process.stdin.write(b'{"jsonrpc":"2.0","id":99,"method":"ping"}')
            healthy.process.stdin.close()
            assert healthy.receive(99) == {}
            healthy.expect_eof()
            healthy.close()
            print('PASS unavailable replacement preserves connection; real EOF dispatches trailing frame')
        finally:
            for connection in connections:
                connection.close()
            subprocess.run(tmux + ['kill-server'], env=env, capture_output=True, timeout=10)


if __name__ == '__main__':
    main()
