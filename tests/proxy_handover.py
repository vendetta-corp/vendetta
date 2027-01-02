#!/usr/bin/env python3
"""Restart handover for the Claude proxy and worker/coordinator relay pipes:

1. Standalone `vendetta-claude-proxy`: an in-flight streaming `/v1/messages`
   request survives a proxy restart (`config_reload`); the old proxy drains
   the in-flight stream to completion while the new proxy takes the listening
   socket FD (inode preserved) and answers new requests immediately.
2. Joined worker + coordinator: a streaming `/v1/messages` relay pipe through
   the worker's mirrored `claude.sock` survives both a worker restart
   (`vendetta notify stop` + `vendetta notify run`) and a coordinator restart
   (graceful `SIGTERM` + fresh coordinator process), with zero dropped bytes
   and new requests continuing to work on the preserved socket.
3. Steady requests through restarts, including a worker whose stop outlasts the
   handover grace after it handed over: the holder's grace starts at its exit.
"""
import base64
import contextlib
import hashlib
import http.server
import json
import os
import select
from pathlib import Path
import signal
import socket
import struct
import subprocess
import sys
import tempfile
import threading
import time

import claude_proxy as proxy
import coordinator as base
import owned_worker
from people import short_runtime
from fixtures import build, waiting  # noqa: E402

BINARY = build.BIN / 'vendetta'
PROXY_BIN = build.BIN / 'vendetta-claude-proxy'
CLAUDE_TOKEN = 'sk-ant-oat01-SYNTHETIC-handover-' + 'h' * 40


class Server(http.server.ThreadingHTTPServer):
    request_queue_size = 64
    daemon_threads = True


gates_lock = threading.Lock()
gates: dict[str, tuple[threading.Event, threading.Event]] = {}


def make_gate(name: str) -> tuple[threading.Event, threading.Event]:
    pair = (threading.Event(), threading.Event())
    with gates_lock:
        gates[name] = pair
    return pair


class GatedStreamingUpstream(proxy.Upstream):
    def do_POST(self):
        body = self.rfile.read(int(self.headers.get('content-length', 0)))
        self.note()
        if 'count_tokens' in self.path:
            return self.reply('application/json', b'{"input_tokens":7}')
        request = json.loads(body or b'{}')
        gate = request.get('gate')
        if not gate:
            return proxy.Upstream.do_POST(self)
        with gates_lock:
            sent_event, release_event = gates[gate]
        message = {
            'id': f'msg_{gate}',
            'type': 'message',
            'role': 'assistant',
            'model': 'claude-sonnet-4-5',
            'stop_sequence': None,
            'usage': {'input_tokens': 100, 'output_tokens': 2},
        }
        self.send_response(200)
        self.send_header('content-type', 'text/event-stream')
        self.send_header('transfer-encoding', 'chunked')
        for name, value in proxy.LIMITS.items():
            self.send_header(name, value)
        self.end_headers()

        def write_chunk(payload: bytes):
            self.wfile.write(f'{len(payload):x}\r\n'.encode() + payload + b'\r\n')
            self.wfile.flush()

        part1 = b''.join([
            proxy.event('message_start', {'type': 'message_start',
                                          'message': {**message, 'content': [], 'stop_reason': None}}),
            proxy.event('content_block_start', {'type': 'content_block_start', 'index': 0,
                                                'content_block': {'type': 'text', 'text': ''}}),
            proxy.event('content_block_delta', {'type': 'content_block_delta', 'index': 0,
                                                'delta': {'type': 'text_delta', 'text': f'BEFORE:{gate}:'}}),
        ])
        write_chunk(part1)
        sent_event.set()
        assert release_event.wait(timeout=30), f'gate {gate} timed out waiting for release'
        part2 = b''.join([
            proxy.event('content_block_delta', {'type': 'content_block_delta', 'index': 0,
                                                'delta': {'type': 'text_delta', 'text': f'AFTER:{gate}'}}),
            proxy.event('content_block_stop', {'type': 'content_block_stop', 'index': 0}),
            proxy.event('message_delta', {'type': 'message_delta', 'delta': {'stop_reason': 'end_turn'},
                                          'usage': {'output_tokens': 20}}),
            proxy.event('message_stop', {'type': 'message_stop'}),
        ])
        write_chunk(part2)
        self.wfile.write(b'0\r\n\r\n')
        self.wfile.flush()


def decode_chunked_sse(raw_response: bytes) -> str:
    head, _, body = raw_response.partition(b'\r\n\r\n')
    assert head.startswith(b'HTTP/1.1 200 '), head[:120]
    lower_head = head.lower()
    if b'transfer-encoding: chunked' not in lower_head:
        return body.decode('utf-8', errors='replace')
    out = bytearray()
    pos = 0
    while pos < len(body):
        line_end = body.find(b'\r\n', pos)
        assert line_end != -1, f'malformed chunk size at {pos}: {body[pos:pos + 64]!r}'
        size_line = body[pos:line_end].split(b';', 1)[0].strip()
        size = int(size_line, 16)
        pos = line_end + 2
        if size == 0:
            break
        assert pos + size <= len(body), f'truncated chunk {size} at {pos}'
        out.extend(body[pos:pos + size])
        assert body[pos + size:pos + size + 2] == b'\r\n', 'missing CRLF after chunk'
        pos += size + 2
    return bytes(out).decode('utf-8', errors='replace')


def open_gated_stream(sock_path: Path, gate: str):
    sent, release = make_gate(gate)
    body = json.dumps({
        'model': 'claude-sonnet-4-5',
        'max_tokens': 16,
        'stream': True,
        'gate': gate,
        'messages': [{'role': 'user', 'content': 'hi'}],
    }).encode()
    conn = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    conn.settimeout(30)
    conn.connect(str(sock_path))
    req = (
        f'POST /v1/messages HTTP/1.1\r\n'
        f'Host: api.anthropic.com\r\n'
        f'Content-Type: application/json\r\n'
        f'Content-Length: {len(body)}\r\n'
        f'Connection: close\r\n\r\n'
    ).encode() + body
    conn.sendall(req)

    buf = bytearray()
    assert sent.wait(timeout=15), f'upstream never reached gate {gate}'
    marker = f'BEFORE:{gate}:'.encode()
    while marker not in buf:
        chunk = conn.recv(4096)
        assert chunk, f'stream closed before {marker!r}; received={bytes(buf)!r}'
        buf.extend(chunk)
    return conn, buf, release


def chunked_complete(raw: bytes) -> bool:
    head, sep, body = raw.partition(b'\r\n\r\n')
    if not sep or b'transfer-encoding: chunked' not in head.lower():
        return False
    pos = 0
    while pos < len(body):
        line_end = body.find(b'\r\n', pos)
        if line_end == -1:
            return False
        size_line = body[pos:line_end].split(b';', 1)[0].strip()
        size = int(size_line, 16)
        pos = line_end + 2
        if size == 0:
            return body[pos:pos + 2] == b'\r\n'
        if pos + size + 2 > len(body):
            return False
        pos += size + 2
    return False


def finish_gated_stream(conn: socket.socket, buf: bytearray, gate: str, release: threading.Event):
    release.set()
    while not chunked_complete(bytes(buf)):
        chunk = conn.recv(4096)
        if not chunk:
            break
        buf.extend(chunk)
    conn.close()
    text = decode_chunked_sse(bytes(buf))
    assert f'BEFORE:{gate}:' in text, text
    assert f'AFTER:{gate}' in text, text
    assert 'message_stop' in text, text


def count_tokens(sock_path: Path) -> int:
    code, body = proxy.call(
        sock_path,
        'POST',
        '/v1/messages/count_tokens?beta=true',
        b'{}',
        {'authorization': 'Bearer ssh-placeholder', 'content-type': 'application/json'},
    )
    assert body, code
    return code


def accepting(pid: int) -> bool:
    """Whether proxy `pid` has a socket's accept thread (`proxy TARGET SOCKET`)."""
    try:
        tasks = list(Path(f'/proc/{pid}/task').iterdir())
    except FileNotFoundError:
        return False
    names = []
    for task in tasks:
        with contextlib.suppress(OSError):
            names.append((task / 'comm').read_text().strip())
    return any(name.startswith('proxy ') and name != 'proxy conn' for name in names)


def proxy_pids_of(parent_pid: int) -> list[int]:
    pids = []
    for entry in os.listdir('/proc'):
        if not entry.isdigit():
            continue
        pid = int(entry)
        try:
            stat_text = Path(f'/proc/{pid}/stat').read_text()
            rparen = stat_text.rfind(')')
            ppid = int(stat_text[rparen + 2:].split()[1])
            if ppid != parent_pid:
                continue
            cmdline = Path(f'/proc/{pid}/cmdline').read_bytes().replace(b'\x00', b' ').decode()
        except OSError:
            continue
        if 'vendetta-claude-proxy' in cmdline:
            pids.append(pid)
    return sorted(pids)


def test_proxy_restart_handover(temp: Path, upstream: Server, no_refresh: Path):
    root = temp / 'standalone'
    repo = root / 'repo'
    repo.mkdir(parents=True)
    owned_worker.git_repo(repo)
    state = root / 'state'
    runtime = short_runtime('vph-')
    creds = root / '.credentials.json'
    proxy.credentials(creds, CLAUDE_TOKEN, int(time.time() * 1000) + 8 * 3600 * 1000)
    tmux_socket = str(root / 'tmux.sock')
    config = root / 'config.toml'

    def write_cfg(codex_bin: str):
        config.write_text(
            owned_worker.tmux_table(tmux_socket)
            + f'''
[sandboxes]
prefix = "vendetta-test-handover-"

[plugins.claude-proxy]
credentials = "{creds}"
claude = "{no_refresh}"
upstream = "http://127.0.0.1:{upstream.server_address[1]}"
codex_auth = "{root / 'no-codex.json'}"
codex = "{codex_bin}"
agy_auth = "{root / 'no-agy'}"
agy = "/bin/false"
'''
        )

    write_cfg('/bin/false')
    env = {k: v for k, v in os.environ.items() if not k.startswith(('CLAUDE', 'ANTHROPIC', 'TMUX'))}
    env.update(
        XDG_STATE_HOME=str(state),
        XDG_RUNTIME_DIR=str(runtime),
        VENDETTA_CONFIG=str(config),
        DISABLE_AUTOUPDATER='1',
        VENDETTA_TEST_PROXY_RESYNC_MS='300',
        VENDETTA_TEST_HANDOVER_MS='5000',
    )
    owned_worker.sandbox_projects(env, {'fixture': repo})
    sock_path = state / 'vendetta/sandboxes/fixture/claude/claude.sock'
    log = root / 'worker.log'
    subprocess.run(
        ['tmux', '-f', '/dev/null', '-S', tmux_socket, 'new-session', '-d', '-s', 'ph', '-c', str(repo)],
        env=env,
        check=True,
    )
    try:
        with owned_worker.worker(BINARY, tmux_socket, config, env, log) as worker_proc:
            waiting.wait(sock_path.exists, lambda: f'No proxy socket:\n{log.read_text()[-3000:]}', 30)
            old_pids = waiting.wait(lambda: proxy_pids_of(worker_proc.pid), 'proxy pid not found', 15)
            old_pid = old_pids[0]
            orig_ino = sock_path.stat().st_ino
            assert count_tokens(sock_path) == 200

            conn, buf, release = open_gated_stream(sock_path, 'proxy-restart')
            write_cfg('/bin/true')
            control = owned_worker.Control(env, 'handover-proxy')
            control.call('config_reload', {})

            new_pids = waiting.wait(
                lambda: [p for p in proxy_pids_of(worker_proc.pid) if p != old_pid],
                lambda: f'new claude-proxy did not start:\n{log.read_text()[-3000:]}',
                20,
            )
            new_pid = new_pids[0]
            assert sock_path.stat().st_ino == orig_ino, 'socket inode changed across proxy restart'
            # Verify the new proxy accepts new requests even while the old proxy drains our open stream.
            assert count_tokens(sock_path) == 200
            assert Path(f'/proc/{old_pid}').exists(), 'old proxy exited before stream finished draining'
            finish_gated_stream(conn, buf, 'proxy-restart', release)
            waiting.wait(lambda: not Path(f'/proc/{old_pid}').exists(), 'old proxy never exited after drain', 15)
            assert new_pid in proxy_pids_of(worker_proc.pid)
            print('PASS standalone claude-proxy handover keeps streaming request alive across restart')
    finally:
        subprocess.run(['tmux', '-S', tmux_socket, 'kill-server'], env=env, capture_output=True)
        subprocess.run(['rm', '-rf', str(runtime)], capture_output=True)


def test_relay_pipe_handover(temp: Path, upstream: Server, no_refresh: Path):
    environ = {k: v for k, v in os.environ.items() if not k.startswith(('CLAUDE', 'ANTHROPIC', 'TMUX', 'GIT_'))}
    timers = {
        'VENDETTA_TEST_COORDINATOR_POLL_MS': '200',
        'VENDETTA_TEST_CLAUDE_SOURCES_MS': '200',
        'VENDETTA_TEST_HANDOVER_MS': '8000',
        'VENDETTA_TEST_PIPE_TTL_MS': '20000',
        # Nothing is granted until a TTL after the coordinator starts.
        'VENDETTA_TEST_LEASE_TTL_MS': '10000',
    }

    def environment(name: str):
        env = {
            **environ,
            **timers,
            'XDG_STATE_HOME': str(temp / name / 'state'),
            'XDG_CONFIG_HOME': str(temp / name / 'config'),
            'DISABLE_AUTOUPDATER': '1',
        }
        (temp / name / 'config/vendetta').mkdir(parents=True, exist_ok=True)
        return env

    login = temp / 'coord/claude/.credentials.json'
    login.parent.mkdir(parents=True)
    proxy.credentials(login, CLAUDE_TOKEN, int(time.time() * 1000) + 8 * 3600 * 1000)
    coord_env = environment('coord')
    coord_env['HOME'] = str(temp / 'coord/home')
    (temp / 'coord/home').mkdir()
    port = waiting.free_port()
    url = f'http://127.0.0.1:{port}'
    (temp / 'coord/config/vendetta/coordinator.toml').write_text(f'''[coordinator]
listen = "127.0.0.1:{port}"
''')
    lends = f'''
[plugins.shared-logins]
credentials = "{login}"
claude = "{no_refresh}"
upstream = "http://127.0.0.1:{upstream.server_address[1]}"
'''

    coord_log = temp / 'coord.log'

    def start_coordinator():
        log_f = open(coord_log, 'ab')
        proc = subprocess.Popen([str(BINARY), 'coordinator', 'run'], env=owned_worker.guarded(coord_env), stdout=log_f, stderr=log_f)
        log_f.close()
        waiting.wait(
            lambda: 'Coordinator running' in coord_log.read_text().split('Coordinator: stopping')[-1],
            lambda: f'coordinator failed to start:\n{coord_log.read_text()[-3000:]}',
            30,
        )
        return proc

    def stop_coordinator(proc: subprocess.Popen):
        if proc.poll() is None:
            proc.terminate()
            proc.wait(timeout=30)

    coord_proc = start_coordinator()
    # The computer that lends the fleet its login.
    holding = contextlib.ExitStack()
    holder_env = {**environment('holder'), 'HOME': coord_env['HOME']}
    holder_env['XDG_RUNTIME_DIR'] = str(short_runtime('vhd-'))
    holding.callback(subprocess.run, ['rm', '-rf', holder_env['XDG_RUNTIME_DIR']])
    lender, _ = holding.enter_context(
        owned_worker.holder(BINARY, temp / 'holder', coord_env, url, lends, holder_env))
    waiting.wait(lambda: lender.call('coordinator_status').get('proxies', {}).get('claude'),
                 lambda: 'the holder was not granted the shared logins'
                 + owned_worker.logs(coord_log, temp / 'holder/worker.log'), 30)

    env = environment('worker')
    runtime = short_runtime('vrh-')
    env['XDG_RUNTIME_DIR'] = str(runtime)
    tmux = str(temp / 'worker/tmux.sock')
    config = temp / 'worker/worker.toml'
    env['VENDETTA_CONFIG'] = str(config)
    config.write_text(owned_worker.tmux_table(tmux) + owned_worker.NO_RESERVE)
    worker_log = temp / 'worker.log'
    sock_path = temp / 'worker/state/vendetta/coordinator/proxies/claude.sock'

    worker_stack = None
    try:
        subprocess.run(
            ['tmux', '-f', '/dev/null', '-S', tmux, 'new-session', '-d', '-s', 'main'],
            env=env,
            check=True,
        )
        worker_stack = contextlib.ExitStack()
        worker_proc = worker_stack.enter_context(
            owned_worker.worker(BINARY, tmux, config, env, worker_log)
        )
        control = owned_worker.Control(env, 'handover-worker')
        invited = subprocess.run([str(BINARY), 'coordinator', 'invite'], env=coord_env,
                                 capture_output=True, text=True, check=True, timeout=30)
        base.cli(env, config, 'coordinator', 'join', url, invited.stdout.strip(), '--name', 'w')
        waiting.wait(lambda: control.call('coordinator_status')['state'] == 'linked', 'worker did not link', 30)
        waiting.wait(lambda: sock_path.exists() and count_tokens(sock_path) == 200,
                     lambda: f'claude.sock not ready:\n{worker_log.read_text()[-2000:]}', 30)
        orig_ino = sock_path.stat().st_ino

        # 1) Worker restart with a live streaming relay pipe in flight.
        conn1, buf1, rel1 = open_gated_stream(sock_path, 'worker-restart')
        old_worker_pid = worker_proc.pid
        worker_stack.close()
        worker_stack = contextlib.ExitStack()
        worker_proc = worker_stack.enter_context(
            owned_worker.worker(BINARY, tmux, config, env, worker_log)
        )
        control = owned_worker.Control(env, 'handover-worker')
        assert worker_proc.pid != old_worker_pid
        waiting.wait(lambda: control.call('coordinator_status')['state'] == 'linked',
                     'restarted worker did not re-link', 30)
        assert sock_path.stat().st_ino == orig_ino, 'worker claude.sock inode changed across restart'
        assert count_tokens(sock_path) == 200
        finish_gated_stream(conn1, buf1, 'worker-restart', rel1)
        print('PASS relay pipe and claude.sock survive worker restart without cutting the stream')

        # 2) Coordinator restart with a live streaming relay pipe in flight.
        conn2, buf2, rel2 = open_gated_stream(sock_path, 'coord-restart')
        old_coord_pid = coord_proc.pid
        stop_coordinator(coord_proc)
        coord_proc = start_coordinator()
        assert coord_proc.pid != old_coord_pid
        waiting.wait(lambda: control.call('coordinator_status')['state'] == 'linked',
                     'worker did not re-link after coordinator restart', 30)
        assert count_tokens(sock_path) == 200
        finish_gated_stream(conn2, buf2, 'coord-restart', rel2)
        print('PASS relay pipe survives coordinator restart without cutting the stream')

        # 3) Mixed LINK_PROTOCOL 6 worker -> real v7 coordinator: no `protocol` in Welcome, plain pipe.
        v6_env = environment('worker6')
        v6_cfg = temp / 'worker6/worker.toml'
        v6_cfg.write_text(owned_worker.tmux_table(str(temp / 'worker6/tmux.sock')))
        inv6 = subprocess.run([str(BINARY), 'coordinator', 'invite'], env=coord_env,
                              capture_output=True, text=True, check=True, timeout=30)
        base.cli(v6_env, v6_cfg, 'coordinator', 'join', url, inv6.stdout.strip(), '--name', 'v6')
        enr6 = json.loads((Path(v6_env['XDG_STATE_HOME']) / 'vendetta/coordinator/enrollment.json').read_text())
        w6_conn, w6_buf = ws_connect('127.0.0.1', port)
        try:
            ws_send(w6_conn, json.dumps({
                'hello': {
                    'worker_id': enr6['worker_id'],
                    'token': enr6['token'],
                    'protocol': 6,
                    'version': '0.6.0',
                    'build': 'v6',
                }
            }), masked=True)
            welcome6 = ws_recv(w6_conn, w6_buf)
            assert 'welcome' in welcome6, welcome6
            assert 'protocol' not in welcome6['welcome'], f'v6 Welcome leaked protocol: {welcome6}'

            v6_reply = bytearray()
            heard = []
            next_s = 1
            pipe_s = None
            sent_req = False
            # As a real worker: it connects once told which sockets to serve.
            told = False
            deadline = time.monotonic() + 20
            while time.monotonic() < deadline:
                if told and pipe_s is None:
                    pipe_s = next_s
                    next_s += 2
                    ws_send(w6_conn, json.dumps({
                        'connect': {'s': pipe_s, 'target': 'host', 'socket': 'claude.sock'}
                    }), masked=True)
                if pipe_s is not None and not sent_req:
                    req = (b'POST /v1/messages/count_tokens?beta=true HTTP/1.1\r\n'
                           b'Host: api.anthropic.com\r\nContent-Type: application/json\r\n'
                           b'Content-Length: 2\r\n\r\n{}')
                    ws_send(w6_conn, json.dumps({
                        'pipe': {'data': {'s': pipe_s, 'data': base64.b64encode(req).decode()}}
                    }), masked=True)
                    sent_req = True
                msg = ws_recv(w6_conn, w6_buf, timeout=15)
                heard.append(f'{time.monotonic() - deadline + 20:.1f} {json.dumps(msg)[:200]}')
                if 'resume_pipe' in msg or 'resumed_pipe' in msg:
                    raise AssertionError(f'unexpected v7 line to v6 worker: {msg}')
                if 'ping' in msg:
                    ws_send(w6_conn, json.dumps({'pong': None}), masked=True)
                elif 'proxy_folders' in msg:
                    told = True
                elif 'open' in msg:
                    pass
                elif 'frame' in msg:
                    f = msg['frame']['frame']
                    if f.get('type') == 'request':
                        fid, meth = f['id'], f['method']
                        res = {'version': 1} if meth == 'hello' else {
                            'targets': [{
                                'id': 'host', 'kind': 'host', 'instance': None, 'sandbox': None,
                                'dir': str(temp / 'worker6/p'), 'inside': str(temp / 'worker6/p'),
                                'claude': True, 'codex': False, 'agy': False,
                            }]
                        }
                        ws_send(w6_conn, json.dumps({
                            'frame': {'c': msg['frame']['c'],
                                      'frame': {'type': 'response', 'id': fid, 'result': res}}
                        }), masked=True)
                elif 'pipe' in msg:
                    p = msg['pipe']
                    if 'data' in p and p['data'].get('s') == pipe_s:
                        v6_reply.extend(base64.b64decode(p['data']['data']))
                        if b'{"input_tokens":7}' in v6_reply:
                            break
                    elif any(end in p and p[end].get('s') == pipe_s for end in ('shut', 'eof')):
                        # The holder has no socket for this worker yet: ask again.
                        time.sleep(0.2)
                        pipe_s = None
                        sent_req = False
            assert b'HTTP/1.1 200 OK' in v6_reply and b'{"input_tokens":7}' in v6_reply, v6_reply
            print('PASS mixed 6/7: old protocol-6 worker links to v7 coordinator and reaches claude.sock')
        finally:
            w6_conn.close()
    except Exception:
        print('--- coord.log ---\n' + (coord_log.read_text(errors='replace')[-4000:] if coord_log.exists() else ''), file=sys.stderr)
        print('--- worker.log ---\n' + (worker_log.read_text(errors='replace')[-4000:] if worker_log.exists() else ''), file=sys.stderr)
        print(owned_worker.logs(temp / 'holder/worker.log'), file=sys.stderr)
        print('--- the protocol 6 stand-in heard\n' + '\n'.join(locals().get('heard', [])[-40:]), file=sys.stderr)
        raise
    finally:
        if worker_stack is not None:
            worker_stack.close()
        holding.close()
        stop_coordinator(coord_proc)
        subprocess.run(['tmux', '-S', tmux, 'kill-server'], env=env, capture_output=True)
        subprocess.run(['rm', '-rf', str(runtime)], capture_output=True)


def ws_connect(host: str, port: int) -> tuple[socket.socket, bytearray]:
    conn = socket.create_connection((host, port), timeout=15)
    key = base64.b64encode(os.urandom(16)).decode()
    conn.sendall((
        f'GET /v1/worker HTTP/1.1\r\nHost: {host}:{port}\r\nUpgrade: websocket\r\n'
        f'Connection: Upgrade\r\nSec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n\r\n'
    ).encode())
    head = bytearray()
    while b'\r\n\r\n' not in head:
        chunk = conn.recv(4096)
        assert chunk, bytes(head)
        head.extend(chunk)
    raw = bytes(head)
    hdr, rest = raw.split(b'\r\n\r\n', 1)
    assert hdr.startswith(b'HTTP/1.1 101'), hdr
    return conn, bytearray(rest)


def ws_accept(conn: socket.socket) -> bytearray:
    head = bytearray()
    while b'\r\n\r\n' not in head:
        chunk = conn.recv(4096)
        assert chunk, 'EOF in websocket handshake'
        head.extend(chunk)
    hdr, rest = bytes(head).split(b'\r\n\r\n', 1)
    ws_key = None
    for line in hdr.decode('latin1').split('\r\n')[1:]:
        if ':' in line:
            k, v = line.split(':', 1)
            if k.strip().lower() == 'sec-websocket-key':
                ws_key = v.strip()
    assert ws_key, hdr
    accept = base64.b64encode(
        hashlib.sha1((ws_key + '258EAFA5-E914-47DA-95CA-C5AB0DC85B11').encode()).digest()
    ).decode()
    conn.sendall((
        'HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\n'
        f'Connection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n'
    ).encode())
    return bytearray(rest)


def ws_send(conn: socket.socket, text: str, masked: bool = False):
    payload = text.encode()
    n = len(payload)
    mask_bit = 0x80 if masked else 0
    if n < 126:
        frame = bytearray([0x81, mask_bit | n])
    elif n < 65536:
        frame = bytearray([0x81, mask_bit | 126]) + struct.pack('!H', n)
    else:
        frame = bytearray([0x81, mask_bit | 127]) + struct.pack('!Q', n)
    if masked:
        mask = os.urandom(4)
        frame.extend(mask)
        frame.extend(bytes(b ^ mask[i % 4] for i, b in enumerate(payload)))
    else:
        frame.extend(payload)
    conn.sendall(bytes(frame))


def ws_recv(conn: socket.socket, buf: bytearray, timeout: float = 15) -> dict:
    conn.settimeout(timeout)

    def read_exact(count: int) -> bytes:
        while len(buf) < count:
            chunk = conn.recv(65536)
            assert chunk, 'WebSocket closed unexpectedly'
            buf.extend(chunk)
        taken = bytes(buf[:count])
        del buf[:count]
        return taken

    while True:
        b0, b1 = read_exact(2)
        opcode = b0 & 0x0f
        masked = (b1 & 0x80) != 0
        length = b1 & 0x7f
        if length == 126:
            length = struct.unpack('!H', read_exact(2))[0]
        elif length == 127:
            length = struct.unpack('!Q', read_exact(8))[0]
        mask = read_exact(4) if masked else b''
        data = bytearray(read_exact(length))
        if masked:
            for i in range(length):
                data[i] ^= mask[i % 4]
        if opcode == 0x8:
            raise EOFError('WebSocket close frame')
        if opcode == 0x9:
            # Pong back if needed; text control frames use opcode 0x1.
            continue
        if opcode == 0x1:
            return json.loads(bytes(data).decode())


def test_v7_worker_to_v6_coordinator(temp: Path):
    seen_protocols: list[int] = []
    seen_connects: list[dict] = []
    worker_id = '0123456789abcdef'
    token = 'v6-secret-token'
    stop = threading.Event()
    srv = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    srv.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    srv.bind(('127.0.0.1', 0))
    srv.listen(16)
    port = srv.getsockname()[1]

    def handle_ws(conn: socket.socket):
        with conn:
            buf = ws_accept(conn)
            first = ws_recv(conn, buf)
            if 'hello' not in first:
                return
            hello = first['hello']
            proto = hello['protocol']
            seen_protocols.append(proto)
            if proto != 6:
                ws_send(conn, json.dumps({
                    'refused': {'error': f'This coordinator speaks link protocol 6, not {proto}'}
                }))
                return
            ws_send(conn, json.dumps({
                'welcome': {
                    'worker_id': worker_id,
                    'build': {'version': '0.6.0', 'build': 'v6'},
                    'master': None,
                    'proxies': {'claude': True, 'git': []},
                }
            }))
            ws_send(conn, json.dumps({
                'proxy_folders': {'folders': [{'target': 'host', 'sockets': ['claude.sock']}]}
            }))
            while not stop.is_set():
                try:
                    msg = ws_recv(conn, buf, timeout=0.5)
                except socket.timeout:
                    continue
                except (EOFError, OSError):
                    return
                if 'ping' in msg:
                    ws_send(conn, json.dumps({'pong': None}))
                elif 'connect' in msg:
                    seen_connects.append(msg['connect'])
                    assert 'id' not in msg['connect'], f'v6 peer got id field: {msg}'
                    s = msg['connect']['s']
                    # Read client's HTTP request payload, then answer 200.
                    while not stop.is_set():
                        inner = ws_recv(conn, buf, timeout=5)
                        if 'pipe' in inner and 'data' in inner['pipe'] and inner['pipe']['data'].get('s') == s:
                            body = b'{"input_tokens":7}'
                            resp = (
                                b'HTTP/1.1 200 OK\r\ncontent-type: application/json\r\n'
                                + f'content-length: {len(body)}\r\nconnection: close\r\n\r\n'.encode()
                                + body
                            )
                            ws_send(conn, json.dumps({
                                'pipe': {'data': {'s': s, 'data': base64.b64encode(resp).decode()}}
                            }))
                            ws_send(conn, json.dumps({'pipe': {'eof': {'s': s}}}))
                            break
                elif 'resume_pipe' in msg:
                    raise AssertionError(f'v7 worker sent resume_pipe to v6 coordinator: {msg}')

    def serve_loop():
        srv.settimeout(0.2)
        while not stop.is_set():
            try:
                conn, _ = srv.accept()
            except socket.timeout:
                continue
            except OSError:
                return
            threading.Thread(target=handle_ws, args=(conn,), daemon=True).start()

    threading.Thread(target=serve_loop, daemon=True).start()
    root = temp / 'v6'
    state = root / 's'
    config_dir = root / 'config/vendetta'
    config_dir.mkdir(parents=True)
    runtime = short_runtime('v6c-')
    tmux = str(root / 'tmux.sock')
    config = root / 'worker.toml'
    config.write_text(owned_worker.tmux_table(tmux) + owned_worker.NO_RESERVE)
    env = {k: v for k, v in os.environ.items() if not k.startswith(('CLAUDE', 'ANTHROPIC', 'TMUX', 'GIT_'))}
    env.update(
        XDG_STATE_HOME=str(state),
        XDG_CONFIG_HOME=str(root / 'config'),
        XDG_RUNTIME_DIR=str(runtime),
        VENDETTA_CONFIG=str(config),
        DISABLE_AUTOUPDATER='1',
        VENDETTA_TEST_COORDINATOR_POLL_MS='200',
        VENDETTA_TEST_CLAUDE_SOURCES_MS='200',
    )
    enr_dir = state / 'vendetta/coordinator'
    enr_dir.mkdir(parents=True)
    (enr_dir / 'enrollment.json').write_text(json.dumps({
        'worker_id': worker_id,
        'token': token,
    }))
    config.write_text(owned_worker.tmux_table(tmux) + f'\n[coordinator]\nurl = "http://127.0.0.1:{port}"\n')
    log = root / 'worker.log'
    try:
        subprocess.run(['tmux', '-f', '/dev/null', '-S', tmux, 'new-session', '-d', '-s', 'v6'],
                       env=env, check=True)
        with owned_worker.worker(BINARY, tmux, config, env, log):
            control = owned_worker.Control(env, 'v6-coord-test')
            waiting.wait(lambda: control.call('coordinator_status')['state'] == 'linked',
                         lambda: f'worker did not downgrade/link to v6 coordinator:\n{log.read_text()[-2000:]}',
                         20)
            sock_path = state / 'vendetta/coordinator/proxies/claude.sock'
            waiting.wait(lambda: sock_path.exists() and count_tokens(sock_path) == 200,
                         'v7 worker did not relay through v6 coordinator', 20)
            # From its own protocol down, one at a time, to the coordinator's.
            newest = seen_protocols[0]
            assert newest > 6 and seen_protocols[:newest - 5] == list(range(newest, 5, -1)), seen_protocols
            assert seen_connects, 'no plain connect seen on v6 coordinator'
            print('PASS mixed 6/7: v7 worker falls back cleanly to old v6 coordinator without resuming fields')
    finally:
        stop.set()
        srv.close()
        subprocess.run(['tmux', '-S', tmux, 'kill-server'], env=env, capture_output=True)
        subprocess.run(['rm', '-rf', str(runtime)], capture_output=True)


def test_grace_expiry_and_second_sigterm(temp: Path, upstream: Server, no_refresh: Path):
    root = temp / 'gs'
    repo = root / 'repo'
    repo.mkdir(parents=True)
    owned_worker.git_repo(repo)
    state = root / 's'
    runtime = short_runtime('vgs-')
    creds = root / '.credentials.json'
    proxy.credentials(creds, CLAUDE_TOKEN, int(time.time() * 1000) + 8 * 3600 * 1000)
    tmux_socket = str(root / 'tmux.sock')
    config = root / 'config.toml'
    delay_flag = root / 'delay-successor'
    gate_sock = root / 'gate.sock'
    wrapper = root / 'proxy-wrap.sh'
    wrapper.write_text(f'''#!/bin/sh
if [ -e "{delay_flag}" ]; then
    python3 -c 'import socket,sys; s=socket.socket(socket.AF_UNIX); s.connect(sys.argv[1]); s.recv(1)' "{gate_sock}"
fi
exec "{PROXY_BIN}" "$@"
''')
    wrapper.chmod(0o755)

    def write_cfg(codex_bin: str):
        config.write_text(
            owned_worker.tmux_table(tmux_socket)
            + f'''
[sandboxes]
prefix = "vendetta-test-grace-"

[plugins.claude-proxy]
command = ["{wrapper}"]
credentials = "{creds}"
claude = "{no_refresh}"
upstream = "http://127.0.0.1:{upstream.server_address[1]}"
codex_auth = "{root / 'no-codex.json'}"
codex = "{codex_bin}"
agy_auth = "{root / 'no-agy'}"
agy = "/bin/false"
'''
        )

    write_cfg('/bin/false')
    env = {k: v for k, v in os.environ.items() if not k.startswith(('CLAUDE', 'ANTHROPIC', 'TMUX'))}
    env.update(
        XDG_STATE_HOME=str(state),
        XDG_RUNTIME_DIR=str(runtime),
        VENDETTA_CONFIG=str(config),
        DISABLE_AUTOUPDATER='1',
        VENDETTA_TEST_PROXY_RESYNC_MS='200',
        VENDETTA_TEST_HANDOVER_MS='200',
        VENDETTA_TEST_PROXY_DRAIN_MS='60000',
    )
    owned_worker.sandbox_projects(env, {'fixture': repo})
    sock_path = state / 'vendetta/sandboxes/fixture/claude/claude.sock'
    log = root / 'worker.log'
    subprocess.run(['tmux', '-f', '/dev/null', '-S', tmux_socket, 'new-session', '-d', '-s', 'gs', '-c', str(repo)],
                   env=env, check=True)
    gate_srv = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    gate_srv.bind(str(gate_sock))
    gate_srv.listen(4)
    try:
        with owned_worker.worker(BINARY, tmux_socket, config, env, log) as worker_proc:
            waiting.wait(sock_path.exists, lambda: f'No proxy socket:\n{log.read_text()[-3000:]}', 30)
            old_pid = waiting.wait(lambda: proxy_pids_of(worker_proc.pid), 'proxy pid not found', 15)[0]
            orig_ino = sock_path.stat().st_ino

            # 1) Delay successor past the 200 ms grace: old proxy must resume accepting so request succeeds.
            delay_flag.write_text('hold')
            write_cfg('/bin/true')
            control = owned_worker.Control(env, 'grace-proxy')
            control.call('config_reload', {})
            held_conn, _ = gate_srv.accept()
            # Request enters backlog during grace and completes as soon as old proxy resumes accepting.
            assert count_tokens(sock_path) == 200
            assert sock_path.stat().st_ino == orig_ino
            # A connection the old proxy takes before it hands over, whose first request
            # comes only once it drains: it is answered, not closed.
            taken = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
            taken.settimeout(30)
            taken.connect(str(sock_path))
            # Queued after it: once this is answered, the old proxy has taken it.
            assert count_tokens(sock_path) == 200
            # Now release delayed successor and verify late handover still completes cleanly.
            delay_flag.unlink()
            held_conn.sendall(b'x')
            held_conn.close()
            new_pid = waiting.wait(
                lambda: [p for p in proxy_pids_of(worker_proc.pid) if p != old_pid],
                'delayed successor never took over',
                15,
            )[0]
            waiting.wait(lambda: not accepting(old_pid), 'the old proxy never stopped accepting', 15)
            # Longer than a head read's wait (`HEAD_READ`), in which a draining proxy
            # that ends untouched connections would end this one.
            # sleep-ok: proving a connection is not ended takes a window in which it would be.
            closed, _, _ = select.select([taken], [], [], 1.0)
            assert not closed, 'the draining proxy ended a connection it had taken, unanswered'
            taken.sendall(b'POST /v1/messages/count_tokens?beta=true HTTP/1.1\r\nHost: localhost\r\n'
                          b'authorization: Bearer ssh-placeholder\r\ncontent-type: application/json\r\n'
                          b'content-length: 2\r\n\r\n{}')
            answer = b''
            while chunk := taken.recv(65536):
                answer += chunk
            taken.close()
            assert answer.startswith(b'HTTP/1.1 200'), answer[:200]
            waiting.wait(lambda: not Path(f'/proc/{old_pid}').exists(), 'the old proxy never ended', 15)
            assert sock_path.stat().st_ino == orig_ino, 'socket inode changed across late handover'
            assert count_tokens(sock_path) == 200
            print('PASS grace expiry: old proxy keeps serving until late successor takes over same socket')

            # 2) Draining proxy with an unfinished stream exits promptly on second SIGTERM.
            conn, buf, release = open_gated_stream(sock_path, 'second-sigterm')
            write_cfg('/bin/false')
            control.call('config_reload', {})
            waiting.wait(
                lambda: [p for p in proxy_pids_of(worker_proc.pid) if p != new_pid],
                'replacement proxy did not start',
                15,
            )
            os.kill(new_pid, signal.SIGTERM)
            waiting.wait(lambda: not Path(f'/proc/{new_pid}').exists(),
                         'draining proxy ignored second SIGTERM', 5)
            release.set()
            conn.close()
            print('PASS draining proxy exits promptly on second SIGTERM')
    finally:
        gate_srv.close()
        subprocess.run(['tmux', '-S', tmux_socket, 'kill-server'], env=env, capture_output=True)
        subprocess.run(['rm', '-rf', str(runtime)], capture_output=True)


def test_failed_ack_keeps_listeners(temp: Path, upstream: Server, no_refresh: Path):
    root = temp / 'fa'
    repo = root / 'repo'
    repo.mkdir(parents=True)
    owned_worker.git_repo(repo)
    state = root / 's'
    runtime = short_runtime('vfa-')
    creds = root / '.credentials.json'
    proxy.credentials(creds, CLAUDE_TOKEN, int(time.time() * 1000) + 8 * 3600 * 1000)
    tmux_socket = str(root / 'tmux.sock')
    config = root / 'config.toml'
    bad_ack_flag = root / 'bad-ack'
    bad_ack_done = root / 'bad-ack.done'
    gate_sock = root / 'gate.sock'
    handover_sock = state / 'vendetta/h-cp.sock'
    wrapper = root / 'proxy-wrap.sh'
    wrapper.write_text(f'''#!/bin/sh
if [ -e "{bad_ack_flag}" ]; then
    rm -f "{bad_ack_flag}"
    python3 - <<'PY'
import array, os, socket, struct
from pathlib import Path
s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
s.connect("{handover_sock}")
hdr = b""
while len(hdr) < 8:
    hdr += s.recv(8 - len(hdr))
mlen, fdc = struct.unpack("<II", hdr)
meta = b""
while len(meta) < mlen:
    meta += s.recv(mlen - len(meta))
fds = []
while len(fds) < fdc:
    want = min(64, fdc - len(fds))
    _, anc, _, _ = s.recvmsg(1, socket.CMSG_SPACE(want * 4))
    for lvl, typ, data in anc:
        if lvl == socket.SOL_SOCKET and typ == socket.SCM_RIGHTS:
            arr = array.array("i")
            arr.frombytes(data[:len(data) - (len(data) % arr.itemsize)])
            fds.extend(arr)
for fd in fds:
    os.close(fd)
# Send a non-ACK byte so sender must NOT mark handover done or drop listeners.
s.sendall(b"\\x00")
s.close()
Path("{bad_ack_done}").write_text("sent")
PY
    python3 -c 'import socket,sys; s=socket.socket(socket.AF_UNIX); s.connect(sys.argv[1]); s.recv(1)' "{gate_sock}"
fi
exec "{PROXY_BIN}" "$@"
''')
    wrapper.chmod(0o755)

    def write_cfg(codex_bin: str):
        config.write_text(
            owned_worker.tmux_table(tmux_socket)
            + f'''
[sandboxes]
prefix = "vendetta-test-ack-"

[plugins.claude-proxy]
command = ["{wrapper}"]
credentials = "{creds}"
claude = "{no_refresh}"
upstream = "http://127.0.0.1:{upstream.server_address[1]}"
codex_auth = "{root / 'no-codex.json'}"
codex = "{codex_bin}"
agy_auth = "{root / 'no-agy'}"
agy = "/bin/false"
'''
        )

    write_cfg('/bin/false')
    env = {k: v for k, v in os.environ.items() if not k.startswith(('CLAUDE', 'ANTHROPIC', 'TMUX'))}
    env.update(
        XDG_STATE_HOME=str(state),
        XDG_RUNTIME_DIR=str(runtime),
        VENDETTA_CONFIG=str(config),
        DISABLE_AUTOUPDATER='1',
        VENDETTA_TEST_PROXY_RESYNC_MS='200',
        VENDETTA_TEST_HANDOVER_MS='200',
        VENDETTA_TEST_PROXY_DRAIN_MS='60000',
    )
    owned_worker.sandbox_projects(env, {'fixture': repo})
    sock_path = state / 'vendetta/sandboxes/fixture/claude/claude.sock'
    log = root / 'worker.log'
    subprocess.run(['tmux', '-f', '/dev/null', '-S', tmux_socket, 'new-session', '-d', '-s', 'fa', '-c', str(repo)],
                   env=env, check=True)
    gate_srv = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    gate_srv.bind(str(gate_sock))
    gate_srv.listen(4)
    try:
        with owned_worker.worker(BINARY, tmux_socket, config, env, log) as worker_proc:
            waiting.wait(sock_path.exists, lambda: f'No proxy socket:\n{log.read_text()[-3000:]}', 30)
            old_pid = waiting.wait(lambda: proxy_pids_of(worker_proc.pid), 'proxy pid not found', 15)[0]
            orig_ino = sock_path.stat().st_ino
            conn, buf, release = open_gated_stream(sock_path, 'failed-ack')

            bad_ack_flag.write_text('1')
            write_cfg('/bin/true')
            control = owned_worker.Control(env, 'failed-ack-proxy')
            control.call('config_reload', {})
            held_conn, _ = gate_srv.accept()
            waiting.wait(bad_ack_done.exists, 'bad-ack probe did not send wrong ack byte', 15)

            # Old proxy rejected the bad ack, kept its listeners, and keeps answering on the same socket.
            assert count_tokens(sock_path) == 200
            assert sock_path.stat().st_ino == orig_ino
            assert Path(f'/proc/{old_pid}').exists()

            # Releasing the wrapper runs the real replacement which sends real ACK and takes over.
            held_conn.sendall(b'x')
            held_conn.close()
            new_pid = waiting.wait(
                lambda: [p for p in proxy_pids_of(worker_proc.pid) if p != old_pid],
                'replacement proxy never started after bad-ack gate released',
                15,
            )[0]
            assert sock_path.stat().st_ino == orig_ino, 'socket inode changed across handover'
            assert count_tokens(sock_path) == 200
            finish_gated_stream(conn, buf, 'failed-ack', release)
            waiting.wait(lambda: not Path(f'/proc/{old_pid}').exists(), 'old proxy never drained', 15)
            assert new_pid in proxy_pids_of(worker_proc.pid)
            print('PASS failed handover ack keeps listeners and serves next valid handover')
    finally:
        gate_srv.close()
        subprocess.run(['tmux', '-S', tmux_socket, 'kill-server'], env=env, capture_output=True)
        subprocess.run(['rm', '-rf', str(runtime)], capture_output=True)


def test_crashloop_past_drain_and_scoped_fallback(temp: Path, upstream: Server, no_refresh: Path):
    root = temp / 'cl'
    repo = root / 'repo'
    repo.mkdir(parents=True)
    owned_worker.git_repo(repo)
    state = root / 's'
    runtime = short_runtime('vcl-')
    fake_bin = root / 'bin'
    fake_bin.mkdir()
    probe_log = root / 'scope-probe.log'
    scope_fail_log = root / 'scope-fail.log'
    fake_systemd_run = fake_bin / 'systemd-run'
    fake_systemd_run.write_text(f'''#!/bin/sh
for arg in "$@"; do
    if [ "$arg" = "true" ]; then
        echo probe >> "{probe_log}"
        exit 0
    fi
done
echo fail >> "{scope_fail_log}"
exit 1
''')
    fake_systemd_run.chmod(0o755)

    creds = root / '.credentials.json'
    proxy.credentials(creds, CLAUDE_TOKEN, int(time.time() * 1000) + 8 * 3600 * 1000)
    tmux_socket = str(root / 'tmux.sock')
    config = root / 'config.toml'
    crash_flag = root / 'crash-successor'
    crash_log = root / 'crash-successor.log'
    wrapper = root / 'proxy-wrap.sh'
    wrapper.write_text(f'''#!/bin/sh
if [ -e "{crash_flag}" ]; then
    echo crash >> "{crash_log}"
    exit 1
fi
exec "{PROXY_BIN}" "$@"
''')
    wrapper.chmod(0o755)

    def write_cfg(codex_bin: str):
        config.write_text(
            owned_worker.tmux_table(tmux_socket)
            + f'''
[sandboxes]
prefix = "vendetta-test-cl-"

[plugins.claude-proxy]
command = ["{wrapper}"]
credentials = "{creds}"
claude = "{no_refresh}"
upstream = "http://127.0.0.1:{upstream.server_address[1]}"
codex_auth = "{root / 'no-codex.json'}"
codex = "{codex_bin}"
agy_auth = "{root / 'no-agy'}"
agy = "/bin/false"
'''
        )

    write_cfg('/bin/false')
    env = {k: v for k, v in os.environ.items() if not k.startswith(('CLAUDE', 'ANTHROPIC', 'TMUX'))}
    env.update(
        PATH=f"{fake_bin}:{env.get('PATH', '')}",
        INVOCATION_ID='vendetta-test-scope',
        XDG_STATE_HOME=str(state),
        XDG_RUNTIME_DIR=str(runtime),
        VENDETTA_CONFIG=str(config),
        DISABLE_AUTOUPDATER='1',
        VENDETTA_TEST_PROXY_RESYNC_MS='150',
        VENDETTA_TEST_HANDOVER_MS='150',
        VENDETTA_TEST_PROXY_DRAIN_MS='600',
    )
    owned_worker.sandbox_projects(env, {'fixture': repo})
    sock_path = state / 'vendetta/sandboxes/fixture/claude/claude.sock'
    log = root / 'worker.log'
    subprocess.run(['tmux', '-f', '/dev/null', '-S', tmux_socket, 'new-session', '-d', '-s', 'cl', '-c', str(repo)],
                   env=env, check=True)
    try:
        with owned_worker.worker(BINARY, tmux_socket, config, env, log) as worker_proc:
            waiting.wait(sock_path.exists, lambda: f'No proxy socket:\n{log.read_text()[-3000:]}', 30)
            old_pid = waiting.wait(lambda: proxy_pids_of(worker_proc.pid), 'proxy pid not found', 15)[0]
            assert probe_log.exists(), 'scopes_work probe never ran'
            assert scope_fail_log.exists(), 'fake systemd-run never ran to trigger fallback'
            stat_fields = Path(f'/proc/{old_pid}/stat').read_text().rsplit(')', 1)[1].split()
            sid = int(stat_fields[3])
            assert sid == old_pid, f'expected setsid session {old_pid}, got {sid}'
            assert count_tokens(sock_path) == 200
            print('PASS scoped spawn failure falls back cleanly to plain setsid')

            orig_ino = sock_path.stat().st_ino
            conn, buf, release = open_gated_stream(sock_path, 'crashloop')
            crash_flag.write_text('1')
            write_cfg('/bin/true')
            control = owned_worker.Control(env, 'crashloop-proxy')
            control.call('config_reload', {})
            started_at = time.monotonic()

            def kept_alive_past_drain() -> bool:
                crashes = len(crash_log.read_text().splitlines()) if crash_log.exists() else 0
                if crashes < 2 or time.monotonic() - started_at < 1.5:
                    assert count_tokens(sock_path) == 200
                    return False
                assert count_tokens(sock_path) == 200
                return True

            waiting.wait(kept_alive_past_drain, 'old proxy stopped serving during crash-loop past PROXY_DRAIN', 15)
            assert sock_path.stat().st_ino == orig_ino
            assert Path(f'/proc/{old_pid}').exists(), 'old proxy exited before handover or second SIGTERM'
            print('PASS crash-looping successor keeps old proxy serving past PROXY_DRAIN cap')

            # Recover successor: handover finishes on same inode, and drain completes once stream ends.
            crash_flag.unlink()
            new_pid = waiting.wait(
                lambda: [p for p in proxy_pids_of(worker_proc.pid) if p != old_pid],
                'recovered successor never started',
                15,
                every=0.05,
            )[0]
            assert sock_path.stat().st_ino == orig_ino
            assert count_tokens(sock_path) == 200
            finish_gated_stream(conn, buf, 'crashloop', release)
            waiting.wait(lambda: not Path(f'/proc/{old_pid}').exists(), 'old proxy never exited after late drain', 15)
            assert new_pid in proxy_pids_of(worker_proc.pid)
    finally:
        subprocess.run(['tmux', '-S', tmux_socket, 'kill-server'], env=env, capture_output=True)
        subprocess.run(['rm', '-rf', str(runtime)], capture_output=True)


def test_steady_load_across_restarts(temp: Path, upstream: Server, no_refresh: Path):
    environ = {k: v for k, v in os.environ.items() if not k.startswith(('CLAUDE', 'ANTHROPIC', 'TMUX', 'GIT_'))}
    timers = {
        'VENDETTA_TEST_COORDINATOR_POLL_MS': '200',
        'VENDETTA_TEST_CLAUDE_SOURCES_MS': '200',
        'VENDETTA_TEST_HANDOVER_MS': '8000',
        'VENDETTA_TEST_PIPE_TTL_MS': '20000',
        # Nothing is granted until a TTL after the coordinator starts.
        'VENDETTA_TEST_LEASE_TTL_MS': '10000',
        'VENDETTA_TEST_PROXY_TOLD_MS': '15000',
    }

    def environment(name: str):
        env = {
            **environ,
            **timers,
            'XDG_STATE_HOME': str(temp / name / 'state'),
            'XDG_CONFIG_HOME': str(temp / name / 'config'),
            'DISABLE_AUTOUPDATER': '1',
        }
        (temp / name / 'config/vendetta').mkdir(parents=True, exist_ok=True)
        return env

    login = temp / 'sc/claude/.credentials.json'
    login.parent.mkdir(parents=True)
    proxy.credentials(login, CLAUDE_TOKEN, int(time.time() * 1000) + 8 * 3600 * 1000)
    coord_env = environment('sc')
    coord_env['HOME'] = str(temp / 'sc/home')
    (temp / 'sc/home').mkdir()
    port = waiting.free_port()
    url = f'http://127.0.0.1:{port}'
    (temp / 'sc/config/vendetta/coordinator.toml').write_text(f'''[coordinator]
listen = "127.0.0.1:{port}"
''')
    lends = f'''
[plugins.shared-logins]
credentials = "{login}"
claude = "{no_refresh}"
upstream = "http://127.0.0.1:{upstream.server_address[1]}"
'''

    coord_log = temp / 'steady-coord.log'

    def start_coordinator():
        log_f = open(coord_log, 'ab')
        proc = subprocess.Popen([str(BINARY), 'coordinator', 'run'], env=owned_worker.guarded(coord_env), stdout=log_f, stderr=log_f)
        log_f.close()
        waiting.wait(
            lambda: 'Coordinator running' in coord_log.read_text().split('Coordinator: stopping')[-1],
            lambda: f'coordinator failed to start:\n{coord_log.read_text()[-3000:]}',
            30,
        )
        return proc

    def stop_coordinator(proc: subprocess.Popen):
        if proc.poll() is None:
            proc.terminate()
            proc.wait(timeout=30)

    coord_proc = start_coordinator()
    # The computer that lends the fleet its login.
    holding = contextlib.ExitStack()
    holder_env = {**environment('steady-holder'), 'HOME': coord_env['HOME']}
    holder_env['XDG_RUNTIME_DIR'] = str(short_runtime('vhd-'))
    holding.callback(subprocess.run, ['rm', '-rf', holder_env['XDG_RUNTIME_DIR']])
    lender, _ = holding.enter_context(
        owned_worker.holder(BINARY, temp / 'steady-holder', coord_env, url, lends, holder_env))
    waiting.wait(lambda: lender.call('coordinator_status').get('proxies', {}).get('claude'),
                 lambda: 'the holder was not granted the shared logins'
                 + owned_worker.logs(coord_log, temp / 'steady-holder/worker.log'), 30)

    env = environment('sw')
    runtime = short_runtime('vsl-')
    env['XDG_RUNTIME_DIR'] = str(runtime)
    tmux = str(temp / 'sw/tmux.sock')
    config = temp / 'sw/worker.toml'
    env['VENDETTA_CONFIG'] = str(config)
    config.write_text(owned_worker.tmux_table(tmux) + owned_worker.NO_RESERVE)
    worker_log = temp / 'steady-worker.log'
    sock_path = temp / 'sw/state/vendetta/coordinator/proxies/claude.sock'

    worker_stack = None
    try:
        subprocess.run(
            ['tmux', '-f', '/dev/null', '-S', tmux, 'new-session', '-d', '-s', 'sl'],
            env=env,
            check=True,
        )
        worker_stack = contextlib.ExitStack()
        worker_stack.enter_context(owned_worker.worker(BINARY, tmux, config, env, worker_log))
        control = owned_worker.Control(env, 'steady-worker')
        invited = subprocess.run([str(BINARY), 'coordinator', 'invite'], env=coord_env,
                                 capture_output=True, text=True, check=True, timeout=30)
        base.cli(env, config, 'coordinator', 'join', url, invited.stdout.strip(), '--name', 'sw')
        waiting.wait(lambda: control.call('coordinator_status')['state'] == 'linked', 'worker did not link', 30)
        waiting.wait(lambda: sock_path.exists() and count_tokens(sock_path) == 200,
                     lambda: f'claude.sock not ready:\n{worker_log.read_text()[-2000:]}', 30)

        stop_probe = threading.Event()
        first_sent = threading.Event()
        failures: list[str] = []
        ok_count = 0
        phase = 'initial'
        lock = threading.Lock()

        def probe_loop():
            nonlocal ok_count
            while not stop_probe.is_set():
                try:
                    code, body = proxy.call(
                        sock_path,
                        'POST',
                        '/v1/messages/count_tokens?beta=true',
                        b'{}',
                        {'authorization': 'Bearer ssh-placeholder', 'content-type': 'application/json'},
                    )
                    if code == 200 and b'input_tokens' in body:
                        with lock:
                            ok_count += 1
                    else:
                        with lock:
                            failures.append(f'[{phase}] HTTP {code}: {body[:200]!r}')
                except Exception as exc:
                    with lock:
                        failures.append(f'[{phase}] EXC {type(exc).__name__}: {exc}')
                first_sent.set()

        threads = [threading.Thread(target=probe_loop, daemon=True) for _ in range(3)]
        for t in threads:
            t.start()
        assert first_sent.wait(timeout=10), 'probe never completed first request'

        def wait_requests(delta: int):
            with lock:
                target = ok_count + delta
            waiting.wait(lambda: ok_count >= target or bool(failures),
                         f'probe stalled in phase {phase}: ok={ok_count} failures={failures[:3]}', 15)

        wait_requests(15)

        # 1) Restart coordinator while steady load runs.
        phase = 'coord-restart'
        stop_coordinator(coord_proc)
        coord_proc = start_coordinator()
        waiting.wait(lambda: control.call('coordinator_status')['state'] == 'linked',
                     'worker did not re-link after coordinator restart', 30)
        wait_requests(15)

        # 2) Restart worker while steady load runs.
        phase = 'worker-restart'
        worker_stack.close()
        worker_stack = contextlib.ExitStack()
        worker_stack.enter_context(owned_worker.worker(BINARY, tmux, config, env, worker_log))
        control = owned_worker.Control(env, 'steady-worker')
        waiting.wait(lambda: control.call('coordinator_status')['state'] == 'linked',
                     'restarted worker did not re-link', 30)
        wait_requests(15)

        # 3) Restart coordinator AND worker together (round 212/213 scenario).
        # This worker hands over with a short grace, for 4.
        phase = 'both-restart'
        short_grace = {**env, 'VENDETTA_TEST_HANDOVER_MS': '1500'}
        stop_coordinator(coord_proc)
        worker_stack.close()
        coord_proc = start_coordinator()
        worker_stack = contextlib.ExitStack()
        worker_proc = worker_stack.enter_context(
            owned_worker.worker(BINARY, tmux, config, short_grace, worker_log))
        control = owned_worker.Control(env, 'steady-worker')
        waiting.wait(lambda: control.call('coordinator_status')['state'] == 'linked',
                     'worker did not re-link after simultaneous restart', 30)
        wait_requests(15)

        # 4) The old worker's stop outlasts the handover grace after it handed over
        # (round 248: a 30 s wait_for_agent held its control server): the holder
        # keeps the sockets until that worker has exited, then the grace runs.
        phase = 'slow-stop'
        holder = temp / 'sw/state/vendetta/h-wk.sock'
        stopping = subprocess.Popen(
            [str(BINARY), '--socket', tmux, '--config', str(config), 'notify', 'stop'],
            env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        # The worker exits some 150 ms after it handed over: held up within that.
        waiting.wait(holder.exists, 'the stopping worker never handed over', 15, every=0.005)
        os.kill(worker_proc.pid, signal.SIGSTOP)
        try:
            # Twice the grace: a holder counting from the handover has let go by now.
            # sleep-ok: the holder must not let go within a window past its grace.
            time.sleep(2 * int(short_grace['VENDETTA_TEST_HANDOVER_MS']) / 1000)
            assert holder.exists(), 'the holder let go while the worker that handed over still runs'
        finally:
            os.kill(worker_proc.pid, signal.SIGCONT)
        stopping.wait(timeout=45)
        worker_stack.close()
        worker_stack = contextlib.ExitStack()
        worker_stack.enter_context(owned_worker.worker(BINARY, tmux, config, env, worker_log))
        control = owned_worker.Control(env, 'steady-worker')
        waiting.wait(lambda: control.call('coordinator_status')['state'] == 'linked',
                     'worker did not re-link after a slow stop', 30)
        wait_requests(15)

        stop_probe.set()
        for t in threads:
            t.join(timeout=15)

        if failures:
            print('--- steady-coord.log ---\n' + (coord_log.read_text(errors='replace')[-3000:] if coord_log.exists() else ''), file=sys.stderr)
            print('--- steady-worker.log ---\n' + (worker_log.read_text(errors='replace')[-3000:] if worker_log.exists() else ''), file=sys.stderr)
        assert not failures, (
            f'steady load had {len(failures)} failures out of {ok_count + len(failures)} requests:\n'
            + '\n'.join(failures[:20])
        )
        print(f'PASS steady load across worker + coordinator restarts and a worker stop slower than the grace: {ok_count}/{ok_count} OK, 0 failures')
    finally:
        if worker_stack is not None:
            worker_stack.close()
        holding.close()
        stop_coordinator(coord_proc)
        subprocess.run(['tmux', '-S', tmux, 'kill-server'], env=env, capture_output=True)
        subprocess.run(['rm', '-rf', str(runtime)], capture_output=True)


def main():
    for binary in (BINARY, PROXY_BIN):
        assert binary.exists(), f'Build first: cargo build --profile itest --locked ({binary.name})'
    upstream = Server(('127.0.0.1', 0), GatedStreamingUpstream)
    threading.Thread(target=upstream.serve_forever, daemon=True).start()
    with tempfile.TemporaryDirectory(prefix='vph-') as temporary:
        temp = Path(temporary)
        no_refresh = temp / 'no-refresh'
        no_refresh.write_text('#!/bin/sh\nexit 1\n')
        no_refresh.chmod(0o755)
        try:
            test_proxy_restart_handover(temp, upstream, no_refresh)
            test_grace_expiry_and_second_sigterm(temp, upstream, no_refresh)
            test_failed_ack_keeps_listeners(temp, upstream, no_refresh)
            test_crashloop_past_drain_and_scoped_fallback(temp, upstream, no_refresh)
            test_relay_pipe_handover(temp, upstream, no_refresh)
            test_steady_load_across_restarts(temp, upstream, no_refresh)
            test_v7_worker_to_v6_coordinator(temp)
        finally:
            upstream.shutdown()


if __name__ == '__main__':
    main()
