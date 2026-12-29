"""A stand-in Anthropic Messages API on loopback for Claude Code tests.

`serve(answer)` starts it; `answer(text, request)` gets each request's raw
body and its JSON and returns what the model says: a string,
`tool(id, name, input)` for one tool call, a list of them for calls Claude
runs one after another, `held(said, until)` for a reply that stops after its
blocks and ends only once the event `until` is set, `slowly(blocks, every, cut)` for text
written piece by piece, `refused(category)`, or None to leave the
request unanswered. Each reply has its own message ID and reports the `usage` given.
Model listings answer empty and token counts answer 1, as every Claude test
needs.
"""

import http.server
import itertools
import json
import socket
import struct
import threading
import time


def event(name, data):
    """One server-sent event."""
    return f'event: {name}\ndata: {json.dumps(data)}\n\n'.encode()


class tool:
    """One tool call the model makes."""

    def __init__(self, id, name, input):
        self.id, self.name, self.input = id, name, input


class held:
    """A reply whose blocks arrive, then nothing more until `until` is set."""

    def __init__(self, said, until):
        self.said, self.until = said, until


class slowly:
    """Text blocks written piece by piece, one each `every` seconds; with `cut`, the connection
    breaks after that many pieces."""

    def __init__(self, blocks, every, cut=None):
        self.blocks, self.every, self.cut = blocks, every, cut

    def events(self):
        written = 0
        for index, pieces in enumerate(self.blocks):
            yield 0, event('content_block_start', {'type': 'content_block_start', 'index': index,
                                                   'content_block': {'type': 'text', 'text': ''}})
            for piece in pieces:
                if written == self.cut:
                    raise ConnectionAbortedError
                written += 1
                yield self.every, event('content_block_delta', {'type': 'content_block_delta', 'index': index,
                                                                'delta': {'type': 'text_delta', 'text': piece}})
            yield 0, event('content_block_stop', {'type': 'content_block_stop', 'index': index})


class refused:
    """A request the model's safeguards refuse whole, in `category`."""

    def __init__(self, category):
        self.category = category


replies = itertools.count(1)


def message(input_tokens, output_tokens):
    return {'id': f'msg_stand_in_{next(replies)}', 'type': 'message', 'role': 'assistant',
            'model': 'claude-sonnet-4-5', 'stop_sequence': None,
            'usage': {'input_tokens': input_tokens, 'output_tokens': output_tokens}}


def stream(said, input_tokens=1, output_tokens=1):
    """A streamed reply saying `said`: text, a `tool` call, or a list of them."""
    return b''.join(stream_parts(said, input_tokens, output_tokens))


def stream_parts(said, input_tokens=1, output_tokens=1):
    """`stream`'s reply as its blocks and then its end."""
    details = {}
    calls = said if isinstance(said, list) else [said] if isinstance(said, tool) else None
    if calls:
        blocks = [({'type': 'tool_use', 'id': call.id, 'name': call.name, 'input': {}},
                   {'type': 'input_json_delta', 'partial_json': json.dumps(call.input)}) for call in calls]
        stop = 'tool_use'
    elif isinstance(said, refused):
        blocks, stop = [], 'refusal'
        details = {'stop_details': {'type': 'refusal', 'category': said.category, 'explanation': 'synthetic'}}
    else:
        blocks = [({'type': 'text', 'text': ''}, {'type': 'text_delta', 'text': said})]
        stop = 'end_turn'
    content = []
    for index, (block, delta) in enumerate(blocks):
        content += [
            event('content_block_start', {'type': 'content_block_start', 'index': index, 'content_block': block}),
            event('content_block_delta', {'type': 'content_block_delta', 'index': index, 'delta': delta}),
            event('content_block_stop', {'type': 'content_block_stop', 'index': index}),
        ]
    return (b''.join([
        event('message_start', {'type': 'message_start', 'message': {
            **message(input_tokens, output_tokens), 'content': [], 'stop_reason': None}}),
        *content,
    ]), b''.join([
        event('message_delta', {'type': 'message_delta', 'delta': {'stop_reason': stop, 'stop_sequence': None, **details},
                                'usage': {'output_tokens': output_tokens}}),
        event('message_stop', {'type': 'message_stop'}),
    ]))


def whole(said, input_tokens=1, output_tokens=1):
    """An unstreamed text reply, as title requests get: "ok" for a tool call
    or nothing."""
    text = said if isinstance(said, str) and said else 'ok'
    return json.dumps({**message(input_tokens, output_tokens), 'content': [{'type': 'text', 'text': text}],
                       'stop_reason': 'end_turn'}).encode()


def handler(answer, usage=(1, 1), headers=None):
    class Model(http.server.BaseHTTPRequestHandler):
        protocol_version = 'HTTP/1.1'

        def log_message(self, *_):
            pass

        def reply(self, kind, body):
            self.send_response(200)
            self.send_header('content-type', kind)
            self.send_header('content-length', str(len(body)))
            for name, value in (headers or {}).items():
                self.send_header(name, value)
            self.end_headers()
            self.wfile.write(body)

        def write_slowly(self, said):
            start, end = stream_parts('', *usage)
            self.send_response(200)
            self.send_header('content-type', 'text/event-stream')
            self.send_header('connection', 'close')
            self.end_headers()
            self.close_connection = True
            try:
                self.wfile.write(start.split(b'event: content_block_start')[0])
                for wait, sent in said.events():
                    time.sleep(wait)  # sleep-ok: the model's own pace, which the test asks for
                    self.wfile.write(sent)
                    self.wfile.flush()
                self.wfile.write(end)
            except ConnectionAbortedError:
                # A reset, not an end: the reader knows the reply is not whole.
                self.connection.setsockopt(socket.SOL_SOCKET, socket.SO_LINGER, struct.pack('ii', 1, 0))
                self.connection.close()
            except OSError:
                pass  # Claude went, as at Escape.

        def do_GET(self):
            if self.path.startswith('/api/claude_code/policy_limits'):
                # What the API answers an account with no organization policy: without it,
                # Claude refuses a Mod's network access, its bridge to Vendetta included.
                return self.reply('application/json', b'{"restrictions":{}}')
            self.reply('application/json', b'{"data":[]}')

        def do_POST(self):
            body = self.rfile.read(int(self.headers['content-length']))
            if 'count_tokens' in self.path:
                return self.reply('application/json', b'{"input_tokens":1}')
            text = body.decode()
            request = json.loads(text)
            said = answer(text, request)
            if said is None:
                return
            if isinstance(said, held) and request.get('stream'):
                blocks, end = stream_parts(said.said, *usage)
                self.send_response(200)
                self.send_header('content-type', 'text/event-stream')
                self.send_header('connection', 'close')
                for name, value in (headers or {}).items():
                    self.send_header(name, value)
                self.end_headers()
                self.wfile.write(blocks)
                self.wfile.flush()
                self.close_connection = True
                if said.until.wait(120):
                    self.wfile.write(end)
                return
            if isinstance(said, slowly) and request.get('stream'):
                return self.write_slowly(said)
            if isinstance(said, slowly):
                said = ''.join(''.join(pieces) for pieces in said.blocks)
            if isinstance(said, held):
                said = said.said
            if request.get('stream'):
                self.reply('text/event-stream', stream(said, *usage))
            else:
                self.reply('application/json', whole(said, *usage))

    return Model


def serve(answer, usage=(1, 1), headers=None):
    """Starts the stand-in on a loopback port, each reply reporting `usage`
    as (input tokens, output tokens) and carrying `headers`, such as rate
    limits; `.base_url` is its address.
    `shutdown()` stops it, and `.thread` is the thread serving it."""
    server = http.server.ThreadingHTTPServer(('127.0.0.1', 0), handler(answer, usage, headers))
    server.base_url = f'http://127.0.0.1:{server.server_address[1]}'
    server.thread = threading.Thread(target=server.serve_forever, daemon=True)
    server.thread.start()
    return server
