#!/usr/bin/env python3
"""Check that an agent answers another agent's question through `muxscope mcp`.

Real OMP on an owned tmux server asks through its native `ask` tool; the MCP
client stands in for the agent that launched it. Model traffic goes to an owned
loopback fixture with a synthetic key.
"""
import argparse
import http.server
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import threading
import time

import tmux_mcp


ROOT = Path(__file__).resolve().parents[1]
ANSWER_PROMPT = 'OWNED_MCP_QUESTION_ANSWER'
CANCEL_PROMPT = 'OWNED_MCP_QUESTION_CANCEL'
QUESTIONS = [
    {'id': 'choice', 'question': 'Which owned option?',
     'options': [{'label': 'First'}, {'label': 'Second'}]},
    {'id': 'extras', 'question': 'Which owned extras?', 'multi': True,
     'options': [{'label': 'Alpha'}, {'label': 'Beta'}, {'label': 'Gamma'}]},
]


def wait_for(predicate, description, timeout=30):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        value = predicate()
        if value:
            return value
        time.sleep(.05)
    raise AssertionError(description)


def text_of(message):
    content = message.get('content')
    if isinstance(content, str):
        return content
    return '\n'.join(block.get('text', '') for block in content or [] if isinstance(block, dict))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--omp', default=shutil.which('omp'))
    parser.add_argument('--binary', type=Path, default=tmux_mcp.BINARY)
    args = parser.parse_args()
    assert args.omp, 'Install OMP or pass --omp /path/to/omp'
    tmux_mcp.BINARY = args.binary.resolve()
    requests = []

    class Model(http.server.BaseHTTPRequestHandler):
        def log_message(self, *_args):
            pass

        def do_POST(self):
            assert self.path == '/v1/chat/completions', self.path
            request = json.loads(self.rfile.read(int(self.headers['Content-Length'])))
            requests.append(request)
            last = request['messages'][-1]
            if last['role'] == 'user' and any(p in text_of(last) for p in (ANSWER_PROMPT, CANCEL_PROMPT)):
                deltas = [({'role': 'assistant', 'tool_calls': [{
                    'index': 0, 'id': f'owned-ask-{len(requests)}', 'type': 'function',
                    'function': {'name': 'ask', 'arguments': json.dumps({'questions': QUESTIONS})}}]}, None),
                    ({}, 'tool_calls')]
            else:
                deltas = [({'role': 'assistant', 'content': f'OWNED_QUESTION_REPLY_{len(requests)}'}, None),
                          ({}, 'stop')]
            self.send_response(200)
            self.send_header('Content-Type', 'text/event-stream')
            self.end_headers()
            for delta, finish in deltas:
                chunk = {'id': 'owned', 'object': 'chat.completion.chunk', 'created': 1,
                         'model': 'fixture', 'choices': [{'index': 0, 'delta': delta,
                                                        'finish_reason': finish}]}
                self.wfile.write(('data: ' + json.dumps(chunk) + '\n\n').encode())
                self.wfile.flush()
            self.wfile.write(b'data: [DONE]\n\n')
            self.wfile.flush()

    with tempfile.TemporaryDirectory(prefix='muxscope-mcp-question-') as temporary:
        directory = Path(temporary)
        for name in ('agent', 'project', 'state', 'data', 'cache', 'config', 'sessions'):
            (directory / name).mkdir()
        server = http.server.ThreadingHTTPServer(('127.0.0.1', 0), Model)
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        (directory / 'agent/config.yml').write_text(
            'startup:\n  setupWizard: false\n  quiet: true\nmemory:\n  backend: off\n')
        (directory / 'agent/models.yml').write_text(json.dumps({'providers': {'openai': {
            'baseUrl': f'http://127.0.0.1:{server.server_port}/v1', 'apiKey': 'owned-synthetic-key',
            'api': 'openai-completions', 'models': [{
                'id': 'fixture', 'name': 'Owned local fixture', 'reasoning': False, 'input': ['text'],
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
        target = 'muxscope-mcp-question'
        command = [args.omp, '--cwd', str(directory / 'project'),
                   '--session-dir', str(directory / 'sessions'), '--no-extensions', '--no-skills',
                   '--no-rules', '--no-lsp', '--no-title', '--tools', 'read,ask', '--thinking', 'off',
                   '--approval-mode', 'write', '--system-prompt', 'Owned loopback fixture.',
                   '-e', str(ROOT / 'integrations/omp.ts'),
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

                def agent_in(*states):
                    return next((agent for agent in call('list_agents')['agents']
                                 if agent['state'] in states), None)

                def asking():
                    agent = agent_in('input')
                    if not agent or not agent['question_pending']:
                        return None
                    read = call('read_agent_question', {'id': agent['id']})
                    return (agent, read) if read['question'] else None

                def screen():
                    return subprocess.check_output(tmux + ['capture-pane', '-p', '-S', '-100', '-t', target],
                                                   env=env).decode()

                tools = {tool['name']: tool for tool in rpc.request('tools/list')['tools']}
                for name in ('read_agent_question', 'answer_agent_question', 'read_agent_todos',
                             'read_agent_progress', 'read_agent_history', 'agent_info', 'agent_commands'):
                    assert name in tools, f'{name} is not an MCP tool'
                assert tools['answer_agent_question']['inputSchema']['required'] == ['id', 'question_id']
                print('PASS muxscope mcp lists the question and agent-inspection tools')

                agent = wait_for(lambda: agent_in('idle', 'input'), 'OMP did not become ready')
                idle = call('read_agent_question', {'id': agent['id']})
                assert idle['question'] is None and idle['question_pending'] is False, idle

                assert call('send_message', {'id': agent['id'], 'text': ANSWER_PROMPT})['submitted'] is True
                agent, read = wait_for(asking, 'OMP did not open its native question')
                question = read['question']
                assert [item['id'] for item in question['questions']] == ['choice', 'extras'], question
                assert [o['label'] for o in question['questions'][0]['options']] == ['First', 'Second']
                assert question['questions'][1].get('multi') is True, question
                blocked = call('send_message', {'id': agent['id'], 'text': 'must not answer'})
                assert blocked == {'id': agent['id'], 'submitted': False, 'rejected': True,
                                   'reason': 'question_pending'}, blocked
                print('PASS read_agent_question shows the open question; ordinary input stays refused')

                good = [{'id': 'choice', 'selected_options': ['Second']},
                        {'id': 'extras', 'selected_options': ['Alpha', 'Gamma'], 'note': 'Owned note'}]
                answered = len(requests)
                stale = 'f' * 32 if question['id'] != 'f' * 32 else 'e' * 32
                rejected = {'id': agent['id'], 'submitted': False, 'rejected': True}
                for bad in (
                    {'question_id': stale, 'answers': good},
                    {'question_id': question['id'], 'answers': good[:1]},
                    {'question_id': question['id'],
                     'answers': [{'id': 'choice', 'selected_options': ['Third']}, good[1]]},
                    {'question_id': question['id'],
                     'answers': [{'id': 'choice', 'selected_options': ['First', 'Second']}, good[1]]},
                    {'question_id': question['id'], 'answers': good, 'cancel': True},
                ):
                    assert call('answer_agent_question', {'id': agent['id'], **bad}) == rejected, bad
                time.sleep(.5)
                assert len(requests) == answered, 'A rejected answer reached the model'
                assert call('read_agent_question', {'id': agent['id']})['question']['id'] == question['id']
                print('PASS stale, partial, unknown-label, and over-selected answers are rejected unanswered')

                receipt = call('answer_agent_question',
                               {'id': agent['id'], 'question_id': question['id'], 'answers': good})
                assert receipt == {'id': agent['id'], 'submitted': True}, receipt
                wait_for(lambda: len(requests) > answered, 'The answer did not continue the turn')
                result = text_of(requests[answered]['messages'][-1])
                assert requests[answered]['messages'][-1]['role'] == 'tool', requests[answered]['messages'][-1]
                assert 'choice: Second' in result and 'extras: [Alpha, Gamma] (note: Owned note)' in result, result
                wait_for(lambda: f'OWNED_QUESTION_REPLY_{answered + 1}' in screen(),
                         'OMP did not finish the answered turn')
                assert len(requests) == answered + 1, 'The answer was replayed'
                again = call('answer_agent_question',
                             {'id': agent['id'], 'question_id': question['id'], 'answers': good})
                assert again['submitted'] is False and again['rejected'] is True, again
                assert len(requests) == answered + 1, 'A repeated answer reached the model'
                print('PASS answer_agent_question answers the exact question once; the model gets it')

                agent = wait_for(lambda: agent_in('idle', 'input'), 'OMP did not return to input')
                history = call('read_agent_history', {'id': agent['id']})
                assert history['supported'] is True, history
                assert any(m['owner'] and m['text'] == ANSWER_PROMPT for m in history['messages']), history
                assert any(not m['owner'] and m['text'] == f'OWNED_QUESTION_REPLY_{answered + 1}'
                           for m in history['messages']), history
                todos = call('read_agent_todos', {'id': agent['id']})
                assert todos['supported'] is True and todos['todos'] is None, todos
                info = call('agent_info', {'id': agent['id']})
                assert info['supported'] is True and info['model']['id'] == 'fixture', info
                assert call('agent_info', {'conversation_key': info['conversation_key']})['model']['id'] == 'fixture'
                commands = call('agent_commands', {'id': agent['id']})
                assert commands['provider'] == 'omp' and commands['commands'], commands
                progress = call('read_agent_progress', {'id': agent['id']})
                assert progress['supported'] is True and progress['cursor'], progress
                print('PASS read_agent_history, read_agent_todos, agent_info, agent_commands, read_agent_progress')

                before = len(requests)
                assert call('send_message', {'id': agent['id'], 'text': CANCEL_PROMPT})['submitted'] is True
                agent, read = wait_for(asking, 'OMP did not open its second question')
                assert read['question']['id'] != question['id'], 'The question identity was reused'
                asked = len(requests)
                assert asked == before + 1, requests[before:]
                receipt = call('answer_agent_question',
                               {'id': agent['id'], 'question_id': read['question']['id'], 'cancel': True})
                assert receipt == {'id': agent['id'], 'submitted': True}, receipt
                wait_for(lambda: agent_in('idle', 'input') and not asking(),
                         'OMP did not close the cancelled question')
                time.sleep(1)
                assert len(requests) == asked, 'A cancelled question continued the turn'
                print('PASS cancel=true dismisses the question natively and ends the turn')
                rpc.close()
                rpc = None
        finally:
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
