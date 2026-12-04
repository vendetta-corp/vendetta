#!/usr/bin/env python3
"""`vendetta agent answer` answers a real Claude Code's AskUserQuestion.

Uses an owned tmux server, an isolated CLAUDE_CONFIG_DIR with the Mod installed,
a synthetic loopback model, and an owned worker. The model asks two questions,
one choice and one multi-select; the CLI answers them as another agent does:

- An answer naming each choice, with a note and the multi-select's own words
  beside its picks, reaches the model as Claude's own tool result, once.
- The same question answered again is refused as closed; a new question asked
  and dismissed with --cancel ends the turn.
"""
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
import tmux_control  # noqa: E402
from fixtures import anthropic_model, build  # noqa: E402
from fixtures.waiting import wait  # noqa: E402
from fixtures import git_env  # noqa: E402

BINARY = build.BIN / 'vendetta'
KEY = 'sk-ant-api03-' + 'x' * 80
ASK_PROMPT = 'SYNTHETIC ASK TWO QUESTIONS'
CANCEL_PROMPT = 'SYNTHETIC ASK TO CANCEL'
ANSWERED = 'SYNTHETIC ANSWERED DONE'
QUESTIONS = {'questions': [
    {'question': 'Which owned option?', 'header': 'Option', 'multiSelect': False,
     'options': [{'label': 'First', 'description': 'The first'},
                 {'label': 'Second', 'description': 'The second'}]},
    {'question': 'Which owned extras?', 'header': 'Extras', 'multiSelect': True,
     'options': [{'label': 'Alpha', 'description': 'A'}, {'label': 'Beta', 'description': 'B'},
                 {'label': 'Gamma', 'description': 'G'}]},
]}

results = []


def reply(text, request):
    """What the stand-in model says: the newest user message decides."""
    if 'Write a title' in text or 'Write the title' in text:
        return 'Synthetic answer fixture'
    content = next((m for m in reversed(request['messages']) if m['role'] == 'user'), {}).get('content')
    blocks = content if isinstance(content, list) else [{'type': 'text', 'text': content or ''}]
    done = [b for b in blocks if b.get('type') == 'tool_result']
    if done:
        results.append(done[0])
        return ANSWERED
    said = ' '.join(b.get('text', '') for b in blocks if b.get('type') == 'text')
    if ASK_PROMPT in said:
        return anthropic_model.tool('toolu_owned_ask', 'AskUserQuestion', QUESTIONS)
    if CANCEL_PROMPT in said:
        return anthropic_model.tool('toolu_owned_cancel', 'AskUserQuestion', QUESTIONS)
    return 'ok'


def text_of(result):
    content = result.get('content')
    if isinstance(content, list):
        return ' '.join(b.get('text', '') for b in content if isinstance(b, dict))
    return str(content)


def main():
    if not shutil.which('claude'):
        print('SKIP claude is not installed')
        return
    root = Path(tempfile.mkdtemp(prefix='vt-cq-'))
    server = anthropic_model.serve(reply)
    socket = str(root / 'tmux.sock')
    rpc = None
    try:
        config = root / 'claude-config'
        config.mkdir()
        project = root / 'project'
        subprocess.run(['git', 'init', '-q', str(project)], check=True, env=git_env.clean())
        (config / '.claude.json').write_text(json.dumps({
            'hasCompletedOnboarding': True, 'theme': 'dark',
            'projects': {str(project): {'hasTrustDialogAccepted': True}},
            'customApiKeyResponses': {'approved': [KEY[-20:]], 'rejected': []}}))
        worker_config = root / 'config.toml'
        worker_config.write_text('')
        env = {key: value for key, value in os.environ.items()
               if not key.startswith(('CLAUDE', 'ANTHROPIC', 'TMUX'))}
        # Never override HOME; Claude's sessions and the Mod stay in the owned config.
        env.update(CLAUDE_CONFIG_DIR=str(config), ANTHROPIC_API_KEY=KEY,
                   ANTHROPIC_BASE_URL=server.base_url,
                   XDG_STATE_HOME=str(root / 'state'), VENDETTA_CONFIG=str(worker_config),
                   DISABLE_AUTOUPDATER='1', CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC='1',
                   TERM='xterm-256color')
        subprocess.run([str(BINARY.with_name('vendetta-harness-claude')), 'install'],
                       check=True, env=env, capture_output=True)

        def tmux(*args):
            return subprocess.run(['tmux', '-f', '/dev/null', '-S', socket, *args],
                                  capture_output=True, text=True, env=env, timeout=15).stdout

        tmux('new-session', '-d', '-s', 'answer', '-x', '160', '-y', '50', '-c', str(project),
             'claude', '--permission-mode', 'default')
        screen = lambda: tmux('capture-pane', '-p', '-t', 'answer')
        wait(lambda: '❯' in screen(), lambda: f'Claude did not start:\n{screen()}', timeout=60)
        rpc = tmux_control.Worker(socket, env, config=worker_config)

        def cli(*arguments, code=0):
            done = subprocess.run([str(BINARY), 'agent', *arguments], env=env,
                                  capture_output=True, text=True, timeout=60)
            assert done.returncode == code, (arguments, done.returncode, done.stdout, done.stderr)
            return json.loads(done.stdout) if done.stdout else done.stderr

        def claude(*states):
            agent = next((a for a in cli('list')['agents'] if a['provider'] == 'claude'), None)
            return agent if agent and (not states or agent['state'] in states) else None

        def asking():
            agent = claude()
            if not agent or not agent.get('question_pending'):
                return None
            read = cli('question', agent['process_key'])
            return read['question']

        agent = wait(lambda: claude('idle'), lambda: f'Claude never became ready: {claude()}\n{screen()}', timeout=90)
        key = agent['process_key']
        assert cli('send', key, ASK_PROMPT)['submitted'] is True
        question = wait(asking, lambda: f'Claude did not open its question: {claude()}\n{screen()}', timeout=60)
        assert [q['id'] for q in question['questions']] == ['0', '1'], question
        answers = [{'id': '0', 'selected_options': ['Second'], 'note': 'Owned note'},
                   {'id': '1', 'selected_options': ['Alpha', 'Gamma'], 'custom_input': 'Delta'}]
        answered = cli('answer', key, question['id'], json.dumps(answers), )
        assert answered == {'submitted': True}, answered
        wait(lambda: ANSWERED in screen(), lambda: f'The answered turn did not end:\n{screen()}', timeout=60)
        assert len(results) == 1, results
        said = text_of(results[0])
        assert '"Which owned option?"="Second (note: Owned note)"' in said and \
            '"Which owned extras?"="Alpha, Gamma, Delta"' in said, said
        print('PASS an answer with a note and words beside multi-select picks reaches the model once')

        refused = cli('answer', key, question['id'], json.dumps(answers), code=1)
        assert refused == {'submitted': False, 'rejected': True, 'reason': 'closed'}, refused
        wait(lambda: claude('idle'), lambda: f'Claude did not settle idle: {claude()}\n{screen()}')
        assert cli('send', key, CANCEL_PROMPT)['submitted'] is True
        second = wait(lambda: (q := asking()) and q['id'] != question['id'] and q,
                      lambda: f'Claude did not ask again: {claude()}\n{screen()}', timeout=60)
        assert cli('answer', key, second['id'], '--cancel') == {'submitted': True}
        wait(lambda: claude('idle'), lambda: f'The cancelled turn did not end: {claude()}\n{screen()}')
        assert len(results) == 1, results
        print('PASS an answered question is refused as closed; --cancel dismisses the next one')
    finally:
        if rpc is not None:
            rpc.close()
        subprocess.run(['tmux', '-S', socket, 'kill-server'], capture_output=True)
        server.shutdown()
        shutil.rmtree(root, ignore_errors=True)


if __name__ == '__main__':
    try:
        main()
    except AssertionError as error:
        print(f'FAIL {error}', file=sys.stderr)
        sys.exit(1)
