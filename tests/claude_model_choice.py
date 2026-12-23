#!/usr/bin/env python3
"""A running Claude Code agent moves to another model and effort through set_agent_choice.

Uses an owned tmux server and worker, an isolated CLAUDE_CONFIG_DIR with the Mod
installed, and a synthetic loopback model. Launched by Vendetta on opus at high
effort, the idle agent moves to sonnet at low: its agent_info shows the new pair
before any response, and the launch a restore repeats names them instead. While a
turn runs, a change waits for the turn and never interrupts it; then it shows.
A level Claude does not take is refused before anything is sent.
Once a reply warmed the prompt cache, Claude asks in its terminal before a model
switch; the one the owner picked through Vendetta goes through without that
dialog. A dialog the Mod cannot settle (here a settings hook that asks before
haiku) is told as such, and the agent takes input again once it is answered
in the terminal. So it is while a background subagent works, over which Claude
reads busy; a slow switch that asks nothing there reads as running, and what is
sent meanwhile goes once it is over.
"""
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import threading
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
import tmux_control  # noqa: E402
from fixtures import anthropic_model, build  # noqa: E402
from fixtures import tmux_end  # noqa: E402
from fixtures.waiting import wait  # noqa: E402
from fixtures import git_env  # noqa: E402

BINARY = build.BIN / 'vendetta'
KEY = 'sk-ant-api03-' + 'x' * 80
HELD = 'SYNTHETIC HELD TURN about the owned fixture'
REPLY = 'SYNTHETIC HELD REPLY'
FIRST = 'SYNTHETIC FIRST TURN'
SPAWN = 'SYNTHETIC SPAWN A SUBAGENT'
TASK = 'SYNTHETIC SUBAGENT TASK'
LAUNCHED = 'SYNTHETIC LAUNCHED'
release = threading.Event()
first = threading.Event()
reported = threading.Event()
prompts = []


def asked(prompt):
    """The model Claude sent the prompt to, or None while it has not."""
    return next((model for text, model in prompts if prompt in text), None)


def reply(text, request):
    if request.get('stream'):
        prompts.append((text, request['model']))
    if HELD in text and 'Write a title' not in text:
        release.wait(60)
        return REPLY
    if FIRST in text and 'Write a title' not in text:
        first.wait(60)
        return 'ok'
    if not request.get('stream'):
        return 'ok'
    if TASK in text and SPAWN not in text:
        reported.wait(100)
        return 'SYNTHETIC REPORT'
    if SPAWN in text:
        if 'toolu_owned_spawn' in text:
            return LAUNCHED
        names = {tool.get('name') for tool in request.get('tools', [])}
        return anthropic_model.tool('toolu_owned_spawn', 'Agent' if 'Agent' in names else 'Task', {
            'description': 'Owned', 'prompt': TASK, 'subagent_type': 'general-purpose', 'run_in_background': True})
    return 'ok'


def beside(root, call, tmux, slow):
    """The same switches in an agent whose background subagent works on."""
    project = root / 'beside'
    # Started here in the default mode: auto mode's check of a subagent needs Claude's own server.
    target = tmux('new-window', '-d', '-P', '-F', '#{pane_id}', '-t', 'fixtures:', '-c', str(project),
                  'claude', '--permission-mode', 'default', '--model', 'claude-sonnet-5-6').strip()
    screen = lambda: tmux('capture-pane', '-p', '-t', target)

    def agent(*states):
        return next((a for a in call('list_agents')['agents']
                     if a['provider'] == 'claude' and a['cwd'] == str(project) and a['state'] in states), None)

    ready = wait(lambda: agent('idle'), lambda: f'The second Claude never became ready:\n{screen()}', timeout=90)
    key = {'id': ready['id']}
    sent = call('send_message', {**key, 'text': SPAWN})
    assert sent.get('submitted') is True, sent
    wait(lambda: LAUNCHED in screen() and 'background agent' in screen(),
         lambda: f'No background subagent works:\n{screen()}', timeout=30)

    slow.touch()
    # Past the 4.5 s a command may take: under way, never said to be done.
    under_way = call('set_agent_choice', {**key, 'model': 'opus'}, timeout=30)
    assert under_way.get('switching') is True and under_way['changed'] is False, f'{under_way}\n{screen()}'
    later = call('send_message', {**key, 'text': 'SYNTHETIC AFTER THE SWITCH'})
    assert later.get('submitted') is True and later.get('delivery') == 'waiting', later
    until = time.monotonic() + 5
    while time.monotonic() < until:
        now = agent('input', 'approval')
        assert now is None, f'A switch that asks nothing read as asking: {now["state"]}\n{screen()}'
        time.sleep(0.2)
    assert asked('SYNTHETIC AFTER THE SWITCH') is None, 'The message did not wait for the switch'
    slow.unlink()
    # The fixture's replies all name one model: what Claude asked for tells the switch.
    model = wait(lambda: asked('SYNTHETIC AFTER THE SWITCH'),
                 lambda: f'The message sent during the switch never went:\n{screen()}', timeout=30)
    assert 'opus' in model, f'{model}\n{screen()}'
    print('PASS beside a background subagent a slow switch that asks nothing reads running, and what waited goes after it')

    wait(lambda: screen().count(LAUNCHED) == 2, lambda: f'The message was not answered:\n{screen()}', timeout=30)
    refused = call('set_agent_choice', {**key, 'model': 'haiku'}, timeout=30)
    assert refused.get('rejected') is True and refused['reason'] == 'terminal_prompt', f'{refused}\n{screen()}'
    assert 'The fixture asks before haiku' in screen(), screen()
    wait(lambda: agent('input'), lambda: f'The dialog beside a subagent was not told:\n{screen()}', timeout=10)
    dialog = call('read_agent_dialog', key)['dialog']
    assert dialog and dialog['header'] == '/model' and 'The fixture asks before haiku' in dialog['question'], dialog
    held = call('send_message', {**key, 'text': 'while the dialog is open'})
    assert held.get('rejected') is True and held.get('reason') == 'terminal_prompt', held
    tmux('send-keys', '-t', target, 'Enter')
    wait(lambda: call('send_message', {**key, 'text': 'SYNTHETIC AFTER THE DIALOG'}).get('submitted'),
         lambda: f'Input did not open again:\n{screen()}', timeout=30)
    model = wait(lambda: asked('SYNTHETIC AFTER THE DIALOG'),
                 lambda: f'The message after the dialog never went:\n{screen()}', timeout=30)
    assert 'haiku' in model, f'{model}\n{screen()}'
    print('PASS beside a background subagent a dialog the command opened is told, holds input, and frees it once answered')


def main():
    if not shutil.which('claude'):
        print('SKIP claude is not installed')
        return
    root = Path(tempfile.mkdtemp(prefix='vt-cc-'))
    server = anthropic_model.serve(reply)
    socket = str(root / 'tmux.sock')
    rpc = None
    try:
        config = root / 'claude-config'
        config.mkdir()
        (config / '.claude.json').write_text(json.dumps({
            'hasCompletedOnboarding': True, 'theme': 'dark',
            'projects': {str(root / 'beside'): {'hasTrustDialogAccepted': True}},
            'customApiKeyResponses': {'approved': [KEY[-20:]], 'rejected': []}}))
        project = root / 'project'
        for path in (project, root / 'beside'):
            subprocess.run(['git', 'init', '-q', str(path)], check=True, env=git_env.clean())
        (root / 'config.toml').write_text('')
        # A settings hook that asks the person before any switch to haiku, and
        # holds one to opus or opusplan, silent, while the file is there, refusing it then if told to.
        ask = root / 'ask-haiku.py'
        slow = root / 'slow-opus'
        refuse = root / 'refuse-haiku'
        deny = root / 'deny-opus'
        ask.write_text('import json, os, sys, time\n'
                       'model = json.load(sys.stdin).get("requested_model")\n'
                       f'while model in ("opus", "opusplan") and os.path.exists({str(slow)!r}):\n'
                       '    time.sleep(0.1)\n'
                       f'if model in ("opus", "opusplan") and os.path.exists({str(deny)!r}):\n'
                       '    print(json.dumps({"hookSpecificOutput": {"hookEventName": "PreModelSwitch",'
                       ' "permissionDecision": "deny", "permissionDecisionReason": "The fixture refuses opus"}}))\n'
                       f'if model == "haiku" and os.path.exists({str(refuse)!r}):\n'
                       # Its text tells one refusal from an earlier one still on screen.
                       f'    why = "The fixture refuses haiku " + open({str(refuse)!r}).read()\n'
                       '    print(json.dumps({"hookSpecificOutput": {"hookEventName": "PreModelSwitch",'
                       ' "permissionDecision": "deny", "permissionDecisionReason": why}}))\n'
                       'elif model == "haiku":\n'
                       '    print(json.dumps({"hookSpecificOutput": {"hookEventName": "PreModelSwitch",'
                       ' "permissionDecision": "ask", "permissionDecisionReason": "The fixture asks before haiku"}}))\n')
        (config / 'settings.json').write_text(json.dumps({'permissions': {'allow': ['Agent', 'Task']}, 'hooks': {'PreModelSwitch': [
            {'hooks': [{'type': 'command', 'command': f'{sys.executable} {ask}'}]}]}}))
        state = root / 'state'
        env = {key: value for key, value in os.environ.items()
               if not key.startswith(('CLAUDE', 'ANTHROPIC', 'TMUX'))}
        # Never override HOME; Claude's sessions and the Mod stay in the owned config.
        env.update(CLAUDE_CONFIG_DIR=str(config), ANTHROPIC_API_KEY=KEY,
                   ANTHROPIC_BASE_URL=server.base_url,
                   XDG_STATE_HOME=str(state), XDG_CONFIG_HOME=str(root / 'xdg'),
                   VENDETTA_CONFIG=str(root / 'config.toml'),
                   DISABLE_AUTOUPDATER='1', CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC='1')
        subprocess.run([str(BINARY.with_name('vendetta-harness-claude')), 'install'], check=True, env=env, capture_output=True)

        def tmux(*args):
            return subprocess.run(['tmux', '-f', '/dev/null', '-S', socket, *args],
                                  capture_output=True, text=True, env=env).stdout

        tmux('new-session', '-d', '-s', 'fixtures', '-x', '160', '-y', '40')
        rpc = tmux_control.Worker(socket, env)
        call = rpc.call
        receipt = call('create_agent', {'provider': 'claude', 'cwd': str(project), 'project': 'choice',
                                        'model': 'opus', 'effort': 'high'}, timeout=120)
        screen = lambda: tmux('capture-pane', '-p', '-t', receipt['target'])

        def agent(state='idle'):
            return next((a for a in call('list_agents')['agents']
                         if a['provider'] == 'claude' and a['state'] == state), None)

        found = wait(agent, f'Claude never became ready for Vendetta:\n{screen()}', timeout=90)
        harnesses = {h['id']: h for h in call('harnesses')['harnesses']}
        assert 'changes_model_live' in harnesses['claude']['capabilities'], harnesses
        assert 'changes_model_live' not in harnesses['codex']['capabilities'], harnesses

        def shown():
            model = call('agent_info', {'id': found['id']})['model'] or {}
            return model.get('name'), model.get('effort')

        def pair():
            # The family alone: its alias moves to each new version.
            name, effort = shown()
            return (name or '').split(' ')[0], effort

        def launches():
            # What a resume repeats, and what it started with where none is kept.
            return [saved.get('own') or saved['command'] for saved in
                    (json.loads(path.read_text()) for path in state.rglob('conversation-launches/process-*.json'))]

        assert any('--model=opus' in c and '--effort=high' in c for c in launches()), launches()
        # Queued with no switch before it, then refused: the launch's own model is saved again.
        refuse.write_text('first')
        sent = call('send_message', {'id': found['id'], 'text': FIRST})
        assert sent.get('submitted') is True, sent
        running = wait(lambda: agent('running'), f'The first turn did not start:\n{screen()}', timeout=30)
        queued = call('set_agent_choice', {'id': running['id'], 'model': 'haiku'})
        assert queued['changed'] is True and queued['queued'] is True and queued['saved'] is True, queued
        assert any('--model=haiku' in c for c in launches()), launches()
        first.set()
        wait(lambda: 'The fixture refuses haiku first' in screen(), lambda: f'The queued switch was not refused:\n{screen()}', timeout=30)
        wait(lambda: any('--model=opus' in c and '--effort=high' in c for c in launches()),
             lambda: f'The refused switch stayed saved: {launches()}')
        refuse.unlink()
        found = wait(agent, f'The first turn did not end:\n{screen()}', timeout=30)
        print('PASS a switch queued behind a turn is saved, and given back once it was refused')

        # The one it was launched on is no refusal, with no switch before to tell of.
        same = call('set_agent_choice', {'id': found['id'], 'model': 'opus'}, timeout=30)
        assert same['changed'] is True and same['saved'] is True, f'{same}\n{screen()}'
        changed = call('set_agent_choice', {'id': found['id'], 'model': 'sonnet', 'effort': 'low'})
        assert changed['changed'] is True and changed['queued'] is False and changed['saved'] is True, changed
        wait(lambda: pair() == ('Sonnet', 'low'), lambda: f'The new pair did not show: {shown()}\n{screen()}')
        commands = launches()
        assert any('--model=sonnet' in c and '--effort=low' in c and '--model=opus' not in c
                   and '--effort=high' not in c for c in commands), commands
        print('PASS an idle agent moves to another model and effort, shown at once and kept for restores')

        # Refused at once: told as such, its effort not sent, and nothing saved.
        refuse.write_text('at once')
        refused = call('set_agent_choice', {'id': found['id'], 'model': 'haiku', 'effort': 'high'}, timeout=30)
        assert refused.get('rejected') is True and refused['reason'] == 'refused' and refused['changed'] is False, refused
        assert 'The fixture refuses haiku at once' in screen() and pair() == ('Sonnet', 'low'), f'{shown()}\n{screen()}'
        assert not any('--model=haiku' in c or '--effort=high' in c for c in launches()), launches()
        refuse.unlink()
        # The one it runs on already is no refusal.
        again = call('set_agent_choice', {'id': found['id'], 'model': 'sonnet'}, timeout=30)
        assert again['changed'] is True and again['saved'] is True, f'{again}\n{screen()}'
        print('PASS a switch refused at once is told as refused and never saved')

        # Slower than the worker waits: saved once Claude runs on it, never when it was refused.
        # A second one sent meanwhile and refused leaves the first's.
        refuse.write_text('after opus')
        for denied in (True, False):
            slow.touch()
            if denied:
                deny.touch()
            under_way = call('set_agent_choice', {'id': found['id'], 'model': 'opus'}, timeout=30)
            assert under_way.get('switching') is True and under_way['changed'] is under_way['saved'] is False, under_way
            assert not any('--model=opus' in c for c in launches()), launches()
            if not denied:
                second = call('set_agent_choice', {'id': found['id'], 'model': 'haiku'}, timeout=30)
                assert second.get('switching') is True and second['changed'] is False, second
            slow.unlink()
            if denied:
                wait(lambda: 'The fixture refuses opus' in screen(), lambda: f'The switch was not refused:\n{screen()}')
                deny.unlink()
                # The next choice is sent once the refused one is over.
                wait(lambda: call('send_message', {'id': found['id'], 'text': 'SYNTHETIC AFTER THE REFUSAL'}).get('delivery') == 'read',
                     lambda: f'The refused switch never ended:\n{screen()}')
                wait(lambda: call('list_agents') and next(a for a in call('list_agents')['agents'] if a['id'] == found['id'])['state'] == 'idle',
                     lambda: f'The turn never ended:\n{screen()}')
                assert not any('--model=opus' in c for c in launches()), launches()
        wait(lambda: any('--model=opus' in c and '--effort=low' in c for c in launches()),
             lambda: f'The slow switch was never saved: {launches()}\n{screen()}')
        wait(lambda: 'The fixture refuses haiku after opus' in screen(), lambda: f'The second switch was not refused:\n{screen()}')
        refuse.unlink()
        assert any('--model=opus' in c for c in launches()) and not any('--model=haiku' in c for c in launches()), launches()
        back = call('set_agent_choice', {'id': found['id'], 'model': 'sonnet', 'effort': 'low'})
        assert back['changed'] is True and any('--model=sonnet' in c for c in launches()), back
        wait(lambda: pair() == ('Sonnet', 'low'), lambda: f'It did not move back: {shown()}\n{screen()}')
        print('PASS a switch slower than the worker waits is saved once it took, whatever was refused after it, and not when it was refused')

        # Claude runs opusplan on Sonnet's id: the same model before and after, taken or refused.
        for denied in (True, False):
            slow.touch()
            if denied:
                deny.touch()
            under_way = call('set_agent_choice', {'id': found['id'], 'model': 'opusplan'}, timeout=30)
            assert under_way.get('switching') is True and under_way['saved'] is False, under_way
            slow.unlink()
            text = f'SYNTHETIC AFTER OPUSPLAN {denied}'
            wait(lambda: call('send_message', {'id': found['id'], 'text': text}).get('delivery') == 'read',
                 lambda: f'The switch to opusplan never ended:\n{screen()}')
            assert 'sonnet' in wait(lambda: asked(text), lambda: f'The message never went:\n{screen()}'), prompts
            wait(lambda: call('list_agents') and next(a for a in call('list_agents')['agents'] if a['id'] == found['id'])['state'] == 'idle',
                 lambda: f'The turn never ended:\n{screen()}')
            if denied:
                deny.unlink()
                assert not any('--model=opusplan' in c for c in launches()), launches()
        wait(lambda: any('--model=opusplan' in c for c in launches()),
             lambda: f'The slow switch to opusplan was never saved: {launches()}\n{screen()}')
        back = call('set_agent_choice', {'id': found['id'], 'model': 'sonnet', 'effort': 'low'})
        assert back['changed'] is True and not any('--model=opusplan' in c for c in launches()), back
        wait(lambda: pair() == ('Sonnet', 'low'), lambda: f'It did not move back: {shown()}\n{screen()}')
        print('PASS a slow switch between two names of one model is saved once it took, and not when it was refused')

        refused = call('set_agent_choice', {'id': found['id'], 'effort': 'off'}, error=True)
        assert 'effort is one of' in refused, refused
        assert pair() == ('Sonnet', 'low'), shown()
        print('PASS a level the provider does not take is refused, changing nothing')

        sent = call('send_message', {'id': found['id'], 'text': HELD})
        assert sent.get('submitted') is True, sent
        running = wait(lambda: agent('running'), f'The turn did not start:\n{screen()}', timeout=30)
        # Behind the turn, one switch that takes and one refused: each is saved
        # at once, and what took stays.
        refuse.write_text('mid-turn')
        for model in ('opusplan', 'haiku'):
            changed = call('set_agent_choice', {'id': running['id'], 'model': model})
            assert changed['changed'] is True and changed['queued'] is True and changed['saved'] is True, changed
            assert any(f'--model={model}' in c for c in launches()), launches()
        changed = call('set_agent_choice', {'id': running['id'], 'effort': 'max'})
        assert changed['changed'] is True and changed['queued'] is True, changed
        assert agent('running') is not None, f'The change interrupted the turn:\n{screen()}'
        assert shown()[1] == 'low', shown()
        release.set()
        wait(lambda: REPLY in screen(), f'The turn did not finish:\n{screen()}', timeout=60)
        wait(lambda: shown()[1] == 'max', lambda: f'The queued effort never applied: {shown()}\n{screen()}', timeout=30)
        wait(lambda: any('--model=opusplan' in c for c in launches()),
             lambda: f'The refused switch stayed saved: {launches()}\n{screen()}')
        assert not any('--model=haiku' in c for c in launches()), launches()
        refuse.unlink()
        print('PASS a change sent mid-turn waits for the turn, then shows, and is saved unless it was refused')

        # The reply warmed the cache: Claude would ask before re-reading it.
        idle = wait(agent, f'The agent did not settle idle:\n{screen()}', timeout=30)
        changed = call('set_agent_choice', {'id': idle['id'], 'model': 'opus'})
        assert changed['changed'] is True and changed['queued'] is False, f'{changed}\n{screen()}'
        wait(lambda: pair()[0] == 'Opus', lambda: f'The switch did not show: {shown()}\n{screen()}')
        assert 'Switch model?' not in screen(), screen()
        print('PASS a switch the owner picked goes through without Claude asking again in the terminal')

        refused = call('set_agent_choice', {'id': idle['id'], 'model': 'haiku'})
        assert refused.get('rejected') is True and refused['reason'] == 'terminal_prompt', refused
        assert 'terminal' in refused['message'], refused
        wait(lambda: 'The fixture asks before haiku' in screen(), f'No dialog in the terminal:\n{screen()}')
        # The apps are told of it: the session waits on the person, the dialog named.
        waiting = wait(lambda: agent('input'), f'The session did not read input:\n{screen()}', timeout=30)
        dialog = call('read_agent_dialog', {'id': waiting['id']})['dialog']
        assert dialog and dialog['header'] == '/model' and len(dialog['id']) == 32, dialog
        sent = call('send_message', {'id': idle['id'], 'text': 'while the dialog is open'})
        assert sent.get('rejected') is True and sent.get('reason') == 'terminal_prompt', sent
        again = call('set_agent_choice', {'id': idle['id'], 'model': 'sonnet'})
        assert again.get('rejected') is True and again['reason'] == 'terminal_prompt', again
        print('PASS a dialog the Mod cannot settle is told as one, named to the apps, and holds input until answered')

        tmux('send-keys', '-t', receipt['target'], 'Enter')
        wait(lambda: pair()[0] == 'Haiku', lambda: f'The answered switch did not show: {shown()}\n{screen()}')
        def takes():
            receipt = call('send_message', {'id': idle['id'], 'text': 'after the dialog'})
            return receipt if receipt.get('submitted') else None
        wait(takes, f'Input did not open again:\n{screen()}', timeout=30)
        assert call('read_agent_dialog', {'id': idle['id']})['dialog'] is None
        print('PASS once answered in the terminal the switch applies and the agent takes input again')

        beside(root, call, tmux, slow)
    finally:
        release.set()
        first.set()
        reported.set()
        if rpc is not None:
            rpc.close()
        tmux_end.kill_server(['tmux', '-S', socket])
        server.shutdown()
        # The worker's tool store is read-only.
        subprocess.run(['chmod', '-R', 'u+w', str(root)], check=False)
        shutil.rmtree(root, ignore_errors=True)


if __name__ == '__main__':
    try:
        main()
    except AssertionError as error:
        print(f'FAIL {error}', file=sys.stderr)
        sys.exit(1)
