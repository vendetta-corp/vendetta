#!/usr/bin/env python3
"""Owned OMP lifecycle through the real router/control and loopback Telegram adapter.

After cargo test --locked and cargo build --release --locked:
    python3 tests/tmux_telegram_lifecycle.py
No credentials, real Telegram calls, or user tmux servers are used.
Image-content checks require ImageMagick's magick when OMP re-encodes images.
The native todo scenario executes view/init/done/block plus a rejected mutation
using synthetic tool-call responses; each continuation waits for the observed
Telegram edit. It also checks /todo is read-only and task text stays off Muxscope
state files. Pass --binary and --test-binary to use already-built artifacts.
"""
import argparse
import base64
import concurrent.futures
import fcntl
import html
import http.server
import io
import json
import os
from pathlib import Path
import pty
import re
import select
import shlex
import signal
import shutil
import struct
import subprocess
import tempfile
import termios
import threading
import time
import zlib
import wave

import plugin_smoke
import tmux_control
from tmux_message_resume import wait_for
from tmux_omp_submit import assert_model_image_batch

ROOT = Path(__file__).resolve().parents[1]
TEST = 'router::lifecycle_smoke::telegram_owned_lifecycle_smoke'
MASTER_TEST = 'router::lifecycle_smoke::telegram_owned_master_reset_smoke'
WIZARD_TEST = 'router::lifecycle_smoke::telegram_owned_session_wizard_smoke'
PROMPT = 'Resume this exact stopped conversation. Literal #{pane_id}; once.'
TODO_PROMPT = 'OWNED_NATIVE_TODO_SEQUENCE'
TODO_TASKS = ['OWNED_TODO_DONE', 'OWNED_TODO_ACTIVE', 'OWNED_TODO_BLOCKED', 'OWNED_TODO_PENDING']
TODO_LONG_PHASE = 'Owned 🧪 <b>literal</b> phase with a deliberately long descriptive name'
TODO_LONG_TASK = (
    'OWNED_TODO_LONG 🧪 <b>literal</b> [not a link](https://example.invalid) '
    '**not bold** `not code` retain every original word when retrieving the complete native plan'
)
TODO_TASKS.append(TODO_LONG_TASK)
TODO_COMMENTS = ['OWNED_TODO_COMMENT_BEFORE', 'OWNED_TODO_COMMENT_LATER',
                 'OWNED_TODO_COMMENT_BLOCK', 'OWNED_TODO_COMMENT_REJECT']
TODO_FINAL = 'OWNED_TODO_FINAL'
DOCUMENT_CAPTION = 'OWNED_DOCUMENT_CAPTION literal #{pane_id}; "quoted"'
REPLY_DOCUMENT_CAPTION = 'OWNED_REPLY_DOCUMENT_CAPTION'
EMPTY_DOCUMENT_CAPTION = 'OWNED_EMPTY_DOCUMENT_CAPTION'
DOCUMENT_NAME = '../../OWNED_PRIVATE_FILE "quoted".bin'
EMPTY_DOCUMENT_NAME = '../OWNED_ZERO_BYTE.txt'
DOCUMENT_BYTES = b'OWNED_PRIVATE_FILE_CONTENT\x00\xff\r\nPK\x03\x04not an archive\n'
HEIC_CAPTIONS = [f'OWNED_HEIC_CAPTION_{index} literal #{{pane_id}}; "quoted"\nline two'
                 for index in range(3)]
VOICE_TRANSCRIPT = 'OWNED_FORWARDED_VOICE_TRANSCRIPT literal #{pane_id}'


def wait_client(client, master, timeout=5):
    """Drain the client's terminal so its detach output cannot block its exit."""
    deadline = time.monotonic() + timeout
    while client.poll() is None:
        if time.monotonic() > deadline:
            raise subprocess.TimeoutExpired(client.args, timeout)
        if master is not None and select.select([master], [], [], .05)[0]:
            try:
                os.read(master, 65536)
            except OSError:
                time.sleep(.05)
        else:
            time.sleep(.05)
    return client.returncode


def tiny_png(index):
    """Distinct valid one-pixel RGB originals, with no imaging dependency."""
    def chunk(kind, body):
        return (struct.pack('>I', len(body)) + kind + body
                + struct.pack('>I', zlib.crc32(kind + body)))

    return (b'\x89PNG\r\n\x1a\n'
            + chunk(b'IHDR', struct.pack('>IIBBBBB', 1, 1, 8, 2, 0, 0, 0))
            + chunk(b'IDAT', zlib.compress(bytes([0, index, 255 - index, index * 7])))
            + chunk(b'IEND', b''))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--binary', type=Path, default=tmux_control.BINARY)
    parser.add_argument('--test-binary', type=Path)
    parser.add_argument('--omp', default=shutil.which('omp'))
    args = parser.parse_args()
    assert args.omp, 'OMP must be installed'
    real_tmux = shutil.which('tmux')
    assert real_tmux, 'tmux must be installed'
    unit_binary = plugin_smoke.test_binary(args.test_binary, TEST)
    tmux_control.BINARY = args.binary.resolve()
    model_requests, api_requests, updates, errors = [], [], [], []
    messages = {}
    initial_bindings = {}
    failed_reaction_ids = set()
    lock = threading.Lock()
    terminating_pid = None
    todo_gates = [threading.Event() for _ in range(6)]
    todo_requests = []
    document_files = {
        'owned-document': {'file_id': 'owned-document', 'file_unique_id': 'owned-document-unique',
                           'file_size': len(DOCUMENT_BYTES), 'file_name': DOCUMENT_NAME,
                           'mime_type': 'application/octet-stream'},
        'owned-empty': {'file_id': 'owned-empty', 'file_unique_id': 'owned-empty-unique',
                        'file_size': 0, 'file_name': EMPTY_DOCUMENT_NAME, 'mime_type': 'text/plain'},
    }
    document_bodies = {'owned-document': DOCUMENT_BYTES, 'owned-empty': b''}
    heic_ids = [f'owned-heic-{index}' for index in range(3)]
    for index, file_id in enumerate(heic_ids):
        # Opaque original bytes: document delivery must not decode or transcode them.
        document_bodies[file_id] = b'\x00\x00\x00\x18ftypheic\x00\x00\x00\x00heicmif1' + bytes([index])
        document_files[file_id] = {
            'file_id': file_id, 'file_unique_id': f'{file_id}-unique',
            'file_size': len(document_bodies[file_id]),
            'file_name': f'OWNED_ORIGINAL_{index}.HEIC', 'mime_type': 'image/heic',
        }
    photo_ids = [f'owned-photo-{index}' for index in range(11)]
    for index, file_id in enumerate(photo_ids + ['owned-photo-invalid']):
        document_bodies[file_id] = tiny_png(index) if file_id in photo_ids else b'not a PNG'
        document_files[file_id] = {
            'file_id': file_id, 'file_unique_id': f'{file_id}-unique',
            'file_size': len(document_bodies[file_id]), 'width': 1, 'height': 1,
        }
    photo_expectations = {}
    document_downloads = []
    failed_file_ids = set()
    update_batches = []
    # When getUpdates answered with nothing: a quiet window the plugin could see.
    empty_polls = []
    transcription_requests = []
    wav_buffer = io.BytesIO()
    with wave.open(wav_buffer, 'wb') as audio:
        audio.setnchannels(1)
        audio.setsampwidth(2)
        audio.setframerate(24000)
        audio.writeframes(b'\x00\x00' * 24000)
    voice_bytes = subprocess.run(
        ['ffmpeg', '-v', 'error', '-f', 'wav', '-i', 'pipe:0',
         '-c:a', 'libopus', '-f', 'ogg', 'pipe:1'],
        input=wav_buffer.getvalue(), capture_output=True, check=True).stdout
    document_bodies['owned-voice'] = voice_bytes
    document_files['owned-voice'] = {
        'file_id': 'owned-voice', 'file_unique_id': 'owned-voice-unique',
        'duration': 1, 'mime_type': 'audio/ogg', 'file_size': len(voice_bytes),
    }
    token_parts = [
        json.dumps({'alg': 'RS256', 'typ': 'JWT'}).encode(),
        json.dumps({'exp': 4102444800,
                    'https://api.openai.com/auth':
                    {'chatgpt_account_id': 'owned-lifecycle'}}).encode(),
        b'synthetic-signature',
    ]
    transcription_token = '.'.join(base64.urlsafe_b64encode(p).decode().rstrip('=')
                                   for p in token_parts)

    def native_album_prompts(marker='OWNED_ORIGINAL_', include_content=False):
        prompts = []
        for path in (root / 'sessions').rglob('*.jsonl'):
            for line in path.read_text().splitlines(keepends=True):
                if not line.endswith('\n'):
                    continue
                message = json.loads(line).get('message', {})
                if message.get('role') == 'user':
                    content = message['content']
                    text = content if isinstance(content, str) else '\n'.join(
                        block.get('text', '') for block in content)
                    if marker in text:
                        prompts.append(content if include_content else text)
        return prompts

    def check_photo_prompt(content, expected_ids, captions, native=False):
        assert isinstance(content, list), 'Photo album fell back to text/file input'
        text = '\n'.join(block.get('text', '') for block in content)
        positions = []
        for caption in captions:
            quoted = json.dumps(caption)
            assert text.count(quoted) == 1, 'Photo caption lost, changed, or duplicated'
            positions.append(text.index(quoted))
        assert positions == sorted(positions), 'Photo captions reordered'
        expected = [base64.b64encode(document_bodies[file_id]).decode() for file_id in expected_ids]
        if native:
            images = [f'data:{block["mimeType"]};base64,{block["data"]}'
                      for block in content if block.get('type') == 'image']
        else:
            images = [block['image_url']['url'] for block in content
                      if block.get('type') == 'image_url']
        expected_urls = ['data:image/png;base64,' + data for data in expected]
        assert_model_image_batch(images, expected_urls)
        assert 'Private local path' not in text, 'Photo album used document fallback'
        return text

    class Model(http.server.BaseHTTPRequestHandler):
        def log_message(self, *_args):
            pass

        def do_POST(self):
            request = json.loads(self.rfile.read(int(self.headers['Content-Length'])))
            assert self.path == '/v1/chat/completions', self.path
            model_requests.append(request)
            # Validate the very first album-bearing native request, not eventual
            # accumulated context after three independently accepted prompts.
            album_users = [message for message in request['messages']
                           if message['role'] == 'user'
                           and 'OWNED_ORIGINAL_' in json.dumps(message)]
            if album_users:
                try:
                    assert len(album_users) == 1, 'Album split across owner prompts'
                    for file_id in heic_ids:
                        assert json.dumps(album_users[0]).count(
                            document_files[file_id]['file_name']) == 1, (
                                'First album request missing or duplicating a member')
                except AssertionError as error:
                    errors.append(f'Atomic native album request: {error}')
            for marker, (expected_ids, captions) in list(photo_expectations.items()):
                photo_users = [message for message in request['messages']
                               if message['role'] == 'user' and marker in json.dumps(message)]
                if photo_users:
                    try:
                        assert len(photo_users) == 1, 'Photos split across native owner prompts'
                        check_photo_prompt(photo_users[0]['content'], expected_ids, captions)
                    except AssertionError as error:
                        errors.append(f'Atomic native photo request: {error}')
            self.send_response(200)
            self.send_header('Content-Type', 'text/event-stream')
            self.end_headers()
            reply = f'OWNED_LIFECYCLE_REPLY_{len(model_requests)}'
            permission_probe = next((value for value in ('OWNED_YOLO_ENABLED', 'OWNED_YOLO_DISABLED')
                                     if request['messages'][-1]['role'] == 'user'
                                     and value in json.dumps(request['messages'][-1])), None)
            last_user = next((m for m in reversed(request['messages']) if m['role'] == 'user'), {})
            if TODO_PROMPT in json.dumps(last_user):
                self.todo_response(request)
                return
            if (request['messages'][-1]['role'] == 'user'
                    and 'OWNED_DESKTOP_QUESTION' in json.dumps(last_user)):
                arguments = {'questions': [{'id': 'desktop', 'question': 'Owned desktop question?',
                                             'options': [{'label': 'First'}, {'label': 'Second'}]}]}
                deltas = [({'role': 'assistant', 'tool_calls': [{
                    'index': 0, 'id': 'owned-desktop-ask', 'type': 'function',
                    'function': {'name': 'ask', 'arguments': json.dumps(arguments)}}]}, None),
                    ({}, 'tool_calls')]
            elif permission_probe:
                arguments = {'path': str(root / 'project' / f'{permission_probe}.txt'),
                             'content': permission_probe, 'i': 'Writing owned permission fixture'}
                deltas = [({'role': 'assistant', 'tool_calls': [{
                    'index': 0, 'id': 'owned-permission-write', 'type': 'function',
                    'function': {'name': 'write', 'arguments': json.dumps(arguments)}}]}, None),
                    ({}, 'tool_calls')]
            else:
                deltas = [({'role': 'assistant', 'content': reply}, None), ({}, 'stop')]
            for delta, finish in deltas:
                chunk = {'id': 'owned', 'object': 'chat.completion.chunk', 'created': 1,
                         'model': 'fixture', 'choices': [{'index': 0, 'delta': delta,
                                                         'finish_reason': finish}]}
                self.wfile.write(('data: ' + json.dumps(chunk) + '\n\n').encode())
                self.wfile.flush()
            self.wfile.write(b'data: [DONE]\n\n')
            self.wfile.flush()

        def todo_response(self, request):
            # These are genuine provider tool calls, not precomputed tool results.
            stage = len(todo_requests)
            todo_requests.append(request)

            def emit(delta, finish=None):
                chunk = {'id': f'owned-todo-{stage}', 'object': 'chat.completion.chunk', 'created': 1,
                         'model': 'fixture', 'choices': [{'index': 0, 'delta': delta,
                                                         'finish_reason': finish}]}
                self.wfile.write(('data: ' + json.dumps(chunk) + '\n\n').encode())
                self.wfile.flush()

            try:
                assert stage < len(todo_gates), 'Native todo sequence unexpectedly replayed'
                if stage == 0:
                    assert any(t['function']['name'] == 'todo' for t in request.get('tools', []))
                    emit({'role': 'assistant', 'content': '> ' + TODO_COMMENTS[0]})
                if stage:
                    assert todo_gates[stage].wait(40), f'Todo stage {stage} observation timed out'
                if stage == 5:
                    emit({'role': 'assistant', 'content': TODO_FINAL})
                    emit({}, 'stop')
                else:
                    if 2 <= stage <= 4:
                        comment = TODO_COMMENTS[stage - 1]
                        emit({'role': 'assistant',
                              'content': '\n\n' + ('```text\n' if stage == 4 else '> ') + comment})
                    operations = [
                        {'op': 'view'},
                        {'op': 'init', 'list': [
                            {'phase': 'Owned phase', 'items': TODO_TASKS[:4]},
                            {'phase': TODO_LONG_PHASE, 'items': [TODO_LONG_TASK]}]},
                        {'op': 'done', 'task': TODO_TASKS[0]},
                        {'op': 'block', 'task': TODO_TASKS[2], 'reason': 'Owned dependency'},
                        {'op': 'done', 'task': 'OWNED_TODO_MISSING_TASK'},
                    ]
                    emit({'tool_calls': [{'index': 0, 'id': f'owned-todo-tool-{stage}',
                                         'type': 'function', 'function': {
                                             'name': 'todo', 'arguments': json.dumps(operations[stage])}}]})
                    emit({}, 'tool_calls')
                self.wfile.write(b'data: [DONE]\n\n')
                self.wfile.flush()
            except Exception as error:
                errors.append(f'Native todo model fixture: {error}')

    class Telegram(http.server.BaseHTTPRequestHandler):
        def log_message(self, *_args):
            pass

        def do_GET(self):
            try:
                prefix = '/file/bot123:' + 'x' * 35 + '/documents/'
                assert self.path.startswith(prefix), self.path
                file_id = self.path[len(prefix):]
                body = document_bodies[file_id]
                with lock:
                    document_downloads.append(file_id)
                self.send_response(200)
                self.send_header('Content-Type', 'application/octet-stream')
                self.send_header('Content-Length', str(len(body)))
                self.end_headers()
                self.wfile.write(body)
            except Exception as error:
                errors.append(f'Synthetic file download: {error}')
                self.send_error(400)

        def do_POST(self):
            raw = self.rfile.read(int(self.headers['Content-Length']))
            if self.path == '/backend-api/transcribe':
                assert self.headers['Authorization'] == f'Bearer {transcription_token}'
                assert b'filename="dictation.wav"' in raw
                assert b'RIFF' in raw and b'WAVE' in raw and len(raw) > 48000
                transcription_requests.append(raw)
                body = json.dumps({'text': VOICE_TRANSCRIPT}).encode()
                self.send_response(200)
                self.send_header('Content-Type', 'application/json')
                self.send_header('Content-Length', str(len(body)))
                self.end_headers()
                self.wfile.write(body)
                return
            payload = json.loads(raw)
            method = self.path.rsplit('/', 1)[-1]
            try:
                with lock:
                    api_requests.append((method, payload))
                    if method == 'getMe':
                        result = {'id': 123, 'is_bot': True, 'has_topics_enabled': True,
                                  'username': 'OwnedLifecycleBot'}
                    elif method == 'getUpdates':
                        result = [u for u in updates if u['update_id'] >= payload.get('offset', 0)]
                        # As Telegram may, each response carries one member of an album at
                        # most: the next member waits for the plugin's next poll.
                        albums, kept = set(), []
                        for u in result:
                            group = u.get('message', {}).get('media_group_id')
                            if group in albums:
                                break
                            if group:
                                albums.add(group)
                            kept.append(u)
                        result = kept
                        if result:
                            update_batches.append((time.monotonic(),
                                                   [u['update_id'] for u in result]))
                        else:
                            empty_polls.append(time.monotonic())
                    elif method == 'getFile':
                        file_id = payload['file_id']
                        if file_id in failed_file_ids:
                            body = json.dumps({'ok': False, 'error_code': 400,
                                               'description': 'Owned missing album member'}).encode()
                            self.send_response(200)
                            self.send_header('Content-Type', 'application/json')
                            self.send_header('Content-Length', str(len(body)))
                            self.end_headers()
                            self.wfile.write(body)
                            return
                        result = {**document_files[file_id], 'file_path': f'documents/{file_id}'}
                    elif method == 'createForumTopic':
                        result = {'message_thread_id': 100 + sum(
                            m == method for m, _ in api_requests), 'name': payload['name']}
                    elif method == 'sendMessage':
                        message_id = len(messages) + 1
                        buttons = payload.get('reply_markup', {}).get('inline_keyboard', [])
                        if any(b['text'] == 'Yes' for row in buttons for b in row):
                            persisted = root / 'state/muxscope/notifications/messaging-telegram-123-42.json'
                            state = json.loads(persisted.read_text())
                            binding = next((t for t in state['topics']
                                            if t.get('destination')
                                            and str(t['destination']['channel']) == str(payload['chat_id'])
                                            and str(t['destination']['thread']) ==
                                            str(payload.get('message_thread_id'))
                                            and not t['deleted'] and not t.get('pending')), None)
                            assert binding and binding['process_key'] and binding['conversation_key'], (
                                'First-message question sent before durable exact topic binding')
                            initial_bindings[message_id] = binding.copy()
                        result = {'message_id': message_id, 'date': 1, 'chat': {'id': 42, 'type': 'private'},
                                  'message_thread_id': payload.get('message_thread_id'),
                                  'from': {'id': 123, 'is_bot': True},
                                  **{k: v for k, v in payload.items() if k != 'chat_id'}}
                        messages[message_id] = result.copy()
                    elif method in ('editMessageText', 'editMessageReplyMarkup'):
                        result = {**messages[payload['message_id']],
                                  **{k: v for k, v in payload.items() if k != 'chat_id'}}
                        messages[payload['message_id']] = result.copy()
                    elif method == 'deleteForumTopic':
                        assert terminating_pid is not None, 'Unexpected topic deletion'
                        # Exit is confirmed when the process ends; tmux may not have reaped it yet.
                        try:
                            process = Path(f'/proc/{terminating_pid}/stat').read_text().rsplit(')', 1)[1].split()[0]
                        except FileNotFoundError:
                            process = 'gone'
                        assert process in ('gone', 'Z'), 'Topic deleted before process exit'
                        result = True
                    elif method == 'setMessageReaction':
                        assert str(payload['chat_id']) == '42', payload
                        assert 'message_thread_id' not in payload, payload
                        assert payload['reaction'] in (
                            [{'type': 'emoji', 'emoji': '👍'}],
                            [{'type': 'emoji', 'emoji': '👎'}]), payload
                        assert payload['is_big'] is False, payload
                        incoming = next(u['message'] for u in updates
                                        if u.get('message', {}).get('message_id') == payload['message_id'])
                        if incoming.get('media_group_id') == 'owned-heic-album':
                            if payload['reaction'] == [{'type': 'emoji', 'emoji': '👍'}]:
                                assert all(file_id in document_downloads for file_id in heic_ids), (
                                    'Album acknowledged before all originals downloaded')
                                delivered = [stamp for stamp, batch in update_batches
                                             if any(u['update_id'] in batch
                                                    and u.get('message', {}).get('document', {}).get('file_id')
                                                    == heic_ids[-1] for u in updates)]
                                assert delivered and time.monotonic() - delivered[0] >= 2, (
                                    'Album acknowledged before final member quiet boundary')
                        photo_group = (incoming.get('media_group_id') or '').upper()
                        if (photo_group in photo_expectations
                                and payload['reaction'] == [{'type': 'emoji', 'emoji': '👍'}]):
                            expected_ids, _ = photo_expectations[photo_group]
                            assert all(file_id in document_downloads for file_id in expected_ids), (
                                'Photo album acknowledged before all images downloaded')
                            sequences = [u['update_id'] for u in updates
                                         if (u.get('message', {}).get('media_group_id') or '').upper() == photo_group]
                            delivered = [stamp for stamp, batch in update_batches
                                         if sequences[-1] in batch]
                            assert delivered and time.monotonic() - delivered[0] >= 2, (
                                'Photo album acknowledged before final quiet boundary')
                        assert incoming['from'] == {'id': 42, 'is_bot': False}, incoming
                        result = True
                    elif method in ('editForumTopic', 'answerCallbackQuery'):
                        result = True
                    else:
                        raise AssertionError(f'Unexpected Bot API call: {method}')
                response = {'ok': True, 'result': result}
                if method == 'setMessageReaction' and payload['message_id'] in failed_reaction_ids:
                    response = {'ok': False, 'error_code': 500, 'description': 'Owned reaction failure'}
            except Exception as error:
                errors.append(str(error))
                response = {'ok': False, 'error_code': 400, 'description': str(error)}
            body = json.dumps(response).encode()
            self.send_response(200)
            self.send_header('Content-Type', 'application/json')
            self.send_header('Content-Length', str(len(body)))
            self.end_headers()
            self.wfile.write(body)

    with tempfile.TemporaryDirectory(prefix='muxscope-telegram-lifecycle-', dir='/tmp') as temporary:
        root = Path(temporary)
        for name in ('agent', 'project', 'free-project', 'state', 'data', 'cache', 'config', 'sessions', 'bin'):
            (root / name).mkdir()
        servers = [http.server.ThreadingHTTPServer(('127.0.0.1', 0), handler)
                   for handler in (Model, Telegram)]
        threads = [threading.Thread(target=server.serve_forever, daemon=True) for server in servers]
        for thread in threads:
            thread.start()
        (root / 'agent/config.yml').write_text(
            'startup:\n  setupWizard: false\n  quiet: true\nmemory:\n  backend: off\n')
        # Use OpenAI's native image budget rather than OMP's five-image unknown-provider cap.
        # The explicit loopback endpoint and synthetic key keep model traffic isolated.
        (root / 'agent/models.yml').write_text(json.dumps({'providers': {'openai': {
            'baseUrl': f'http://127.0.0.1:{servers[0].server_port}/v1', 'apiKey': 'owned-synthetic-key',
            'api': 'openai-completions', 'models': [{
                'id': 'fixture', 'name': 'Owned local fixture', 'reasoning': False, 'input': ['text', 'image'],
                'cost': {'input': 0, 'output': 0, 'cacheRead': 0, 'cacheWrite': 0},
                'contextWindow': 128000, 'maxTokens': 8192,
            }],
        }}}))
        omp_command = [args.omp, '--session-dir', str(root / 'sessions'), '--no-extensions',
                       '--no-skills', '--no-rules', '--no-lsp', '--no-title', '--tools', 'read,write,todo,ask',
                       '--thinking', 'off', '--approval-mode', 'always-ask',
                       '--system-prompt', 'Owned loopback fixture.',
                       '-e', str(ROOT / 'integrations/omp.ts'),
                       '--provider', 'openai', '--model', 'fixture']
        for name, command in [('omp', omp_command), ('tmux', [real_tmux, '-f', '/dev/null'])]:
            wrapper = root / 'bin' / name
            wrapper.write_text('#!/bin/sh\nexec ' + shlex.join(command) + ' "$@"\n')
            wrapper.chmod(0o700)
        env = dict(os.environ)
        for key in ('TMUX', 'TMUX_PANE', 'OMP_PROFILE', 'PI_PROFILE'):
            env.pop(key, None)
        # The worker of a smoke serves tmux here too, so every process shares its runtime.
        (root / 'runtime').mkdir(mode=0o700, exist_ok=True)
        env.update(XDG_RUNTIME_DIR=str(root / 'runtime'))
        env.update(PI_CODING_AGENT_DIR=str(root / 'agent'), XDG_STATE_HOME=str(root / 'state'),
                   XDG_DATA_HOME=str(root / 'data'), XDG_CACHE_HOME=str(root / 'cache'),
                   XDG_CONFIG_HOME=str(root / 'config'), TERM='xterm-256color',
                   PATH=str(root / 'bin') + os.pathsep + env['PATH'])
        socket = str(root / 'tmux.sock')
        (root / 'config/muxscope').mkdir()
        (root / 'config/muxscope/config.toml').write_text(
            '[plugins.host-tmux]\nsocket = ' + json.dumps(socket) + '\n[master]\nproject = "owned-master"\n'
            '[[master.sessions.profiles]]\nname = "reader"\ndescription = "Owned read-only tools"\n'
            'skills = []\ntools = ["read"]\nmodel = "openai/fixture"\n')
        tmux = [str(root / 'bin/tmux'), '-S', socket]
        rpc = smoke = None
        client = None
        master = slave = None
        try:
            subprocess.run(tmux + ['new-session', '-d', '-s', 'lifecycle', '-n', 'ordinary',
                                   '-x', '140', '-y', '40', '-c', str(root / 'project'), '/bin/sleep', '300'],
                           env=env, check=True)
            shell = subprocess.check_output(tmux + [
                'new-window', '-d', '-P', '-F', '#{pane_id}', '-t', 'lifecycle:8',
                '-n', 'unselected-shell', '/bin/sh'], env=env, text=True).strip()
            shell_pid = int(subprocess.check_output(
                tmux + ['display-message', '-p', '-t', shell, '#{pane_pid}'], env=env, text=True))
            panes = [subprocess.check_output(tmux + [
                'new-window', '-d', '-P', '-F', '#{pane_id}', '-t', f'lifecycle:{index}',
                '-c', str(root / 'project'), str(root / 'bin/omp')], env=env, text=True).strip()
                     for index in (2, 3)]
            with (root / 'smoke.log').open('w+') as smoke_log:
                rpc = tmux_control.Worker(socket, env)

                def call(name, arguments=None):
                    return rpc.call(name, arguments)

                def manual_windows(session):
                    return subprocess.check_output(tmux + [
                        'list-windows', '-t', session, '-f', '#{==:#{@muxscope_agents},}',
                        '-F', '#{window_id}:#{window_name}:#{window_active}'],
                        env=env, text=True)

                def assert_managed(agent, project):
                    assert agent['project'] == project, agent
                    tmux_control.OBSERVED_SERVERS.setdefault(socket, set()).add(agent['server_key'])
                    transport = tmux_control.physical_tmux(agent)
                    assert transport[-1] == socket, 'Managed agent escaped the native server'
                    name, index, owner = subprocess.check_output(transport + [
                        'display-message', '-p', '-t', agent['pane'],
                        '#{session_name}\t#{window_index}\t#{@muxscope_agents}'],
                        env=env, text=True).strip().split('\t')
                    assert name == project and index == '0' and owner.startswith('v1-'), agent
                    metadata = json.loads(subprocess.check_output(transport + [
                        'show-options', '-pqv', '-t', agent['pane'], '@muxscope_launch'],
                        env=env, text=True))
                    assert metadata['owner'] == owner and metadata['project'] == project, metadata

                def ready(pane, server_key=None):
                    return next((a for a in call('list_agents')['agents']
                                 if a['pane'] == pane
                                 and (a['server_key'] == server_key if server_key else
                                      a['server_key'].rsplit(',', 3)[0] == socket)
                                 and a['state'] in ('idle', 'input')), None)

                for index, pane in enumerate(panes, 1):
                    agent = wait_for(lambda: ready(pane), 'Owned seed not ready')
                    wait_for(lambda: call('read_agent', {
                        'id': agent['id'], 'lines': 1, 'check_input': True}).get('input_ready'),
                        'Owned input bridge not ready')
                    assert call('send_message', {'id': agent['id'], 'text': f'Owned lifecycle seed {index}.'})['submitted']
                    wait_for(lambda: len(model_requests) == index, 'Seed did not reach local model')
                    wait_for(lambda: ready(pane), 'Seed did not finish')
                seeds = [next(a for a in call('list_agents')['agents'] if a['pane'] == pane) for pane in panes]
                assert all(a['project'] == 'lifecycle' for a in seeds), seeds
                ids = [a['session_id'] for a in seeds]
                assert all(ids) and ids[0] != ids[1]
                transcripts = {p: p.read_bytes() for p in (root / 'sessions').rglob('*.jsonl')}
                assert transcripts, 'No saved OMP transcripts'
                # The owned worker transcribes voice notes through a loopback codex-lb route.
                with (root / 'config/muxscope/config.toml').open('a') as config:
                    config.write('[plugins.speech.transcription]\nprovider = "codex-lb"\n'
                                 f'endpoint = "http://127.0.0.1:{servers[1].server_port}/backend-api/transcribe"\n'
                                 'token = { env = "MUXSCOPE_LIFECYCLE_TRANSCRIPTION_TOKEN" }\n')
                smoke_env = {**env, 'MUXSCOPE_LIFECYCLE_SOCKET': socket,
                             'MUXSCOPE_LIFECYCLE_IDS': json.dumps(ids),
                             'MUXSCOPE_LIFECYCLE_API': f'http://127.0.0.1:{servers[1].server_port}',
                             'MUXSCOPE_LIFECYCLE_TRANSCRIPTION_TOKEN': transcription_token}

                def run_smoke(test, extra_env=None):
                    """The test is the messaging plugin of an owned worker serving this tmux socket."""
                    (root / 'status.json').unlink(missing_ok=True)
                    return plugin_smoke.Smoke(
                        binary=tmux_control.BINARY, root=root, env=smoke_env, socket=socket,
                        unit_binary=unit_binary, test=test, log=smoke_log, extra_env=extra_env)

                smoke = run_smoke(TEST)

                def status():
                    assert smoke.poll() is None, 'Rust driver exited; inspect captured smoke output'
                    assert not errors, errors
                    path = root / 'status.json'
                    current = json.loads(path.read_text()) if path.exists() else {}
                    return current if current.get('router_pid') == smoke.pid else {}

                state = wait_for(lambda: (s if len(s.get('topics', [])) == 2 else None)
                                 if (s := status()) else None, 'Router did not bind both topics')
                target = next(a for a in state['agents'] if a['session_id'] == ids[0])
                topic = next(t for t in state['topics'] if t['conversation_key'] == target['conversation_key'])
                thread_id = int(topic['destination']['thread'])

                def inject(text=None, confirmation=None, choice=None, owner=42, thread=None,
                           document=None, reply_document=None, reply_owner=42, reply_thread=None,
                           media_group=None, photo=None, reply_photo=None,
                           voice=False, reply_voice=False, reply_message=None, wait=True):
                    with lock:
                        sequence = len(updates) + 1
                        if text is not None or document is not None or photo is not None or voice:
                            update = {'message': {'message_id': 1000 + sequence, 'date': 1,
                                      'chat': {'id': 42, 'type': 'private'},
                                      'message_thread_id': thread_id if thread is None else thread,
                                      'from': {'id': owner, 'is_bot': False},
                                      **({'document': document_files[document],
                                          **({'caption': text} if text is not None else {})}
                                         if document is not None else {'text': text})}}
                            if photo is not None:
                                update['message'].pop('text', None)
                                update['message']['photo'] = [document_files[photo]]
                                if text is not None:
                                    update['message']['caption'] = text
                            if voice or reply_voice:
                                note = {
                                    'message_id': 902, 'date': 1,
                                    'chat': {'id': 42, 'type': 'private'},
                                    'message_thread_id': thread_id,
                                    'from': {'id': 42, 'is_bot': False},
                                    'forward_origin': {'type': 'user', 'date': 1,
                                                       'sender_user': {'id': 42, 'is_bot': False}},
                                    'forward_from': {'id': 42, 'is_bot': False},
                                    'forward_date': 1,
                                    'voice': document_files['owned-voice'],
                                }
                                if voice:
                                    message_id = update['message']['message_id']
                                    update['message'] = {**note, 'message_id': message_id}
                                else:
                                    update['message']['reply_to_message'] = note
                            if media_group is not None:
                                update['message']['media_group_id'] = media_group
                            if reply_document is not None:
                                update['message']['reply_to_message'] = {
                                    'message_id': 900, 'date': 1,
                                    'chat': {'id': 42, 'type': 'private'},
                                    'message_thread_id': thread_id if reply_thread is None else reply_thread,
                                    'from': {'id': reply_owner, 'is_bot': reply_owner == 123},
                                    'document': document_files[reply_document],
                                    'caption': REPLY_DOCUMENT_CAPTION,
                                }
                            if reply_photo is not None:
                                update['message']['reply_to_message'] = {
                                    'message_id': 901, 'date': 1,
                                    'chat': {'id': 42, 'type': 'private'},
                                    'message_thread_id': thread_id,
                                    'from': {'id': 42, 'is_bot': False},
                                    'photo': [document_files[reply_photo]],
                                    'caption': 'OWNED_REFERENCED_PHOTO',
                                }
                            if reply_message is not None:
                                update['message']['reply_to_message'] = reply_message
                        else:
                            button = next(b for row in confirmation['reply_markup']['inline_keyboard']
                                          for b in row if b['text'] == choice)
                            message = {**confirmation,
                                       'message_thread_id': thread_id if thread is None else thread}
                            update = {'callback_query': {'id': f'click-{sequence}',
                                      'from': {'id': owner, 'is_bot': False}, 'message': message,
                                      'chat_instance': 'owned', 'data': button['callback_data']}}
                        updates.append({'update_id': sequence, **update})
                    if wait:
                        wait_for(lambda: (status().get('offset') or 0) > sequence, 'Update not consumed')
                    return sequence

                def confirmation():
                    with lock:
                        return next((m.copy() for m in reversed(list(messages.values()))
                                     if any(b['text'] == 'Yes, delete'
                                            for row in m.get('reply_markup', {}).get('inline_keyboard', [])
                                            for b in row)), None)

                def intact():
                    current = status()['agents']
                    assert {(a['session_id'], a['pid']) for a in current} == {
                        (a['session_id'], a['pid']) for a in seeds}
                    assert not any(m == 'deleteForumTopic' for m, _ in api_requests)

                inject('/delete')
                cancelled = wait_for(confirmation, 'Delete confirmation missing')
                intact()
                inject(confirmation=cancelled, choice='No, keep')
                intact()
                resolved = messages[cancelled['message_id']]
                assert resolved['reply_markup']['inline_keyboard'] == [], resolved
                assert 'cancel' in resolved['text'].lower(), resolved
                print('PASS /delete before confirmation and No preserve both processes; controls removed')
                rejected_message_id = 1000 + len(updates) + 1
                failed_reaction_ids.add(rejected_message_id)
                rejected_sequence = inject('OWNED_INVALID_PROMPT\x01')
                assert rejected_message_id == 1000 + rejected_sequence
                assert [(p['message_id'], p['reaction']) for m, p in api_requests
                        if m == 'setMessageReaction'] == [
                            (rejected_message_id, [{'type': 'emoji', 'emoji': '👎'}])]
                assert len(model_requests) == 2, 'Rejected prompt reached the model'
                intact()
                print('PASS confirmed invalid prompt gets thumbs-down; reaction failure preserves agents')
                inject('/delete')
                stale = wait_for(confirmation, 'Second confirmation missing')
                inject(confirmation=stale, choice='Yes, delete', owner=43)
                intact()
                other_thread = next(int(t['destination']['thread']) for t in state['topics'] if t != topic)
                inject(confirmation=stale, choice='Yes, delete', thread=other_thread)
                intact()
                inject('/stop')
                stopped = status()
                assert [a['session_id'] for a in stopped['agents']] == [ids[1]], stopped
                assert not Path(f"/proc/{target['pid']}").exists()
                assert any(h['session_id'] == ids[0] and h['exited'] for h in stopped['history']), stopped
                assert all(p.exists() and p.read_bytes().startswith(data) for p, data in transcripts.items())
                assert not any(m == 'deleteForumTopic' for m, _ in api_requests)
                print('PASS /stop confirmed process exit with exited history, topic and transcripts retained')
                preserved_windows = manual_windows('lifecycle')
                accepted_sequence = inject(PROMPT)
                resumed = wait_for(lambda: next((a for a in status()['agents'] if a['session_id'] == ids[0]
                                                and a['state'] in ('idle', 'input')), None), 'Exact resume failed')
                wait_for(lambda: any(m == 'sendMessage' and 'OWNED_LIFECYCLE_REPLY_3' in p['text']
                                     for m, p in api_requests), 'Resumed final not delivered')
                assert resumed['pid'] != target['pid']
                assert (resumed['server_key'], resumed['pane']) != (target['server_key'], target['pane']), 'Restore reused the original manual pane'
                assert_managed(resumed, 'lifecycle')
                manual_after = manual_windows('lifecycle')
                assert manual_after == preserved_windows, ('Restore changed manual project windows', preserved_windows, manual_after)
                assert len(model_requests) == 3, 'Prompt was replayed'
                user = next(m for m in reversed(model_requests[2]['messages']) if m['role'] == 'user')['content']
                assert (user == PROMPT if isinstance(user, str) else
                        [b['text'] for b in user if b.get('type') == 'text'] == [PROMPT]), user
                assert [(p['message_id'], p['reaction']) for m, p in api_requests
                        if m == 'setMessageReaction'] == [
                            (rejected_message_id, [{'type': 'emoji', 'emoji': '👎'}]),
                            (1000 + accepted_sequence, [{'type': 'emoji', 'emoji': '👍'}])]
                print('PASS acceptance reacts after failed rejection display; controls do not')
                stale_sequence = len(updates) + 1
                (root / 'expected-rejection').write_text(str(stale_sequence + 1))
                inject(confirmation=stale, choice='Yes, delete')
                assert status()['rejected_offsets'] == [stale_sequence + 1]
                assert any(a['pid'] == resumed['pid'] for a in status()['agents'])
                assert not any(m == 'deleteForumTopic' for m, _ in api_requests)
                print('PASS exact topic resume once; unauthorized, cross-topic and stale replacement callbacks safe')

                # Hold synthetic continuations until each real native mutation
                # traverses Control, Router and Telegram.
                probe = root / 'todo-probe-id'
                probe.write_text(resumed['id'])
                wait_for(lambda: (t := status().get('todos')) is not None
                         and not t['present'] and t['statuses'] == [],
                         'New native conversation unexpectedly has a plan')
                todo_api_start = len(api_requests)
                inject(TODO_PROMPT)

                def plain(payload):
                    # Entity payloads already contain literal text, including untrusted HTML.
                    if payload.get('parse_mode') == 'HTML':
                        return html.unescape(re.sub(r'<[^>]*>', '', payload['text']))
                    return payload['text']

                def units(text):
                    return len(text.encode('utf-16-le')) // 2

                def entity_text(payload, entity):
                    encoded = plain(payload).encode('utf-16-le')
                    start = entity['offset'] * 2
                    return encoded[start:start + entity['length'] * 2].decode('utf-16-le')

                def assert_todo_entities(payload, full=False):
                    text = plain(payload)
                    assert 'parse_mode' not in payload, 'Todo must use explicit Telegram entities'
                    assert units(text) <= 4000, 'Rendered Telegram message exceeds budget'
                    entities = payload.get('entities', [])
                    for entity in entities:
                        assert 0 <= entity['offset'] < units(text)
                        assert 0 < entity['length'] <= units(text) - entity['offset']
                        entity_text(payload, entity)  # Also rejects split UTF-16 surrogate pairs.
                    headings = [entity for entity in entities if entity['type'] == 'bold'
                                and entity_text(payload, entity).startswith('Todo')]
                    assert len(headings) == 1, 'Expected one bold Todo heading'
                    heading = headings[0]
                    start = heading['offset']
                    footer = text.encode('utf-16-le')[start * 2:].decode('utf-16-le')
                    for entity in entities:
                        if entity['offset'] + entity['length'] > start:
                            assert entity['type'] in ('bold', 'bot_command'), (
                                'Task text inherited or injected formatting', entity)
                            assert entity['offset'] >= start, 'Commentary entity crosses into Todo'
                    phase_labels = [entity_text(payload, entity) for entity in entities
                                    if entity['type'] == 'bold' and entity['offset'] > start]
                    assert any('Owned phase' in label for label in phase_labels), phase_labels
                    assert phase_labels == ['Owned phase', TODO_LONG_PHASE], phase_labels
                    assert '\n\n' in footer, 'Full plan needs clearly separated phases'
                    if full:
                        return footer
                    assert re.search(r'\d+\s*/\s*5', footer.splitlines()[0]), footer
                    prefix = text.encode('utf-16-le')[:start * 2].decode('utf-16-le')
                    divider = prefix.rstrip().splitlines()[-1]
                    assert divider.strip() and not any(char.isalnum() for char in divider), (
                        'Missing distinct divider after commentary', prefix)
                    rows = [line for line in footer.splitlines()
                            if line.startswith(('✓ ', '▶ ', '○ ', '⚠ ', '⊘ '))]
                    assert len(rows) == len(TODO_TASKS), rows
                    assert all(row.endswith(task) for row, task in zip(rows, TODO_TASKS)), (
                        'Todo task text or order changed', rows)
                    for comment in TODO_COMMENTS:
                        if comment in text:
                            assert comment in prefix, 'Commentary appeared below Todo'
                    return footer

                receipt = None

                def progress_edits():
                    with lock:
                        return [p.copy() for m, p in api_requests[todo_api_start:]
                                if m == 'editMessageText'
                                and (p.get('message_id') == receipt
                                     or any(marker in p.get('text', '') for marker in TODO_COMMENTS + TODO_TASKS))]

                def initial_progress():
                    with lock:
                        return next((message.copy() for message in messages.values()
                                     if TODO_COMMENTS[0] in message.get('text', '')), None)

                first = wait_for(initial_progress, 'Initial commentary message was not delivered')
                receipt = first['message_id']
                assert not any(task in plain(first) for task in TODO_TASKS)
                assert str(first['chat']['id']) == '42'
                assert messages[receipt]['message_thread_id'] == thread_id
                todo_gates[1].set()

                def rendered(statuses, comment):
                    icons = {'done': '✓', 'in_progress': '▶', 'pending': '○', 'blocked': '⚠'}
                    selected = range(len(statuses))
                    for payload in reversed(progress_edits()):
                        text = plain(payload)
                        if comment not in text or 'Todo' not in text:
                            continue
                        rows = [line for line in text.splitlines()
                                if line.startswith(('✓ ', '▶ ', '○ ', '⚠ ', '⊘ '))]
                        if len(rows) != len(TODO_TASKS) or any(
                                not row.startswith(icons[statuses[i]] + ' ')
                                or TODO_TASKS[i].split(' 🧪')[0] not in row
                                for row, i in zip(rows, selected)):
                            continue
                        assert payload['message_id'] == receipt, 'Progress switched Telegram receipt'
                        footer = assert_todo_entities(payload)
                        assert re.search(rf'\b{statuses.count("done")}\s*/\s*5\b',
                                         footer.splitlines()[0]), footer
                        for row, i in zip(rows, selected):
                            assert row.endswith(TODO_TASKS[i]), 'Task text was shortened or rewritten'
                        assert '<b>literal</b>' in footer, 'Task HTML was interpreted'
                        return payload
                    return None

                expected_states = [
                    ['in_progress', 'pending', 'pending', 'pending', 'pending'],
                    ['done', 'in_progress', 'pending', 'pending', 'pending'],
                    ['done', 'in_progress', 'blocked', 'pending', 'pending'],
                ]
                for stage, expected in enumerate(expected_states, 1):
                    wait_for(lambda: len(todo_requests) == stage + 2,
                             f'Native todo operation {stage} did not execute')
                    wait_for(lambda: status().get('todos', {}).get('statuses') == expected,
                             f'Native todo state mismatch after operation {stage}')
                    wait_for(lambda: rendered(expected, TODO_COMMENTS[stage - 1]),
                             f'Live Todo missing or not below commentary after operation {stage}')
                    if stage == 3:
                        before_rejection = status()['todos']
                    todo_gates[stage + 1].set()
                wait_for(lambda: len(todo_requests) == 6, 'Rejected native mutation did not return')
                wait_for(lambda: rendered(expected_states[-1], TODO_COMMENTS[3]),
                         'Later commentary displaced or rewrote the authoritative Todo')
                assert status()['todos'] == before_rejection, 'Rejected mutation changed native plan'

                def native_todo_results():
                    found = {}
                    for path in (root / 'sessions').rglob('*.jsonl'):
                        for line in path.read_text().splitlines(keepends=True):
                            if not line.endswith('\n'):
                                continue
                            message = json.loads(line).get('message', {})
                            call_id = message.get('toolCallId', '')
                            if message.get('role') == 'toolResult' and call_id.startswith('owned-todo-tool-'):
                                assert call_id not in found, 'Native todo tool executed more than once'
                                found[call_id] = message
                    return found

                results = wait_for(lambda: r if len(r := native_todo_results()) == 5 else None,
                                   'Native todo tool results missing from provider transcript')
                assert all(not results[f'owned-todo-tool-{i}'].get('isError') for i in range(4))
                assert results['owned-todo-tool-4'].get('isError') is True
                native_phases = results['owned-todo-tool-3']['details']['phases']
                assert results['owned-todo-tool-4']['details']['phases'] == native_phases
                assert [task['status'] for phase in native_phases for task in phase['tasks']] == [
                    'completed', 'in_progress', 'blocked', 'pending', 'pending']
                todo_gates[5].set()

                def final_message():
                    with lock:
                        return next((m.copy() for m in messages.values()
                                     if TODO_FINAL in m.get('text', '')), None)

                final = wait_for(final_message, 'Separate native final was not sent')
                assert final['message_id'] != receipt
                assert final['message_thread_id'] == thread_id
                assert not any(task in final['text'] for task in TODO_TASKS)
                wait_for(lambda: ready(resumed['pane'], resumed['server_key']), 'Native todo turn did not finish')

                # /todo reads the native plan without a model turn or transcript mutation.
                before_read = {p: p.read_bytes() for p in (root / 'sessions').rglob('*.jsonl')}
                request_count = len(model_requests)
                read_start = len(api_requests)
                inject('/todo')
                todo_reply = wait_for(lambda: next((p for m, p in api_requests[read_start:]
                                                   if m == 'sendMessage'
                                                   and all(task in p.get('text', '') for task in TODO_TASKS)), None),
                                      '/todo did not retrieve the current native plan')
                assert todo_reply['message_thread_id'] == thread_id
                full_todo = assert_todo_entities(todo_reply, full=True)
                for icon, task in zip(('✓', '▶', '⚠', '○', '○'), TODO_TASKS):
                    assert f'{icon} {task}' in full_todo, 'Full plan changed original task text'
                assert len(model_requests) == request_count, '/todo submitted a model request'
                assert {p: p.read_bytes() for p in (root / 'sessions').rglob('*.jsonl')} == before_read
                assert status()['todos'] == before_rejection
                edits = progress_edits()
                assert all(p['message_id'] == receipt and str(p['chat_id']) == '42' for p in edits)
                has_todo = False
                for payload in edits:
                    text = plain(payload)
                    assert units(text) <= 4000
                    has_todo = has_todo or any(task in text for task in TODO_TASKS)
                    if has_todo:
                        assert_todo_entities(payload)
                for method, payload in api_requests[todo_api_start:]:
                    if method in ('sendMessage', 'editMessageText'):
                        assert not any(secret in payload.get('text', '') for secret in (
                            'owned-todo-tool-', 'OWNED_TODO_MISSING_TASK', 'Owned dependency'))
                for path in (root / 'state/muxscope').rglob('*'):
                    if path.is_file():
                        assert not any(task.encode() in path.read_bytes() for task in TODO_TASKS), path
                probe.unlink()
                print('PASS native todo success/rejection, rich isolated bottom footer on exact receipt, '
                      'all full Unicode tasks in phase order, literal read-only /todo, separate final and private state')

                # Documents remain inert bytes. All Telegram getFile and file
                # requests terminate on the owned loopback fixture above.
                document_request_start = len(model_requests)
                file_api_start = len(api_requests)
                for overrides in (
                    {'owner': 43},
                    {'thread': 999999},
                    {'reply_document': 'owned-document', 'reply_owner': 43},
                    {'reply_document': 'owned-document', 'reply_thread': other_thread},
                ):
                    inject(EMPTY_DOCUMENT_CAPTION, document='owned-empty', **overrides)
                    assert len(model_requests) == document_request_start, (
                        'Unauthorized/cross-topic document submitted partial context')
                    assert not document_downloads, 'Rejected document downloaded bytes'
                    assert not any(method == 'getFile' for method, _ in api_requests[file_api_start:]), (
                        'Rejected document requested a Telegram file')

                def user_texts(request):
                    return [message['content'] if isinstance(message['content'], str) else
                            '\n'.join(block.get('text', '') for block in message['content'])
                            for message in request['messages'] if message['role'] == 'user']

                document_prompts = []

                def document_turn(caption, **kwargs):
                    before = len(model_requests)
                    baseline = set(user_texts(model_requests[-1]))
                    api_start = len(api_requests)
                    sequence = inject(caption, **kwargs)

                    def delivered():
                        for number, request in enumerate(model_requests[before:], before + 1):
                            for text in user_texts(request):
                                if (text not in baseline and 'Private local path (quoted): ' in text
                                        and caption in text):
                                    return number, text
                        return None

                    number, prompt = wait_for(delivered, 'Document did not reach actual native model context')
                    wait_for(lambda: any(method == 'sendMessage'
                                         and f'OWNED_LIFECYCLE_REPLY_{number}' in payload['text']
                                         for method, payload in api_requests[api_start:]),
                             'Document native model final was not delivered')
                    wait_for(lambda: ready(resumed['pane'], resumed['server_key']), 'Document native turn did not finish')
                    # Native todo reminders may cause additional model requests;
                    # the owner-authored document prompt must still occur exactly once.
                    assert user_texts(model_requests[-1]).count(prompt) == 1, 'Document prompt replayed'
                    assert [(payload['message_id'], payload['reaction'])
                            for method, payload in api_requests[api_start:]
                            if method == 'setMessageReaction'] == [
                                (1000 + sequence, [{'type': 'emoji', 'emoji': '👍'}])]
                    document_prompts.append(prompt)
                    return prompt

                def check_document_prompt(prompt, expected):
                    paths = [Path(json.loads(line.split(': ', 1)[1]))
                             for line in prompt.splitlines()
                             if line.startswith('Private local path (quoted): ')]
                    assert len(paths) == len(expected), prompt
                    for path, (file_id, caption) in zip(paths, expected):
                        metadata = document_files[file_id]
                        cache = root / 'state/muxscope/notifications/messaging-telegram-123-42.media'
                        assert path.is_absolute() and path.parent == cache, path
                        assert not path.is_symlink() and not path.parent.is_symlink(), path
                        assert path.stat().st_mode & 0o777 == 0o600, path
                        assert path.parent.stat().st_mode & 0o777 == 0o700, path.parent
                        assert path.read_bytes() == document_bodies[file_id], path
                        assert 'OWNED_' not in path.name, 'Original filename used as cache path'
                        for label, value in (
                            ('Original filename', metadata['file_name']),
                            ('MIME type', metadata['mime_type']),
                            ('Caption', caption),
                            ('Private local path', str(path)),
                        ):
                            quoted = f'{label} (quoted): {json.dumps(value)}'
                            assert prompt.count(quoted) == 1, (quoted, prompt)
                    return paths

                prompt = document_turn(DOCUMENT_CAPTION, document='owned-document')
                first_paths = check_document_prompt(prompt, [('owned-document', DOCUMENT_CAPTION)])
                assert document_downloads == ['owned-document']
                assert 'Current document' in prompt and 'Replied-to document' not in prompt
                for reply_owner in (42, 123):
                    prompt = document_turn(EMPTY_DOCUMENT_CAPTION, document='owned-empty',
                                           reply_document='owned-document', reply_owner=reply_owner)
                    paths = check_document_prompt(prompt, [
                        ('owned-document', REPLY_DOCUMENT_CAPTION),
                        ('owned-empty', EMPTY_DOCUMENT_CAPTION),
                    ])
                    assert paths[0] != paths[1]
                    assert prompt.index('Replied-to document') < prompt.index('Current document')
                    assert prompt.index(str(paths[0])) < prompt.index(str(paths[1]))
                assert document_downloads == [
                    'owned-document', 'owned-document', 'owned-empty', 'owned-document', 'owned-empty']
                assert [payload['file_id'] for method, payload in api_requests[file_api_start:]
                        if method == 'getFile'] == document_downloads
                assert all(user_texts(model_requests[-1]).count(prompt) == 1 for prompt in document_prompts)
                assert first_paths[0].read_bytes() == DOCUMENT_BYTES

                # Each member arrives in a distinct getUpdates response, with
                # later members resetting the quiet window before it expires.
                heic_api_start = len(api_requests)
                heic_download_start = len(document_downloads)
                heic_request_start = len(model_requests)
                # Every member is queued at once; the server hands out one per poll.
                heic_sequences = [inject(HEIC_CAPTIONS[index], document=file_id,
                                         media_group='owned-heic-album', wait=False)
                                  for index, file_id in enumerate(heic_ids)]
                wait_for(lambda: (status().get('offset') or 0) > heic_sequences[-1], 'Album not consumed')
                assert len(model_requests) == heic_request_start, (
                    'Partial album reached model before collection completed')
                assert document_downloads[heic_download_start:] == [], (
                    'Partial album started native file submission')
                assert not any(method in ('getFile', 'setMessageReaction')
                               for method, _ in api_requests[heic_api_start:]), (
                    'Album downloaded or acknowledged before quiet completion')
                deliveries = [next((stamp for stamp, batch in update_batches if sequence in batch), None)
                              for sequence in heic_sequences]
                assert all(stamp is not None for stamp in deliveries)
                # The plugin never saw a quiet poll between members, however slow its loop ran.
                assert all(earlier < later for earlier, later in zip(deliveries, deliveries[1:])), deliveries
                assert not any(deliveries[0] < stamp < deliveries[-1] for stamp in empty_polls), (
                    'A poll came back empty between album members')
                assert all(sum(sequence in batch for sequence in heic_sequences) <= 1
                           for _, batch in update_batches), 'Album was not split across responses'

                wait_for(lambda: len(model_requests) > heic_request_start,
                         'Collected HEIC album did not reach actual native model')
                first_request = model_requests[heic_request_start]
                album_prompts = [text for text in user_texts(first_request)
                                 if 'OWNED_ORIGINAL_' in text]
                assert len(album_prompts) == 1, 'First album request must contain ONE owner prompt'
                context = album_prompts[0]
                previous_position = -1
                for file_id, caption in zip(heic_ids, HEIC_CAPTIONS):
                    filename = document_files[file_id]['file_name']
                    quoted_name = f'Original filename (quoted): {json.dumps(filename)}'
                    assert context.count(quoted_name) == 1, 'First request lost or duplicated HEIC member'
                    assert context.count(f'Caption (quoted): {json.dumps(caption)}') == 1, (
                        'Album caption changed')
                    position = context.index(quoted_name)
                    assert position > previous_position, 'HEIC original order changed'
                    previous_position = position
                    following = context[position:].split('Private local path (quoted): ', 1)[1]
                    path = Path(json.loads(following.splitlines()[0]))
                    assert path.read_bytes() == document_bodies[file_id], 'HEIC original bytes changed'
                    assert path.stat().st_mode & 0o777 == 0o600
                    assert path.parent.stat().st_mode & 0o777 == 0o700
                wait_for(lambda: any(method == 'sendMessage'
                                     and f'OWNED_LIFECYCLE_REPLY_{heic_request_start + 1}' in payload['text']
                                     for method, payload in api_requests[heic_api_start:]),
                         'Album model final was not delivered')
                wait_for(lambda: ready(resumed['pane'], resumed['server_key']), 'Grouped HEIC native input did not finish')
                assert document_downloads[heic_download_start:] == heic_ids
                assert [(payload['message_id'], payload['reaction'])
                        for method, payload in api_requests[heic_api_start:]
                        if method == 'setMessageReaction'] == [
                            (1000 + sequence, [{'type': 'emoji', 'emoji': '👍'}])
                            for sequence in heic_sequences]
                # Provider todo continuations are not extra owner submissions.
                # Every subsequent request must retain precisely the one album prompt.
                for request in model_requests[heic_request_start:]:
                    assert [text for text in user_texts(request) if 'OWNED_ORIGINAL_' in text] == [context]
                assert native_album_prompts() == [context], 'Native session accepted more than one album prompt'
                assert not errors, errors
                print('PASS first native album request contains all three ordered HEIC originals '
                      'and literal captions in ONE owner prompt; split responses stay quiet, '
                      'all member acknowledgements follow full submission')

                # A tombstoned group must not reopen for a newly arriving message.
                # A rejected member must poison its entire new group, not submit siblings.
                rejected_request_start = len(model_requests)
                rejected_api_start = len(api_requests)
                rejected_download_start = len(document_downloads)
                inject('OWNED_LATE_ALBUM_MEMBER', document='owned-empty',
                       media_group='owned-heic-album')
                for overrides in ({'owner': 43}, {'thread': 999999}):
                    inject('OWNED_UNAUTHORIZED_ALBUM', document='owned-empty',
                           media_group='owned-ignored-album', **overrides)
                time.sleep(2.5)
                assert len(model_requests) == rejected_request_start, 'Late/unauthorized album submitted'
                assert len(document_downloads) == rejected_download_start
                assert not any(method == 'getFile'
                               for method, _ in api_requests[rejected_api_start:])

                failed_file_ids.add('owned-empty')
                failed_api_start = len(api_requests)
                for file_id in ('owned-document', 'owned-empty', 'owned-document'):
                    inject('OWNED_FAILED_ALBUM', document=file_id, media_group='owned-failed-album')
                wait_for(lambda: any(method == 'getFile' and payload['file_id'] == 'owned-empty'
                                     for method, payload in api_requests[failed_api_start:]),
                         'Failed album member was not exercised')
                time.sleep(2.5)
                assert len(model_requests) == rejected_request_start, 'Failed album submitted siblings'
                assert not any(method == 'setMessageReaction'
                               and payload['reaction'] == [{'type': 'emoji', 'emoji': '👍'}]
                               for method, payload in api_requests[rejected_api_start:]), (
                    'Rejected album claimed accepted member input')
                failed_file_ids.clear()
                failed_downloads = list(document_downloads)
                # Even a now-downloadable late member cannot replay the failed group.
                inject('OWNED_FAILED_ALBUM_LATE', document='owned-empty',
                       media_group='owned-failed-album')
                time.sleep(2.5)
                status()
                assert document_downloads == failed_downloads, 'Failed album late member downloaded again'
                assert not any(method == 'setMessageReaction'
                               and payload['reaction'] == [{'type': 'emoji', 'emoji': '👍'}]
                               for method, payload in api_requests[rejected_api_start:]), (
                    'Late failed album member claimed accepted input')
                assert len(model_requests) == rejected_request_start, 'Failed album reopened after rejection'
                assert native_album_prompts() == [context], 'Rejected album changed native owner input'
                assert not errors, errors
                print('PASS late tombstoned album, failed member and unrelated owner/topic '
                      'never create a partial or replayed native prompt')

                def photo_album_turn(marker, members, reply_photo=None):
                    captions = [f'{marker}_{index} literal #{{pane_id}}; "quoted"\nline two'
                                for index in range(len(members))]
                    expected_ids = ([reply_photo] if reply_photo else []) + members
                    photo_expectations[marker] = (expected_ids, captions)
                    request_start = len(model_requests)
                    api_start = len(api_requests)
                    download_start = len(document_downloads)
                    sequences = [inject(captions[index], photo=file_id, media_group=marker.lower(),
                                        reply_photo=reply_photo if index == 0 else None, wait=False)
                                 for index, file_id in enumerate(members)]
                    wait_for(lambda: (status().get('offset') or 0) > sequences[-1], 'Photos not consumed')
                    assert len(model_requests) == request_start, 'Partial photo album reached model'
                    assert document_downloads[download_start:] == [], (
                        'Partial photo album downloaded before quiet completion')
                    assert not any(method in ('getFile', 'setMessageReaction')
                                   for method, _ in api_requests[api_start:]), (
                        'Photo album fetched or acknowledged during collection')
                    deliveries = [next(stamp for stamp, batch in update_batches if sequence in batch)
                                  for sequence in sequences]
                    assert all(earlier < later for earlier, later in zip(deliveries, deliveries[1:])), deliveries
                    assert not any(deliveries[0] < stamp < deliveries[-1] for stamp in empty_polls), (
                        'A poll came back empty between photos')
                    assert all(sum(sequence in batch for sequence in sequences) <= 1
                               for _, batch in update_batches), 'Photos not split across getUpdates'
                    wait_for(lambda: len(model_requests) > request_start,
                             'Collected photos did not reach actual native model')
                    first = model_requests[request_start]
                    photo_users = [message for message in first['messages']
                                   if message['role'] == 'user' and marker in json.dumps(message)]
                    assert len(photo_users) == 1, 'First photo request must have ONE owner prompt'
                    photo_context = check_photo_prompt(photo_users[0]['content'], expected_ids, captions)
                    if reply_photo:
                        assert 'OWNED_REFERENCED_PHOTO' in photo_context, 'Reference caption lost'
                    wait_for(lambda: any(method == 'sendMessage'
                                         and f'OWNED_LIFECYCLE_REPLY_{request_start + 1}' in payload['text']
                                         for method, payload in api_requests[api_start:]),
                             'Native photo model final was not delivered')
                    wait_for(lambda: ready(resumed['pane'], resumed['server_key']), 'Native photo turn did not finish')
                    assert document_downloads[download_start:] == expected_ids
                    assert [(payload['message_id'], payload['reaction'])
                            for method, payload in api_requests[api_start:]
                            if method == 'setMessageReaction'] == [
                                (1000 + sequence, [{'type': 'emoji', 'emoji': '👍'}])
                                for sequence in sequences]
                    for request in model_requests[request_start:]:
                        assert [text for text in user_texts(request) if marker in text] == [photo_context]
                    native = native_album_prompts(marker, include_content=True)
                    assert len(native) == 1, 'Native session accepted multiple photo owner prompts'
                    assert check_photo_prompt(native[0], expected_ids, captions, native=True) == photo_context
                    assert not errors, errors

                photo_album_turn('OWNED_FIVE_PHOTOS', photo_ids[:5])
                photo_album_turn('OWNED_TEN_WITH_REFERENCE', photo_ids[:9], reply_photo=photo_ids[9])
                print('PASS split Telegram photo albums: first native model request contains ONE '
                      'owner prompt with five ordered image contents and literal captions; '
                      'nine photos plus replied photo reach the ten-image total boundary')

                def reject_photo_album(marker, members, reply_photo=None, group=None):
                    request_start = len(model_requests)
                    api_start = len(api_requests)
                    sequences = []
                    for index, file_id in enumerate(members):
                        sequences.append(inject(
                            f'{marker}_{index}', photo=file_id, media_group=group or marker.lower(),
                            reply_photo=reply_photo if index == 0 else None))
                    wait_for(lambda: any(method == 'setMessageReaction'
                                         and payload['message_id'] in [1000 + n for n in sequences]
                                         and payload['reaction'] == [{'type': 'emoji', 'emoji': '👎'}]
                                         for method, payload in api_requests[api_start:]),
                             'Rejected photo album did not report rejection')
                    # Include a complete quiet window after rejection: a later sibling
                    # must not escape the failed collection as a fresh native prompt.
                    time.sleep(2.5)
                    status()
                    assert len(model_requests) == request_start, 'Rejected photos submitted partial model input'
                    assert native_album_prompts(marker) == [], 'Rejected photos reached native owner history'
                    assert not any(method == 'setMessageReaction'
                                   and payload['reaction'] == [{'type': 'emoji', 'emoji': '👍'}]
                                   for method, payload in api_requests[api_start:]), (
                        'Rejected photo album acknowledged partial success')
                    return api_start

                reject_photo_album('OWNED_LATE_PHOTO', [photo_ids[5]], group='owned_five_photos')
                invalid_start = reject_photo_album(
                    'OWNED_INVALID_PHOTOS', [photo_ids[0], 'owned-photo-invalid', photo_ids[2]])
                assert any(method == 'getFile' and payload['file_id'] == 'owned-photo-invalid'
                           for method, payload in api_requests[invalid_start:]), (
                    'Invalid PNG member was not exercised')
                reject_photo_album('OWNED_ELEVEN_PHOTOS', photo_ids)
                reject_photo_album('OWNED_ELEVEN_WITH_REFERENCE', photo_ids[:10], reply_photo=photo_ids[10])
                for marker, (expected_ids, captions) in photo_expectations.items():
                    native = native_album_prompts(marker, include_content=True)
                    assert len(native) == 1, 'Rejected photo album changed accepted owner prompts'
                    check_photo_prompt(native[0], expected_ids, captions, native=True)
                assert not errors, errors
                print('PASS late photo, invalid PNG, eleven-member album and ten photos plus '
                      'replied photo reject atomically: no native partial prompt or positive acknowledgement')
                private_markers = (DOCUMENT_NAME, EMPTY_DOCUMENT_NAME, DOCUMENT_CAPTION,
                                   REPLY_DOCUMENT_CAPTION, EMPTY_DOCUMENT_CAPTION,
                                   'OWNED_PRIVATE_FILE_CONTENT', *HEIC_CAPTIONS, *heic_ids,
                                   *(document_files[file_id]['file_name'] for file_id in heic_ids),
                                   'OWNED_FAILED_ALBUM', 'OWNED_LATE_ALBUM_MEMBER',
                                   *photo_ids, 'OWNED_REFERENCED_PHOTO',
                                   *photo_expectations,
                                   'OWNED_LATE_PHOTO', 'OWNED_INVALID_PHOTOS',
                                   'OWNED_ELEVEN_PHOTOS', 'OWNED_ELEVEN_WITH_REFERENCE')
                for path in (root / 'state/muxscope').rglob('*'):
                    if path.is_file() and path.suffix in ('.json', '.next'):
                        checkpoint = path.read_bytes()
                        assert not any(marker.encode() in checkpoint
                                       or json.dumps(marker)[1:-1].encode() in checkpoint
                                       for marker in private_markers), path
                print('PASS native generic document and owner/bot replied-file prompts exactly once; '
                      'literal quoted metadata, exact binary/zero-byte cache in private modes, '
                      'unauthorized/cross-topic no-download guards and no private checkpoint text')

                inject('/delete')
                accepted = wait_for(confirmation, 'Final confirmation missing')
                terminating_pid = resumed['pid']
                start = len(api_requests)
                deleted_session = resumed.get('session_id')
                sequence = inject(confirmation=accepted, choice='Yes, delete')
                # The conversation goes as the chooser's x deletes it: its history
                # entry at once, then its topic with the deletion request that brings.
                wait_for(lambda: any(m == 'deleteForumTopic' for m, _ in api_requests[start:]),
                         'The deleted conversation\'s topic was not deleted')
                calls = api_requests[start:]
                deletion = next(i for i, (m, _) in enumerate(calls) if m == 'deleteForumTopic')
                assert not any(h.get('session_id') == deleted_session
                               for h in call('list_history')['entries']), \
                    'The deleted conversation is still in the history, resumable'
                assert any(m == 'answerCallbackQuery' and p['callback_query_id'] == f'click-{sequence}'
                           for m, p in calls[:deletion])
                assert any(m == 'editMessageReplyMarkup' and p['message_id'] == accepted['message_id']
                           and p['reply_markup']['inline_keyboard'] == [] for m, p in calls[:deletion])
                assert calls[deletion][1]['message_thread_id'] == thread_id
                inject(confirmation=accepted, choice='Yes, delete')
                assert sum(m == 'deleteForumTopic' for m, _ in api_requests) == 1
                assert len(status()['topics']) == 2, 'Deleted topic was recreated'
                survivor = status()['agents']
                assert len(survivor) == 1 and survivor[0]['pid'] == seeds[1]['pid']
                assert all(p.exists() for p in transcripts), 'Explicit deletion removed transcript files'
                print('PASS Yes acknowledged and controls removed before confirmed exit/topic deletion; replay safe')
                # Confirm the second exact conversation through the actual chooser,
                # sharing the worker checkpoint rather than manufacturing topic authority.
                terminating_pid = seeds[1]['pid']
                remaining_topic = next(t for t in status()['topics'] if not t['deleted'])
                remaining_thread = int(remaining_topic['destination']['thread'])
                subprocess.run(tmux + ['rename-window', '-t', panes[1], 'owned-survivor-window'],
                               env=env, check=True)
                config = root / 'chooser.toml'
                config.write_text('tui.view = "all"\nicons = "text"\ntui.expand = "tabs"\n'
                                  'tui.focus = "tree"\ntui.refresh_ms = 250\n[tui.history]\nenabled = false\n'
                                  # The tree: every project's agents in one list.
                                  '[tui.layout]\ncolumns = [{ panels = ["tree", "history"] }, { width = 40, panels = ["preview"] }]\n')
                subprocess.run(tmux + ['new-session', '-d', '-s', 'chooser-home', '/bin/sh'],
                               env=env, check=True)
                master, slave = pty.openpty()
                fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack('HHHH', 44, 180, 0, 0))

                def controlling_terminal():
                    os.setsid()
                    fcntl.ioctl(slave, termios.TIOCSCTTY, 0)

                client = subprocess.Popen(tmux + ['attach-session', '-t', 'chooser-home'],
                                          stdin=slave, stdout=slave, stderr=slave, env=env,
                                          preexec_fn=controlling_terminal)
                client_name = wait_for(lambda: subprocess.check_output(
                    tmux + ['list-clients', '-F', '#{client_name}'], env=env, text=True).strip(),
                    'Owned chooser client did not attach')
                # The chooser deletes through the owned worker's control socket.
                chooser = subprocess.check_output(tmux + [
                    'new-window', '-P', '-F', '#{pane_id}', '-t', 'chooser-home:',
                    'env', 'XDG_RUNTIME_DIR=' + smoke.env['XDG_RUNTIME_DIR'],
                    str(tmux_control.BINARY.with_name("muxscope-tui")), '--socket', socket, '--client', client_name,
                    '--config', str(config)], env=env, text=True).strip()
                subprocess.run(tmux + ['switch-client', '-c', client_name, '-t', chooser],
                               env=env, check=True)
                subprocess.run(tmux + ['resize-window', '-t', chooser, '-x', '180', '-y', '44'],
                               env=env, check=True)

                def screen():
                    while select.select([master], [], [], 0)[0]:
                        try:
                            os.read(master, 65536)
                        except OSError:
                            break
                    return subprocess.check_output(
                        tmux + ['capture-pane', '-p', '-t', chooser], env=env, text=True).replace('\u00a0', ' ')

                def key(*keys):
                    subprocess.run(tmux + ['send-keys', '-t', chooser, *keys], env=env, check=True)
                    time.sleep(.16)
                    return screen()

                wait_for(lambda: 'MUXSCOPE' in screen(), 'Chooser did not render')
                key('/')
                key('-l', '--', 'owned-survivor-window')
                key('Enter')
                key('Home')
                key('Down')
                key('x')
                confirmation_screen = wait_for(
                    lambda: s if 'Enter delete' in (s := screen())
                    and f'topic {remaining_thread}' in s and ids[1] in s else None,
                    'Chooser confirmation omitted exact conversation or Telegram topic')
                assert str(remaining_thread) in confirmation_screen
                assert Path(f'/proc/{terminating_pid}').exists(), 'Chooser mutated before confirmation'
                assert sum(m == 'deleteForumTopic' for m, _ in api_requests) == 1
                key('Enter')
                try:
                    wait_for(lambda: sum(m == 'deleteForumTopic' for m, _ in api_requests) == 2,
                             'Worker did not consume confirmed chooser deletion')
                except AssertionError as error:
                    raise AssertionError(f'{error}\n{screen()}') from None
                wait_for(lambda: not status()['agents']
                         and not any(h['session_id'] == ids[1] for h in status()['history']),
                         'Chooser deletion retained selected process/history')
                deletions = [p['message_thread_id'] for m, p in api_requests if m == 'deleteForumTopic']
                assert deletions == [thread_id, remaining_thread], deletions
                assert all(p.exists() for p in transcripts), 'Chooser deletion removed provider files'
                assert int(subprocess.check_output(
                    tmux + ['display-message', '-p', '-t', shell, '#{pane_pid}'],
                    env=env, text=True)) == shell_pid, 'Chooser affected unselected shell'
                assert Path(f'/proc/{shell_pid}').exists()
                assert status()['rejected_offsets'] == [stale_sequence + 1]
                subprocess.run(tmux + ['send-keys', '-t', chooser, 'q'], env=env, check=True)
                wait_for(lambda: chooser not in subprocess.check_output(
                    tmux + ['list-panes', '-a', '-F', '#{pane_id}'], env=env, text=True).splitlines(),
                    'Owned chooser did not exit')
                subprocess.run(tmux + ['detach-client', '-t', client_name], env=env, check=True)
                wait_client(client, master)
                client = None
                print('PASS actual chooser confirmation names exact topic; worker deletes only after exit; '
                      'history removed, provider files and unselected shell retained')
                (root / 'finish').write_text('done')
                assert smoke.wait(timeout=15) == 0
                smoke_log.seek(0)
                print(smoke_log.read())

                # A configured Master is a singleton even during concurrent startup.
                master_shell = subprocess.check_output(tmux + [
                    'new-session', '-d', '-P', '-F', '#{pane_id}', '-s', 'owned-master', '-n', 'manual-master-shell',
                    '-c', str(root / 'project'), '/bin/sh', '-i'], env=env, text=True).strip()
                wait_for(lambda: subprocess.check_output(tmux + [
                    'display-message', '-p', '-t', master_shell, '#{pane_current_command}'],
                    env=env, text=True).strip() == 'sh', 'Owned Master shell did not become idle')
                master_windows = manual_windows('owned-master')
                create = {'provider': 'omp', 'project': 'owned-master', 'cwd': str(root / 'project')}
                other_rpc = tmux_control.Worker(socket, env)
                try:
                    barrier = threading.Barrier(2)

                    def create_master(connection):
                        barrier.wait(timeout=5)
                        return connection.receive(connection.send('create_agent', create))

                    with concurrent.futures.ThreadPoolExecutor(max_workers=2) as pool:
                        results = list(pool.map(create_master, (rpc, other_rpc)))
                    assert sum(result.get('error') is None for result in results) == 1, results
                    rejected = next(result for result in results if result.get('error') is not None)
                    assert 'master' in rejected['error'].lower(), rejected
                    receipt = next(result['result'] for result in results if result.get('error') is None)
                    assert receipt['placement'] == 'managed', receipt
                    assert_managed(receipt, 'owned-master')
                    assert manual_windows('owned-master') == master_windows
                finally:
                    other_rpc.close()

                def live_master():
                    agents = call('list_agents')['agents']
                    masters = [a for a in agents if a['project'] == 'owned-master']
                    assert len(masters) <= 1, masters
                    return masters[0] if masters and masters[0]['state'] in ('idle', 'input') else None

                def saved_session(path):
                    with path.open() as source:
                        header = json.loads(source.readline())
                        if header.get('type') == 'title':
                            header = json.loads(source.readline())
                    return header.get('id') if header.get('type') == 'session' else None

                def seed_master(prompt):
                    agent = wait_for(live_master, 'Singleton Master did not become ready')
                    assert_managed(agent, 'owned-master')
                    assert manual_windows('owned-master') == master_windows
                    wait_for(lambda: call('read_agent', {
                        'id': agent['id'], 'lines': 1, 'check_input': True}).get('input_ready'),
                        'Master native input bridge did not become ready')
                    count = len(model_requests)
                    assert call('send_message', {'id': agent['id'], 'text': prompt})['submitted']
                    wait_for(lambda: len(model_requests) == count + 1, 'Master seed missed local model')
                    return wait_for(live_master, 'Master seed did not finish')

                # Retain a genuinely exited Master conversation for restore guards.
                retired = seed_master('OWNED_RETIRED_MASTER')
                retired_file = next(p for p in (root / 'sessions').rglob('*.jsonl')
                                    if saved_session(p) == retired['session_id'])
                call('list_history')
                os.kill(retired['pid'], signal.SIGTERM)
                wait_for(lambda: not any(a['project'] == 'owned-master'
                                         for a in call('list_agents')['agents']),
                         'Owned previous Master did not exit')
                wait_for(lambda: any(h['session_id'] == retired['session_id'] and h['exited']
                                     for h in call('list_history')['entries']),
                         'Exited Master history was not retained')
                call('create_agent', create)
                seed_prompt = 'OWNED_MASTER_CONTEXT_BEFORE_RESET'
                original = seed_master(seed_prompt)
                assert original['session_id'] != retired['session_id']
                original_files = [p for p in (root / 'sessions').rglob('*.jsonl')
                                  if saved_session(p) == original['session_id']]
                assert len(original_files) == 1, original_files

                def start_master_router(worker=False):
                    return run_smoke(MASTER_TEST, {'MUXSCOPE_WORKER_RESET_SMOKE': '1' if worker else '0'})

                smoke = start_master_router()

                def bound_master():
                    s = status()
                    agents = [a for a in s.get('agents', []) if a['project'] == 'owned-master']
                    topics = [t for t in s.get('topics', []) if not t['deleted']]
                    if len(agents) == len(topics) == 1:
                        agent, topic = agents[0], topics[0]
                        if (agent['conversation_key'] == topic['conversation_key']
                                and not topic['pending'] and not topic['rename_pending']):
                            return agent, topic
                    return None

                original, topic = wait_for(bound_master, 'Master topic did not bind')
                thread_id = int(topic['destination']['thread'])
                original_process = original['process_key']
                original_pane = original['pane']
                creates = sum(method == 'createForumTopic' for method, _ in api_requests)
                assert creates == 3, creates

                def reset_in_place(previous, command='/new', master=True):
                    inject(command)

                    def changed():
                        pair = bound_master()
                        return pair if pair and pair[0]['session_id'] != previous['session_id'] else None

                    current, current_topic = wait_for(changed, 'Master reset did not retain its topic')
                    assert current['process_key'] == original_process
                    assert current['pane'] == original_pane
                    assert int(current_topic['destination']['thread']) == thread_id
                    assert (' / ' not in current_topic['name']) == master
                    assert sum(method == 'createForumTopic' for method, _ in api_requests) == creates
                    return current

                current = reset_in_place(original)
                assert all(saved_session(path) == original['session_id']
                           and seed_prompt in path.read_text() for path in original_files)
                baseline = len(model_requests)
                follow_up = 'OWNED_MASTER_FOLLOWUP_AFTER_RESET'
                failed_reaction_id = 1000 + len(updates) + 1
                failed_reaction_ids.add(failed_reaction_id)
                inject(follow_up)
                wait_for(lambda: len(model_requests) == baseline + 1, 'Fresh Master missed follow-up')
                request_text = json.dumps(model_requests[-1])
                assert follow_up in request_text and seed_prompt not in request_text
                reply = f'OWNED_LIFECYCLE_REPLY_{baseline + 1}'
                wait_for(lambda: any(method == 'sendMessage'
                                    and payload.get('message_thread_id') == thread_id
                                    and reply in payload.get('text', '')
                                    for method, payload in api_requests),
                         'Fresh Master reply missed original Telegram topic')
                wait_for(live_master, 'Fresh Master did not finish')
                assert sum(m == 'setMessageReaction' and p['message_id'] == failed_reaction_id
                           for m, p in api_requests) == 1

                # Exact old-conversation restore must not create another Master.
                archived = next(h for h in call('list_history')['entries']
                                if h['session_id'] == retired['session_id'] and h['exited'])
                rpc.call('resume_agent', {'id': archived['id']}, error=True)
                scheduled = [str(tmux_control.BINARY), '--socket', socket, 'schedule']
                subprocess.run(scheduled + [
                    'add', '--id', 'old-master', '--cron', '* * * * *',
                    '--provider', 'omp', '--session-id', retired['session_id'],
                    '--session-file', str(retired_file), '--cwd', str(root / 'project'),
                    '--tmux-session', 'owned-master', '--prompt', 'Never fork the old Master.'],
                    env=env, check=True, capture_output=True, text=True)
                before_panes = subprocess.check_output(
                    tmux + ['list-panes', '-a', '-F', '#{pane_id}'], env=env, text=True)
                outcome = subprocess.run(scheduled + ['run-now', '--id', 'old-master'],
                                         env=env, check=True, capture_output=True, text=True)
                assert json.loads(outcome.stdout)[0]['status'] in ('failed', 'uncertain'), outcome.stdout
                assert subprocess.check_output(
                    tmux + ['list-panes', '-a', '-F', '#{pane_id}'], env=env, text=True) == before_panes
                assert live_master()['process_key'] == original_process
                assert len(model_requests) == baseline + 1
                print('PASS concurrent Master creation, old-history restore and scheduled resume enforce singleton')

                # A fresh router must retain the same binding and accept another explicit reset.
                wait_for(bound_master, 'Master checkpoint remained busy')
                smoke.terminate()
                smoke.wait(timeout=10)
                smoke = start_master_router()
                wait_for(bound_master, 'Restart lost Master topic')
                reset_in_place(current, '/new@OwnedLifecycleBot')
                assert len(model_requests) == baseline + 1, 'Reset/restart replayed model input'
                assert sum(m == 'setMessageReaction' and p['message_id'] == failed_reaction_id
                           for m, p in api_requests) == 1, 'Restart replayed an uncertain reaction'
                assert sum(m == 'setMessageReaction' and p['message_id'] == rejected_message_id
                           for m, p in api_requests) == 1, 'Restart replayed a failed rejection reaction'
                print('PASS reaction failure does not block the reply or replay input/reaction after restart')
                assert all(path.exists() for path in original_files), 'Reset deleted old saved conversation'
                (root / 'master-reset-finish').write_text('done')
                assert smoke.wait(timeout=15) == 0
                smoke_log.seek(0)
                print(smoke_log.read())
                print('PASS /new keeps exact Master PID and Telegram topic; fresh context, reply delivery, restart, repeated reset')

                # The same process is now routed as a worker, with no configured Master.
                smoke = start_master_router(worker=True)
                # A worker's topic names its project; the Master's does not.
                wait_for(lambda: bound_master()
                         and ' / ' in bound_master()[1]['name'],
                         'Worker routing did not replace Master role')
                previous = live_master()
                current = reset_in_place(previous, master=False)
                baseline = len(model_requests)
                follow_up = 'OWNED_WORKER_FOLLOWUP_AFTER_RESET'
                inject(follow_up)
                wait_for(lambda: len(model_requests) == baseline + 1,
                         'Fresh worker missed follow-up')
                request_text = json.dumps(model_requests[-1])
                assert follow_up in request_text and seed_prompt not in request_text
                assert 'OWNED_MASTER_FOLLOWUP_AFTER_RESET' not in request_text
                reply = f'OWNED_LIFECYCLE_REPLY_{baseline + 1}'
                wait_for(lambda: any(method == 'sendMessage'
                                    and payload.get('message_thread_id') == thread_id
                                    and reply in payload.get('text', '')
                                    for method, payload in api_requests),
                         'Fresh worker reply missed original Telegram topic')
                wait_for(live_master, 'Fresh worker did not finish')
                wait_for(bound_master, 'Worker checkpoint remained busy')
                smoke.terminate()
                smoke.wait(timeout=10)
                smoke = start_master_router(worker=True)
                wait_for(bound_master, 'Restart lost worker topic')
                reset_in_place(current, '/new@OwnedLifecycleBot', master=False)
                assert len(model_requests) == baseline + 1, 'Worker reset replayed input'
                assert all(path.exists() for path in original_files)
                (root / 'worker-reset-finish').write_text('done')
                assert smoke.wait(timeout=15) == 0
                print('PASS worker /new keeps exact PID/topic, fresh context, reply delivery and restart')

                def start_wizard_router():
                    return run_smoke(WIZARD_TEST)

                def menu(label, destination=None):
                    with lock:
                        return next((m.copy() for m in reversed(list(messages.values()))
                                     if (destination is None
                                         or m.get('message_thread_id') == destination)
                                     and any(b['text'] == label
                                            for row in m.get('reply_markup', {}).get('inline_keyboard', [])
                                            for b in row)), None)

                def click(label, **kwargs):
                    selected = wait_for(lambda: menu(label), f'Wizard button missing: {label}')
                    before_click = len(api_requests)
                    inject(confirmation=selected, choice=label, **kwargs)
                    if label == 'Cancel':
                        assert not messages[selected['message_id']].get('reply_markup', {}).get('inline_keyboard')
                        feedback = [payload for method, payload in api_requests[before_click:]
                                    if method == 'sendMessage'
                                    and payload.get('message_thread_id') == selected.get('message_thread_id')]
                        assert len(feedback) == 1, 'Cancel did not deliver one persistent confirmation'
                        print('PASS Cancel feedback:', feedback[0]['text'])
                    return selected

                # Picker entries must come from real tmux sessions, not configured projects.
                subprocess.run(tmux + ['new-session', '-d', '-s', 'wizard-project',
                                       '-n', 'wizard-shell', '-c', str(root / 'project'), '/bin/sh'], env=env, check=True)
                project_session_id = subprocess.check_output(
                    tmux + ['display-message', '-p', '-t', '=wizard-project:',
                            '#{session_id}'], env=env, text=True).strip()
                project_windows = manual_windows(project_session_id)
                smoke = start_wizard_router()
                wait_for(bound_master, 'Wizard startup lost original Master')
                master_topic = thread_id
                original_process = live_master()['process_key']
                before = len(call('list_agents')['agents'])
                baseline = len(model_requests)
                inject('/session')
                project_menu = wait_for(lambda: menu('wizard-project'), 'Running project menu missing')
                assert not any(button['text'] == 'owned-master'
                               for row in project_menu['reply_markup']['inline_keyboard']
                               for button in row), 'Master project was offered for a new worker session'
                assert not any(button['text'] == 'muxscope-managed'
                               for row in project_menu['reply_markup']['inline_keyboard']
                               for button in row), 'Physical managed storage leaked into project choices'
                click('wizard-project')
                click('OMP')  # The reader profile is an OMP profile.
                click('reader')
                launch_menu = wait_for(lambda: menu('Start'), 'Launch confirmation missing')
                inject(confirmation=launch_menu, choice='Start', owner=43)
                assert len(call('list_agents')['agents']) == before, 'Unauthorized wizard launch'
                inject(confirmation=launch_menu, choice='Start')

                def wizard_agent(project):
                    s = status()
                    return next((a for a in s.get('agents', []) if a['project'] == project
                                 and a['session_id'] and a['state'] in ('idle', 'input')
                                 and any(t['conversation_key'] == a['conversation_key']
                                         and t['destination'] and not t['pending']
                                         for t in s.get('topics', []))), None)

                created = wait_for(lambda: wizard_agent('wizard-project'),
                                   'Profiled agent did not acquire a bound conversation without a prompt')
                assert len(model_requests) == baseline, 'Wizard injected a hidden model prompt'
                assert live_master()['process_key'] == original_process
                assert Path(created['cwd']).resolve() == root / 'project'
                assert_managed(created, 'wizard-project')
                assert created['tmux_session_id'] == project_session_id
                assert manual_windows(project_session_id) == project_windows
                inject(confirmation=launch_menu, choice='Start')
                assert len(call('list_agents')['agents']) == before + 1, 'Launch button replay duplicated agent'
                topic = next(t for t in status()['topics'] if t['conversation_key'] == created['conversation_key'])
                thread_id = int(topic['destination']['thread'])
                assert thread_id != master_topic, 'Explicit /session rebound the existing topic'
                inject('OWNED_PROFILE_WIZARD_PROMPT')
                wait_for(lambda: len(model_requests) == baseline + 1, 'New profile prompt missed model')
                tools = {tool['function']['name'] for tool in model_requests[-1].get('tools', [])}
                assert 'read' in tools and 'write' not in tools, tools
                wait_for(lambda: wizard_agent('wizard-project'), 'Profiled prompt did not finish')
                wait_for(lambda: any(m == 'sendMessage' and p.get('message_thread_id') == thread_id
                                     and f'OWNED_LIFECYCLE_REPLY_{baseline + 1}' in p.get('text', '')
                                     for m, p in api_requests), 'First profiled final missed its new topic')
                inject('/stop')
                wait_for(lambda: not Path(f"/proc/{created['pid']}").exists(), 'Profiled agent did not stop')
                inject('OWNED_PROFILE_WIZARD_RESUME')
                restored = wait_for(lambda: wizard_agent('wizard-project'), 'Profiled conversation did not restore')
                assert restored['session_id'] == created['session_id']
                assert restored['pid'] != created['pid']
                assert (restored['server_key'], restored['pane']) != (created['server_key'], created['pane']), 'Profile restore reused original managed pane'
                assert_managed(restored, 'wizard-project')
                assert manual_windows(project_session_id) == project_windows
                wait_for(lambda: len(model_requests) == baseline + 2, 'Profiled resume missed model')
                tools = {tool['function']['name'] for tool in model_requests[-1].get('tools', [])}
                assert 'read' in tools and 'write' not in tools, tools
                wait_for(lambda: any(m == 'sendMessage' and p.get('message_thread_id') == thread_id
                                     and f'OWNED_LIFECYCLE_REPLY_{baseline + 2}' in p.get('text', '')
                                     for m, p in api_requests), 'Resumed profiled final missed its original topic')
                print('PASS project/profile wizard creates separate OMP and preserves profile on exact restore')

                thread_id = master_topic
                inject('/session')
                click('wizard-project')
                click('OMP')  # The reader profile is an OMP profile.
                click('reader')
                click('Start')
                sibling = wait_for(lambda: next((a for a in status().get('agents', [])
                                   if a['project'] == 'wizard-project' and a['session_id']
                                   and a['session_id'] != restored['session_id']
                                   and any(t['conversation_key'] == a['conversation_key']
                                           and t['destination'] and not t['pending']
                                           for t in status().get('topics', []))), None),
                                   'Second project conversation did not bind')
                assert sibling['tmux_session_id'] == restored['tmux_session_id']
                assert sibling['window'] == restored['window']
                assert sibling['pane'] != restored['pane']
                assert_managed(sibling, 'wizard-project')
                assert manual_windows(project_session_id) == project_windows
                print('PASS repeated project selection creates separate conversations in one native Agents tab')
                inject('/session')
                click('Type project/path')
                inject(str(root / 'free-project'))
                click('OMP')  # The reader profile is an OMP profile.
                click('reader')
                click('Start')
                free_agent = wait_for(lambda: wizard_agent('free-project'), 'Free-typed project did not launch')
                assert Path(free_agent['cwd']).resolve() == root / 'free-project'
                assert_managed(free_agent, 'free-project')
                assert 'free-project' in subprocess.check_output(tmux + [
                    'list-sessions', '-F', '#{session_name}'], env=env, text=True).splitlines()
                assert live_master()['process_key'] == original_process
                terminal_activity = {
                    name: subprocess.check_output(tmux + [
                        'display-message', '-p', '-t', f'={name}:', '#{session_activity}'],
                        env=env, text=True).strip()
                    for name in ('wizard-project',)
                }
                for agent, expected_order in (
                    (free_agent, ['free-project', 'wizard-project']),
                    (restored, ['wizard-project', 'free-project']),
                ):
                    topic = next(t for t in status()['topics']
                                 if t['conversation_key'] == agent['conversation_key'])
                    thread_id = int(topic['destination']['thread'])
                    previous_requests = len(model_requests)
                    inject('OWNED_RECENCY_' + agent['project'])
                    wait_for(lambda: any(
                        method == 'sendMessage'
                        and payload.get('message_thread_id') == thread_id
                        and f'OWNED_LIFECYCLE_REPLY_{previous_requests + 1}' in payload.get('text', '')
                        for method, payload in api_requests),
                        'Remote activity turn did not complete')
                    baseline += 1
                    thread_id = master_topic
                    inject('/session')
                    picker = wait_for(lambda: menu('wizard-project'), 'Recency picker missing')
                    displayed = [button['text']
                                 for row in picker['reply_markup']['inline_keyboard']
                                 for button in row if button['text'] in expected_order]
                    assert displayed == expected_order, (
                        'Telegram picker ignored latest native agent activity', displayed, expected_order)
                    for name, previous in terminal_activity.items():
                        assert subprocess.check_output(tmux + [
                            'display-message', '-p', '-t', f'={name}:', '#{session_activity}'],
                            env=env, text=True).strip() == previous, 'Remote ranking changed tmux usage'
                    click('Cancel')
                print('PASS Telegram picker follows recent native agent activity across both projects without terminal use')
                count = len(call('list_agents')['agents'])
                smoke.terminate()
                smoke.wait(timeout=10)
                smoke = start_wizard_router()
                restarted_master = wait_for(lambda: wizard_agent('owned-master'),
                                            'Wizard restart lost original Master')
                assert restarted_master['process_key'] == original_process
                inject(confirmation=launch_menu, choice='Start')
                assert len(call('list_agents')['agents']) == count, 'Restart replayed old launch'
                assert len(model_requests) == baseline + 2, 'Wizard leaked controls/path as model input'
                print('PASS free-typed project, cancel, unauthorized/stale controls, and restart preserve agents')

                thread_id = 7100
                inject('OWNED_IDLE_MENU_PROMPT')
                idle_menu = wait_for(lambda: menu('Cancel', thread_id), 'Idle picker did not open')
                (root / 'expire-wizard').write_text('expire owned menu deadline')
                wait_for(lambda: not messages[idle_menu['message_id']].get('reply_markup', {}).get('inline_keyboard'),
                         'Idle picker buttons remained active without another owner message')
                state_path = root / 'state/muxscope/notifications/messaging-telegram-123-42.json'
                assert json.loads(state_path.read_text())['session_draft'] is None
                inject('OWNED_MESSAGE_AFTER_AUTOMATIC_TIMEOUT')
                replacement_menu = wait_for(lambda: (m if (m := menu('wizard-project', thread_id))
                                                     and m['message_id'] != idle_menu['message_id'] else None),
                                            'Automatic timeout did not release new-message entry')
                inject(confirmation=idle_menu, choice='Cancel')
                inject(confirmation=replacement_menu, choice='wizard-project')
                click('OMP')  # The reader profile is an OMP profile.
                click('reader')
                click('Cancel')
                assert len(model_requests) == baseline + 2, 'Timed-out prompt was submitted'
                print('PASS idle timeout clears buttons and draft without input; next message opens a fresh picker')

                recovery_agents = {a['process_key'] for a in status()['agents']}
                for cancel_first, recovery_thread in [(True, 7101), (False, 7102)]:
                    thread_id = recovery_thread
                    inject('OWNED_EXPIRED_DRAFT_ORIGINAL')
                    old_menu = wait_for(lambda: menu('Cancel', recovery_thread),
                                        'Recovery fixture did not open picker')
                    smoke.terminate()
                    smoke.wait(timeout=10)
                    smoke = start_wizard_router()
                    if cancel_first:
                        inject(confirmation=old_menu, choice='Cancel')
                    inject('OWNED_NEW_MESSAGE_AFTER_EXPIRED_DRAFT')
                    fresh_menu = wait_for(lambda: (m if (m := menu('wizard-project', recovery_thread))
                                                   and m['message_id'] != old_menu['message_id'] else None),
                                          'New message stayed trapped in expired draft')
                    inject(confirmation=old_menu, choice='Cancel')
                    inject(confirmation=fresh_menu, choice='wizard-project')
                    click('OMP')  # The reader profile is an OMP profile.
                    click('reader')
                    click('Cancel')
                    assert {a['process_key'] for a in status()['agents']} == recovery_agents
                    assert len(model_requests) == baseline + 2, 'Expired menu recovery submitted a prompt'
                print('PASS expired Cancel and direct messages reopen fresh menus; old controls cannot cancel them')

                def bound_in_thread(destination):
                    s = status()
                    binding = next((t for t in s.get('topics', [])
                                    if t.get('destination')
                                    and str(t['destination']['thread']) == str(destination)
                                    and not t['deleted'] and not t['pending']), None)
                    return next((a for a in s.get('agents', [])
                                 if binding and a['conversation_key'] == binding['conversation_key']
                                 and a['session_id'] and a['state'] in ('idle', 'input')), None)

                def auto_session(destination, first_message, voice=False):
                    nonlocal thread_id
                    thread_id = destination
                    assert not any(t.get('destination')
                                   and str(t['destination']['thread']) == str(destination)
                                   for t in status()['topics']), 'Auto destination was already known'
                    before_requests = len(model_requests)
                    before_agents = {a['process_key'] for a in status()['agents']}
                    before_topics = sum(m == 'createForumTopic' for m, _ in api_requests)
                    first_sequence = inject(None if voice else first_message, voice=voice)
                    picker = wait_for(lambda: menu('wizard-project', destination),
                                      'First message did not open running-session picker')
                    assert len(model_requests) == before_requests, 'Picker submitted first message'
                    assert menu('Yes', destination) is None, 'Asked about prompt before launch'
                    inject(confirmation=picker, choice='wizard-project')
                    click('OMP')  # The reader profile is an OMP profile.
                    click('reader')
                    assert len(model_requests) == before_requests, 'Profile selection submitted prompt'
                    assert menu('Yes', destination) is None, 'Asked about prompt before Start'
                    click('Start')
                    question = wait_for(lambda: menu('Yes', destination),
                                        'Bound agent did not offer first-message confirmation')
                    agent = wait_for(lambda: bound_in_thread(destination),
                                     'First-message confirmation has no exact conversation binding')
                    receipt_binding = initial_bindings[question['message_id']]
                    assert receipt_binding['conversation_key'] == agent['conversation_key']
                    assert receipt_binding['process_key'] == agent['process_key']
                    assert agent['process_key'] not in before_agents
                    assert_managed(agent, 'wizard-project')
                    assert agent['tmux_session_id'] == project_session_id
                    assert manual_windows(project_session_id) == project_windows
                    assert Path(agent['cwd']).resolve() == root / 'project'
                    assert any(b['text'] == 'No'
                               for row in question['reply_markup']['inline_keyboard'] for b in row)
                    assert len(model_requests) == before_requests, 'Launch submitted unconfirmed prompt'
                    assert sum(m == 'createForumTopic' for m, _ in api_requests) == before_topics, (
                        'Automatic wizard created a second topic')
                    persisted = root / 'state/muxscope/notifications/messaging-telegram-123-42.json'
                    assert first_message not in persisted.read_text(), 'First message persisted by router'
                    return question, agent, 1000 + first_sequence

                initial = VOICE_TRANSCRIPT
                accepted, auto_agent, first_id = auto_session(7001, initial, voice=True)
                auto_baseline = len(model_requests)
                inject(confirmation=accepted, choice='Yes', owner=43)
                inject(confirmation=accepted, choice='Yes', thread=master_topic)
                wrong_receipt = {**accepted, 'message_id': accepted['message_id'] + 100000}
                inject(confirmation=wrong_receipt, choice='Yes')
                wrong_bot = {**accepted, 'from': {'id': 124, 'is_bot': True}}
                inject(confirmation=wrong_bot, choice='Yes')
                assert len(model_requests) == auto_baseline, 'Mismatched confirmation submitted prompt'
                inject(confirmation=accepted, choice='Yes')
                wait_for(lambda: len(model_requests) == auto_baseline + 1,
                         'Yes did not submit retained first message')
                user_messages = [m for m in model_requests[-1]['messages'] if m['role'] == 'user']
                assert json.dumps(user_messages).count(initial) == 1, user_messages
                tools = {tool['function']['name'] for tool in model_requests[-1].get('tools', [])}
                assert 'read' in tools and 'write' not in tools, tools
                reply = f'OWNED_LIFECYCLE_REPLY_{auto_baseline + 1}'
                wait_for(lambda: any(m == 'sendMessage' and p.get('message_thread_id') == 7001
                                     and reply in p.get('text', '') for m, p in api_requests),
                         'Auto first-message reply missed originating topic')
                assert not any(m == 'sendMessage' and p.get('message_thread_id') != 7001
                               and reply in p.get('text', '') for m, p in api_requests)
                inject(confirmation=accepted, choice='Yes')
                assert len(model_requests) == auto_baseline + 1, 'Yes replay resubmitted first message'
                assert sum(m == 'setMessageReaction' and p['message_id'] == first_id
                           and p['reaction'] == [{'type': 'emoji', 'emoji': '👍'}]
                           for m, p in api_requests) == 1
                finished = wait_for(lambda: bound_in_thread(7001), 'Auto first prompt did not finish')
                assert finished['process_key'] == auto_agent['process_key']
                assert len(transcription_requests) == 1
                assert document_downloads.count('owned-voice') == 1
                assert any(m == 'sendMessage' and p.get('message_thread_id') == 7001
                           and p.get('text') == f'Voice message sent to agent:\n\n{VOICE_TRANSCRIPT}'
                           for m, p in api_requests)
                print('PASS forwarded first voice: exact topic binding, Yes, real Ogg decode, '
                      'loopback transcription, native OMP input, reply and transcript echo once')
                inject('.', reply_voice=True)
                wait_for(lambda: len(model_requests) == auto_baseline + 2,
                         'Reply to forwarded voice missed native model')
                user_messages = [m for m in model_requests[-1]['messages'] if m['role'] == 'user']
                current_prompt = json.dumps(user_messages[-1])
                assert VOICE_TRANSCRIPT in current_prompt and 'Current message:\\n.' in current_prompt
                assert len(transcription_requests) == 2
                assert document_downloads.count('owned-voice') == 2
                wait_for(lambda: bound_in_thread(7001), 'Voice reply did not finish')
                persisted = root / 'state/muxscope/notifications/messaging-telegram-123-42.json'
                assert VOICE_TRANSCRIPT not in persisted.read_text()
                auto_baseline += 1
                print('PASS reply to forwarded voice retains quoted audio and current message; '
                      'no transcription in durable messaging state')

                declined, no_agent, no_id = auto_session(7002, 'OWNED_AUTO_DECLINED_FIRST_MESSAGE')
                inject(confirmation=declined, choice='No')
                inject(confirmation=declined, choice='Yes')
                assert len(model_requests) == auto_baseline + 1, 'No or replay submitted declined prompt'
                assert bound_in_thread(7002)['process_key'] == no_agent['process_key']
                assert not any(m == 'setMessageReaction' and p['message_id'] == no_id
                               and p['reaction'] == [{'type': 'emoji', 'emoji': '👍'}]
                               for m, p in api_requests)
                print('PASS No leaves newly bound agent idle and discards the triggering message')

                expired, pending_agent, _ = auto_session(7003, 'OWNED_AUTO_RESTART_EXPIRES_FIRST_MESSAGE')
                before_restart = {a['process_key'] for a in status()['agents']}
                smoke.terminate()
                smoke.wait(timeout=10)
                smoke = start_wizard_router()
                restarted = wait_for(lambda: bound_in_thread(7003), 'Restart lost auto topic binding')
                assert restarted['process_key'] == pending_agent['process_key']
                inject(confirmation=expired, choice='Yes')
                inject(confirmation=accepted, choice='Yes', thread=7001)
                inject(confirmation=declined, choice='Yes', thread=7002)
                assert len(model_requests) == auto_baseline + 1, 'Restart replay submitted retained prompt'
                assert {a['process_key'] for a in status()['agents']} == before_restart
                assert live_master()['process_key'] == original_process
                print('PASS restart expires pending first message and never replays accepted or declined prompts')

                placement = call('create_agent', {
                    'provider': 'omp', 'project': 'desktop-question', 'cwd': str(root / 'project'),
                })
                assert_managed(placement, 'desktop-question')
                observed = wait_for(lambda: ready(placement['pane'], placement['server_key']),
                                    'Desktop question agent not ready')
                wait_for(lambda: call('read_agent', {'id': observed['id'], 'check_input': True}).get('input_ready'),
                         'Desktop question bridge not ready')
                baseline = len(model_requests)
                assert call('send_message', {'id': observed['id'], 'text': 'OWNED_DESKTOP_QUESTION'})['submitted']
                question_menu = wait_for(lambda: menu('Other / custom'), 'Native question menu not delivered')
                thread_id = question_menu['message_thread_id']
                inject(confirmation=question_menu, choice='Other / custom')
                wait_for(lambda: any(m.get('message_thread_id') == thread_id
                                     and m.get('reply_markup', {}).get('force_reply')
                                     for m in messages.values()), 'Custom reply prompt not delivered')
                answer = '  OWNED_DESKTOP_CUSTOM_ANSWER\nliteral second line  '
                accepted = inject(answer, reply_message=question_menu)
                wait_for(lambda: len(model_requests) == baseline + 2, 'Desktop answer did not resolve native ask')
                def desktop_answer_result():
                    for path in (root / 'sessions').rglob('*.jsonl'):
                        for line in path.read_text().splitlines(keepends=True):
                            if not line.endswith('\n'):
                                continue
                            message = json.loads(line).get('message', {})
                            if message.get('role') == 'toolResult' and message.get('toolCallId') == 'owned-desktop-ask':
                                return message['details']
                    return None
                native_answer = wait_for(desktop_answer_result, 'Native answer receipt not recorded')
                assert native_answer['customInput'] == answer
                assert native_answer['selectedOptions'] == []
                wait_for(lambda: any(method == 'setMessageReaction'
                                     and payload['message_id'] == 1000 + accepted
                                     and payload['reaction'] == [{'type': 'emoji', 'emoji': '👍'}]
                                     for method, payload in api_requests), 'Desktop answer not acknowledged')
                wait_for(lambda: not messages[question_menu['message_id']].get(
                    'reply_markup', {}).get('inline_keyboard'), 'Answered question buttons remained active')
                duplicate = inject(answer, reply_message=question_menu)
                assert any(method == 'setMessageReaction' and payload['message_id'] == 1000 + duplicate
                           and payload['reaction'] == [{'type': 'emoji', 'emoji': '👎'}]
                           for method, payload in api_requests), 'Stale desktop reply was not rejected'
                assert len(model_requests) == baseline + 2, 'Stale answer became a new prompt'
                assert 'OWNED_DESKTOP_CUSTOM_ANSWER' not in (
                    root / 'state/muxscope/notifications/messaging-telegram-123-42.json').read_text()
                print('PASS desktop reply to original question resolves real OMP ask once; stale reply rejected')
                assert not errors, errors
                (root / 'wizard-finish').write_text('done')
                assert smoke.wait(timeout=15) == 0

                diagnostic_lines = [
                    line.removeprefix('messaging_delivery ')
                    for line in (root / 'smoke.log').read_text().splitlines()
                    if line.startswith('messaging_delivery ')
                ]
                diagnostics = [json.loads(line) for line in diagnostic_lines]
                diagnostic_text = '\n'.join(diagnostic_lines)
                for private in (PROMPT, 'OWNED_INVALID_PROMPT', 'Owned reaction failure',
                                TODO_PROMPT, TODO_LONG_TASK, DOCUMENT_CAPTION,
                                VOICE_TRANSCRIPT, transcription_token):
                    assert private not in diagnostic_text, 'Private content entered delivery diagnostics'
                for sequence, expected in (
                    (rejected_sequence, ['received', 'rejected', 'reaction_failed', 'handled']),
                    (accepted_sequence, ['received', 'dispatching', 'accepted', 'handled']),
                ):
                    records = [record for record in diagnostics if record['sequence'] == sequence]
                    events = [record['event'] for record in records]
                    # A slow resume can be held and handled before its deferred dispatch.
                    assert [event for event in events if event != 'handled'] == [
                        event for event in expected if event != 'handled'
                    ], records
                    assert events[-1] == 'handled', records
                    assert all(record['message_id'] == str(1000 + sequence)
                               and record['channel'] == '42'
                               for record in records), records
                after_acceptance = [
                    record['event'] for record in diagnostics
                    if record['message_id'] == str(failed_reaction_id)
                ]
                assert after_acceptance == [
                    'received', 'dispatching', 'accepted', 'reaction_failed', 'handled'
                ]
                print('PASS private delivery diagnostics distinguish rejection from post-acceptance reaction failure')

                # Exercise native tool approval behavior, not merely launch argv.
                for enabled, marker in [(True, 'OWNED_YOLO_ENABLED'), (False, 'OWNED_YOLO_DISABLED')]:
                    if not enabled:
                        config_path = root / 'config/muxscope/config.toml'
                        config_path.write_text(config_path.read_text() + '\n[harnesses.omp]\nargs = []\n')
                        rpc.close()
                        rpc = tmux_control.Worker(socket, env)
                    placement = call('create_agent', {
                        'provider': 'omp', 'project': 'yolo-enabled' if enabled else 'yolo-disabled',
                        'cwd': str(root / 'project'),
                    })
                    assert placement['placement'] == 'managed', placement
                    assert_managed(placement, 'yolo-enabled' if enabled else 'yolo-disabled')
                    def permission_agent():
                        return next((a for a in call('list_agents')['agents']
                                     if a['pane'] == placement['pane'] and a['session_id']), None)
                    observed = wait_for(permission_agent, 'Permission probe agent not identified')
                    wait_for(lambda: call('read_agent', {'id': observed['id'], 'check_input': True}).get('input_ready'),
                             'Permission probe agent not ready')
                    submitted = call('send_message', {'id': observed['id'], 'text': marker})
                    assert submitted['submitted'], submitted
                    output = root / 'project' / f'{marker}.txt'
                    if enabled:
                        wait_for(output.exists, 'Default YOLO did not execute the owned write tool')
                        assert output.read_text() == marker
                        wait_for(lambda: permission_agent()['state'] in ('idle', 'input'),
                                 'YOLO tool turn did not finish')
                        print('PASS default OMP YOLO executes owned write without an approval dialog')
                    else:
                        blocked = wait_for(lambda: (a if (a := permission_agent()) and a['state'] == 'approval' else None),
                                           'Disabled YOLO did not preserve native write approval')
                        assert not output.exists(), 'Disabled YOLO performed an unapproved write'
                        assert call('read_agent', {'id': blocked['id'], 'check_input': True})['input_ready'] is False
                        print('PASS OMP args=[] preserves native approval; no dialog was answered or file written')
        finally:
            for gate in todo_gates:
                gate.set()
            if client is not None:
                subprocess.run(tmux + ['detach-client', '-s', 'chooser-home'], env=env,
                               stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, check=False)
                client.terminate()
                wait_client(client, master)
            for descriptor in (master, slave):
                if descriptor is not None:
                    os.close(descriptor)
            if smoke is not None and smoke.poll() is None:
                smoke.terminate()
                smoke.wait(timeout=10)
            if (root / 'smoke.log').exists() and smoke is not None and smoke.returncode:
                print((root / 'smoke.log').read_text())
            if rpc is not None:
                rpc.close()
            tmux_control.cleanup_servers(socket, env)
            for server in servers:
                server.shutdown()
                server.server_close()
            for thread in threads:
                thread.join(timeout=5)


if __name__ == '__main__':
    main()
