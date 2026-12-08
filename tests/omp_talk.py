#!/usr/bin/env python3
"""A voice call's model process on real omp: `vendetta-harness-omp talk`.

After cargo build --profile itest --locked:
    python3 tests/omp_talk.py
Runs the talk process over real omp in RPC mode with an owned loopback model.
A turn streams its text and ends; a turn sent while another is answered ends
that one early and is answered itself; omp's history carries between turns;
closing standard input ends omp.
"""
import json
import os
from pathlib import Path
import queue
import subprocess
import sys
import tempfile
import threading

sys.path.insert(0, str(Path(__file__).resolve().parent))
from fixtures import build, openai_model  # noqa: E402

TIMEOUT = int(os.environ.get('VENDETTA_TEST_OMP_TALK_MS', '60000')) / 1000
seen = []


def answer(request):
    seen.append(request)
    messages = request.get('messages', [])
    last = messages[-1]['content'] if messages else ''
    # omp sends a dated reminder before the turn's own text.
    last = last if isinstance(last, str) else last[-1].get('text', '')
    if 'slow' in last:
        return openai_model.lines('slow ' * 400, pause=.05)
    return openai_model.lines(f'Heard: {last.strip()}.\n', pause=.01)


def main():
    program = build.BIN / 'vendetta-harness-omp'
    assert program.exists(), f'{program} is missing: {build.BUILD}'
    server = openai_model.serve(answer)
    root = Path(tempfile.mkdtemp(prefix='vt-omp-talk-'))
    agent = root / 'agent'
    agent.mkdir()
    (agent / 'config.yml').write_text('startup:\n  setupWizard: false\n  quiet: true\nmemory:\n  backend: off\n')
    (agent / 'models.yml').write_text(json.dumps({'providers': {'openai': {
        'baseUrl': server.base_url, 'apiKey': 'owned', 'api': 'openai-completions',
        'models': [{'id': 'fixture', 'name': 'Fixture', 'reasoning': False, 'input': ['text'],
                    'cost': {'input': 0, 'output': 0, 'cacheRead': 0, 'cacheWrite': 0},
                    'contextWindow': 128000, 'maxTokens': 8192}]}}}))
    env = {k: v for k, v in os.environ.items() if k not in ('TMUX', 'TMUX_PANE')}
    env['PI_CODING_AGENT_DIR'] = str(agent)
    talk = subprocess.Popen(
        [str(program), 'talk', '--system-prompt', 'OWNED TALK INSTRUCTIONS', '--model', 'openai/fixture',
         '--effort', 'off'],
        stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True,
        env=env, cwd=root)
    lines = queue.Queue()
    threading.Thread(target=lambda: [lines.put(json.loads(line)) for line in talk.stdout], daemon=True).start()

    def send(id, text):
        talk.stdin.write(json.dumps({'type': 'turn', 'id': id, 'text': text}) + '\n')
        talk.stdin.flush()

    def until_end(id):
        text = []
        while True:
            line = lines.get(timeout=TIMEOUT)
            if line['type'] == 'end' and line['id'] == id:
                return ''.join(text)
            assert line['type'] == 'text', line
            if line['id'] == id:
                text.append(line['text'])

    try:
        send(1, 'hello')
        got = until_end(1)
        assert got == 'Heard: hello.\n', (got, seen[-1:])
        system = json.dumps(seen[-1]['messages'][0])
        assert 'OWNED TALK INSTRUCTIONS' in system, system
        assert not seen[-1].get('tools'), 'talk offers omp no tools'

        send(2, 'slow please')
        first = lines.get(timeout=TIMEOUT)
        assert first == {'type': 'text', 'id': 2, 'text': first['text']}, first
        send(3, 'again')
        # Turn 2 ends early, its rest dropped; turn 3 is answered after it.
        rest = until_end(2)
        assert len(first['text'] + rest) < len('slow ' * 400), 'turn 2 ran to its end'
        assert until_end(3) == 'Heard: again.\n'
        history = json.dumps(seen[-1]['messages'])
        assert 'hello' in history and 'Heard: hello.' in history, history

        talk.stdin.close()
        assert talk.wait(timeout=TIMEOUT) == 0, talk.stderr.read()
        print('omp talk: turns stream and end, a new turn ends the last, history kept, input close ends it')
    finally:
        if talk.poll() is None:
            talk.kill()
            talk.wait()
        server.shutdown()


if __name__ == '__main__':
    main()
