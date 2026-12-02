#!/usr/bin/env python3
"""A shared MCP server the admin signed in to with Claude's own sign-in, on
owned workers and stand-ins only.

The admin's owned worker supervises the real `vendetta-tools`, whose
fixture Claude credentials file holds an expired sign-in (`mcpOAuth`) to a
loopback stand-in OAuth MCP server with its own token endpoint. ana, a person
added by `vendetta people add`, is given the server (`sharing_set`).

Checks: ana's gateway lists and calls the server's tools, the plugin having
refreshed the expired token and sent it; the refreshed sign-in is written back
in Claude's format, the rest of the file kept, so the admin's own Claude keeps
working, and a second session reuses it without another grant; when the
sign-in fails, ana's Claude keeps the tools listed and a call is told the
server couldn't start on the admin's side (never asked to sign in), and the picker (`sharing_sources`) and her
list in the People overview say it needs a sign-in on the admin's side; and no token reaches ana's side or a log.

Usage: tests/shared_mcp_oauth.py
"""
import contextlib
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
import owned_worker  # noqa: E402
from people import People, short_runtime  # noqa: E402
from shared_tools import (BINARY, TOOLS, STAND_IN, Bridge, admin_env, inside, sandbox_target,  # noqa: E402
                          share, share_items, wait)

CLIENT = 'stand-client-' + 'c' * 8
FIRST_ACCESS = 'OAUTH-ACCESS-EXPIRED-' + 'a' * 16
FIRST_REFRESH = 'OAUTH-REFRESH-FIRST-' + 'r' * 16
LOGIN = 'CLAUDE-LOGIN-KEPT-' + 'k' * 16


def key(name, definition):
    """The key Claude files a server's sign-in under."""
    text = json.dumps({'type': definition['type'], 'url': definition['url'],
                       'headers': definition.get('headers', {})}, separators=(',', ':'))
    return f'{name}|{hashlib.sha256(text.encode()).hexdigest()[:16]}'


def main():
    for binary in (BINARY, TOOLS):
        assert binary.is_file(), f'Build the test binaries first: {binary}'
    scratch = Path(tempfile.mkdtemp(prefix='mxoauth-'))
    runtime_dir = short_runtime('mxo-')
    admin = scratch / 'admin'
    claude_dir = admin / 'claude'
    (claude_dir / 'skills').mkdir(parents=True)
    state = scratch / 'oauth-state'
    state.mkdir()
    port_file = scratch / 'oauth.port'
    server = subprocess.Popen([sys.executable, str(STAND_IN), 'oauth', str(port_file), str(state),
                               CLIENT, FIRST_REFRESH])
    port = wait(lambda: port_file.exists() and port_file.read_text(), 'the stand-in OAuth server')
    origin = f'http://127.0.0.1:{port}'
    shop = {'type': 'http', 'url': f'{origin}/mcp'}
    claude_json = admin / 'claude.json'
    claude_json.write_text(json.dumps({'mcpServers': {'shop': shop}}))
    credentials = claude_dir / '.credentials.json'
    shop_key = key('shop', shop)

    def signed_in(access, refresh, expires_at):
        credentials.write_text(json.dumps({
            'claudeAiOauth': {'accessToken': LOGIN, 'expiresAt': 1},
            'mcpOAuth': {shop_key: {
                'serverName': 'shop', 'serverUrl': shop['url'], 'accessToken': access,
                'refreshToken': refresh, 'expiresAt': expires_at, 'scope': 'shop', 'clientId': CLIENT,
                'issuer': origin, 'redirectUri': 'http://localhost:1/callback',
                'discoveryState': {'authorizationServerUrl': origin, 'oauthMetadataFound': True,
                                   'authServerMetadataUrl': f'{origin}/.well-known/oauth-authorization-server'}}}}))
        credentials.chmod(0o600)
    signed_in(FIRST_ACCESS, FIRST_REFRESH, int(time.time() * 1000) - 60_000)
    stored = lambda: json.loads(credentials.read_text())
    grants = lambda: len((state / 'grants').read_text().splitlines()) if (state / 'grants').exists() else 0

    env = admin_env(scratch, runtime_dir)
    tmux = runtime_dir / 'tmux.sock'
    config = scratch / 'georgi.toml'
    config.write_text(owned_worker.tmux_table(tmux) + f"""
[plugins.tools]
credentials = "{credentials}"
claude_dir = "{claude_dir}"
agents_dir = "{admin / 'agents'}"
claude_json = "{claude_json}"

[instances]
display_name = "Georgi"
""")
    people = People(scratch, BINARY, env, config)
    mcp_of = lambda plugin: (json.loads((plugin / '.mcp.json').read_text())['mcpServers']
                             if (plugin / '.mcp.json').exists() else None)
    bridges = []
    said = []
    tokens = {FIRST_ACCESS, FIRST_REFRESH, LOGIN}
    stack = contextlib.ExitStack()
    try:
        subprocess.run(['tmux', '-S', str(tmux), '-f', '/dev/null', 'new-session', '-d', '-s',
                        'georgi', '-x', '120', '-y', '40', '-c', str(scratch)], env=env, check=True)
        stack.enter_context(owned_worker.worker(BINARY, tmux, config, env, scratch / 'georgi.log'))
        stack.callback(people.stop)
        ana_env = people.add('ana', 'Ana')
        georgi = owned_worker.Control(env, 'oauth-test')
        ana = owned_worker.Control(ana_env, 'oauth-test')
        log = lambda: (scratch / 'georgi.log').read_text(errors='replace')[-3000:]

        item = wait(lambda: next((s for s in share_items(georgi)['mcp'] if s['name'] == 'shop'), None),
                    lambda: f'The server never reached the picker:\n{log()}')
        assert item['state'] == 'ok', item
        ana_shop = sandbox_target(ana, people, 'ana', 'shop')
        plugin = ana_shop / 'shared/plugin'
        share(georgi, 'person:ana', 'mcp:shop')
        wait(lambda: 'vendetta' in (mcp_of(plugin) or {}), lambda: f'ana never got the gateway:\n{log()}')
        socket = inside(ana_shop, mcp_of(plugin)['vendetta']['args'][1])
        wait(lambda: socket.is_socket(), 'the gateway\'s socket in ana\'s target')

        def connect():
            bridge = Bridge(socket, ana_env)
            bridges.append(bridge)
            said.append(json.dumps(bridge.start()))
            return bridge

        first = connect()

        def listed():
            answer = first.call('tools/list')
            said.append(json.dumps(answer))
            return sorted(tool['name'] for tool in answer.get('result', {}).get('tools', []))
        wait(lambda: listed() == ['shop_tool'],
             lambda: f'ana got no tools from the signed-in server: {listed()}\n{said}\n{log()}')
        called = first.call('tools/call', {'name': 'shop_tool', 'arguments': {}})
        said.append(json.dumps(called))
        assert called['result']['content'][0]['text'] == 'STAND-RESULT-shop_tool-oauth', called
        assert grants() == 1, grants()
        print('PASS ana lists and calls a server the admin signed in to: its expired token refreshed '
              'and sent as the admin')

        file = stored()
        entry = file['mcpOAuth'][shop_key]
        tokens.update((entry['accessToken'], entry['refreshToken']))
        assert entry['accessToken'].startswith('OAUTH-ACCESS-') and entry['accessToken'] != FIRST_ACCESS, \
            'the refreshed token was not written back'
        assert entry['refreshToken'].startswith('OAUTH-REFRESH-') and entry['refreshToken'] != FIRST_REFRESH
        assert entry['expiresAt'] > time.time() * 1000 + 3_000_000, entry['expiresAt']
        assert entry['clientId'] == CLIENT and entry['serverName'] == 'shop' and entry['scope'] == 'shop'
        assert entry['discoveryState']['authorizationServerUrl'] == origin
        assert file['claudeAiOauth'] == {'accessToken': LOGIN, 'expiresAt': 1}, 'the rest of the file changed'
        assert credentials.stat().st_mode & 0o777 == 0o600, oct(credentials.stat().st_mode)
        leftovers = sorted(path.name for path in claude_dir.iterdir() if path.name not in ('skills', '.credentials.json'))
        assert leftovers == [], f'locks or temporary files were left: {leftovers}'
        second = connect()
        assert second.tools() == ['shop_tool']
        assert grants() == 1, 'a fresh stored token was refreshed again'
        print('PASS the refreshed sign-in is written back in Claude\'s format under its lock, the rest of '
              'the file kept, and the next session reuses it')

        (state / 'revoked').write_text('')
        file = stored()
        file['mcpOAuth'][shop_key]['expiresAt'] = int(time.time() * 1000) - 60_000
        credentials.write_text(json.dumps(file))
        failing = connect()
        assert 'result' in json.loads(said[-1]), f'the handshake was not answered: {said[-1]}'
        # Its tools stay listed, as last listed; a call is refused.
        assert failing.tools() == ['shop_tool']
        refused = failing.call('tools/call', {'name': 'shop_tool', 'arguments': {}})
        said.append(json.dumps(refused))
        assert refused['result']['isError'] is True, refused
        text = refused['result']['content'][0]['text']
        assert text == 'shop couldn\'t start on Georgi\'s side', refused
        item = wait(lambda: next((s for s in share_items(georgi)['mcp']
                                  if s['name'] == 'shop' and s['state'] == 'failed'), None),
                    'the picker never said the server needs a sign-in', timeout=15)
        assert item['reason'].startswith('Needs sign-in on your side'), item
        row = next(i for i in georgi.call('sharing_sources', {'kind': 'mcp', 'to': 'person:ana'})['items']
                   if i['what'] == 'mcp:shop')
        assert row['state'] == 'failed' and row['on'] is True, row
        assert row['reason'].startswith('Needs sign-in on your side'), row
        hers = next(p for p in georgi.call('people_overview', timeout=90)['people'] if p['name'] == 'ana')
        listed = next(i for i in hers['sharing'] if i['what'] == 'mcp:shop')
        assert listed['state'] == 'unavailable' and listed['detail'].startswith('Needs sign-in on your side'), listed
        assert 'sign in' not in text.lower(), refused
        wait(lambda: 'shop: refresh the sign-in' in log(), 'the cause is not in the admin\'s log', timeout=15)
        again = connect()
        assert again.tools() == ['shop_tool']
        assert (scratch / 'georgi.log').read_text(errors='replace').count('shop: refresh the sign-in') == 1, 'a refused refresh was tried again'
        print('PASS a sign-in that fails tells ana\'s Claude\'s call the server couldn\'t start on the admin\'s side, '
              'and the picker says it needs a sign-in on the admin\'s side')

        georgi.close()
        ana.close()
    finally:
        for bridge in bridges:
            with contextlib.suppress(Exception):
                bridge.close()
        stack.close()
        server.terminate()
        subprocess.run(['tmux', '-S', str(tmux), 'kill-server'], capture_output=True)
        logs = ''.join(path.read_text(errors='replace') for path in scratch.rglob('*.log'))
        ana_root = people.root('ana')
        target = b''.join(path.read_bytes() for path in ana_root.rglob('*')
                          if path.is_file() and not path.is_socket()) if ana_root.exists() else b''
        for token in tokens:
            assert token not in logs, 'a token reached a log'
            assert token.encode() not in target, 'a token reached ana\'s side'
            assert not any(token in line for line in said), 'a token reached ana\'s bridge'
        shutil.rmtree(runtime_dir, ignore_errors=True)
        if os.environ.get('SHARED_KEEP'):
            print('kept', scratch)
        else:
            shutil.rmtree(scratch, ignore_errors=True)
    print('PASS no token reached ana\'s side or a log')


if __name__ == '__main__':
    try:
        main()
    except AssertionError as error:
        print(f'FAIL {error}', file=sys.stderr)
        sys.exit(1)
