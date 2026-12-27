#!/usr/bin/env python3
"""A stand-in stdio MCP server, `slow_mcp.py FILE`: its one tool, `wait`, answers once FILE exists."""
import json
import os
import sys
import threading
import time


def send(ident, result):
    sys.stdout.write(json.dumps({'jsonrpc': '2.0', 'id': ident, 'result': result}) + '\n')
    sys.stdout.flush()


def wait(ident):
    while not os.path.exists(sys.argv[1]):
        time.sleep(.1)
    send(ident, {'content': [{'type': 'text', 'text': 'The slow call is done.'}]})


for line in sys.stdin:
    message = json.loads(line)
    ident, method = message.get('id'), message.get('method')
    if ident is None:
        continue
    if method == 'initialize':
        send(ident, {'protocolVersion': message['params'].get('protocolVersion', '2025-06-18'),
                     'capabilities': {'tools': {}}, 'serverInfo': {'name': 'slow', 'version': '1'}})
    elif method == 'tools/list':
        send(ident, {'tools': [{'name': 'wait', 'description': 'stand-in wait',
                                'inputSchema': {'type': 'object', 'properties': {}}}]})
    elif method == 'tools/call':
        threading.Thread(target=wait, args=(ident,), daemon=True).start()
    else:
        send(ident, {})
