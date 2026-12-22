"""A stand-in OpenAI chat-completions API on loopback for OMP tests.

`serve(answer)` starts it; `answer(request)` gets each request's JSON and
returns the streamed chunks: `text(reply)`, `lines(reply)`,
`tool_call(id, name, arguments)`, a list of `(delta, finish_reason)`, an
HTTP status to refuse the request with, or None to close it without a reply.
"""

import http.server
import json
import threading
import time


def text(reply, reasoning=None):
    """One assistant message, optionally with reasoning beside it."""
    delta = {'role': 'assistant', 'content': reply}
    if reasoning is not None:
        delta['reasoning_content'] = reasoning
    return [(delta, None), ({}, 'stop')]


def lines(reply, pause=.01):
    """A reply streamed a line at a time, `pause` seconds apart."""
    return [({'content': line}, None, pause) for line in reply.splitlines(keepends=True)] + [({}, 'stop')]


def tool_call(id, name, arguments):
    """One tool call."""
    return [({'role': 'assistant', 'tool_calls': [{
        'index': 0, 'id': id, 'type': 'function',
        'function': {'name': name, 'arguments': json.dumps(arguments)}}]}, None),
        ({}, 'tool_calls')]


def handler(answer, chunk_id='owned', errors=None):
    class Model(http.server.BaseHTTPRequestHandler):
        def log_message(self, *_args):
            pass

        def do_POST(self):
            try:
                self.answer()
            except Exception as error:
                if errors is not None:
                    errors.append(repr(error))
                raise

        def answer(self):
            assert self.path == '/v1/chat/completions', self.path
            request = json.loads(self.rfile.read(int(self.headers['Content-Length'])))
            chunks = answer(request)
            if chunks is None:
                return
            if isinstance(chunks, int):
                self.send_error(chunks)
                return
            self.send_response(200)
            self.send_header('Content-Type', 'text/event-stream')
            self.end_headers()
            for delta, finish, *pause in chunks:
                chunk = {'id': chunk_id, 'object': 'chat.completion.chunk', 'created': 1,
                         'model': 'fixture', 'choices': [{'index': 0, 'delta': delta,
                                                        'finish_reason': finish}]}
                self.wfile.write(('data: ' + json.dumps(chunk) + '\n\n').encode())
                self.wfile.flush()
                if pause:
                    time.sleep(pause[0])  # sleep-ok: the stand-in model's pause, the case its test names.
            self.wfile.write(b'data: [DONE]\n\n')
            self.wfile.flush()

    return Model


def serve(answer, chunk_id='owned', errors=None):
    """Starts the stand-in on a loopback port; `.base_url` is its `/v1` address.
    A request that fails adds its error to `errors`, when given.
    `shutdown()` stops it, and `.thread` is the thread serving it."""
    server = http.server.ThreadingHTTPServer(('127.0.0.1', 0), handler(answer, chunk_id, errors))
    server.base_url = f'http://127.0.0.1:{server.server_address[1]}/v1'
    server.thread = threading.Thread(target=server.serve_forever, daemon=True)
    server.thread.start()
    return server
