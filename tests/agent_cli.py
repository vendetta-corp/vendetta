#!/usr/bin/env python3
"""Check `vendetta agent`, the CLI agents control other agents with, against real OMP.

Real OMP on an owned tmux server asks through its native `ask` tool; the test
stands in for the agent that launched it and answers with the CLI, through an
owned worker. Model traffic goes to an owned loopback fixture with a synthetic key.
"""
import argparse
import json
import os
from pathlib import Path
import shutil
import signal
import subprocess
import tempfile
import time

import tmux_control
from fixtures import openai_model, waiting, omp_extension, strangers  # noqa: E402


ROOT = Path(__file__).resolve().parents[1]
ANSWER_PROMPT = 'OWNED_CLI_QUESTION_ANSWER'
CANCEL_PROMPT = 'OWNED_CLI_QUESTION_CANCEL'
IMAGE_PROMPT = 'Owned image caption.'
QUESTIONS = [
    {'id': 'choice', 'question': 'Which owned option?',
     'options': [{'label': 'First'}, {'label': 'Second'}]},
    {'id': 'extras', 'question': 'Which owned extras?', 'multi': True,
     'options': [{'label': 'Alpha'}, {'label': 'Beta'}, {'label': 'Gamma'}]},
]


def wait_for(predicate, description, timeout=30):
    return waiting.wait(predicate, description, timeout, every=.05)


def session_members(sid):
    """Live processes of terminal session `sid`: the pane's process and all it started."""
    members = []
    for stat in Path('/proc').glob('[0-9]*/stat'):
        try:
            fields = stat.read_text().rsplit(')', 1)[1].split()
        except OSError:
            continue
        if int(fields[3]) == sid and fields[0] != 'Z':
            members.append(int(stat.parent.name))
    return members


def wait_session_exited(sid, timeout=15):
    """Waits for OMP's pane session to end once tmux hung it up; kills what outlives `timeout`."""
    deadline = time.monotonic() + timeout
    while session_members(sid) and time.monotonic() < deadline:
        time.sleep(.05)
    for pid in session_members(sid):
        print(f'OMP session process {pid} outlived its hangup; killing it')
        try:
            os.kill(pid, signal.SIGKILL)
        except ProcessLookupError:
            pass
    wait_for(lambda: not session_members(sid), 'OMP\'s session did not end', timeout=10)


def text_of(message):
    content = message.get('content')
    if isinstance(content, str):
        return content
    return '\n'.join(block.get('text', '') for block in content or [] if isinstance(block, dict))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--omp', default=shutil.which('omp'))
    parser.add_argument('--binary', type=Path, default=tmux_control.BINARY)
    args = parser.parse_args()
    assert args.omp, 'Install OMP or pass --omp /path/to/omp'
    tmux_control.BINARY = args.binary.resolve()
    requests = []

    def reply(request):
        requests.append(request)
        last = request['messages'][-1]
        if last['role'] == 'user' and any(p in text_of(last) for p in (ANSWER_PROMPT, CANCEL_PROMPT)):
            return openai_model.tool_call(f'owned-ask-{len(requests)}', 'ask', {'questions': QUESTIONS})
        return openai_model.text(f'OWNED_QUESTION_REPLY_{len(requests)}')

    with tempfile.TemporaryDirectory(prefix='vt-ac-') as temporary:
        directory = Path(temporary)
        for name in ('agent', 'project', 'state', 'data', 'cache', 'config', 'sessions'):
            (directory / name).mkdir()
        server = openai_model.serve(reply)
        (directory / 'agent/config.yml').write_text(
            'startup:\n  setupWizard: false\n  quiet: true\nmemory:\n  backend: off\n')
        (directory / 'agent/models.yml').write_text(json.dumps({'providers': {'openai': {
            'baseUrl': server.base_url, 'apiKey': 'owned-synthetic-key',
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
        target = 'vendetta-agent-cli'
        command = [args.omp, '--cwd', str(directory / 'project'),
                   '--session-dir', str(directory / 'sessions'), '--no-extensions', '--no-skills',
                   '--no-rules', '--no-lsp', '--no-title', '--tools', 'read,ask', '--thinking', 'off',
                   '--approval-mode', 'write', '--system-prompt', 'Owned loopback fixture.',
                   '-e', omp_extension.path(),
                   '--provider', 'openai', '--model', 'fixture']
        omp = None
        try:
            subprocess.run(tmux + ['new-session', '-d', '-s', target, '-x', '140', '-y', '40'] + command,
                           env=env, check=True)
            omp = int(subprocess.check_output(tmux + ['display-message', '-p', '-t', target, '#{pane_pid}'],
                                              env=env, text=True))
            tmux_control.ensure_tmux_terminal(socket, env)

            def cli(*arguments, code=0, stdin=None):
                done = subprocess.run([str(tmux_control.BINARY), 'agent', *arguments], env=env, input=stdin,
                                      capture_output=True, text=True, timeout=60)
                assert done.returncode == code, (arguments, done.returncode, done.stdout, done.stderr)
                return json.loads(done.stdout) if done.stdout else done.stderr

            def agent_in(*states):
                return next((agent for agent in strangers.mine(cli('list')['agents'],
                                                               lambda agent: agent['provider'] == 'omp')
                             if agent['state'] in states), None)

            def asking():
                agent = agent_in('input')
                if not agent or not agent['question_pending']:
                    return None
                read = cli('question', agent['process_key'])
                return (agent, read) if read['question'] else None

            def screen():
                return subprocess.check_output(tmux + ['capture-pane', '-p', '-S', '-100', '-t', target],
                                               env=env).decode()

            agent = wait_for(lambda: agent_in('idle', 'input'), 'OMP did not become ready')
            key = agent['process_key']
            assert 'id' not in agent, 'A connection handle left its connection'
            idle = cli('question', key)
            assert idle == {'question_pending': False, 'question': None, 'images_supported': True}, idle
            assert 'No live agent' in cli('read', 'vendetta:process:v1/1:x', code=1)
            print('PASS agents are named by their keys; a connection handle never leaves its command')

            assert cli('send', key, stdin=ANSWER_PROMPT + '\n\n')['submitted'] is True
            agent, read = wait_for(asking, 'OMP did not open its native question')
            prompt = requests[-1]['messages'][-1]
            assert any(block.get('text') == ANSWER_PROMPT for block in prompt['content']), \
                ('A prompt from stdin was changed', prompt)
            question = read['question']
            assert [item['id'] for item in question['questions']] == ['choice', 'extras'], question
            assert [o['label'] for o in question['questions'][0]['options']] == ['First', 'Second']
            assert question['questions'][1].get('multi') is True, question
            blocked = cli('send', key, 'must not answer', code=1)
            assert blocked == {'submitted': False, 'rejected': True, 'reason': 'question_pending'}, blocked
            print('PASS question shows the open question; send stays refused, exiting 1')

            good = [{'id': 'choice', 'selected_options': ['Second']},
                    {'id': 'extras', 'selected_options': ['Alpha', 'Gamma'], 'note': 'Owned note'}]
            answered = len(requests)
            stale = 'f' * 32 if question['id'] != 'f' * 32 else 'e' * 32
            for question_id, answers in (
                (stale, good),
                (question['id'], good[:1]),
                (question['id'], [{'id': 'choice', 'selected_options': ['Third']}, good[1]]),
                (question['id'], [{'id': 'choice', 'selected_options': ['First', 'Second']}, good[1]]),
            ):
                refused = cli('answer', key, question_id, json.dumps(answers), code=1)
                assert set(refused) == {'submitted', 'rejected', 'reason'}, (answers, refused)
                assert refused['submitted'] is False and refused['rejected'] is True, (answers, refused)
                assert isinstance(refused['reason'], str) and refused['reason'], (answers, refused)
            assert 'cannot be used with' in cli('answer', key, question['id'], json.dumps(good),
                                                '--cancel', code=2)
            time.sleep(.5)  # sleep-ok: a window in which a refused answer must not reach the model
            assert len(requests) == answered, 'A rejected answer reached the model'
            assert cli('question', key)['question']['id'] == question['id']
            print('PASS stale, partial, unknown-label, and over-selected answers are refused unanswered')

            assert cli('answer', key, question['id'], '-', stdin=json.dumps(good)) == {'submitted': True}
            wait_for(lambda: len(requests) > answered, 'The answer did not continue the turn')
            result = requests[answered]['messages'][-1]
            assert result['role'] == 'tool', result
            assert 'choice: Second' in text_of(result) and \
                'extras: [Alpha, Gamma] (note: Owned note)' in text_of(result), result
            wait_for(lambda: f'OWNED_QUESTION_REPLY_{answered + 1}' in screen(),
                     'OMP did not finish the answered turn')
            assert len(requests) == answered + 1, 'The answer was replayed'
            refused = cli('answer', key, question['id'], json.dumps(good), code=1)
            assert set(refused) == {'submitted', 'rejected', 'reason'}, refused
            assert refused['submitted'] is False and refused['rejected'] is True, refused
            assert isinstance(refused['reason'], str) and refused['reason'], refused
            assert len(requests) == answered + 1, 'A repeated answer reached the model'
            print('PASS answer answers the exact question once; the model gets it')

            agent = wait_for(lambda: agent_in('idle', 'input'), 'OMP did not return to input')
            history = cli('transcript', key)
            assert history['supported'] is True, history
            assert any(m['owner'] and m['text'] == ANSWER_PROMPT for m in history['messages']), history
            assert any(not m['owner'] and m['text'] == f'OWNED_QUESTION_REPLY_{answered + 1}'
                       for m in history['messages']), history
            messages = cli('messages', key)
            assert messages['messages'] == [] and messages['cursor'], messages
            # The conversation names the agent as well as its process does.
            info = cli('info', agent['conversation_key'])
            assert info['supported'] is True and info['model']['id'] == 'fixture', info
            todos = cli('todos', key)
            assert todos == {'supported': True, 'todos': None}, todos
            commands = cli('commands', key)
            assert commands['provider'] == 'omp' and commands['commands'], commands
            progress = cli('progress', key, '--tool-calls')
            assert progress['supported'] is True and progress['cursor'], progress
            terminal = cli('read', key, '--lines', '5', '--check-input')
            assert terminal['input_ready'] is True and terminal['untrusted'] is True, terminal
            waited = cli('wait', key, '--state', 'idle', '--timeout', '1')
            assert waited['agent']['state'] in ('idle', 'input') and 'id' not in waited['agent'], waited
            print('PASS transcript, messages, info, todos, commands, progress, read, and wait')

            red = directory / 'red.png'
            subprocess.run(['magick', '-size', '4x4', 'xc:#ff0000', str(red)], check=True)
            before = len(requests)
            sent = cli('image', key, str(red), '--text', IMAGE_PROMPT)
            assert set(sent.pop('row')) == {'source', 'ts_ms'}, 'It names no row of the message log'
            assert sent == {'submitted': True, 'completed': False}, sent
            wait_for(lambda: len(requests) > before, 'The image did not reach the model')
            content = requests[before]['messages'][-1]['content']
            assert any(block.get('type') == 'image_url' for block in content), content
            assert any(block.get('type') == 'text' and IMAGE_PROMPT in block.get('text', '')
                       for block in content), content
            wait_for(lambda: agent_in('idle', 'input'), 'OMP did not finish the image turn')
            print('PASS image sends an image file with its caption natively')

            before = len(requests)
            assert cli('send', key, CANCEL_PROMPT)['submitted'] is True
            agent, read = wait_for(asking, 'OMP did not open its second question')
            assert read['question']['id'] != question['id'], 'The question identity was reused'
            asked = len(requests)
            assert asked == before + 1, requests[before:]
            assert cli('answer', key, read['question']['id'], '--cancel') == {'submitted': True}
            wait_for(lambda: agent_in('idle', 'input') and not asking(),
                     'OMP did not close the cancelled question')
            time.sleep(1)  # sleep-ok: a window in which the cancelled turn must not continue
            assert len(requests) == asked, 'A cancelled question continued the turn'
            print('PASS answer --cancel dismisses the question natively and ends the turn')
        finally:
            subprocess.run(tmux + ['kill-session', '-t', target], env=env,
                           stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            subprocess.run(tmux + ['kill-server'], env=env,
                           stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            # OMP and the owned worker write into the directory until they exit:
            # both are gone before it is removed.
            if omp is not None:
                wait_session_exited(omp)
            tmux_control.stop_tmux_terminal(env)
            server.shutdown()
            server.server_close()
            server.thread.join(timeout=5)


if __name__ == '__main__':
    main()
