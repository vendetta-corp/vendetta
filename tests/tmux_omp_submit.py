#!/usr/bin/env python3
"""Check MCP prompt submission in real OMP with owned tmux and loopback model traffic.

Requires ImageMagick's magick for provider-normalized image-content checks.
"""
import argparse
import base64
import http.server
import json
import os
from pathlib import Path
import shutil
import socket as socket_module
import struct
import subprocess
import tempfile
import threading
import time
import zlib

import tmux_mcp


ROOT = Path(__file__).resolve().parents[1]


def wait_for(predicate, description, timeout=30):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        value = predicate()
        if value:
            return value
        time.sleep(.05)
    raise AssertionError(description)


def assert_model_image_batch(actual, expected):
    """Check ordered solid-color fixture images across provider image optimization."""
    assert len(actual) == len(expected), 'Native image batch lost, split, or duplicated images'
    if actual == expected:
        return
    decoder = shutil.which('magick')
    assert decoder, 'Install ImageMagick to verify provider-normalized fixture images'

    def pixel(url):
        header, data = url.split(',', 1)
        assert header in ('data:image/png;base64', 'data:image/jpeg;base64',
                          'data:image/webp;base64'), header
        result = subprocess.run(
            [decoder, '-', '-alpha', 'off', '-scale', '1x1!', '-depth', '8', 'rgb:-'],
            input=base64.b64decode(data, validate=True), capture_output=True,
            check=True, timeout=10).stdout
        assert len(result) == 3, 'Fixture image did not decode to one RGB sample'
        return result

    for index, (received, original) in enumerate(zip(actual, expected)):
        # OMP may upscale tiny images and re-encode as lossy WebP before the API.
        # Distinct fixture colors identify every image independently of that encoding.
        received_rgb, original_rgb = pixel(received), pixel(original)
        assert all(abs(a - b) <= 3 for a, b in zip(received_rgb, original_rgb)), (
            'Native image changed or reordered', index, list(received_rgb), list(original_rgb))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--omp', default=shutil.which('omp'))
    parser.add_argument('--binary', type=Path, default=tmux_mcp.BINARY)
    args = parser.parse_args()
    assert args.omp, 'Install OMP or pass --omp /path/to/omp'
    tmux_mcp.BINARY = args.binary.resolve()
    requests = []
    held = threading.Event()
    release = threading.Event()

    class Model(http.server.BaseHTTPRequestHandler):
        def log_message(self, *_args):
            pass

        def do_POST(self):
            assert self.path == '/v1/chat/completions', self.path
            requests.append(json.loads(self.rfile.read(int(self.headers['Content-Length']))))
            number = len(requests)
            reply = '' if number == 10 else f'OWNED_SUBMISSION_CONFIRMED_{number}'
            if number in (4, 6, 8, 11, 12, 13):
                held.set()
                assert release.wait(30), 'Running submission fixture was not released'
                if number in (12, 13):
                    return
            self.send_response(200)
            self.send_header('Content-Type', 'text/event-stream')
            self.end_headers()
            delta = {'role': 'assistant', 'content': reply}
            if number == 10:
                delta['reasoning_content'] = 'Owned reasoning-only response.'
            for delta, finish in [(delta, None), ({}, 'stop')]:
                chunk = {'id': 'owned', 'object': 'chat.completion.chunk', 'created': 1,
                         'model': 'fixture', 'choices': [{'index': 0, 'delta': delta,
                                                        'finish_reason': finish}]}
                self.wfile.write(('data: ' + json.dumps(chunk) + '\n\n').encode())
                self.wfile.flush()
            self.wfile.write(b'data: [DONE]\n\n')
            self.wfile.flush()

    with tempfile.TemporaryDirectory(prefix='muxscope-omp-submit-') as temporary:
        directory = Path(temporary)
        for name in ('agent', 'project', 'state', 'data', 'cache', 'config', 'sessions'):
            (directory / name).mkdir()
        server = http.server.ThreadingHTTPServer(('127.0.0.1', 0), Model)
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        (directory / 'agent/config.yml').write_text(
            'startup:\n  setupWizard: false\n  quiet: true\nmemory:\n  backend: off\n')
        # Use OpenAI's native image budget; OMP caps unknown provider IDs at five.
        # All traffic still targets the owned loopback API with a synthetic key.
        (directory / 'agent/models.yml').write_text(json.dumps({'providers': {'openai': {
            'baseUrl': f'http://127.0.0.1:{server.server_port}/v1', 'apiKey': 'owned-synthetic-key',
            'api': 'openai-completions', 'models': [{
                'id': 'fixture', 'name': 'Owned local fixture', 'reasoning': False, 'input': ['text', 'image'],
                'cost': {'input': 0, 'output': 0, 'cacheRead': 0, 'cacheWrite': 0},
                'contextWindow': 128000, 'maxTokens': 8192,
            }],
        }}}))
        env = dict(os.environ)
        for key in ('TMUX', 'TMUX_PANE', 'OMP_PROFILE', 'PI_PROFILE'):
            env.pop(key, None)
        # Isolate provider configuration and state without repurposing HOME/CODEX_HOME.
        env.update(PI_CODING_AGENT_DIR=str(directory / 'agent'),
                   XDG_STATE_HOME=str(directory / 'state'), XDG_DATA_HOME=str(directory / 'data'),
                   XDG_CACHE_HOME=str(directory / 'cache'), XDG_CONFIG_HOME=str(directory / 'config'),
                   TERM='xterm-256color')
        socket = str(directory / 'tmux.sock')
        tmux = ['tmux', '-S', socket]
        target = 'muxscope-omp-submit'
        lifecycle = directory / 'lifecycle.jsonl'
        observer = directory / 'lifecycle.ts'
        observer.write_text(
            'import { appendFileSync } from "node:fs";\n'
            'export default function (pi) { pi.on("agent_end", (event, ctx) => '
            'appendFileSync(' + json.dumps(str(lifecycle)) +
            ', JSON.stringify({willContinue: event.willContinue === true, idle: ctx.isIdle(), keys: Object.keys(event)}) + "\\n")); }\n')
        command = [args.omp, '--cwd', str(directory / 'project'),
                   '--session-dir', str(directory / 'sessions'), '--no-extensions', '--no-skills',
                   '--no-rules', '--no-lsp', '--no-title', '--tools', 'read', '--thinking', 'off',
                   '--approval-mode', 'write', '--system-prompt', 'Owned loopback fixture.',
                   '-e', str(ROOT / 'integrations/omp.ts'), '-e', str(observer),
                   '--provider', 'openai', '--model', 'fixture']
        rpc = None
        try:
            subprocess.run(tmux + ['new-session', '-d', '-s', target, '-x', '140', '-y', '40'] + command,
                           env=env, check=True)
            with (directory / 'mcp.log').open('wb') as errors:
                rpc = tmux_mcp.Rpc(socket, env, errors, lambda: None)
                rpc.initialize()

                def call(name, arguments=None):
                    result = rpc.request('tools/call', {'name': name, 'arguments': arguments or {}})
                    assert not result.get('isError'), result
                    return json.loads(result['content'][0]['text'])

                def idle():
                    return next((agent for agent in call('list_agents')['agents']
                                 if agent['state'] in ('idle', 'input')), None)

                def screen():
                    return subprocess.check_output(tmux + ['capture-pane', '-p', '-S', '-100', '-t', target],
                                                   env=env).decode()

                wait_for(idle, 'OMP did not become ready')
                boundary = ('Owned boundary line.\n' * 4000)[:65536 - len('BOUNDARY_SENTINEL')] + 'BOUNDARY_SENTINEL'
                prompts = ['Submit this exact owned prompt once.',
                           '\n'.join(f'Owned line {n}: literal #{{pane_id}}; λ.' for n in range(150)),
                           boundary]
                for number, prompt in enumerate(prompts, 1):
                    agent = wait_for(idle, 'OMP did not return to input')
                    receipt = call('send_message', {'id': agent['id'], 'text': prompt})
                    assert receipt['submitted'] is True, receipt
                    wait_for(lambda: len(requests) >= number,
                             f'Prompt {number} was pasted but not submitted')
                    user = next(message for message in reversed(requests[number - 1]['messages'])
                                if message['role'] == 'user')
                    content = user['content']
                    assert (content == prompt if isinstance(content, str) else
                            any(block.get('type') == 'text' and block.get('text') == prompt
                                for block in content)), 'Prompt was changed during submission'
                    wait_for(lambda: f'OWNED_SUBMISSION_CONFIRMED_{number}' in screen(),
                             'Native OMP did not render the completed response')
                    assert len(requests) == number, 'Prompt was submitted more than once'
                    assert not subprocess.check_output(tmux + ['list-buffers'], env=env).strip(), \
                        'Temporary paste buffer leaked'
                    print(f'PASS real OMP submission {number}: exact text, one turn, rendered reply')
                for request in requests[:len(prompts)]:
                    system = json.dumps([message for message in request['messages']
                                         if message['role'] in ('system', 'developer')])
                    assert system.count('Read the `muxscope` skill') == 1, \
                        f'The muxscope note is not in the system prompt once: {system[-600:]}'
                print('PASS real OMP: every turn\'s system prompt points at the muxscope skill once')
                agent = wait_for(idle, 'OMP did not become ready for the running-input check')
                call('send_message', {'id': agent['id'], 'text': 'Start the owned held response.'})
                assert held.wait(10), 'Owned model request did not start'
                running = wait_for(lambda: next((item for item in call('list_agents')['agents']
                                                 if item['state'] == 'running'), None),
                                   'OMP did not report running')
                steering = 'Owned running steering prompt.'
                receipt = call('send_message', {'id': running['id'], 'text': steering})
                assert receipt['submitted'], receipt
                release.set()
                wait_for(lambda: len(requests) == 5, 'OMP did not consume the running prompt')
                user = next(message for message in reversed(requests[4]['messages'])
                            if message['role'] == 'user')
                content = user['content']
                texts = [content] if isinstance(content, str) else [
                    block['text'] for block in content if block.get('type') == 'text']
                # OMP adds its native interjection envelope around running input.
                assert any((text == steering or text.endswith('\n' + steering))
                           and text.count(steering) == 1 for text in texts), \
                    'Running prompt was changed or duplicated'
                wait_for(lambda: 'OWNED_SUBMISSION_CONFIRMED_5' in screen(),
                         'OMP did not render the running prompt response')
                assert len(requests) == 5, 'Running prompt was replayed'
                print('PASS real running OMP: normal prompt submission, exact model input, rendered reply')
                agent = wait_for(idle, 'OMP did not become ready for photo verification')
                held.clear()
                release.clear()
                call('send_message', {'id': agent['id'], 'text': 'Start the owned image response.'})
                assert held.wait(10), 'Owned image request did not start'
                wait_for(lambda: any(item['id'] == agent['id'] and item['state'] == 'running'
                                     for item in call('list_agents')['agents']),
                         'OMP did not report running before photo input')
                start = tmux_mcp.process_start(agent['pid'])
                bridge = directory / 'state/muxscope/interactive' / f'omp-{agent["pid"]}-{start}.sock'
                wait_for(bridge.exists, 'Native OMP image bridge did not start')
                def photo(color):
                    def chunk(kind, data):
                        return struct.pack('>I', len(data)) + kind + data + struct.pack(
                            '>I', zlib.crc32(kind + data))
                    header = struct.pack('>IIBBBBB', 8, 8, 8, 2, 0, 0, 0)
                    pixels = (b'\0' + bytes(color) * 8) * 8
                    png = b'\x89PNG\r\n\x1a\n' + chunk(b'IHDR', header) + chunk(
                        b'IDAT', zlib.compress(pixels)) + chunk(b'IEND', b'')
                    return {'mime_type': 'image/png', 'data': base64.b64encode(png).decode()}

                photos = [photo((index * 25, 255 - index * 25, index * 17)) for index in range(10)]
                caption = 'Original ten-photo caption.\nCompare every photo in the supplied order.'
                with socket_module.socket(socket_module.AF_UNIX) as connection:
                    connection.settimeout(10)
                    connection.connect(str(bridge))
                    connection.sendall((json.dumps({
                        'v': 1, 'identity': {'provider': 'omp', 'pid': agent['pid'],
                                             'process_start': start, 'session_id': agent['session_id']},
                        'op': 'image', 'images': photos,
                        'text': caption,
                    }) + '\n').encode())
                    with connection.makefile('rb') as response:
                        receipt = json.loads(response.readline())
                assert receipt.get('ok') and receipt.get('submitted'), receipt
                release.set()
                wait_for(lambda: len(requests) == 7, 'Running image did not reach the native model request')
                content = next(message['content'] for message in reversed(requests[6]['messages'])
                               if message['role'] == 'user')
                assert isinstance(content, list), 'Image was converted to plain text'
                assert any(block.get('type') == 'text'
                           and (block['text'] == caption or block['text'].endswith('\n' + caption))
                           and block['text'].count(caption) == 1
                           for block in content), 'Native image caption was changed or duplicated'
                images = [block['image_url']['url'] for block in content if block.get('type') == 'image_url']
                expected_images = [f'data:{photo["mime_type"]};base64,{photo["data"]}' for photo in photos]
                assert_model_image_batch(images, expected_images)
                wait_for(lambda: 'OWNED_SUBMISSION_CONFIRMED_7' in screen(),
                         'OMP did not render the running image response')
                assert len(requests) == 7, 'Native image batch was replayed'
                print('PASS real running OMP photo batch: ten ordered image contents and caption reach model once')
                agent = wait_for(idle, 'OMP did not become ready for native queue verification')
                held.clear()
                release.clear()
                call('send_message', {'id': agent['id'], 'text': 'Start the owned queue response.'})
                assert held.wait(10), 'Owned queue request did not start'
                running = wait_for(lambda: next((item for item in call('list_agents')['agents']
                                                 if item['id'] == agent['id'] and item['state'] == 'running'), None),
                                   'OMP did not report running before queue input')
                queued = 'Owned queued follow-up, after this turn.'
                receipt = call('send_message', {'id': running['id'], 'text': '/queue ' + queued})
                assert receipt['submitted'], receipt
                wait_for(lambda: queued in screen(), 'OMP did not display the queued prompt')
                assert len(requests) == 8, 'Queue started before the current response completed'
                release.set()
                wait_for(lambda: len(requests) == 9, 'OMP did not consume its queued prompt')
                messages = requests[8]['messages']
                user = next(message for message in reversed(messages) if message['role'] == 'user')
                content = user['content']
                texts = [content] if isinstance(content, str) else [
                    block['text'] for block in content if block.get('type') == 'text']
                assert texts == [queued], 'Queue command reached the model literally or became steering input'
                assert any(message['role'] == 'assistant' and 'OWNED_SUBMISSION_CONFIRMED_8' in str(message['content'])
                           for message in messages), 'Queue interrupted the preceding response'
                wait_for(lambda: 'OWNED_SUBMISSION_CONFIRMED_9' in screen(), 'Queued response was not rendered')
                assert len(requests) == 9, 'Queued prompt was replayed'
                print('PASS native OMP /queue: waits for completion, exact follow-up, no steering or replay')
                agent = wait_for(idle, 'OMP did not become ready for continuation verification')
                held.clear()
                release.clear()
                lifecycle_start = len(lifecycle.read_text().splitlines()) if lifecycle.exists() else 0
                call('send_message', {'id': agent['id'], 'text': 'Start the owned automatic continuation check.'})
                assert held.wait(15), 'Empty response did not trigger the held automatic continuation'
                assert len(requests) == 11
                wait_for(lambda: lifecycle.exists() and any(json.loads(line)['willContinue']
                         for line in lifecycle.read_text().splitlines()[lifecycle_start:]),
                         'OMP did not publish the nonterminal completion event: ' + lifecycle.read_text())
                current = next(item for item in call('list_agents')['agents'] if item['id'] == agent['id'])
                assert current['state'] == 'running', 'Nonterminal agent_end hid an active continuation'
                release.set()
                wait_for(lambda: 'OWNED_SUBMISSION_CONFIRMED_11' in screen(), 'Continuation did not complete')
                wait_for(idle, 'True completion did not restore the ready state')
                print('PASS real OMP automatic continuation stays running across nonterminal agent_end')
                agent = wait_for(idle, 'OMP did not become ready for interrupt verification')
                assert call('interrupt_agent', {'id': agent['id']}) == {
                    'id': agent['id'], 'interrupt_sent': False, 'rejected': True, 'reason': 'not_running',
                }, 'An idle OMP took an interrupt'
                held.clear()
                release.clear()
                call('send_message', {'id': agent['id'], 'text': 'Start the owned interrupt check.'})
                assert held.wait(10), 'Owned interrupt request did not start'
                running = wait_for(lambda: next((item for item in call('list_agents')['agents']
                                                 if item['id'] == agent['id'] and item['state'] == 'running'), None),
                                   'OMP did not report running before the interrupt')
                assert call('interrupt_agent', {'id': running['id']}) == {
                    'id': running['id'], 'interrupt_sent': True,
                }
                wait_for(idle, 'The interrupted OMP turn stayed running')
                assert len(requests) == 12, 'The interrupted turn went on'
                release.set()
                print('PASS real OMP interrupt ends the running turn natively and the agent waits for a prompt')
                agent = wait_for(idle, 'OMP did not become ready for shutdown verification')
                transcripts = {path: path.stat().st_size
                               for path in (directory / 'sessions').rglob('*.jsonl')}
                assert transcripts, 'OMP did not persist its owned conversation'
                held.clear()
                release.clear()
                call('send_message', {'id': agent['id'], 'text': 'Start the owned shutdown check.'})
                assert held.wait(10), 'Owned shutdown request did not start'
                wait_for(lambda: any(item['id'] == agent['id'] and item['state'] == 'running'
                                     for item in call('list_agents')['agents']),
                         'OMP did not report running before shutdown')
                assert call('close_agent', {'id': agent['id']})['terminated'] is True
                release.set()
                wait_for(lambda: not Path(f'/proc/{agent["pid"]}').exists(),
                         'OMP process survived shutdown')
                assert all(path.exists() and path.stat().st_size >= size
                           for path, size in transcripts.items()), 'Shutdown removed conversation data'
                print('PASS real running OMP: confirmed process exit with conversation files preserved')
                rpc.close()
                rpc = None
        finally:
            release.set()
            if rpc:
                rpc.close()
            subprocess.run(tmux + ['kill-session', '-t', target], env=env,
                           stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            subprocess.run(tmux + ['kill-server'], env=env,
                           stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            server.shutdown()
            server.server_close()
            thread.join(timeout=5)


if __name__ == '__main__':
    main()
