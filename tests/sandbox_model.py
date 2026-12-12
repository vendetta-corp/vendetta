#!/usr/bin/env python3
"""Synthetic Anthropic Messages endpoint: every turn answers SYNTHETIC REPLY <n>,
with an image reference when the prompt says "send image", and a link to the
sandbox's page `plan` when it says "send page". "ask question" asks one with
AskUserQuestion, "run: COMMAND" runs the rest of its line with Bash, and "slow"
makes the turn take three seconds. While the file SANDBOX_MODEL_POLICY_HOLD names
holds a Unix time still ahead, Claude's policy request is answered only then, or once the file
holds an earlier one.

Usage: model.py [HOST] [PORT]   (default 127.0.0.1 8765). Logs one line per request.
"""
import http.server
import json
import os
import re
import sys
import time

count = 0
REMINDER = re.compile(r'<system-reminder>.*?</system-reminder>', re.S)


def event(name, data):
    return f'event: {name}\ndata: {json.dumps(data)}\n\n'.encode()


class Model(http.server.BaseHTTPRequestHandler):
    protocol_version = 'HTTP/1.1'

    def log_message(self, *_):
        pass

    def reply(self, kind, body):
        self.send_response(200)
        self.send_header('content-type', kind)
        self.send_header('content-length', str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        print('GET', self.path, flush=True)
        if self.path.startswith('/api/claude_code/policy_limits'):
            hold = os.environ.get('SANDBOX_MODEL_POLICY_HOLD')
            # Read again as it waits: a test releases the hold early by writing an earlier time.
            given = time.time() + 60
            while time.time() < given:
                try:
                    until = float(open(hold).read()) if hold else 0
                except (OSError, ValueError):
                    until = 0
                if time.time() >= until:
                    break
                time.sleep(0.05)
            # What the API answers an account with no organization policy.
            return self.reply('application/json', b'{"restrictions":{}}')
        self.reply('application/json', b'{"data":[]}')

    def do_POST(self):
        global count
        body = self.rfile.read(int(self.headers.get('content-length', 0)))
        auth = self.headers.get('x-api-key') or self.headers.get('authorization') or ''
        print('POST', self.path, len(body), 'auth-prefix', auth[:14], flush=True)
        if 'count_tokens' in self.path:
            return self.reply('application/json', b'{"input_tokens":1}')
        count += 1
        text = f'SYNTHETIC REPLY {count}'
        # What the user said since the model last answered, reminders and all.
        try:
            messages = json.loads(body)['messages']
            parts = []
            for message in reversed(messages):
                if message.get('role') == 'assistant':
                    break
                # Claude's own context comes as `system` messages: its skills list has
                # `- run: Launch and drive…`, never a command the test gave.
                if message.get('role') != 'user':
                    continue
                content = message['content']
                parts.insert(0, content if isinstance(content, str) else ' '.join(
                    part.get('text', '') for part in content if isinstance(part, dict)))
            # The owner's words alone: Claude's reminders quote them (`The user named this
            # session "run: …"`), which a command read from them would break (#508).
            said = REMINDER.sub(' ', ' '.join(parts))
        except (ValueError, KeyError, TypeError):
            said = ''
        print('SAID', repr(said[-120:]), flush=True)
        if 'slow' in said:
            time.sleep(3)  # sleep-ok: the stand-in model's slow turn
        if 'ask question' in said and b'AskUserQuestion' in body:
            return self.ask()
        if 'run: ' in said and b'"Bash"' in body:
            command = said.split('run: ', 1)[1].splitlines()[0].strip()
            return self.tool('Bash', {'command': command, 'description': 'Run what the test asked'})
        if 'send image' in said:
            text += '\n\n![plot](plot.png)'
        if 'send page' in said:
            text += '\n\n[The plan](file:///home/agent/.local/state/vendetta/pages/plan.html)'
        out = b''.join([
            event('message_start', {'type': 'message_start', 'message': {
                'id': f'msg_{count}', 'type': 'message', 'role': 'assistant', 'model': 'claude-sonnet-4-5',
                'content': [], 'stop_reason': None, 'stop_sequence': None,
                'usage': {'input_tokens': 1, 'output_tokens': 1}}}),
            event('content_block_start', {'type': 'content_block_start', 'index': 0,
                                          'content_block': {'type': 'text', 'text': ''}}),
            event('content_block_delta', {'type': 'content_block_delta', 'index': 0,
                                          'delta': {'type': 'text_delta', 'text': text}}),
            event('content_block_stop', {'type': 'content_block_stop', 'index': 0}),
            event('message_delta', {'type': 'message_delta',
                                    'delta': {'stop_reason': 'end_turn', 'stop_sequence': None},
                                    'usage': {'output_tokens': 1}}),
            event('message_stop', {'type': 'message_stop'}),
        ])
        self.reply('text/event-stream', out)

    def ask(self):
        questions = {'questions': [{'question': 'Milk or oat milk?', 'header': 'Milk',
                                    'multiSelect': False,
                                    'options': [{'label': 'Milk', 'description': 'Cow'},
                                                {'label': 'Oat', 'description': 'Oat'}]}]}
        self.tool('AskUserQuestion', questions)

    def tool(self, name, arguments):
        self.reply('text/event-stream', b''.join([
            event('message_start', {'type': 'message_start', 'message': {
                'id': f'msg_{count}', 'type': 'message', 'role': 'assistant', 'model': 'claude-sonnet-4-5',
                'content': [], 'stop_reason': None, 'stop_sequence': None,
                'usage': {'input_tokens': 1, 'output_tokens': 1}}}),
            event('content_block_start', {'type': 'content_block_start', 'index': 0, 'content_block': {
                'type': 'tool_use', 'id': f'toolu_{count}', 'name': name, 'input': {}}}),
            event('content_block_delta', {'type': 'content_block_delta', 'index': 0, 'delta': {
                'type': 'input_json_delta', 'partial_json': json.dumps(arguments)}}),
            event('content_block_stop', {'type': 'content_block_stop', 'index': 0}),
            event('message_delta', {'type': 'message_delta',
                                    'delta': {'stop_reason': 'tool_use', 'stop_sequence': None},
                                    'usage': {'output_tokens': 1}}),
            event('message_stop', {'type': 'message_stop'}),
        ]))


host = sys.argv[1] if len(sys.argv) > 1 else '127.0.0.1'
port = int(sys.argv[2]) if len(sys.argv) > 2 else 8765
http.server.ThreadingHTTPServer((host, port), Model).serve_forever()
