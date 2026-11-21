#!/usr/bin/env python3
"""Stream a large media copy from a real worker-supervised plugin over a slow,
flaky link, as a phone's player and its kept-copy download read it.

After cargo build --profile itest --locked:
    python3 tests/app_media_link.py
Uses isolated state, loopback ports, and no credentials or network. Pairs a
device, sends an 8 MiB owner photo (the same media URLs serve videos), and
through a throttling relay that can cut connections checks that a reader
paused past a write's wait gets the rest, that a download cut mid-way resumes
by range to the exact bytes, that seeks and the last bytes come exact, that a
burst of concurrent streams is answered rather than dropped, and that several
ranges in one request get the whole copy.
"""
import argparse
import base64
import hashlib
import http.client
import os
from pathlib import Path
import random
import re
import socket
import struct
import subprocess
import tempfile
import threading
import time
import zlib

from app_transport import Client, wait_for
from fixtures.waiting import free_port
from fixtures import build  # noqa: E402

ROOT = Path(__file__).resolve().parents[1]
# Past the 10 s write timeout the app's listener sets before a media response takes over.
PAUSE = 12


def noise_png(side):
    """A real PNG that barely compresses, so its file stays large."""
    def chunk(kind, data):
        return struct.pack('!I', len(data)) + kind + data + struct.pack('!I', zlib.crc32(kind + data))
    rng = random.Random(7)
    rows = b''.join(b'\0' + rng.randbytes(side * 3) for _ in range(side))
    return (b'\x89PNG\r\n\x1a\n' + chunk(b'IHDR', struct.pack('!IIBBBBB', side, side, 8, 2, 0, 0, 0))
            + chunk(b'IDAT', zlib.compress(rows, 1)) + chunk(b'IEND', b''))


class Link:
    """A loopback relay to the plugin's port: at most `rate` bytes a second
    toward the client, and a connection cut once it has carried `cut` bytes."""

    def __init__(self, port, rate):
        self.port, self.rate, self.cut = port, rate, None
        self.listener = socket.create_server(('127.0.0.1', 0))
        self.address = self.listener.getsockname()
        threading.Thread(target=self.accept, daemon=True).start()

    def accept(self):
        while True:
            client, _ = self.listener.accept()
            upstream = socket.create_connection(('127.0.0.1', self.port))
            cut = self.cut
            threading.Thread(target=self.pipe, args=(client, upstream, None, None), daemon=True).start()
            threading.Thread(target=self.pipe, args=(upstream, client, self.rate, cut), daemon=True).start()

    @staticmethod
    def pipe(source, target, rate, cut):
        carried, started = 0, time.monotonic()
        try:
            while True:
                data = source.recv(16 * 1024)
                if not data:
                    break
                if cut is not None and carried + len(data) >= cut:
                    target.sendall(data[:cut - carried])
                    break
                target.sendall(data)
                carried += len(data)
                if rate:
                    ahead = carried / rate - (time.monotonic() - started)
                    if ahead > 0:
                        time.sleep(ahead)
        except OSError:
            pass
        for end in (source, target):
            try:
                end.shutdown(socket.SHUT_RDWR)
            except OSError:
                pass
            end.close()


def read_response(sock, take=None):
    """A response's status, headers, and body (its first `take` bytes)."""
    head = b''
    while b'\r\n\r\n' not in head:
        data = sock.recv(1)
        assert data, f'closed before the head: {head!r}'
        head += data
    lines = head.decode().split('\r\n')
    status = int(lines[0].split()[1])
    headers = {k.lower(): v.strip() for k, v in (line.split(':', 1) for line in lines[1:] if ':' in line)}
    length = int(headers.get('content-length', 0)) if take is None else take
    body = bytearray()
    while len(body) < length:
        data = sock.recv(min(65536, length - len(body)))
        if not data:
            break
        body += data
    return status, headers, bytes(body)


def get(address, url, headers=None, timeout=60):
    stream = http.client.HTTPConnection(*address, timeout=timeout)
    stream.request('GET', url, headers=headers or {})
    response = stream.getresponse()
    try:
        body = response.read()
    except http.client.IncompleteRead as cut:
        body = cut.partial
    stream.close()
    return response.status, dict((k.lower(), v) for k, v in response.getheaders()), body


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--binary', type=Path, default=build.BIN / 'vendetta')
    binary = parser.parse_args().binary.resolve(strict=True)
    plugin = binary.parent / 'vendetta-app'
    assert plugin.is_file(), 'Build vendetta-app beside vendetta'
    with tempfile.TemporaryDirectory(prefix='vendetta-media-link-', dir='/tmp') as temporary:
        root = Path(temporary)
        env = dict(os.environ)
        for variable in ('XDG_STATE_HOME', 'XDG_CONFIG_HOME', 'XDG_CACHE_HOME', 'XDG_DATA_HOME', 'XDG_RUNTIME_DIR'):
            directory = root / variable.lower()
            directory.mkdir(mode=0o700)
            env[variable] = str(directory)
        env.pop('VENDETTA_CONFIG', None)
        port = free_port()
        tmux = root / 'tmux.sock'
        (Path(env['XDG_CONFIG_HOME']) / 'vendetta').mkdir()
        (Path(env['XDG_CONFIG_HOME']) / 'vendetta/config.toml').write_text(
            f'[plugins.host-tmux]\nsocket = "{tmux}"\n'
            f'[plugins.app]\nlisten = "127.0.0.1:{port}"\n'
            f'public_url = "wss://example.invalid:{port}/v1"\n')
        command = [str(binary), '--socket', str(tmux), 'notify']
        log = (root / 'worker.log').open('w')
        worker = subprocess.Popen(command + ['run'], env=env, stdin=subprocess.DEVNULL,
                                  stdout=log, stderr=subprocess.STDOUT)
        try:
            wait_for(lambda: 'app=running' in subprocess.run(
                command + ['status'], env=env, capture_output=True, text=True, timeout=20).stdout,
                'messaging plugin running', timeout=60)
            pairing = subprocess.run([str(plugin), 'pair'], env=env, capture_output=True,
                                     text=True, timeout=20, check=True).stdout
            code = re.search(r'Pairing code: ([A-Z0-9-]+)', pairing).group(1)
            client = Client(port)
            client.send({'type': 'pair', 'code': code, 'device_name': 'Link iPhone'})
            client.until(lambda f: f['type'] == 'paired', 'paired')
            client.until(lambda f: f['type'] == 'snapshot', 'snapshot')

            photo = noise_png(1640)
            assert 7 * 1024 * 1024 < len(photo) <= 8 * 1024 * 1024, len(photo)
            client.send({'type': 'send', 'client_id': 'link-photo', 'topic': None, 'attachments': [
                {'kind': 'photo', 'mime': 'image/png', 'data': base64.b64encode(photo).decode()}]})
            shown = client.until(lambda f: f['type'] == 'message' and f['message'].get('client_id') == 'link-photo',
                                 'the photo message', timeout=60)['message']
            blob = shown['blobs'][0]
            assert blob['size'] == len(photo), blob
            client.send({'type': 'media', 'request': 'link', 'blob': blob['id']})
            url = client.until(lambda f: f['type'] == 'media_result' and f['request'] == 'link', 'media')['url']
            size = len(photo)

            # A player paused mid-stream: it stops reading for longer than a
            # write waits, the connection's 10 s included, then reads on. The
            # response waits for it.
            sock = socket.create_connection(('127.0.0.1', port))
            sock.setsockopt(socket.SOL_SOCKET, socket.SO_RCVBUF, 16 * 1024)
            sock.settimeout(60)
            sock.sendall(f'GET {url} HTTP/1.1\r\nHost: x\r\nRange: bytes=0-\r\n\r\n'.encode())
            status, headers, first = read_response(sock, take=512 * 1024)
            assert status == 206 and headers['content-range'] == f'bytes 0-{size - 1}/{size}', headers
            time.sleep(PAUSE)
            # Read on with room again: a window smaller than loopback's segment
            # would leave the rest to the sender's backed-off zero-window probes.
            sock.setsockopt(socket.SOL_SOCKET, socket.SO_RCVBUF, 4 * 1024 * 1024)
            rest = bytearray()
            while len(first) + len(rest) < size:
                data = sock.recv(65536)
                assert data, f'the paused stream was cut after {len(first) + len(rest)} of {size} bytes'
                rest += data
            sock.close()
            assert first + rest == photo
            print(f'PASS a player paused for {PAUSE} s mid-stream gets the rest of its response')

            # A slow link that drops: each cut download resumes by range from
            # what it has, to the exact bytes.
            link = Link(port, rate=2 * 1024 * 1024)
            link.cut = 3 * 1024 * 1024
            kept, attempts = b'', 0
            while len(kept) < size:
                attempts += 1
                assert attempts <= 5, 'the download never finished'
                status, headers, body = get(link.address, url, {'Range': f'bytes={len(kept)}-'})
                assert status == 206, (status, headers)
                assert headers['content-range'].startswith(f'bytes {len(kept)}-'), headers
                kept += body
            assert kept == photo and attempts > 1, attempts
            print(f'PASS a download cut on a slow link resumes by range to the exact bytes ({attempts} parts)')

            # Seeks: ranges anywhere, the last bytes, a suffix.
            link.cut = None
            rng = random.Random(3)
            for start, end in [(size - 1, size - 1), (0, 1), *[(s, min(size - 1, s + rng.randrange(1, 300_000)))
                                                               for s in (rng.randrange(size) for _ in range(6))]]:
                status, headers, body = get(link.address, url, {'Range': f'bytes={start}-{end}'})
                assert (status, body) == (206, photo[start:end + 1]), (start, end, status)
                assert headers['content-range'] == f'bytes {start}-{end}/{size}', headers
            status, _, body = get(link.address, url, {'Range': 'bytes=-1000'})
            assert (status, body) == (206, photo[-1000:])
            print('PASS seeks, the last byte, and a suffix come exact over the slow link')

            # A burst: several players and downloads at once, more than the
            # old eight streams, each answered with its bytes.
            results = [None] * 20
            def stream(index):
                start = index * 100_000
                results[index] = get(link.address, url, {'Range': f'bytes={start}-{start + 99_999}'})
            threads = [threading.Thread(target=stream, args=(index,)) for index in range(len(results))]
            for thread in threads:
                thread.start()
            for thread in threads:
                thread.join(120)
            for index, result in enumerate(results):
                assert result is not None, index
                start = index * 100_000
                assert (result[0], result[2]) == (206, photo[start:start + 100_000]), (index, result[0])
            print(f'PASS a burst of {len(results)} concurrent streams is answered in full')

            # Several ranges at once: the whole copy, never a refusal.
            status, _, body = get(('127.0.0.1', port), url, {'Range': 'bytes=0-1,10-20'})
            assert (status, hashlib.sha256(body).digest()) == (200, hashlib.sha256(photo).digest()), status
            print('PASS several ranges in one request get the whole copy')
            client.close()
        finally:
            subprocess.run(command + ['stop'], env=env, capture_output=True, timeout=30)
            try:
                worker.wait(30)
            except subprocess.TimeoutExpired:
                worker.kill()
            log.close()


if __name__ == '__main__':
    main()
