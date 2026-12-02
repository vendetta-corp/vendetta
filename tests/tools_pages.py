#!/usr/bin/env python3
"""The MCP gateway's pages, as the worker publishes them, on an owned worker
supervising the real `vendetta-tools` with a stand-in stdio server and a
person, ana, added by `vendetta people add`; stand-ins only.

Checks: the worker's `ui_page` gives the MCP gateway page (the server Ready
with its tools, who gets what) and ana's tool picker, the server's tools
listed by the browse an open page asks for; a tool's switch (`ui_call`)
shares it with ana in the sharing store and her sandbox's folder gets the
gateway; the server's All switch shares it whole and locks its tools on;
Add a server writes `[plugins.tools.upstreams.NAME]` into the config, the
rest kept, and it shows waiting for its token; Remove takes it out again;
and a caller that is not the owner is refused both the page and its
switches.

Usage: tests/tools_pages.py
"""
import contextlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
import owned_worker  # noqa: E402
from people import People, short_runtime  # noqa: E402
from shared_tools import (BINARY, STAND_IN, TOOLS, admin_env, sandbox_target, proxy_table,  # noqa: E402
                          tools_table, wait)


def page(control, name):
    return control.call('ui_page', {'plugin': 'vendetta', 'page': name}, timeout=30)


def nodes(control, name):
    return page(control, name)['nodes']


def press(control, name, node, **extra):
    return control.call('ui_call', {'plugin': 'vendetta', 'page': name, 'node': node, **extra}, timeout=30)


def main():
    for binary in (BINARY, TOOLS):
        assert binary.is_file(), f'Build the test binaries first: {binary}'
    scratch = Path(tempfile.mkdtemp(prefix='mxtp-'))
    runtime_dir = short_runtime('mxt-')
    admin = scratch / 'admin'
    (admin / 'claude/skills').mkdir(parents=True)
    tools = admin / 'tools.json'
    tools.write_text(json.dumps(['ping', 'pong']))
    claude_json = admin / 'claude.json'
    claude_json.write_text(json.dumps({'mcpServers': {'stand': {
        'command': sys.executable, 'args': [str(STAND_IN), 'stdio', str(tools)]}}}))
    env = admin_env(scratch, runtime_dir)
    tmux = runtime_dir / 'tmux.sock'
    config = scratch / 'georgi.toml'
    config.write_text(owned_worker.tmux_table(tmux) + proxy_table(scratch) + tools_table(scratch, admin, claude_json))
    people = People(scratch, BINARY, env, config)
    stack = contextlib.ExitStack()
    try:
        subprocess.run(['tmux', '-S', str(tmux), '-f', '/dev/null', 'new-session', '-d', '-s', 'georgi',
                        '-x', '120', '-y', '40', '-c', str(scratch)], env=env, check=True)
        stack.enter_context(owned_worker.worker(BINARY, tmux, config, env, scratch / 'georgi.log'))
        stack.callback(people.stop)
        ana_env = people.add('ana', 'Ana')
        georgi = owned_worker.Control(env, 'pages-test')
        ana = owned_worker.Control(ana_env, 'pages-test')
        shop = sandbox_target(ana, people, 'ana', 'shop')
        log = lambda: (scratch / 'georgi.log').read_text(errors='replace')[-3000:]

        gateway = wait(lambda: (lambda n: n if n.get('server:stand', {}).get('status') == 'Ready' else None)(
            nodes(georgi, 'mcp-gateway')), lambda: f'the gateway never showed stand ready\n{log()}')
        assert gateway['server:stand']['detail'] == 'Command · 2 tools · from your Claude', gateway['server:stand']
        assert gateway['who:tools-ana']['text'] == 'Nothing picked', gateway['who:tools-ana']
        assert gateway['who:tools-ana']['on'] == {'page': 'tools-ana'}
        picker = wait(lambda: (lambda n: n if 'tool:stand/ping' in n else None)(nodes(georgi, 'tools-ana')),
                      'ana\'s picker never listed stand\'s tools')
        assert picker['head']['subtitle'] == '0 of 2 tools', picker['head']
        print('PASS the gateway page shows the server ready with its tools, and ana\'s picker lists them')

        press(georgi, 'tools-ana', 'tool:stand/ping')
        entries = json.loads((scratch / 'g/state/vendetta/sharing.json').read_text())['entries']
        assert {'to': 'person:ana', 'what': 'tool:stand/ping'} in entries, entries
        wait(lambda: 'vendetta' in json.loads((shop / 'shared/plugin/.mcp.json').read_text())['mcpServers'],
             'ana\'s sandbox never got the gateway')
        wait(lambda: nodes(georgi, 'tools-ana')['tool:stand/ping']['value'] is True, 'the switch never showed on')
        press(georgi, 'tools-ana', 'all:stand')
        picker = wait(lambda: (lambda n: n if n['all:stand']['value'] is True else None)(nodes(georgi, 'tools-ana')),
                      'the All switch never showed on')
        assert picker['tool:stand/pong'].get('locked') is True and picker['tool:stand/pong']['value'] is True
        assert picker['head']['subtitle'] == '2 of 2 tools', picker['head']
        print('PASS a tool\'s switch shares it with ana and her sandbox gets the gateway; All shares the '
              'server whole, its tools locked on')

        before = config.read_text()
        press(georgi, 'mcp-gateway', 'servers:add', choice=0,
              context={'fields': {'name': 'homelab', 'url': 'https://gateway.example/mcp',
                                  'token': 'pass://Homelab/Gateway'}})
        added = config.read_text()
        assert added.startswith(before) and added[len(before):] == (
            '\n[plugins.tools.upstreams.homelab]\nurl = "https://gateway.example/mcp"\n'
            'token = { secret = "pass://Homelab/Gateway" }\n'), added[len(before):]
        homelab = wait(lambda: nodes(georgi, 'mcp-gateway').get('server:homelab'),
                       lambda: f'the added server never showed\n{log()}', timeout=60)
        assert homelab['status'] in ('Waiting for its token',), homelab
        assert homelab['actions'][0]['label'] == 'Remove'
        print('PASS Add a server writes its table into the config, the rest kept, and it waits for its token')

        press(georgi, 'mcp-gateway', 'server:homelab', item=0, choice=0)
        assert config.read_text() == before, config.read_text()
        wait(lambda: 'server:homelab' not in nodes(georgi, 'mcp-gateway'), 'the removed server stayed', timeout=60)
        print('PASS Remove takes it out of the config again')

        refused = owned_worker.call_without_terminal(env, 'ui_page', {'plugin': 'vendetta', 'page': 'tools-ana'})
        assert 'owner_only' in json.dumps(refused), refused
        refused = owned_worker.call_without_terminal(env, 'ui_call', {'plugin': 'vendetta', 'page': 'tools-ana',
                                                                      'node': 'all:stand'})
        assert 'owner_only' in json.dumps(refused), refused
        assert {'to': 'person:ana', 'what': 'mcp:stand'} in json.loads(
            (scratch / 'g/state/vendetta/sharing.json').read_text())['entries']
        print('PASS a caller that is not the owner is refused the page and its switches')
        for control in (georgi, ana):
            control.close()
    finally:
        stack.close()
        subprocess.run(['tmux', '-S', str(tmux), 'kill-server'], capture_output=True)
        shutil.rmtree(runtime_dir, ignore_errors=True)
        if os.environ.get('TOOLS_KEEP'):
            print('kept', scratch)
        else:
            shutil.rmtree(scratch, ignore_errors=True)


if __name__ == '__main__':
    try:
        main()
    except AssertionError as error:
        print(f'FAIL {error}', file=sys.stderr)
        sys.exit(1)
