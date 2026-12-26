#!/usr/bin/env python3
"""The owner's MCP servers through an owned worker with no coordinator: one
tools plugin plays the gateway and the relay (it runs with no table).

Checks: `mcp add` refuses a literal secret header and an unencrypted remote
URL; an added server is listed, and the host target gets the gateway entry in
its Claude-layout folder; `mcp list` says each server's state (unknown until used, ok, needs sign-in, waiting for
the owner, token refused, couldn't start; unknown with the tools plugin off) and no secret of a URL; a session on the target's gateway socket lists the
server's tools and calls one once its first line names a live host agent, and a
session that names none is ended; the last server's removal ends the gateway and the folder stops offering it.

Usage, after cargo build --profile itest --locked: tests/central_mcp.py
"""
import json
import os
from pathlib import Path
import socket
import subprocess
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
from fixtures import build, waiting  # noqa: E402
import owned_worker  # noqa: E402
import secrets_world  # noqa: E402

BINARY = build.BIN / 'vendetta'
STAND_IN = Path(__file__).resolve().parent / 'stand_in_mcp.py'


def wait_for(predicate, description, timeout=30):
    return waiting.wait(predicate, description, timeout, every=.1)


class Session:
    """One MCP session on a gateway socket, as the bridge speaks it."""

    def __init__(self, path, token=None):
        self.sock = socket.socket(socket.AF_UNIX)
        self.sock.settimeout(30)
        self.sock.connect(str(path))
        self.reader = self.sock.makefile('r')
        self.next = 0
        if token:
            # The bridge's first line: the agent's caller token.
            self.sock.sendall((json.dumps({'jsonrpc': '2.0', 'method': 'notifications/vendetta/caller',
                                           'params': {'token': token}}) + '\n').encode())

    def call(self, method, params=None):
        self.next += 1
        ident = self.next
        self.sock.sendall((json.dumps({'jsonrpc': '2.0', 'id': ident, 'method': method,
                                       'params': params or {}}) + '\n').encode())
        while True:
            message = json.loads(self.reader.readline())
            if message.get('id') == ident:
                return message

    def close(self):
        self.sock.close()


def main():
    assert BINARY.exists(), 'Build first: cargo build --profile itest --locked'
    world = secrets_world.World('central-mcp')
    stands = []
    try:
        root = world.root
        env = world.env
        env['VENDETTA_TEST_SHARE_REREAD_MS'] = '200'
        env['VENDETTA_TEST_TOOLS_REPORT_MS'] = '200'
        config = world.config
        shared = world.state / 'tools/host/vendetta-tools/shared'
        port_file = root / 'port'
        stands.append(subprocess.Popen([sys.executable, str(STAND_IN), 'http', str(port_file), '-']))

        def vendetta(*args, check=True):
            ran = subprocess.run([str(BINARY), '--config', str(config), *args], env=env, capture_output=True,
                                 text=True, stdin=subprocess.DEVNULL, timeout=180)
            assert not check or ran.returncode == 0, (args, ran.stdout, ran.stderr)
            return ran

        def listed():
            return {row['name']: row for row in json.loads(vendetta('mcp', 'list', '--json').stdout)['servers']}

        wait_for(port_file.exists, 'the stand-in server started')
        url = f'http://127.0.0.1:{port_file.read_text()}/mcp'
        world.start()
        agent = world.agent('a1', 'alpha')
        refused = vendetta('mcp', 'add', 'bad', url, '--header', 'X-Api-Key=abc123', check=False)
        assert refused.returncode != 0 and 'secret reference' in refused.stderr, refused.stderr
        refused = vendetta('mcp', 'add', 'bad', 'http://mcp.example.com/mcp', check=False)
        assert refused.returncode != 0 and 'not encrypted' in refused.stderr, refused.stderr
        assert listed() == {}

        public = vendetta('mcp', 'add', 'open', 'https://mcp.example.com/mcp', '--caller', check=False)
        assert public.returncode != 0 and '--caller' in public.stderr and listed() == {}, public.stderr
        vendetta('mcp', 'add', 'stand', url)
        assert listed()['stand']['url'] == url and listed()['stand']['state'] == 'unknown', listed()
        duplicate = vendetta('mcp', 'add', 'stand', url, check=False)
        assert duplicate.returncode != 0 and 'already' in duplicate.stderr, duplicate.stderr

        # The host target gets the gateway entry, in Claude's plugin layout.
        wait_for(lambda: (shared / '.mcp.json').is_file()
                 and 'vendetta' in json.loads((shared / '.mcp.json').read_text())['mcpServers'],
                 'the host folder offers the gateway')
        entry = json.loads((shared / '.mcp.json').read_text())['mcpServers']['vendetta']
        assert entry['type'] == 'stdio' and entry['args'][0] == 'mcp-bridge', entry
        gateway = Path(entry['args'][1])
        wait_for(gateway.exists, 'the target gateway socket exists')

        # A session that names no agent is ended before any MCP.
        nameless = Session(gateway)
        nameless.sock.sendall(b'{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}\n')
        assert nameless.reader.readline() == '', 'a session with no caller was served'
        nameless.close()

        # A live host agent's session lists the server's tools and calls one.
        token = agent.cli('caller')['stdout'].strip()
        session = Session(gateway, token)
        init = session.call('initialize', {'protocolVersion': '2025-06-18'})
        assert init['result']['serverInfo']['name'] == 'vendetta', init
        tools = wait_for(lambda: session.call('tools/list')['result']['tools'], 'the tools are listed')
        assert [tool['name'] for tool in tools] == ['web_tool'], tools
        called = session.call('tools/call', {'name': 'web_tool', 'arguments': {}})
        assert 'result' in called and not called['result'].get('isError'), called

        # Each server's state, as the gateway found it for that session.
        wait_for(lambda: listed()['stand']['state'] == 'ok', 'a server that answers is ok')
        asks_port, dead_port = root / 'asks-port', waiting.free_port()
        asks = subprocess.Popen([sys.executable, str(STAND_IN), 'http', str(asks_port), 'WANTED'])
        stands.append(asks)
        wait_for(asks_port.exists, 'the token-checking stand-in started')
        guarded = f'http://127.0.0.1:{asks_port.read_text()}/mcp'
        vendetta('mcp', 'add', 'asks', guarded)
        vendetta('mcp', 'add', 'url-keyed', guarded + '?api_key=hunter2')
        vendetta('mcp', 'add', 'keyed', guarded, '--header', 'Authorization=Bearer {test://Agents/npm/token}')
        vendetta('mcp', 'add', 'gone', f'http://127.0.0.1:{dead_port}/mcp')
        states = lambda: {name: row['state'] for name, row in listed().items()}
        wanted = {'stand': 'ok', 'asks': 'needs_sign_in', 'keyed': 'needs_confirm', 'gone': 'failed',
                  'url-keyed': 'refused'}
        wait_for(lambda: states() == wanted, 'each server has its state', 60)
        text = vendetta('mcp', 'list').stdout
        assert 'needs sign-in: `vendetta mcp login asks`' in text and "couldn't start" in text, text
        assert 'token refused: check the key in its URL' in text, text
        assert 'hunter2' not in text + json.dumps(listed()) and 'api_key=…' in text, text
        pending = json.loads(vendetta('secret', 'confirm', '--json').stdout)
        vendetta('secret', 'confirm', '--hash', pending['hash'])
        wait_for(lambda: states()['keyed'] == 'refused', 'a header the server turns down is a refused token', 60)
        for extra in ('asks', 'keyed', 'gone', 'url-keyed'):
            vendetta('mcp', 'remove', extra)

        # Who gets it, and a skip: the owner's own agents lose the server, then get it again.
        assert listed()['stand']['gets'] == {'host': True, 'skipped': False, 'to': []}, listed()
        said = vendetta('share', 'host', '--skip', 'mcp:stand').stdout
        assert 'mcp:stand' in said, said
        assert listed()['stand']['gets']['skipped'] is True and listed()['stand']['gets']['host'] is False
        # The only server skipped, the folder stops offering the gateway, as when it is removed.
        offered = lambda: 'vendetta' in json.loads((shared / '.mcp.json').read_text()).get('mcpServers', {})
        wait_for(lambda: not offered(), 'a skipped server leaves the folder')
        session.close()
        refused = vendetta('share', 'host', '--skip', 'brave', check=False)
        assert refused.returncode != 0, refused.stdout
        refused = vendetta('share', 'host', '--mcp', 'stand', check=False)
        assert refused.returncode != 0 and '--skip' in refused.stderr, refused.stderr
        vendetta('share', 'host', '--unskip', 'mcp:stand')
        wait_for(offered, 'the folder offers the gateway again')
        wait_for(gateway.exists, 'the gateway socket is back')
        session = Session(gateway, token)
        session.call('initialize', {'protocolVersion': '2025-06-18'})
        wait_for(lambda: [tool['name'] for tool in session.call('tools/list')['result']['tools']] == ['web_tool'],
                 'the server\'s tools are back')
        assert listed()['stand']['gets']['skipped'] is False

        # With the tools plugin off the server is still listed, its state unknown.
        written = config.read_text()
        config.write_text(written + '\n[plugins.tools]\nenabled = false\n')
        world.restart()
        listing = wait_for(lambda: (lambda said: said if said.get('unavailable') else None)(
            json.loads(vendetta('mcp', 'list', '--json').stdout)), 'the listing says the plugin is off')
        assert [row['state'] for row in listing['servers']] == ['unknown'], listing
        assert "No server's state is known" in vendetta('mcp', 'list').stdout
        config.write_text(written)
        world.restart()
        wait_for(lambda: 'unavailable' not in json.loads(vendetta('mcp', 'list', '--json').stdout),
                 'the tools plugin is back')

        # Removing the last server ends the gateway: the session ends and the entry goes.
        vendetta('mcp', 'remove', 'stand')
        assert listed() == {}
        wait_for(lambda: 'vendetta' not in json.loads((shared / '.mcp.json').read_text()).get('mcpServers', {})
                 if (shared / '.mcp.json').exists() else True, 'the folder stops offering the gateway')
        session.close()

        # Header reference reporting: pending, already confirmed, not a secret, and two servers.
        gw_out = vendetta('mcp', 'add', 'gateway', url,
                          '--header', 'Authorization=Bearer {test://Vault/Gateway}').stdout
        assert 'gateway' in gw_out and 'test://Vault/Gateway' in gw_out and 'pending' in gw_out, gw_out
        assert 'vendetta secret confirm' in gw_out, gw_out

        brave_out = vendetta('mcp', 'add', 'brave', url,
                             '--header', 'Authorization=Bearer {test://Vault/Brave}',
                             '--header', 'Accept=application/json').stdout
        assert 'brave' in brave_out and 'test://Vault/Brave' in brave_out and 'pending' in brave_out, brave_out
        assert 'vendetta secret confirm' in brave_out, brave_out
        assert 'Accept' in brave_out and 'not a secret' in brave_out, brave_out
        assert 'gateway' not in brave_out, brave_out

        # Confirm gateway and brave, then add a pending third server `other` and re-add brave:
        # brave's own reference must report `already confirmed` and never print `other`.
        pending = json.loads(vendetta('secret', 'confirm', '--json').stdout)
        vendetta('secret', 'confirm', '--hash', pending['hash'])
        vendetta('mcp', 'add', 'other', url, '--header', 'Authorization=Bearer {test://Vault/Other}')
        vendetta('mcp', 'remove', 'brave')
        brave_again = vendetta('mcp', 'add', 'brave', url,
                               '--header', 'Authorization=Bearer {test://Vault/Brave}').stdout
        assert 'brave' in brave_again and 'test://Vault/Brave' in brave_again, brave_again
        assert 'already confirmed' in brave_again and 'pending' not in brave_again, brave_again
        assert 'other' not in brave_again, brave_again

        for extra in ('gateway', 'brave', 'other'):
            vendetta('mcp', 'remove', extra)
    finally:
        for stand in stands:
            stand.terminate()
            stand.wait()
        world.close()
    print('PASS central mcp')


if __name__ == '__main__':
    main()
