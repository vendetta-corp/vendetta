#!/usr/bin/env python3
"""Real Claude Code takes what the admin shares, and reloads for it in place.

The setup of tests/shared_tools.py (georgi the admin, ana a person, on the peer
seam, fixture skills and a stand-in stdio MCP server), with real Claude
sessions in ana's owned tmux: an isolated CLAUDE_CONFIG_DIR with the Mod
installed, `CLAUDE_CODE_PLUGIN_DIRS` at her shared plugin, and a synthetic
loopback model. A Claude session of georgi's own stands for someone the share
is not for.

Checks: ana's session lists the shared skill and calls nothing it was not
given; an edited skill reaches her idle session through a plain plugin reload,
the same process; once a server is shared, the admin's reload has her idle
session load it in place (same process, same conversation, never a resent
prompt) and her chat a one-line note, while a session mid-turn reads
`reload_pending` and reloads only once its turn ends; a session of hers with no
Mod is told once, in its chat, to restart for the new tools, and never again;
and georgi's session is never reloaded.

Usage: tests/claude_shared.py
"""
import contextlib
import http.server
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
import owned_worker  # noqa: E402
from shared_tools import BINARY, PROXY, STAND_IN, skill, wait  # noqa: E402

KEY = 'sk-ant-api03-' + 'x' * 80
HOLD = 'SYNTHETIC HOLD THIS TURN'
requests = []
release = threading.Event()
held = []


def event(name, data):
    return f'event: {name}\ndata: {json.dumps(data)}\n\n'.encode()


def text_of(request):
    return json.dumps(request.get('messages', []))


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
        self.reply('application/json', b'{"data":[]}')

    def do_POST(self):
        body = self.rfile.read(int(self.headers['content-length']))
        if 'count_tokens' in self.path:
            return self.reply('application/json', b'{"input_tokens":1}')
        request = json.loads(body)
        requests.append(request)
        # Only the session's own turn is held, once, never a title request beside it.
        if HOLD in json.dumps(request.get('messages', [])) and request.get('tools') and not held:
            held.append(True)
            release.wait(120)
        answer = f'SYNTHETIC-REPLY-{len(requests)}'
        message = {'id': f'msg_{len(requests)}', 'type': 'message', 'role': 'assistant',
                   'model': 'claude-sonnet-4-5', 'stop_sequence': None,
                   'usage': {'input_tokens': 1, 'output_tokens': 1}}
        if not request.get('stream'):
            return self.reply('application/json', json.dumps({
                **message, 'content': [{'type': 'text', 'text': answer}], 'stop_reason': 'end_turn'}).encode())
        self.reply('text/event-stream', b''.join([
            event('message_start', {'type': 'message_start', 'message': {**message, 'content': [],
                                                                         'stop_reason': None}}),
            event('content_block_start', {'type': 'content_block_start', 'index': 0,
                                          'content_block': {'type': 'text', 'text': ''}}),
            event('content_block_delta', {'type': 'content_block_delta', 'index': 0,
                                          'delta': {'type': 'text_delta', 'text': answer}}),
            event('content_block_stop', {'type': 'content_block_stop', 'index': 0}),
            event('message_delta', {'type': 'message_delta', 'delta': {'stop_reason': 'end_turn',
                                                                       'stop_sequence': None},
                                    'usage': {'output_tokens': 1}}),
            event('message_stop', {'type': 'message_stop'}),
        ]))


def main():
    claude = shutil.which('claude')
    if not claude:
        print('SKIP claude is not installed')
        return
    for binary in (BINARY, PROXY):
        assert binary.is_file(), f'Build the release binaries first: {binary}'
    scratch = Path(tempfile.mkdtemp(prefix='mxcs-'))
    model = http.server.ThreadingHTTPServer(('127.0.0.1', 0), Model)
    threading.Thread(target=model.serve_forever, daemon=True).start()
    people = ('georgi', 'ana')
    seam = [{'name': person, 'display_name': person.capitalize(), 'admin': person == 'georgi',
             'socket': f'muxscope-test-cshare-{os.getpid()}-{person}'} for person in people]
    targets_root = scratch / 'targets'
    targets_root.mkdir(mode=0o700)
    admin = scratch / 'admin'
    skills = admin / 'claude/skills'
    skills.mkdir(parents=True)
    skill(skills, 'notes', 'NOTES-DESCRIPTION-ONE')
    tools = admin / 'tools.json'
    tools.write_text(json.dumps(['ping']))
    claude_json = admin / 'claude.json'
    claude_json.write_text(json.dumps({'mcpServers': {'stand': {
        'command': sys.executable, 'args': [str(STAND_IN), 'stdio', str(tools)]}}}))
    ana_plugin = targets_root / 'ana/host/shared/plugin'
    envs, tmux, configs = {}, {}, {}
    for person in people:
        env = {key: value for key, value in os.environ.items()
               if key not in ('TMUX', 'TMUX_PANE', 'MUXSCOPE_CONTROL_SOCKET', 'MUXSCOPE_CONFIG')
               and not key.startswith(('CLAUDE', 'ANTHROPIC'))}
        home = scratch / person[0]
        config_dir = home / 'claude'
        config_dir.mkdir(parents=True)
        env.update(XDG_STATE_HOME=str(home / 'state'), XDG_CONFIG_HOME=str(home / 'config'),
                   XDG_RUNTIME_DIR=str(home / 'run'), CLAUDE_CONFIG_DIR=str(config_dir),
                   MUXSCOPE_CLAUDE_ROOT_TEST=str(targets_root),
                   MUXSCOPE_PEER_TEST=json.dumps({'me': person, 'people': seam}),
                   ANTHROPIC_API_KEY=KEY, ANTHROPIC_BASE_URL=f'http://127.0.0.1:{model.server_address[1]}',
                   DISABLE_AUTOUPDATER='1', CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC='1',
                   ENABLE_TOOL_SEARCH='false')
        if person == 'ana':
            env['CLAUDE_CODE_PLUGIN_DIRS'] = str(ana_plugin)
        (home / 'run').mkdir(mode=0o700)
        (home / 'state/muxscope').mkdir(parents=True, mode=0o700)
        (home / 'state').chmod(0o700)
        envs[person], tmux[person] = env, home / 'run/tmux.sock'
        configs[person] = scratch / f'{person}.toml'
        env['MUXSCOPE_CONFIG'] = str(configs[person])
        subprocess.run([str(BINARY), 'install-claude'], check=True, env=env, capture_output=True)
        (config_dir / 'settings.json').write_text(json.dumps({'permissions': {
            'allow': ['mcp__plugin_shared_stand']}}))
        projects = json.loads((config_dir / '.claude.json').read_text()) \
            if (config_dir / '.claude.json').exists() else {}
        projects.update({'hasCompletedOnboarding': True, 'theme': 'dark',
                         'customApiKeyResponses': {'approved': [KEY[-20:]], 'rejected': []}})
        projects.setdefault('projects', {})[str(scratch)] = {'hasTrustDialogAccepted': True}
        (config_dir / '.claude.json').write_text(json.dumps(projects))
        if person == 'ana':
            # The same Claude without the Mod: nothing can reload it in place.
            plain = home / 'claude-plain'
            plain.mkdir()
            shutil.copy(config_dir / 'settings.json', plain / 'settings.json')
            (plain / '.claude.json').write_text(json.dumps(projects))
            ana_plain = plain
    configs['georgi'].write_text(owned_worker.tmux_table(tmux['georgi']) + f'''
[plugins.claude-proxy]
credentials = "{scratch / 'no-credentials.json'}"
claude = "/bin/false"
upstream = "http://127.0.0.1:9"

[plugins.claude-proxy.share]
claude_dir = "{admin / 'claude'}"
agents_dir = "{admin / 'agents'}"
claude_json = "{claude_json}"
''')
    configs['ana'].write_text(owned_worker.tmux_table(tmux['ana']))
    stack = contextlib.ExitStack()

    def tmux_of(person, *args):
        return subprocess.run(['tmux', '-f', '/dev/null', '-S', str(tmux[person]), *args],
                              capture_output=True, text=True, env=envs[person]).stdout

    try:
        for person in people:
            tmux_of(person, 'new-session', '-d', '-s', 'base', '-x', '160', '-y', '45', '-c', str(scratch),
                    'sleep 100000')
            stack.enter_context(owned_worker.worker(BINARY, tmux[person], configs[person], envs[person],
                                                    scratch / f'{person}.log'))
        georgi = owned_worker.Control(envs['georgi'], 'claude-shared-test')
        ana = owned_worker.Control(envs['ana'], 'claude-shared-test')
        wait(lambda: any(s['name'] == 'notes' for s in georgi.call('share_items')['skills']),
             'no inventory from the plugin', timeout=60)
        georgi.call('instance_share_item', {'name': 'ana', 'item': 'skill:notes', 'on': True})
        wait(lambda: (ana_plugin / 'skills/notes/SKILL.md').exists(), 'ana never got notes')

        def start(person, name, command='claude'):
            tmux_of(person, 'new-session', '-d', '-s', name, '-x', '160', '-y', '45', '-c', str(scratch), command)
            screen = lambda: tmux_of(person, 'capture-pane', '-p', '-t', name)
            wait(lambda: '❯' in screen(), lambda: f'{name} did not start:\n{screen()}', timeout=60)
            return screen

        def agents(control):
            return [agent for agent in control.call('list_agents')['agents'] if agent['provider'] == 'claude']

        def ready(control, pid):
            return next((agent for agent in agents(control)
                         if agent['pid'] == pid and agent['state'] in ('idle', 'input')), None)

        def prompt(name, text, want):
            """Types `text` in the owned pane, as Claude lists skills only for a
            typed prompt; the turn's request that has `want`, or none."""
            seen = len(requests)
            tmux_of('ana', 'send-keys', '-t', name, '-l', text)
            time.sleep(.5)
            tmux_of('ana', 'send-keys', '-t', name, 'Enter')
            wait(lambda: any(text in text_of(r) for r in requests[seen:]),
                 f'the model never got {text!r}', timeout=60)
            time.sleep(3)
            return next((r for r in requests[seen:] if text in text_of(r) and want in json.dumps(r)), None)

        start('ana', 'one')
        first = wait(lambda: agents(ana) and agents(ana)[0], 'ana\'s first session is not listed', timeout=60)
        pid_one = first['pid']
        wait(lambda: ready(ana, pid_one), 'ana\'s first session never took input', timeout=60)
        start('georgi', 'own')
        own = wait(lambda: agents(georgi) and agents(georgi)[0], 'georgi\'s session is not listed', timeout=60)
        own_helper = lambda: sorted(p.name for p in (scratch / 'g/state/muxscope').glob(
            f'claude-native-{own["pid"]}-*.json'))
        wait(own_helper, 'georgi\'s Mod never registered', timeout=60)
        own_before = own_helper()
        request = prompt('one', 'FIRST PROMPT', 'NOTES-DESCRIPTION-ONE')
        assert request and 'shared:notes' in json.dumps(request), 'ana\'s session does not list the shared skill'
        print('PASS ana\'s session lists the skill the admin shares with her')

        skill(skills, 'notes', 'NOTES-DESCRIPTION-TWO')
        wait(lambda: 'TWO' in (ana_plugin / 'skills/notes/SKILL.md').read_text(), 'the edit never reached ana')
        time.sleep(12)
        wait(lambda: ready(ana, pid_one), 'ana\'s session did not settle', timeout=60)
        request = prompt('one', 'SECOND PROMPT', 'NOTES-DESCRIPTION-TWO')
        assert request, 'the edited skill did not reach her session'
        print('PASS an edited skill reaches ana\'s idle session by a plain plugin reload, the same process')

        # A new skill shared with her running session.
        helper_one = lambda: sorted(p.name for p in (scratch / 'a/state/muxscope').glob(
            f'claude-native-{pid_one}-*.json'))
        before_probe = helper_one()
        skill(skills, 'probe', 'PROBE-DESCRIPTION-NEW')
        wait(lambda: any(s['name'] == 'probe' for s in georgi.call('share_items')['skills']),
             'the new skill never reached the picker', timeout=30)
        georgi.call('instance_share_item', {'name': 'ana', 'item': 'skill:probe', 'on': True})
        wait(lambda: (ana_plugin / 'skills/probe/SKILL.md').exists(), 'ana never got probe')
        wait(lambda: helper_one() != before_probe, 'her session never reloaded for the new skill', timeout=60)
        wait(lambda: ready(ana, pid_one), 'ana\'s session did not settle', timeout=60)
        changed = 'The skills shared with this session changed'

        def via_mod(text):
            seen = len(requests)
            receipt = ana.call('send_message', {'id': ready(ana, pid_one)['id'], 'text': text})
            assert receipt.get('submitted') is True, receipt
            wait(lambda: any(text in text_of(r) for r in requests[seen:]), f'{text} never ran', timeout=60)
            time.sleep(3)
            wait(lambda: ready(ana, pid_one), 'ana\'s session did not settle', timeout=60)
            return next(r for r in requests[seen:] if text in text_of(r))

        request = via_mod('PROBE VIA MOD')
        assert 'shared:probe: PROBE-DESCRIPTION-NEW' in text_of(request), 'a Muxscope prompt never told of the new skill'
        assert 'shared:notes' not in text_of(request).split(changed)[1].split('system-reminder')[0], \
            'a skill Claude listed with a typed prompt was told again'
        assert text_of(request).index(changed) < text_of(request).index('PROBE VIA MOD'), 'told after the prompt'
        request = via_mod('PROBE AGAIN')
        assert text_of(request).count(changed) == 1, 'the new skill was told twice'
        georgi.call('instance_share_item', {'name': 'ana', 'item': 'skill:probe', 'on': False})
        before_probe = helper_one()
        wait(lambda: not (ana_plugin / 'skills/probe').exists(), 'probe stayed with ana')
        wait(lambda: helper_one() != before_probe, 'her session never reloaded for the removed skill', timeout=60)
        wait(lambda: ready(ana, pid_one), 'ana\'s session did not settle', timeout=60)
        request = via_mod('PROBE GONE')
        gone = text_of(request)[text_of(request).rfind('No longer available:'):]
        assert gone.startswith('No longer available:') and '- shared:probe' in gone[:60], \
            'a Muxscope prompt never told it went'
        print('PASS a running session learns a newly shared skill, and one unshared, once, before its next '
              'Muxscope prompt')

        # A second session of hers runs a long turn while the server comes.
        start('ana', 'two')
        two = wait(lambda: next((a for a in agents(ana) if a['pid'] != pid_one), None),
                   'ana\'s second session is not listed', timeout=60)
        pid_two = two['pid']
        wait(lambda: ready(ana, pid_two), 'ana\'s second session never took input', timeout=60)
        # A third, with no Mod.
        start('ana', 'three', f'env CLAUDE_CONFIG_DIR={ana_plain} claude')
        three = wait(lambda: next((a for a in agents(ana) if a['pid'] not in (pid_one, pid_two)), None),
                     'ana\'s session with no Mod is not listed', timeout=60)
        pid_three = three['pid']
        georgi.call('instance_share_item', {'name': 'ana', 'item': 'mcp:stand', 'on': True})
        wait(lambda: (ana_plugin / '.mcp.json').exists() and 'stand' in (ana_plugin / '.mcp.json').read_text(),
             'the server never reached ana\'s plugin')
        receipt = ana.call('send_message', {'id': ready(ana, pid_two)['id'], 'text': HOLD})
        assert receipt.get('submitted') is True, receipt
        wait(lambda: any(HOLD in text_of(r) and r.get('tools') for r in requests),
             'the held turn never reached the model')
        wait(lambda: next(a for a in agents(ana) if a['pid'] == pid_two)['state'] == 'running',
             lambda: f'the held session does not read running: {agents(ana)}\n{tmux_of("ana", "capture-pane", "-p", "-t", "two")}')
        notes_before = len(ana.call('agent_notes')['notes'])
        reloaded = georgi.call('instance_reload', {'name': 'ana'}, timeout=90)
        states = sorted(s['state'] for s in reloaded['sessions'])
        assert states == ['pending', 'reloading', 'restart'], reloaded
        restart = 'Restart this conversation to use the new tools from Georgi'
        three_key = next(a for a in agents(ana) if a['pid'] == pid_three)['conversation_key']
        told = [n for n in ana.call('agent_notes')['notes'][notes_before:] if n['text'] == restart]
        assert [n['conversation_key'] for n in told] == [three_key], told
        wait(lambda: any(n['text'] == 'Reloaded to pick up new tools from Georgi'
                         for n in ana.call('agent_notes')['notes'][notes_before:]),
             'ana\'s idle session never reloaded', timeout=60)
        held = next(a for a in agents(ana) if a['pid'] == pid_two)
        assert held['state'] == 'running' and held['reload_pending'] is True, held
        wait(lambda: ready(ana, pid_one), 'ana\'s first session did not come back', timeout=60)
        request = prompt('one', 'THIRD PROMPT', 'mcp__plugin_shared_stand__ping')
        assert request, 'the shared server\'s tool did not reach her session'
        # The same conversation, carried on: each earlier prompt in it once.
        assert text_of(request).count('FIRST PROMPT') == 1, 'the conversation lost or repeated a prompt'
        assert text_of(request).count('SECOND PROMPT') == 1, 'the conversation lost or repeated a prompt'
        print('PASS the admin\'s reload has ana\'s idle session load the new server in place, and her chat '
              'gets its note')

        release.set()
        wait(lambda: len([n for n in ana.call('agent_notes')['notes'][notes_before:]
                          if n['text'].startswith('Reloaded')]) == 2,
             'the held session never reloaded once its turn ended', timeout=90)
        assert all(a['pid'] in (pid_one, pid_two, pid_three) for a in agents(ana)), 'a session was replaced'
        assert not any(a['reload_pending'] for a in agents(ana)), agents(ana)
        print('PASS a session mid-turn waits, then reloads once idle, never interrupted')

        # Asked again: the Mod-less session is not told twice, the reloaded never.
        again = georgi.call('instance_reload', {'name': 'ana'}, timeout=90)
        assert [s['state'] for s in again['sessions']] == ['restart'], again
        time.sleep(6)
        told = [n for n in ana.call('agent_notes')['notes'][notes_before:] if n['text'] == restart]
        assert [n['conversation_key'] for n in told] == [three_key], told
        print('PASS a session with no Mod is told once to restart for the new tools, never again, '
              'and a reloaded one never')

        assert own_helper() == own_before, 'georgi\'s session was reloaded'
        print('PASS a session of someone the share is not for is never reloaded')
        georgi.close()
        ana.close()
    finally:
        release.set()
        stack.close()
        for person in people:
            subprocess.run(['tmux', '-S', str(tmux[person]), 'kill-server'], capture_output=True)
        model.shutdown()
        if os.environ.get('SHARED_KEEP'):
            (scratch / 'requests.json').write_text(json.dumps(requests))
            print('kept', scratch)
        else:
            shutil.rmtree(scratch, ignore_errors=True)


if __name__ == '__main__':
    try:
        main()
    except AssertionError as error:
        import traceback
        traceback.print_exc()
        print(f'FAIL {error}', file=sys.stderr)
        sys.exit(1)
