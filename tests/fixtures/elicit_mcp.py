#!/usr/bin/env python3
"""A stand-in stdio MCP server whose tools each ask the person through an
elicitation, never a real one.

`elicit_mcp.py LOG`: each tool asks with its form (`ask_choice` one choice field,
`ask_text` one text field, `ask_confirm` no fields) and returns what the person
answered as `ELICITED <result>`; LOG gets one JSON line per answer.
"""
import json
import sys

FORMS = {
    'ask_confirm': {'type': 'object', 'properties': {}},
    'ask_choice': {'type': 'object', 'required': ['color'], 'properties': {
        'color': {'type': 'string', 'title': 'Color', 'enum': ['red', 'green', 'blue']}}},
    'ask_text': {'type': 'object', 'required': ['name'], 'properties': {
        'name': {'type': 'string', 'title': 'Name'}}},
}


def send(message):
    sys.stdout.write(json.dumps(message) + '\n')
    sys.stdout.flush()


def main():
    log = open(sys.argv[1], 'a')
    asking = {}
    for line in sys.stdin:
        message = json.loads(line)
        ident = message.get('id')
        if 'method' not in message and ident in asking:
            result = message.get('result')
            log.write(json.dumps(result) + '\n')
            log.flush()
            send({'jsonrpc': '2.0', 'id': asking.pop(ident),
                  'result': {'content': [{'type': 'text', 'text': 'ELICITED ' + json.dumps(result)}]}})
            continue
        method = message.get('method')
        if ident is None:
            continue
        if method == 'initialize':
            send({'jsonrpc': '2.0', 'id': ident, 'result': {
                'protocolVersion': message['params'].get('protocolVersion', '2025-06-18'),
                'capabilities': {'tools': {}}, 'serverInfo': {'name': 'elicit', 'version': '1'}}})
        elif method == 'tools/list':
            send({'jsonrpc': '2.0', 'id': ident, 'result': {'tools': [
                {'name': name, 'description': f'stand-in {name}', 'inputSchema': {'type': 'object', 'properties': {}}}
                for name in FORMS]}})
        elif method == 'tools/call':
            name = message['params']['name']
            request = f'ask-{ident}'
            asking[request] = ident
            send({'jsonrpc': '2.0', 'id': request, 'method': 'elicitation/create', 'params': {
                'message': f'The fixture asks through {name}', 'requestedSchema': FORMS[name]}})
        else:
            send({'jsonrpc': '2.0', 'id': ident, 'result': {}})


if __name__ == '__main__':
    main()
