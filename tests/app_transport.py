#!/usr/bin/env python3
"""Pair and talk to the native app transport of a real worker-supervised plugin.

After cargo build --release --locked:
    python3 tests/app_transport.py
Uses isolated state, a loopback port, and no credentials, tmux server, or
network. Pairs with the CLI, resumes with the issued token, sends a root
command through the router, catches up on missed events in one batch, checks
that message text never reaches disk, and revokes the device.
"""
import argparse
import base64
import json
import os
from pathlib import Path
import re
import socket
import struct
import subprocess
import tempfile
import time
import zlib

ROOT = Path(__file__).resolve().parents[1]


def wait_for(predicate, description, timeout=20):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        value = predicate()
        if value:
            return value
        time.sleep(.05)
    raise AssertionError(description)


class Client:
    """A minimal RFC 6455 text client."""

    def __init__(self, port):
        self.sock = socket.create_connection(('127.0.0.1', port), timeout=10)
        key = base64.b64encode(os.urandom(16)).decode()
        self.sock.sendall((f'GET /v1 HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nUpgrade: websocket\r\n'
                           f'Connection: Upgrade\r\nSec-WebSocket-Key: {key}\r\n'
                           'Sec-WebSocket-Version: 13\r\n\r\n').encode())
        response = b''
        while b'\r\n\r\n' not in response:
            chunk = self.sock.recv(4096)
            assert chunk, 'handshake closed'
            response += chunk
        head, self.buffer = response.split(b'\r\n\r\n', 1)
        assert head.startswith(b'HTTP/1.1 101'), head
        self.pending = []

    def send(self, value):
        payload = json.dumps(value).encode()
        mask = os.urandom(4)
        header = bytes([0x81])
        if len(payload) < 126:
            header += bytes([0x80 | len(payload)])
        elif len(payload) < 65536:
            header += bytes([0x80 | 126]) + struct.pack('!H', len(payload))
        else:
            header += bytes([0x80 | 127]) + struct.pack('!Q', len(payload))
        masked = bytes(byte ^ mask[index % 4] for index, byte in enumerate(payload))
        self.sock.sendall(header + mask + masked)

    def read_exact(self, size):
        while len(self.buffer) < size:
            chunk = self.sock.recv(65536)
            if not chunk:
                raise EOFError
            self.buffer += chunk
        data, self.buffer = self.buffer[:size], self.buffer[size:]
        return data

    def receive(self):
        """The next frame, with an `events` batch's events one by one, as clients apply them."""
        if not self.pending:
            frame = self.frame()
            self.pending = frame['events'] if frame.get('type') == 'events' else [frame]
        return self.pending.pop(0)

    def frame(self):
        while True:
            first, second = self.read_exact(2)
            opcode = first & 0x0F
            size = second & 0x7F
            if size == 126:
                size = struct.unpack('!H', self.read_exact(2))[0]
            elif size == 127:
                size = struct.unpack('!Q', self.read_exact(8))[0]
            payload = self.read_exact(size)
            if opcode == 0x1:
                return json.loads(payload)
            if opcode == 0x2:
                # A long frame comes deflated (RFC 1951, no header).
                return json.loads(zlib.decompress(payload, -15))
            if opcode == 0x8:
                return {'type': 'closed'}
            if opcode == 0x9:
                self.sock.sendall(bytes([0x8A, 0x80 | len(payload)]) + b'\0\0\0\0' + payload)

    def until(self, predicate, description, timeout=20):
        deadline = time.monotonic() + timeout
        seen = []
        while time.monotonic() < deadline:
            self.sock.settimeout(max(.1, deadline - time.monotonic()))
            try:
                frame = self.receive()
            except TimeoutError:
                break
            seen.append(frame)
            if predicate(frame):
                return frame
            assert frame.get('type') != 'closed', f'closed while waiting for {description}'
        raise AssertionError(f'{description}; received {json.dumps(seen)[:2000]}')

    def close(self):
        self.sock.close()


def free_port():
    with socket.socket() as probe:
        probe.bind(('127.0.0.1', 0))
        return probe.getsockname()[1]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--binary', type=Path, default=ROOT / 'target/release/muxscope')
    binary = parser.parse_args().binary.resolve(strict=True)
    plugin = binary.parent / 'muxscope-messaging'
    assert plugin.is_file(), 'Build muxscope-messaging beside muxscope'
    with tempfile.TemporaryDirectory(prefix='muxscope-app-transport-', dir='/tmp') as temporary:
        root = Path(temporary)
        env = dict(os.environ)
        for variable in ('XDG_STATE_HOME', 'XDG_CONFIG_HOME', 'XDG_CACHE_HOME',
                         'XDG_DATA_HOME', 'XDG_RUNTIME_DIR'):
            directory = root / variable.lower()
            directory.mkdir(mode=0o700)
            env[variable] = str(directory)
        env.pop('MUXSCOPE_CONFIG', None)
        port = free_port()
        (Path(env['XDG_CONFIG_HOME']) / 'muxscope').mkdir()
        tmux = root / 'tmux.sock'
        (Path(env['XDG_CONFIG_HOME']) / 'muxscope/config.toml').write_text(
            f'[master]\nsocket = "{tmux}"\nproject = "smoke-master"\n'
            f'[plugins.messaging.app]\nlisten = "127.0.0.1:{port}"\n'
            f'public_url = "wss://example.invalid:{port}/v1"\n')
        command = [str(binary), '--socket', str(tmux), 'notify']
        log = (root / 'worker.log').open('w')
        worker = subprocess.Popen(command + ['run'], env=env, stdin=subprocess.DEVNULL,
                                  stdout=log, stderr=subprocess.STDOUT)
        try:
            wait_for(lambda: 'messaging=running' in subprocess.run(
                command + ['status'], env=env, capture_output=True, text=True, timeout=20).stdout,
                'messaging plugin running')

            pairing = subprocess.run([str(plugin), 'app', 'pair'], env=env, capture_output=True,
                                     text=True, timeout=20, check=True).stdout
            code = re.search(r'Pairing code: ([A-Z0-9-]+)', pairing).group(1)
            assert f'example.invalid%3A{port}' in pairing or 'example.invalid' in pairing

            client = Client(port)
            client.send({'type': 'hello', 'token': 'guess'})
            assert client.until(lambda f: f['type'] == 'error', 'refusal')['code'] == 'unauthorized'
            client.close()

            client = Client(port)
            client.send({'type': 'pair', 'code': code, 'device_name': 'Smoke iPhone'})
            paired = client.until(lambda f: f['type'] == 'paired', 'paired')
            snapshot = client.until(lambda f: f['type'] == 'snapshot', 'snapshot')
            token = paired['token']
            client.close()

            client = Client(port)
            client.send({'type': 'hello', 'token': token, 'epoch': snapshot['epoch'],
                         'cursor': str(snapshot['seq'])})
            assert client.until(lambda f: f['type'] in ('welcome', 'snapshot'), 'resume')['type'] == 'welcome'
            client.send({'type': 'send', 'client_id': 'smoke-1', 'topic': None, 'text': '/agents'})
            frames = []
            client.until(lambda f: frames.append(f) or f['type'] == 'delivered', 'router consumed the input')
            sent = next(f for f in frames if f['type'] == 'sent')
            assert any(f['type'] == 'delivered' and f['id'] == sent['id'] for f in frames)
            reply = next((f for f in frames if f['type'] == 'message' and f['message']['from'] == 'agent'), None) \
                or client.until(lambda f: f['type'] == 'message' and f['message']['from'] == 'agent', 'router reply')
            assert reply['message'].get('topic') is None
            assert reply['message']['text'].startswith('Live agents'), reply
            sentinel = 'app smoke private sentinel'
            client.send({'type': 'send', 'client_id': 'smoke-2', 'topic': None, 'text': sentinel})
            reply = client.until(lambda f: f['type'] == 'message' and f['message']['from'] == 'agent',
                                 'master notice')
            assert 'No unique Master' in reply['message']['text'], reply
            client.send({'type': 'ping'})
            client.until(lambda f: f['type'] == 'pong', 'pong')

            # Missed events arrive as one batch after the welcome.
            behind = Client(port)
            behind.send({'type': 'hello', 'token': token, 'epoch': snapshot['epoch'],
                         'cursor': str(snapshot['seq'])})
            assert behind.frame()['type'] == 'welcome'
            batch = behind.frame()
            assert batch['type'] == 'events', batch
            assert batch['seq'] >= max(event['seq'] for event in batch['events'])
            texts = [event['message']['text'] for event in batch['events'] if event['type'] == 'message']
            assert any(text.startswith('Live agents') for text in texts), texts
            assert sentinel in texts, texts
            behind.close()

            state = Path(env['XDG_STATE_HOME'])
            for path in state.rglob('*'):
                if path.is_file():
                    assert sentinel.encode() not in path.read_bytes(), f'message text persisted in {path}'
                    assert token.encode() not in path.read_bytes(), f'device token persisted in {path}'

            devices = json.loads(subprocess.run([str(plugin), 'app', 'devices'], env=env,
                                                capture_output=True, text=True, check=True).stdout)
            assert [device['name'] for device in devices] == ['Smoke iPhone'], devices
            subprocess.run([str(plugin), 'app', 'revoke', '--', devices[0]['id']], env=env,
                           capture_output=True, check=True)
            assert client.until(lambda f: f['type'] == 'error', 'revocation')['code'] == 'unauthorized'
            client.close()
            print('app transport smoke passed')
        except BaseException:
            log.flush()
            print((root / 'worker.log').read_text()[-4000:])
            raise
        finally:
            subprocess.run(command + ['stop'], env=env, capture_output=True, timeout=30)
            try:
                worker.wait(timeout=30)
            except subprocess.TimeoutExpired:
                worker.kill()
            log.close()


if __name__ == '__main__':
    main()
