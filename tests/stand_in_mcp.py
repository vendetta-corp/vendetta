#!/usr/bin/env python3
"""A stand-in MCP server for the sharing tests, never a real one.

stdio: `stand_in_mcp.py stdio TOOLS_FILE [LOG]` serves the tools named in
TOOLS_FILE (a JSON list), says `notifications/tools/list_changed` when the
file changes, and answers a call with its name and the `STAND_MARK` it was
started with, which shows whose environment ran it.

http: `stand_in_mcp.py http PORT_FILE TOKEN` serves streamable HTTP on a
loopback port (written to PORT_FILE), answering only requests that carry
`Authorization: Bearer TOKEN`, with a session id and SSE replies.
"""
import http.server
import json
import os
import sys
import threading
import time


def tools(names):
    return [{'name': name, 'description': f'stand-in {name}',
             'inputSchema': {'type': 'object', 'properties': {}}} for name in names]


def answer(message, names, mark):
    method, ident = message.get('method'), message.get('id')
    if ident is None:
        return None
    if method == 'initialize':
        result = {'protocolVersion': message['params'].get('protocolVersion', '2025-06-18'),
                  'capabilities': {'tools': {'listChanged': True}},
                  'serverInfo': {'name': 'stand-in', 'version': '1'}}
    elif method == 'tools/list':
        result = {'tools': tools(names)}
    elif method == 'tools/call':
        name = message['params']['name']
        result = {'content': [{'type': 'text', 'text': f'STAND-RESULT-{name}-{mark}'}]}
    elif method == 'ping':
        result = {}
    else:
        return {'jsonrpc': '2.0', 'id': ident, 'error': {'code': -32601, 'message': 'unknown'}}
    return {'jsonrpc': '2.0', 'id': ident, 'result': result}


def stdio(tools_file, log):
    lock = threading.Lock()

    def send(message):
        with lock:
            sys.stdout.write(json.dumps(message) + '\n')
            sys.stdout.flush()

    def note(line):
        if log:
            with open(log, 'a') as handle:
                handle.write(line + '\n')

    def watch():
        seen = os.stat(tools_file).st_mtime_ns
        while True:
            time.sleep(.2)
            now = os.stat(tools_file).st_mtime_ns
            if now != seen:
                seen = now
                send({'jsonrpc': '2.0', 'method': 'notifications/tools/list_changed'})

    mark = os.environ.get('STAND_MARK', '')
    note(f'start {os.getpid()} uid={os.getuid()}')
    threading.Thread(target=watch, daemon=True).start()
    for line in sys.stdin:
        message = json.loads(line)
        note(f'<- {message.get("method")}')
        reply = answer(message, json.load(open(tools_file)), mark)
        if reply is not None:
            send(reply)


def serve_http(port_file, token):
    names = ['web_tool']

    class Handler(http.server.BaseHTTPRequestHandler):
        protocol_version = 'HTTP/1.1'

        def log_message(self, *_):
            pass

        def do_POST(self):
            body = self.rfile.read(int(self.headers.get('content-length', 0)))
            if self.headers.get('authorization') != f'Bearer {token}':
                self.send_response(401)
                self.send_header('content-length', '0')
                self.end_headers()
                return
            message = json.loads(body)
            reply = answer(message, names, 'http')
            if reply is None:
                self.send_response(202)
                self.send_header('content-length', '0')
                self.end_headers()
                return
            data = f'event: message\ndata: {json.dumps(reply)}\n\n'.encode()
            self.send_response(200)
            self.send_header('content-type', 'text/event-stream')
            self.send_header('mcp-session-id', 'stand-in-session')
            self.send_header('content-length', str(len(data)))
            self.end_headers()
            self.wfile.write(data)

    server = http.server.ThreadingHTTPServer(('127.0.0.1', 0), Handler)
    with open(port_file + '.tmp', 'w') as handle:
        handle.write(str(server.server_address[1]))
    os.replace(port_file + '.tmp', port_file)
    server.serve_forever()


if __name__ == '__main__':
    if sys.argv[1] == 'stdio':
        stdio(sys.argv[2], sys.argv[3] if len(sys.argv) > 3 else None)
    else:
        serve_http(sys.argv[2], sys.argv[3])
