#!/usr/bin/env python3
"""`people_overview` and `people_connect` on one owned worker, with stand-ins.

The admin (the test's login name) runs an owned worker whose relay plugin
`exposes`, so the test reports through it as the Tailscale plugin does. Four
people are in the admin's registry; no worker of theirs runs. Ana and boris
each have a stand-in worker on the socket the admin's link calls them on: it
says hello, its build (ana's an older one), its projects, its own providers,
and a pairing code. Ana's name answers on the tailnet; boris's waits for
approval, with the plugin's fix steps; cleo's endpoint is down; dana's add stopped at a step.

Checks: every field of each person as the shared fixture has it (status,
setup, outdated, master, the off confirmation, the one address and its state,
the Fix steps as a list, the account line, the line, projects, and lists);
`people_connect` gives the one address, a new code, the QR's text, the invite,
and the port address only while the address needs fixing; and Ana's own
providers reach the account line only as name and account.

Usage: tests/people_overview.py
"""
import contextlib
import hashlib
import http.server
import json
import os
from pathlib import Path
import shutil
import socket as sockets
import sys
import tempfile
import threading

sys.path.insert(0, str(Path(__file__).resolve().parent))
import owned_worker  # noqa: E402
from fixtures import build  # noqa: E402
from sandboxes import RELAY, Owner, run, wait  # noqa: E402
from people import ADMIN, free_port, short_runtime  # noqa: E402

BINARY = build.BIN / 'vendetta'
ROOT = Path(__file__).resolve().parents[1]


def build_of(path):
    """The build id the worker says in `peer_hello`: its executable's hash, the first 8 bytes."""
    return hashlib.sha256(path.read_bytes()).hexdigest()[:16]


def stand_in_peer(path, answers):
    """A person's worker on the socket the admin's link calls: `answers` by method."""
    for folder in (path.parent.parent.parent, path.parent.parent, path.parent):
        folder.mkdir(exist_ok=True, mode=0o700)
    server = sockets.socket(sockets.AF_UNIX)
    server.bind(str(path))
    path.chmod(0o600)
    server.listen(16)

    def serve(connection):
        stream = connection.makefile()
        try:
            for line in stream:
                frame = json.loads(line)
                if frame.get('type') != 'request':
                    continue
                method = frame['method']
                if method == 'hello':
                    result = {'protocol': 1, 'tmux_socket': '/nonexistent'}
                else:
                    result = answers.get(method, {})
                connection.sendall((json.dumps({'type': 'response', 'id': frame['id'],
                                                'result': result}) + '\n').encode())
        except (OSError, ValueError):
            pass
        finally:
            connection.close()

    def accept():
        while True:
            try:
                connection, _ = server.accept()
            except OSError:
                return
            threading.Thread(target=serve, args=(connection,), daemon=True).start()
    threading.Thread(target=accept, daemon=True).start()
    return server


class Up(http.server.BaseHTTPRequestHandler):
    """A person's app endpoint that answers."""

    def log_message(self, *_):
        pass

    def do_GET(self):
        self.send_response(200)
        self.send_header('content-length', '0')
        self.end_headers()


def peer_answers(name, display, build, projects, providers, code):
    return {
        'peer_hello': {'name': name, 'display_name': display, 'admin': False, 'version': '0', 'build': build},
        'subscribe': {},
        'list_agents': {'agents': []},
        'list_history': {'entries': []},
        'overview': {'attention': [], 'running': [], 'ready': [], 'ended': []},
        'teams': {'teams': [], 'managers': []},
        'shares_with_me': {'by': display, 'person': name, 'shares': []},
        'prompts': {'prompts': []},
        'projects': {'projects': [{'name': project, 'sandbox': {'name': project, 'state': state}}
                                  for project, state in projects]},
        'provider_summaries': {'providers': providers},
        'pair': {'code': code, 'qr': f'https://port.example/#pair={code}', 'web_url': 'https://port.example/',
                 'expires_ms': 1_795_000_600_000},
        'directory': {},
    }


def main():
    assert BINARY.is_file(), f'Build the test binaries first: {BINARY}'
    fixture = json.loads((ROOT / 'fixtures/kit/people_overview.json').read_text())
    scratch = Path(tempfile.mkdtemp(prefix='vt-po-'))
    runtime_dir = short_runtime('mxpo-')
    env = {key: value for key, value in os.environ.items()
           if key not in ('TMUX', 'TMUX_PANE', 'VENDETTA_CONTROL_SOCKET', 'VENDETTA_CONFIG')}
    env.update(XDG_STATE_HOME=str(scratch / 'state'), XDG_CONFIG_HOME=str(scratch / 'config'),
               XDG_RUNTIME_DIR=str(runtime_dir))
    state = scratch / 'state/vendetta'
    state.mkdir(parents=True, mode=0o700)
    (scratch / 'state').chmod(0o700)
    ports = {name: free_port() for name in ('ana', 'boris', 'cleo', 'dana')}
    person = lambda name, display, registered='ready', **more: dict({
        'name': name, 'port': ports[name], 'public_url': f'wss://host.example.ts.net:{ports[name]}/v1',
        'state': registered, 'created': '2026-11-22T00:00:00Z', 'display_name': display, 'master': True},
        **more)
    (state / 'instances.json').write_text(json.dumps({'instances': [
        person('ana', 'Ana'), person('boris', 'Boris'), person('cleo', 'Cleo', master=False),
        person('dana', 'Dana', 'adding', failed_step='master')]}))
    (state / 'sharing.json').write_text(json.dumps({'entries': [
        {'to': 'person:ana', 'what': 'claude'}, {'to': 'person:ana', 'what': 'voice'},
        {'to': 'person:boris', 'what': 'claude'}]}))
    (state / 'sharing.json').chmod(0o600)
    tmux = runtime_dir / 'tmux.sock'
    relay = runtime_dir / 'relay.sock'
    (scratch / 'relay.py').write_text(RELAY)
    config = scratch / 'admin.toml'
    config.write_text(owned_worker.tmux_table(tmux) + f'''
[plugins.relay]
command = ["{sys.executable}", "{scratch / 'relay.py'}"]
listen = "{relay}"
exposes = true

[people]
master = false
''')
    env['VENDETTA_CONFIG'] = str(config)
    links = runtime_dir / 'vendetta/links'
    acme = [{'id': 'acme', 'name': 'Acme Code', 'icon': {'symbol': 'code'}, 'origin': 'own',
             'state': {'status': 'connected', 'account': 'ana-acme'}, 'actions': []},
            {'id': 'other', 'name': 'Other', 'icon': {'symbol': 'box'}, 'origin': 'own',
             'state': {'status': 'not_connected'}, 'actions': []}]
    servers = [stand_in_peer(links / 'ana' / f'{ADMIN}.sock',
                             peer_answers('ana', 'Ana', '0000000000000000', [('pinebox', 'running'),
                                                                             ('chats', 'running')],
                                          acme, 'K7Q-2MX')),
               stand_in_peer(links / 'boris' / f'{ADMIN}.sock',
                             peer_answers('boris', 'Boris', build_of(BINARY), [('shop', 'stopped')], [],
                                          '2MX-K7Q'))]
    endpoints = []
    for name in ('ana', 'boris'):
        endpoint = http.server.ThreadingHTTPServer(('127.0.0.1', ports[name]), Up)
        threading.Thread(target=endpoint.serve_forever, daemon=True).start()
        endpoints.append(endpoint)
    stack = contextlib.ExitStack()
    try:
        run(['tmux', '-S', str(tmux), '-f', '/dev/null', 'new-session', '-d', '-s', 'admin',
             '-x', '120', '-y', '40', '-c', str(scratch)], env=env)
        stack.enter_context(owned_worker.worker(BINARY, tmux, config, env, scratch / 'admin.log'))
        tailscale = Owner(relay)
        tailscale.call('expose_report', {
            'node': {'host': 'host.example.ts.net', 'tags': ['tag:vendetta']},
            'targets': [
                {'id': 'instance:ana', 'port': ports['ana'], 'port_state': 'served', 'service': 'svc:vendetta-ana',
                 'host': 'vendetta-ana.example.ts.net', 'state': 'answering'},
                {'id': 'instance:boris', 'port': ports['boris'], 'port_state': 'served',
                 'service': 'svc:vendetta-boris', 'host': 'vendetta-boris.example.ts.net', 'state': 'waiting',
                 'fix_steps': fixture['overview']['people'][1]['fix']['steps']},
                {'id': 'instance:cleo', 'port': ports['cleo'], 'port_state': 'served',
                 'service': 'svc:vendetta-cleo', 'host': 'vendetta-cleo.example.ts.net', 'state': 'answering'}]})
        owner = owned_worker.Control(env)

        def overview():
            return owner.call('people_overview', timeout=60)

        def person_of(name):
            return next(p for p in overview()['people'] if p['name'] == name)

        wait(lambda: person_of('ana')['status'] == 'online' and person_of('ana')['projects']
             and person_of('ana').get('account'), lambda: f'ana never linked: {person_of("ana")}', timeout=60)
        wait(lambda: person_of('boris')['status'] == 'online' and person_of('boris')['projects'],
             'boris never linked', timeout=60)
        listed = overview()
        assert set(fixture['overview']) <= set(listed), set(fixture['overview']) - set(listed)
        people = {p['name']: p for p in listed['people']}
        for name, row in people.items():
            # Optional fields are left out while empty, as in the app's frames.
            missing = set(fixture['overview']['people'][0]) - set(row) - {'setup', 'fix', 'account'}
            assert not missing, (name, missing)

        ana = people['ana']
        assert ana['address'] == {'state': 'live', 'url': 'https://vendetta-ana.example.ts.net/'}, ana['address']
        assert ana.get('fix') is None and ana.get('setup') is None, ana
        assert ana['outdated'] is True and ana['master'] is True, ana
        assert 'can be resumed' in ana['master_off_confirm'], ana
        assert ana['account'] == 'Acme Code ana-acme', ana['account']
        assert ana['projects'] == [{'name': 'pinebox', 'owner': 'ana', 'shared_with_me': False,
                                    'state': 'running'}], ana['projects']
        assert ana['line'] == 'Claude · Voice · 1 project', ana['line']
        assert [i['what'] for i in ana['project_sharing']['pinebox']] == ['claude'], ana['project_sharing']
        print('PASS a live person: online, their one address, older build outdated, account, line, and '
              'their projects without their Chats')

        boris = people['boris']
        assert boris['address'] == {'state': 'fix', 'url': 'https://vendetta-boris.example.ts.net/'}, boris
        assert boris['outdated'] is False, boris
        fix = boris['fix']
        assert fix['title'] == 'Fix Boris\'s address', fix
        assert [step['label'] for step in fix['steps']] == [
            'Define the service in Tailscale', 'Approve this computer as its host', 'Or approve every name at once']
        assert fix['steps'][0]['url'].endswith('/admin/services/new?name=vendetta-boris'), fix
        assert '"svc:vendetta-boris"' in fix['steps'][2]['copy'], fix
        assert fix['steps'] == fixture['overview']['people'][1]['fix']['steps'], fix
        assert fix['note'] == f'Boris can use host.example.ts.net:{ports["boris"]} until then.', fix
        assert boris.get('account') is None, boris
        print('PASS an address waiting for approval: one address, and the Fix steps as a list')

        cleo, dana = people['cleo'], people['dana']
        assert cleo['status'] == 'offline' and cleo['master'] is False, cleo
        assert cleo['address'] == {'state': 'offline', 'url': 'https://vendetta-cleo.example.ts.net/'}, cleo
        assert cleo['line'] == '', cleo
        assert dana['status'] == 'setting_up' and dana['setup']['state'] == 'failed', dana
        assert dana['setup']['step'] == 'master', dana
        print('PASS an offline person shows the address they would have; one whose add stopped is setting up')

        connect = owner.call('people_connect', {'name': 'ana'}, timeout=60)
        assert connect == {'url': 'https://vendetta-ana.example.ts.net/', 'code': 'K7Q-2MX',
                           'qr': 'vendetta://pair?url=wss://vendetta-ana.example.ts.net/v1&code=K7Q-2MX',
                           'expires_ms': 1_795_000_600_000,
                           'invite': 'In the Vendetta app on your iPhone, enter '
                                     'vendetta-ana.example.ts.net and K7Q-2MX.'}, connect
        connect = owner.call('people_connect', {'name': 'boris'}, timeout=60)
        assert connect['url'] == 'https://vendetta-boris.example.ts.net/', connect
        assert connect['fallback_url'] == f'https://host.example.ts.net:{ports["boris"]}/', connect
        refused = owner.call('people_connect', {'name': 'cleo'}, error=True, timeout=60)
        assert refused.startswith('peer_unreachable'), refused
        print('PASS people_connect: the one address, a new code, the QR, the invite, and the port address '
              'only while it needs fixing')

        text = run([str(BINARY), '--config', str(config), 'people', 'list'], env=env).stdout
        assert 'Ana (ana) · online' in text and 'Runs an older Vendetta' in text, text
        assert 'not live yet' in text and 'Their own Master: off' in text, text
        shown = run([str(BINARY), '--config', str(config), 'people', 'connect', 'ana'], env=env).stdout
        assert 'Code: K7Q-2MX' in shown and ('█' in shown or '▀' in shown), shown
        print('PASS vendetta people list and connect say the same, with a QR code in the terminal')
        owner.close()
        tailscale.close()
    finally:
        stack.close()
        for server in servers:
            server.close()
        for endpoint in endpoints:
            endpoint.shutdown()
        run(['tmux', '-S', str(tmux), 'kill-server'], check=False)
        shutil.rmtree(runtime_dir, ignore_errors=True)
        if os.environ.get('PEOPLE_KEEP'):
            print('kept', scratch)
        else:
            shutil.rmtree(scratch, ignore_errors=True)


if __name__ == '__main__':
    try:
        main()
    except AssertionError as error:
        print(f'FAIL {error}', file=sys.stderr)
        sys.exit(1)
