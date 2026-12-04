#!/usr/bin/env python3
"""Apps as a device sees them: an owned worker on an owned tmux server running
the real messaging and apps plugins over the repository's marketplace, a paired
device over the app transport, and real OMP with an isolated configuration and
an owned loopback model, whose bash tool runs `vendetta apps` as the agent.

Checks: the `ui` frame lists the Apps nav entry with its letter, given again once
the device's `ui_keys` take it, and the Apps page arrives with
nothing in use and every official app; the agent's `vendetta apps use` adds the
In use row by patch, its Open chat and its page_view carrying the chat's topic;
the device opens the instance's page by name, fetches it, follows it, and hears
the session the agent writes with `vendetta apps state --set`, the page's own
key kept; the device saves as the page does and sends from it, and the agent's
model gets the text under the line naming the page, then reads the saved log
with `vendetta apps state`; Add source through the page's ask sends the typed
fields as context and lists a loopback source; the agent's own press of it is
refused.

Usage, after cargo build --profile itest --locked: tests/apps_device.py [--omp PATH]
"""
import argparse
import base64
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
import functools
import json
import os
from pathlib import Path
import re
import shlex
import shutil
import subprocess
import sys
import tempfile
import threading
from fixtures import build, omp_extension, openai_model  # noqa: E402

sys.path.insert(0, str(Path(__file__).resolve().parent))
import app_transport  # noqa: E402
import owned_worker  # noqa: E402
from fixtures import git_env  # noqa: E402

ROOT = Path(__file__).resolve().parents[1]
TESTS = Path(__file__).resolve().parent
BINARY = build.BIN / 'vendetta'
wait_for = app_transport.wait_for

# What the agent runs to press a page's button: a ui_call from its own process.
AGENT_CALL = '''
import json, os, sys
sys.path.insert(0, sys.argv[1])
import owned_worker
control = owned_worker.Control(dict(os.environ), 'agent-call')
print(json.dumps(control.receive(control.send('ui_call', json.loads(sys.argv[2])))))
'''


class Quiet(SimpleHTTPRequestHandler):
    def log_message(self, *args):
        pass


def text_of(message):
    content = message.get('content')
    if isinstance(content, str):
        return content
    return '\n'.join(block.get('text', '') for block in content or [] if isinstance(block, dict))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--omp', default=shutil.which('omp'))
    args = parser.parse_args()
    assert args.omp, 'Install OMP or pass --omp /path/to/omp'
    assert BINARY.is_file(), 'Build first: cargo build --profile itest --locked'
    for name in ('app', 'apps'):
        assert (BINARY.parent / f'vendetta-{name}').is_file(), f'Build vendetta-{name} beside vendetta'

    # The agent's model: OWNED_RUN_N runs command N with its bash tool; every prompt is kept.
    asked, commands = [], {}

    def reply(request):
        last = request['messages'][-1]
        if last['role'] == 'tool':
            return openai_model.text('Owned: ran it.')
        prompt = text_of(last)
        asked.append(prompt)
        run = re.search(r'OWNED_RUN_(\d+)', prompt)
        if run:
            return openai_model.tool_call(f'owned-run-{run.group(1)}', 'bash', {'command': commands[run.group(1)]})
        return openai_model.text('Owned reply.')

    with tempfile.TemporaryDirectory(prefix='vt-ad-', dir='/tmp') as temporary:
        temp = Path(temporary)
        env = {key: value for key, value in os.environ.items()
               if not key.startswith(('TMUX', 'VENDETTA')) and key not in ('OMP_PROFILE', 'PI_PROFILE')}
        for variable in ('XDG_STATE_HOME', 'XDG_CONFIG_HOME', 'XDG_CACHE_HOME', 'XDG_DATA_HOME',
                         'XDG_RUNTIME_DIR'):
            directory = temp / variable.lower()
            directory.mkdir(mode=0o700)
            env[variable] = str(directory)
        # What install.sh puts beside the web client.
        shutil.copytree(ROOT / 'marketplace', Path(env['XDG_DATA_HOME']) / 'vendetta/marketplace/vendetta')
        for name in ('agent', 'project', 'sessions', 'out'):
            (temp / name).mkdir()
        subprocess.run(['git', 'init', '-q', str(temp / 'project')], check=True, env=git_env.clean())
        model = openai_model.serve(reply)
        (temp / 'agent/config.yml').write_text('startup:\n  setupWizard: false\n  quiet: true\nmemory:\n  backend: off\n')
        (temp / 'agent/models.yml').write_text(json.dumps({'providers': {'openai': {
            'baseUrl': model.base_url, 'apiKey': 'owned-synthetic-key', 'api': 'openai-completions',
            'models': [{'id': 'fixture', 'name': 'Owned local fixture', 'reasoning': False, 'input': ['text'],
                        'cost': {'input': 0, 'output': 0, 'cacheRead': 0, 'cacheWrite': 0},
                        'contextWindow': 128000, 'maxTokens': 8192}]}}}))
        # Isolate provider configuration and state without repurposing HOME/CODEX_HOME.
        env.update(PI_CODING_AGENT_DIR=str(temp / 'agent'), TERM='xterm-256color')
        omp = [args.omp, '--cwd', str(temp / 'project'), '--session-dir', str(temp / 'sessions'),
               '--no-extensions', '--no-skills', '--no-rules', '--no-lsp', '--no-title', '--no-pty',
               '--tools', 'read,bash', '--approval-mode', 'yolo', '--thinking', 'off',
               '--system-prompt', 'Owned loopback fixture.', '-e', omp_extension.path(),
               '--provider', 'openai', '--model', 'fixture']

        # A source on loopback: one app, its index written as a publisher would.
        served = temp / 'served'
        served.mkdir()
        apps_cli = str(BINARY.parent / 'vendetta-apps')
        subprocess.run([apps_cli, 'cli', 'new', str(served / 'tracker')], check=True, capture_output=True)
        subprocess.run([apps_cli, 'cli', 'index', str(served), '--name', 'Ana'], check=True, capture_output=True)
        server = ThreadingHTTPServer(('127.0.0.1', 0), functools.partial(Quiet, directory=str(served)))
        threading.Thread(target=server.serve_forever, daemon=True).start()
        source_url = f'http://127.0.0.1:{server.server_address[1]}/index.json'

        socket = str(temp / 'tmux.sock')
        tmux = ['tmux', '-S', socket]
        port = app_transport.free_port()
        config = Path(env['XDG_CONFIG_HOME']) / 'vendetta/config.toml'
        config.parent.mkdir()
        config.write_text(owned_worker.tmux_table(socket)
                          + f'[plugins.app]\nlisten = "127.0.0.1:{port}"\n'
                          + f'public_url = "wss://example.invalid:{port}/v1"\n[plugins.apps]\n')
        log = temp / 'worker.log'
        # As a person's server has other sessions.
        subprocess.run([*tmux, '-f', '/dev/null', 'new-session', '-d', '-s', 'keep', 'sleep 3600'], env=env, check=True)
        try:
            with owned_worker.worker(BINARY, socket, config, env, log):
                status = [str(BINARY), '--socket', socket, '--config', str(config), 'notify', 'status']
                wait_for(lambda: all(f'{name}=running' in subprocess.run(
                    status, env=env, capture_output=True, text=True, timeout=20).stdout for name in ('app', 'apps')),
                    'the app and apps plugins running', timeout=60)
                control = owned_worker.Control(env, 'apps-device-test')
                pairing = subprocess.run([str(BINARY.parent / 'vendetta-app'), 'pair'], env=env,
                                         capture_output=True, text=True, timeout=20, check=True).stdout
                code = re.search(r'Pairing code: ([A-Z0-9-]+)', pairing).group(1)
                device = app_transport.Client(port)
                device.send({'type': 'pair', 'code': code, 'device_name': 'Apps device test'})
                device.until(lambda f: f['type'] == 'paired', 'paired')
                device.until(lambda f: f['type'] == 'snapshot', 'snapshot')
                seen = []
                ui = device.until(lambda f: seen.append(f) or f['type'] == 'ui'
                                  and any(c['plugin'] == 'apps' for c in f['contributions']), 'the Apps nav entry',
                                  timeout=30)
                entry = next(c for c in ui['contributions'] if c['plugin'] == 'apps')
                assert entry['slot'] == 'nav' and entry['label'] == 'Apps' and entry['on'] == {'page': 'apps'}, entry
                # The worker's letter, the web's default; once a device's keys take it, the page gets another.
                assert entry['letter'] == 'j', entry
                device.send({'type': 'ui_keys', 'taken': ['j', 'm', 'n']})
                moved = device.until(lambda f: seen.append(f) or f['type'] == 'ui' and any(
                    c['plugin'] == 'apps' and c.get('letter') not in (None, 'j') for c in f['contributions']),
                    'the Apps page given another letter', timeout=30)
                letter = next(c for c in moved['contributions'] if c['plugin'] == 'apps')['letter']
                assert letter not in ('j', 'm', 'n'), letter
                assert json.loads((Path(env['XDG_STATE_HOME']) / 'vendetta/page-letters.json').read_text())[
                    'letters']['nav:apps/apps'] == letter
                print(f'PASS the Apps page has the worker\'s letter J, and {letter.upper()} once a device\'s keys take J')

                device.send({'type': 'ui_open', 'request': 'open-apps', 'plugin': 'apps', 'page': 'apps'})
                opened = device.until(lambda f: seen.append(f) or f['type'] == 'ui_page'
                                      and f.get('request') == 'open-apps', 'the Apps page')
                assert not opened.get('gone'), opened
                nodes = dict(opened['nodes'])
                rev = opened['rev']
                official = json.loads((ROOT / 'marketplace/index.json').read_text())['apps']
                assert nodes['used']['children'] == [], nodes['used']
                assert len(official) == 14 and nodes['grid:vendetta']['children'] == [
                    f'a:vendetta/{a["id"]}' for a in official], nodes['grid:vendetta']
                print(f'PASS the device gets the Apps nav entry and the Apps page: nothing in use, {len(official)} official apps')

                # Every official app shows itself: its tile names a preview page, which the
                # device opens by name and fetches as any page; it is never in use.
                tile = nodes['a:vendetta/gym-log']
                media = nodes[tile['media']]
                assert media['kind'] == 'page_preview' and media['page'] == 'preview-vendetta-gym-log', media
                assert all(nodes[f'a:vendetta/{a["id"]}'].get('media') for a in official), 'an official app without a preview'
                device.send({'type': 'page', 'request': 'open-preview', 'action': 'open', 'args': {'page': media['page']}})
                shown = device.until(lambda f: seen.append(f) or (
                    f['type'] == 'page_result' and f.get('request') == 'open-preview'), 'the preview page')
                assert shown['ok'], shown
                device.send({'type': 'fetch', 'blob': shown['data']['blob'], 'request': 'fetch-preview'})
                drawn = device.until(lambda f: seen.append(f) or f['type'] in ('blob', 'error'), 'the preview fetch')
                assert drawn['type'] == 'blob', drawn
                assert 'Gym log</title>' in base64.b64decode(drawn['data']).decode()
                device.send({'type': 'page', 'request': 'load-preview', 'action': 'load', 'args': {'blob': shown['data']['blob']}})
                loaded = device.until(lambda f: seen.append(f) or (
                    f['type'] == 'page_result' and f.get('request') == 'load-preview'), 'the preview state')
                assert loaded['data'] == json.loads((ROOT / 'marketplace/gym-log/state.json').read_text()), loaded
                assert nodes['used']['children'] == [], 'a preview is never in use'
                print('PASS each official tile names its preview page; the device opens it, fetches it, and loads its starting state')

                applied = [0]

                def ours(f):
                    return f['type'] in ('ui_patch', 'ui_page') and f.get('plugin') == 'apps' and f.get('page') == 'apps'

                def follow(predicate, description, timeout=30):
                    """The Apps page as patched, from frames other waits took first, then new ones."""
                    nonlocal rev
                    while not predicate(nodes):
                        frame = None
                        while applied[0] < len(seen) and frame is None:
                            candidate = seen[applied[0]]
                            applied[0] += 1
                            frame = candidate if ours(candidate) and candidate.get('rev', 0) > rev else None
                        if frame is None:
                            frame = device.until(lambda f: seen.append(f) or ours(f), description, timeout=timeout)
                            applied[0] = len(seen)
                        if frame['type'] == 'ui_page':
                            nodes.clear()
                            nodes.update(frame['nodes'])
                        else:
                            assert frame['rev'] == rev + 1, ('a gap in patches', rev, frame['rev'])
                            for key, node in frame['set'].items():
                                if node is None:
                                    nodes.pop(key, None)
                                else:
                                    nodes[key] = node
                        rev = frame['rev']

                # Real OMP on the owned server; its chat comes once it names its conversation.
                subprocess.run([*tmux, 'new-session', '-d', '-s', 'omp', '-x', '140', '-y', '40',
                                '-c', str(temp / 'project'), *omp], env=env, check=True)
                agent = wait_for(lambda: next((a for a in control.call('list_agents')['agents']
                                               if a['state'] in ('idle', 'input')), None),
                                 'OMP did not become ready', timeout=60)
                sent = subprocess.run([str(BINARY), 'agent', 'send', agent['process_key'], 'Owned first prompt.'],
                                      env=env, capture_output=True, text=True, timeout=60)
                assert sent.returncode == 0, sent.stdout + sent.stderr
                conversation = wait_for(lambda: next((a['conversation_key'] for a in control.call('list_agents')['agents']
                                                      if a.get('session_id') and a['state'] in ('idle', 'input')), None),
                                        'OMP did not finish its first turn', timeout=60)
                requests = iter(range(1000))

                def agents(action, arguments=None):
                    request = f'agents-{next(requests)}'
                    device.send({'type': 'agents', 'request': request, 'action': action, 'args': arguments})
                    return device.until(lambda f: seen.append(f) or (
                        f['type'] in ('agents_result', 'error') and request in (f.get('request'), f.get('id'))),
                        f'agents {action}')

                chat = wait_for(lambda: next((e.get('topic') for e in agents('history')['value']['entries']
                                              if e['conversation_key'] == conversation and e.get('topic')), None),
                                'the agent got no app chat', timeout=30)
                runs = iter(range(1000))

                def send(text):
                    client = f'send-{next(requests)}'
                    device.send({'type': 'send', 'client_id': client, 'topic': chat, 'text': text})
                    reply = device.until(lambda f: seen.append(f) or (
                        f['type'] in ('sent', 'send_failed') and f.get('client_id') == client), 'the send')
                    assert reply['type'] == 'sent', reply

                def as_agent(shell):
                    """SHELL, run by the agent's bash tool as the owner's message asks; its code and output."""
                    number = str(next(runs))
                    out = temp / 'out' / f'{number}.txt'
                    commands[number] = f'{shell} > {shlex.quote(str(out))} 2>&1; echo $? > {shlex.quote(str(out))}.code'
                    send(f'OWNED_RUN_{number}')
                    code = Path(f'{out}.code')
                    wait_for(code.exists, f'the agent did not run {shell[:80]}', timeout=60)
                    return int(code.read_text()), out.read_text()

                def apps(*arguments):
                    code, out = as_agent(shlex.join([str(BINARY), 'apps', '--json', *map(str, arguments)]))
                    assert code == 0, (arguments, out)
                    return json.loads(out)

                used = apps('use', 'vendetta/gym-log')
                page = used['page']
                state_file = Path(used['state_file'])
                row_key = f'u:{page}'
                follow(lambda n: row_key in n and row_key in n['used']['children'], 'the In use row')
                row = nodes[row_key]
                assert row['title'] == 'Gym log' and row['chat'] == chat, row
                assert row['on'] == {'navigate': {'page_view': {'page': page, 'topic': chat}}}, row
                open_chat = next(a for a in row['actions'] if a['label'] == 'Open chat')
                assert open_chat['on'] == {'navigate': {'chat': {'topic': chat}}}, open_chat
                print('PASS the agent\'s use adds the In use row by patch; Open chat and the page carry its chat')

                def page_call(action, arguments):
                    request = f'page-{next(requests)}'
                    device.send({'type': 'page', 'request': request, 'action': action, 'args': arguments})
                    return device.until(lambda f: seen.append(f) or (
                        f['type'] == 'page_result' and f.get('request') == request), f'page {action}')

                opened = page_call('open', {'page': page})
                assert opened['ok'], opened
                blob = opened['data']['blob']
                device.send({'type': 'fetch', 'blob': blob, 'request': 'fetch-page'})
                fetched = device.until(lambda f: seen.append(f) or f['type'] in ('blob', 'error'), 'the page fetch')
                assert fetched['type'] == 'blob', fetched
                html = base64.b64decode(fetched['data']).decode()
                assert 'Gym log</title>' in html and '<script src=' not in html, html[:300]
                watched = page_call('watch', {'blob': blob})
                assert watched['ok'] and watched['data']['page'] == page, watched
                assert watched['data']['state'] == json.loads(state_file.read_text()), watched
                print('PASS the device opens the instance\'s page by name, fetches it whole, and follows its state')

                # The owner logged a set; the agent writes a new session; the page's key stays.
                logged = dict(watched['data']['state'], log={'sets': {'squat-0': {'kg': '60', 'reps': '8', 'done': True}}})
                assert page_call('save', {'blob': blob, 'data': logged})['ok']
                plan = temp / 'project/legs.json'
                plan.write_text(json.dumps(dict(logged, session='2026-01-07-legs', title='Legs', log={})))
                wrote = apps('state', page, '--set', plan)
                assert wrote['kept'] == ['log'], wrote
                heard = device.until(lambda f: seen.append(f) or (f['type'] == 'page_state' and f.get('page') == page
                                                                  and f['data'].get('title') == 'Legs'),
                                     'page_state after the agent wrote the state', timeout=30)
                assert heard['data']['session'] == '2026-01-07-legs', heard
                assert heard['data']['log'] == logged['log'], ('the page\'s own key was not kept', heard['data'])
                print('PASS the device hears the session the agent writes with apps state --set, the page\'s log kept')

                # The page saves its log and sends from a tap; its text asks the agent to read the state back.
                done = dict(heard['data'], log={'sets': {'lunge-0': {'reps': '10', 'done': True}}})
                assert page_call('save', {'blob': blob, 'data': done})['ok']
                number = str(next(runs))
                out = temp / 'out' / f'{number}.txt'
                commands[number] = (shlex.join([str(BINARY), 'apps', '--json', 'state', page])
                                    + f' > {shlex.quote(str(out))} 2>&1; echo $? > {shlex.quote(str(out))}.code')
                text = f'Legs done. OWNED_RUN_{number}'
                device.send({'type': 'send', 'client_id': 'from-page', 'topic': chat, 'text': text, 'page': blob})
                sent = device.until(lambda f: seen.append(f) or (f['type'] in ('sent', 'send_failed')
                                                                 and f.get('client_id') == 'from-page'), 'the page send')
                assert sent['type'] == 'sent', sent
                code = Path(f'{out}.code')
                wait_for(code.exists, f'the agent did not read the state; its prompts: {asked[-3:]}', timeout=60)
                prompt = next(p for p in reversed(asked) if text in p)
                line = f'Sent from the Vendetta page "Gym log" ({state_file.parent / (page + ".html")}):'
                assert line in prompt and prompt.index(line) < prompt.index(text), prompt
                assert int(code.read_text()) == 0, out.read_text()
                assert json.loads(out.read_text())['state']['log'] == done['log'], out.read_text()
                print('PASS the device saves and sends from the page; the agent gets it under the page\'s line and reads the log')

                # Add source: what the owner types, and the review switch, reach the plugin as context.fields.
                device.send({'type': 'ui_action', 'request': 'add-source', 'plugin': 'apps', 'page': 'apps',
                             'node': 'add-source', 'choice': 0,
                             'context': {'fields': {'name': 'ana', 'url': source_url, 'review': 'true'}}})
                added = device.until(lambda f: seen.append(f) or (
                    f['type'] == 'ui_action_result' and f['request'] == 'add-source'), 'the Add source reply',
                    timeout=40)
                assert added['ok'], added
                follow(lambda n: 's:ana' in n and 'a:ana/tracker' in n, 'the source and its app listed')
                assert 'Waiting for you' in json.dumps(nodes['a:ana/tracker']), nodes['a:ana/tracker']
                assert 'Reviews each app' in json.dumps(nodes['s:ana']), nodes['s:ana']
                (temp / 'agent_call.py').write_text(AGENT_CALL)
                code, pressed = as_agent(shlex.join([sys.executable, str(temp / 'agent_call.py'), str(TESTS), json.dumps(
                    {'plugin': 'apps', 'page': 'apps', 'node': 'add-source', 'choice': 0,
                     'context': {'fields': {'name': 'eve', 'url': source_url}}})]))
                assert 'Only the owner adds a source' in pressed, pressed
                listed = control.call('service_call', {'service': 'apps', 'method': 'source_list', 'args': {}})
                assert 'eve' not in {s['name'] for s in listed['sources']}, listed
                print('PASS Add source sends the typed fields and the review switch, and lists a reviewed loopback '
                      'source; the agent\'s own press is refused')
                device.close()
                control.close()
        except BaseException:
            print(log.read_text(errors='replace')[-4000:] if log.exists() else '(no worker log)')
            raise
        finally:
            server.shutdown()
            model.shutdown()
            subprocess.run([*tmux, 'kill-server'], env=env, capture_output=True)
    print('apps device passed')


if __name__ == '__main__':
    try:
        main()
    except AssertionError as error:
        print(f'FAIL {error}', file=sys.stderr)
        sys.exit(1)
