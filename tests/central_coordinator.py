#!/usr/bin/env python3
"""The central library on the owner's setup: an owned coordinator and a joined worker, neither with a
`[plugins.tools]` or `[plugins.local-secrets]` table (both run by default).

Checks: a skill installed on the worker is in the coordinator's library and comes back through the
manifest into the worker's host folder; a session of a live host agent on the worker's gateway
socket lists and calls the tools of a local server through the coordinator's gateway; `mcp login`
to an OAuth server keeps its tokens in the coordinator's `local://MCP` vault, renewed there, and no
token is in the worker's state or in either log.

Usage, after cargo build --profile itest --locked: tests/central_coordinator.py
"""
import http.client
import json
import os
import secrets
from pathlib import Path
import shutil
import signal
import subprocess
import sys
import tempfile
import urllib.parse

sys.path.insert(0, str(Path(__file__).resolve().parent))
from fixtures import build, waiting  # noqa: E402
import owned_worker  # noqa: E402
import central_mcp  # noqa: E402
import secrets_world  # noqa: E402

BINARY = build.BIN / 'vendetta'
STAND_IN = Path(__file__).resolve().parent / 'stand_in_mcp.py'
wait_for = central_mcp.wait_for


def main():
    assert BINARY.exists(), 'Build first: cargo build --profile itest --locked'
    root = Path(tempfile.mkdtemp(prefix='vt-cc-', dir='/tmp'))
    world = secrets_world.World('central-coordinator')
    coordinator = None
    stands = []
    try:
        base = {key: value for key, value in os.environ.items()
                if (not key.startswith(('TMUX', 'VENDETTA', 'PROTON_PASS')) or key == 'VENDETTA_TEST_HARNESS_HOME') and not key.lower().endswith('_proxy')}
        coordinator_env = {**base, 'XDG_STATE_HOME': str(root / 'c/state'), 'XDG_CONFIG_HOME': str(root / 'c/config'),
                           'XDG_RUNTIME_DIR': str(root / 'c/run')}
        (root / 'c/run').mkdir(parents=True, mode=0o700)
        (root / 'c/config/vendetta').mkdir(parents=True)
        port = waiting.free_port()
        (root / 'c/config/vendetta/coordinator.toml').write_text(f'[coordinator]\nlisten = "127.0.0.1:{port}"\n[plugins.local-secrets]\nkey = "file"\n')
        coordinator_log = root / 'coordinator.log'
        with open(coordinator_log, 'ab') as log:
            coordinator = subprocess.Popen([str(BINARY), 'coordinator', 'run'], env=owned_worker.guarded(coordinator_env),
                                           stdout=log, stderr=log, stdin=subprocess.DEVNULL)
        wait_for(lambda: 'Coordinator running' in coordinator_log.read_text(errors='replace'),
                 'the coordinator started', 60)

        env = world.env
        env['VENDETTA_TEST_SHARE_REREAD_MS'] = '200'
        env['VENDETTA_TEST_TOOLS_REPORT_MS'] = '200'
        world.start()
        shared = world.state / 'tools/host/vendetta-tools/shared'

        def vendetta(*args, check=True, extra=None):
            ran = subprocess.run([str(BINARY), '--config', str(world.config), *args], env={**env, **(extra or {})},
                                 capture_output=True, text=True, stdin=subprocess.DEVNULL, timeout=180)
            assert not check or ran.returncode == 0, (args, ran.stdout, ran.stderr)
            return ran

        invited = subprocess.run([str(BINARY), 'coordinator', 'invite'], env=coordinator_env, capture_output=True,
                                 text=True, timeout=30)
        assert invited.returncode == 0, invited
        vendetta('coordinator', 'join', f'http://127.0.0.1:{port}', invited.stdout.strip(), '--name', 'w')
        wait_for(lambda: world.owner('coordinator_status')['state'] == 'linked', 'the worker linked', 60)
        # A worker that joined runs no local-secrets: its next start is the one that proves it.
        world.restart()
        wait_for(lambda: world.owner('coordinator_status')['state'] == 'linked', 'the worker linked again', 60)
        agent = world.agent('a1', 'alpha')

        # A store no plugin has touched has no vault yet: the owner's first save into a new
        # `local://` vault creates it.
        assert not list((root / 'c/state').rglob('*.vault')), list((root / 'c/state').rglob('*.vault'))
        first = subprocess.run([str(BINARY), '--config', str(world.config), 'secret', 'save', '--vault', 'local://Fresh', '--title', 'first'],
                               env=env, input='fresh-' + secrets.token_hex(8), capture_output=True, text=True, timeout=120)
        assert first.returncode == 0 and 'local://Fresh/first' in first.stdout, (first.stdout, first.stderr)
        assert list((root / 'c/state').rglob('Fresh.vault')), list((root / 'c/state').rglob('*'))
        again = subprocess.run([str(BINARY), '--config', str(world.config), 'secret', 'save', '--vault', 'local://Fresh', '--title', 'first'],
                               env=env, input='other', capture_output=True, text=True, timeout=120)
        assert again.returncode != 0 and 'unavailable' not in (again.stdout + again.stderr).lower(), (again.stdout, again.stderr)
        print('PASS  the owner saved into a new local:// vault of an untouched store')

        def listed(kind):
            return {row['name']: row for row in json.loads(vendetta(kind, 'list', '--json').stdout)[f'{kind}s' if kind == 'skill' else 'servers']}

        # A skill installed on the worker is the coordinator's, and returns through the manifest.
        repo = root / 'repo'
        (repo / 'skills/greeter').mkdir(parents=True)
        (repo / 'skills/greeter/SKILL.md').write_text('---\nname: greeter\ndescription: says hello\n---\nhello from the worker\n')
        for command in (['init', '-q', '-b', 'main'], ['add', '.'], ['-c', 'user.name=t', '-c', 'user.email=t@t',
                                                                       'commit', '-q', '-m', 'one']):
            subprocess.run(['git', '-C', str(repo), *command], check=True, capture_output=True)
        vendetta('skill', 'install', f'{repo}//skills', '--skill', 'greeter', '--yes')
        libraries = list((root / 'c/state').rglob('library.json'))
        assert len(libraries) == 1 and 'greeter' in libraries[0].read_text(), libraries
        assert not list((world.root / 'state').rglob('library.json')) or \
            'greeter' not in ''.join(path.read_text() for path in (world.root / 'state').rglob('library.json'))
        copy = shared / 'skills/greeter/SKILL.md'
        wait_for(lambda: copy.is_file() and 'hello from the worker' in copy.read_text(),
                 'the skill returns through the manifest into the host folder')
        print('PASS  a skill installed on the worker is the coordinator\'s and comes back through the manifest')

        # A skip is kept with the library and reaches the worker through the manifest.
        assert listed('skill')['greeter']['gets']['host'] is True
        vendetta('share', 'host', '--skip', 'skill:greeter')
        wait_for(lambda: not copy.exists(), 'a skipped skill leaves the host folder')
        assert listed('skill')['greeter']['gets']['skipped'] is True
        assert 'skill:greeter' in json.loads((libraries[0]).read_text())['skip']
        vendetta('share', 'host', '--unskip', 'skill:greeter')
        wait_for(copy.is_file, 'an unskipped skill returns')
        print('PASS  a skip in the library leaves the skill out of the host folder and gives it back')

        # An MCP server local to the coordinator's host, called through the worker's relay.
        port_file = root / 'plain-port'
        stands.append(subprocess.Popen([sys.executable, str(STAND_IN), 'http', str(port_file), '-']))
        wait_for(port_file.exists, 'the stand-in server started')
        url = f'http://127.0.0.1:{port_file.read_text()}/mcp'
        vendetta('mcp', 'add', 'plain', url)
        wait_for(lambda: (shared / '.mcp.json').is_file()
                 and 'vendetta' in json.loads((shared / '.mcp.json').read_text()).get('mcpServers', {}),
                 'the host folder offers the gateway')
        entry = json.loads((shared / '.mcp.json').read_text())['mcpServers']['vendetta']
        gateway = Path(entry['args'][1])
        wait_for(gateway.exists, 'the worker\'s gateway socket exists')
        session = central_mcp.Session(gateway, agent.cli('caller')['stdout'].strip())
        session.call('initialize', {'protocolVersion': '2025-06-18'})
        tools = wait_for(lambda: session.call('tools/list')['result']['tools'], 'the tools are listed')
        assert [tool['name'] for tool in tools] == ['web_tool'], tools
        called = session.call('tools/call', {'name': 'web_tool', 'arguments': {}})
        assert 'result' in called and not called['result'].get('isError'), called
        print('PASS  a session on the worker called a server through the coordinator\'s gateway')

        # `mcp login`: the browser's way back is played here; its tokens last a minute, so the first use renews.
        oauth_state = root / 'oauth'
        oauth_state.mkdir()
        oauth_port = root / 'oauth-port'
        stands.append(subprocess.Popen([sys.executable, str(STAND_IN), 'oauth', str(oauth_port), str(oauth_state), '60']))
        wait_for(oauth_port.exists, 'the oauth stand-in started')
        shop = f'http://127.0.0.1:{oauth_port.read_text()}/mcp'
        vendetta('mcp', 'add', 'shop', shop)
        state = lambda name: listed('mcp')[name]['state']
        wait_for(lambda: (state('plain'), state('shop')) == ('ok', 'needs_sign_in'),
                 'the worker lists the states the coordinator\'s gateway found', 60)
        # No browser opens: `xdg-open` here does nothing.
        bin_dir = root / 'bin'
        bin_dir.mkdir()
        (bin_dir / 'xdg-open').write_text('#!/bin/sh\nexit 0\n')
        (bin_dir / 'xdg-open').chmod(0o755)
        login = subprocess.Popen([str(BINARY), '--config', str(world.config), 'mcp', 'login', 'shop'],
                                 env={**env, 'PATH': f'{bin_dir}:{env["PATH"]}'}, stdout=subprocess.PIPE,
                                 stderr=subprocess.PIPE, text=True, stdin=subprocess.DEVNULL)
        try:
            lines = []
            while not any(line.startswith('http://') for line in lines):
                line = login.stdout.readline()
                assert line, login.stderr.read()
                lines.append(line.strip())
            address = urllib.parse.urlsplit(next(line for line in lines if line.startswith('http://')))
            authorize = http.client.HTTPConnection(address.hostname, address.port, timeout=30)
            authorize.request('GET', f'{address.path}?{address.query}')
            back = authorize.getresponse()
            assert back.status == 302, back.status
            callback = urllib.parse.urlsplit(back.getheader('location'))
            returned = http.client.HTTPConnection(callback.hostname, callback.port, timeout=30)
            returned.request('GET', f'{callback.path}?{callback.query}')
            assert returned.getresponse().status == 200
            out, err = login.communicate(timeout=60)
            assert login.returncode == 0 and 'Signed in to shop' in out, (out, err)
        finally:
            if login.poll() is None:
                login.kill()
        assert listed('mcp')['shop'].get('oauth'), listed('mcp')
        shop_tools = wait_for(lambda: [tool['name'] for tool in session.call('tools/list')['result']['tools']
                                       if 'shop_tool' in tool['name']], 'the signed-in server\'s tools are listed', 60)
        called = session.call('tools/call', {'name': shop_tools[0], 'arguments': {}})
        assert 'result' in called and not called['result'].get('isError'), called
        grants = (oauth_state / 'grants').read_text().split()
        assert grants[0] == 'authorization_code' and 'refresh_token' in grants[1:], grants
        print('PASS  mcp login signed in, and the first use renewed the tokens')
        wait_for(lambda: state('shop') == 'ok', 'the signed-in server is ok')
        (oauth_state / 'revoked').touch()
        wait_for(lambda: state('shop') == 'refused', 'a sign-in the server turns down is a refused token', 120)
        print('PASS  mcp list says a server needs sign-in, is ok, and refused its token')

        # A server that registers no client: the owner's client id is used.
        given_port = root / 'given-port'
        given_state = root / 'given'
        given_state.mkdir()
        stands.append(subprocess.Popen([sys.executable, str(STAND_IN), 'oauth', str(given_port), str(given_state),
                                        '3600', 'owner-client']))
        wait_for(given_port.exists, 'the no-registration stand-in started')
        other = f'http://127.0.0.1:{given_port.read_text()}/mcp'
        vendetta('mcp', 'add', 'other', other)
        refused = subprocess.run([str(BINARY), '--config', str(world.config), 'mcp', 'login', 'other'], env=env,
                                 capture_output=True, text=True, stdin=subprocess.DEVNULL, timeout=60)
        assert refused.returncode != 0 and '--client-id' in refused.stderr, refused.stderr
        vendetta('mcp', 'remove', 'other')
        added = vendetta('mcp', 'add', 'other', other, '--oauth', '--client-id', 'owner-client')
        assert 'mcp login other' in added.stdout, added.stdout
        login = subprocess.Popen([str(BINARY), '--config', str(world.config), 'mcp', 'login', 'other'],
                                 env={**env, 'PATH': f'{bin_dir}:{env["PATH"]}'}, stdout=subprocess.PIPE,
                                 stderr=subprocess.PIPE, text=True, stdin=subprocess.DEVNULL)
        try:
            lines = []
            while not any(line.startswith('http://') for line in lines):
                line = login.stdout.readline()
                assert line, login.stderr.read()
                lines.append(line.strip())
            address = urllib.parse.urlsplit(next(line for line in lines if line.startswith('http://')))
            assert 'client_id=owner-client' in address.query, address.query
            authorize = http.client.HTTPConnection(address.hostname, address.port, timeout=30)
            authorize.request('GET', f'{address.path}?{address.query}')
            back = authorize.getresponse()
            assert back.status == 302, back.status
            callback = urllib.parse.urlsplit(back.getheader('location'))
            returned = http.client.HTTPConnection(callback.hostname, callback.port, timeout=30)
            returned.request('GET', f'{callback.path}?{callback.query}')
            assert returned.getresponse().status == 200
            out, err = login.communicate(timeout=60)
            assert login.returncode == 0 and 'Signed in to other' in out, (out, err)
        finally:
            if login.poll() is None:
                login.kill()
        assert (given_state / 'grants').read_text().split() == ['authorization_code']
        print('PASS  a server with no registration signs in with the owner\'s client id')

        # The tokens are in the coordinator's sealed vault, nowhere else.
        vault = next((root / 'c/state').rglob('MCP.vault'), None)
        assert vault is not None and vault.read_bytes()[:4] == b'VLS1', list((root / 'c/state').rglob('*.vault'))
        assert not list((world.root / 'state').rglob('MCP.vault'))
        issued = (oauth_state / 'issued').read_text().split() + (given_state / 'issued').read_text().split()
        session.close()
        for path in [*root.rglob('*'), *world.root.rglob('*')]:
            if path.is_file() and not path.is_socket() and path not in (oauth_state / 'issued', given_state / 'issued', vault):
                data = path.read_bytes()
                for token in issued:
                    assert token.encode() not in data, f'{path} holds a token'
        assert b'shop' not in vault.read_bytes(), 'the vault shows a title'
        print('PASS  the sign-in is sealed in the coordinator\'s local://MCP and nowhere else')

        # The owner's terminal on the joined worker (which runs no local-secrets) saves into the
        # coordinator's local://, a server's header names it, the owner confirms it, and the gateway
        # sends the value. No agent sees or saves there.
        session2 = central_mcp.Session(gateway, agent.cli('caller')['stdout'].strip())
        session2.call('initialize', {'protocolVersion': '2025-06-18'})
        value = 'tok-' + secrets.token_hex(12)
        keyed_port = root / 'keyed-port'
        stands.append(subprocess.Popen([sys.executable, str(STAND_IN), 'http', str(keyed_port), value]))
        wait_for(keyed_port.exists, 'the token-checking stand-in started')
        saved = subprocess.run([str(BINARY), '--config', str(world.config), 'secret', 'save', '--vault', 'local://MCP', '--title', 'keyed'],
                               env=env, input=value, capture_output=True, text=True, timeout=120)
        assert saved.returncode == 0, (saved.stdout, saved.stderr)
        assert value not in saved.stdout + saved.stderr
        assert 'local://MCP/keyed' in saved.stdout, saved.stdout
        assert list((root / 'c/state').rglob('MCP.vault')) and not list((world.root / 'state').rglob('MCP.vault'))
        found = agent.cli('search', 'keyed')
        assert 'keyed' not in found['stdout'], found
        refused = agent.cli('save', '--vault', 'local://MCP', '--title', 'sneaky', '--reason', 'test', '--wait', '0')
        assert refused['code'] != 0 and 'local://MCP/sneaky' not in refused['stdout'], refused
        vendetta('mcp', 'add', 'keyed', f'http://127.0.0.1:{keyed_port.read_text()}/mcp',
                 '--header', 'Authorization=Bearer {local://MCP/keyed}')
        pending = wait_for(lambda: world.owner('secret_policy').get('config_pending'), 'the header reference waits')
        world.owner('secret_policy_confirm', {'hash': pending['hash']})
        names = lambda: [tool['name'] for tool in session2.call('tools/list')['result']['tools']]
        wait_for(lambda: 'keyed__web_tool' in names(), 'the keyed server\'s tools are listed (its header carried the value)', 60)
        called = session2.call('tools/call', {'name': 'keyed__web_tool', 'arguments': {}})
        assert 'result' in called and not called['result'].get('isError'), called
        print('PASS  the owner saved into the coordinator\'s local:// from the joined worker and the gateway sent it')
        session2.close()
    finally:
        for stand in stands:
            stand.terminate()
            stand.wait()
        if coordinator and coordinator.poll() is None:
            coordinator.send_signal(signal.SIGTERM)
            coordinator.wait(timeout=30)
        world.close()
        shutil.rmtree(root, ignore_errors=True)
    print('PASS central coordinator')


if __name__ == '__main__':
    main()
