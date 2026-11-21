#!/usr/bin/env python3
"""The admin's skills and MCP servers, shared one by one, on owned workers and
stand-ins only.

The admin is the test's login name, whose owned worker supervises the real
`vendetta-claude-proxy` reading fixture skills and a fixture `.claude.json`
(never the owner's). ana and bo are people added by the real `vendetta
instance add` (tests/people.py): workers under the test's account, with no
host Claude. What is shared reaches a person's machines: each asks the
admin's proxies for its targets (`proxy_target`, through her worker), and the
proxy keeps the target's `shared/` folder, which the machine mounts at
/run/vendetta-claude. The servers are stand-ins: a stdio one that says the mark
its environment gave it, and a loopback streamable-HTTP one that answers only
the admin's bearer token.

Checks: the inventory lists names and states only; nothing is shared until
picked; a picked skill is copied into ana's machine target and a picked server
bridged, run as the admin with the admin's environment and headers, which never
reach her side; a skill holding a secret is never shared; the admin's changes
reach her without restarts (a new skill listed, an edited one copied again, a
changed server listed again through `list_changed`, a removed one empty and
refused, and unpicked once gone past the grace; one that cannot start told as such,
its cause only in the admin's log; so adding it back shares nothing,
while a config caught half-written unpicks nothing); the host's Claude folders are never taken as hers, and her Connections
list what she is given; everyone's
picks reach her and bo but ana's alone never reach bo; a reload asked for her
answers; unsharing takes it away; and no mark or token reaches a log.

Usage: tests/shared_tools.py
"""
import contextlib
import json
import os
from pathlib import Path
import queue
import shutil
import subprocess
import sys
import tempfile
import threading
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
import owned_worker  # noqa: E402
from people import People, short_runtime  # noqa: E402
from fixtures import build  # noqa: E402

ROOT = Path(__file__).resolve().parents[1]
BINARY = build.BIN / 'vendetta'
PROXY = build.BIN / 'vendetta-claude-proxy'
STAND_IN = Path(__file__).resolve().parent / 'stand_in_mcp.py'
MARK = 'ADMIN-ONLY-MARK-' + 'm' * 16
BEARER = 'ADMIN-ONLY-BEARER-' + 'b' * 16
# How long a deleted item stays picked, in seconds, and (in admin_env) the admin's status pass,
# which unpicks it and asks each person what clashes: 60 s and 15 s, shortened for owned workers.
GRACE = 2


def wait(predicate, what, timeout=30):
    deadline = time.monotonic() + timeout
    while True:
        result = predicate()
        if result:
            return result
        assert time.monotonic() < deadline, what() if callable(what) else what
        time.sleep(.25)


def skill(folder, name, description, extra=None):
    (folder / name).mkdir(parents=True, exist_ok=True)
    (folder / name / 'SKILL.md').write_text(
        f'---\nname: {name}\ndescription: {description}\n---\nUse it well.\n')
    for path, text in (extra or {}).items():
        (folder / name / path).write_text(text)


class Bridge:
    """`vendetta mcp-bridge` as Claude runs it: JSON-RPC lines on its stdio."""

    def __init__(self, socket, env):
        self.process = subprocess.Popen([str(BINARY), 'mcp-bridge', str(socket)], env=env,
                                        stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
        self.lines = queue.Queue()
        threading.Thread(target=self.read, daemon=True).start()
        self.next = 0

    def read(self):
        for line in self.process.stdout:
            self.lines.put(json.loads(line))

    def send(self, message):
        self.process.stdin.write(json.dumps(message) + '\n')
        self.process.stdin.flush()

    def until(self, predicate, what, timeout=30):
        deadline = time.monotonic() + timeout
        while True:
            try:
                message = self.lines.get(timeout=max(.1, deadline - time.monotonic()))
            except queue.Empty:
                raise AssertionError(f'The bridge never said: {what}')
            if predicate(message):
                return message
            assert time.monotonic() < deadline, f'The bridge never said: {what}'

    def call(self, method, params=None, timeout=30):
        self.next += 1
        ident = self.next
        self.send({'jsonrpc': '2.0', 'id': ident, 'method': method, 'params': params or {}})
        return self.until(lambda m: m.get('id') == ident, f'an answer to {method}', timeout)

    def start(self):
        answer = self.call('initialize', {'protocolVersion': '2025-06-18', 'capabilities': {},
                                          'clientInfo': {'name': 'test', 'version': '1'}})
        self.send({'jsonrpc': '2.0', 'method': 'notifications/initialized'})
        return answer

    def tools(self):
        return sorted(tool['name'] for tool in self.call('tools/list')['result']['tools'])

    def close(self):
        self.process.stdin.close()
        self.process.terminate()
        self.process.wait(timeout=10)


def admin_env(scratch, runtime_dir):
    """The admin's environment: the test's own state, config, and runtime,
    and a Claude folder of the test's (a person's worker, which inherits it,
    reads its own names there)."""
    env = {key: value for key, value in os.environ.items()
           if key not in ('TMUX', 'TMUX_PANE', 'VENDETTA_CONTROL_SOCKET', 'VENDETTA_CONFIG')
           and not key.startswith(('CLAUDE', 'ANTHROPIC'))}
    home = scratch / 'g'
    env.update(XDG_STATE_HOME=str(home / 'state'), XDG_CONFIG_HOME=str(home / 'config'),
               XDG_RUNTIME_DIR=str(runtime_dir), CLAUDE_CONFIG_DIR=str(scratch / 'host-claude'),
               VENDETTA_SHARE_GRACE_TEST=str(GRACE), VENDETTA_TEST_SHARED_STATUS_MS='500',
               # The proxy's read of the admin's skills and servers (3 s) and report (2 s), and
               # how long a bridge waits for a server's socket before it is gone (10 s).
               VENDETTA_TEST_SHARE_REREAD_MS='500', VENDETTA_TEST_PROXY_REPORT_MS='250',
               VENDETTA_TEST_BRIDGE_GONE_MS='2000',
               # People added are linked within a quarter second, not five.
               VENDETTA_TEST_PEER_RELOAD_MS='250')
    (home / 'state/vendetta').mkdir(parents=True, mode=0o700)
    (home / 'state').chmod(0o700)
    (scratch / 'host-claude/skills').mkdir(parents=True)
    return env


def proxy_table(scratch, admin, claude_json):
    return f"""
[plugins.claude-proxy]
credentials = "{scratch / 'no-credentials.json'}"
claude = "/bin/false"
upstream = "http://127.0.0.1:9"

[plugins.claude-proxy.share]
claude_dir = "{admin / 'claude'}"
agents_dir = "{admin / 'agents'}"
claude_json = "{claude_json}"

[instances]
display_name = "Georgi"
"""


def machine_target(control, people, name, machine):
    """`name`'s machine's target at the admin's proxy, asked for as their
    machine asks before its container exists: its folder."""
    def ask():
        # Their link to the admin may still be coming up.
        frame = control.receive(control.send('proxy_target', {'machine': machine}))
        return frame.get('result')
    asked = wait(ask, f'{name}\'s worker never got a target for {machine}', timeout=60)
    folder = people.root(name) / 'targets/machines' / machine
    assert asked == {'claude': str(folder), 'git': str(people.root(name) / 'targets/git' / machine),
                     'git_served': False}, asked
    return folder


def inside(target, path):
    """A path as the target's machine sees it, on the host."""
    return target / Path(path).relative_to('/run/vendetta-claude')


def main():
    for binary in (BINARY, PROXY):
        assert binary.is_file(), f'Build the test binaries first: {binary}'
    scratch = Path(tempfile.mkdtemp(prefix='mxshare-'))
    runtime_dir = short_runtime('mxs-')
    admin = scratch / 'admin'
    skills = admin / 'claude/skills'
    agents = admin / 'agents/skills'
    skills.mkdir(parents=True)
    skill(agents, 'linked', 'A skill linked from agents')
    (skills / 'linked').symlink_to(agents / 'linked')
    skill(skills, 'notes', 'Take notes well')
    skill(skills, 'leaky', 'Holds a token', {'setup.md': 'token: "ghp_' + 'A' * 36 + '"\n'})
    skill(skills, 'vendetta', 'Never listed: every instance has its own')
    tools = admin / 'tools.json'
    tools.write_text(json.dumps(['ping']))
    port_file = scratch / 'web.port'
    web = subprocess.Popen([sys.executable, str(STAND_IN), 'http', str(port_file), BEARER])
    port = wait(lambda: port_file.exists() and port_file.read_text(), 'the stand-in HTTP server')
    claude_json = admin / 'claude.json'

    def servers(mark=MARK, with_web=True, broken=None):
        listed = {
            'stand': {'command': sys.executable, 'args': [str(STAND_IN), 'stdio', str(tools)],
                      'env': {'STAND_MARK': mark}},
            'old': {'type': 'sse', 'url': 'http://127.0.0.1:9/sse'},
        }
        if broken == 'missing':
            listed['broken'] = {'command': str(scratch / 'no-such-server-BROKEN-PATH')}
        elif broken == 'fixed':
            listed['broken'] = {'command': sys.executable, 'args': [str(STAND_IN), 'stdio', str(tools)]}
        if with_web:
            listed['web'] = {'type': 'http', 'url': f'http://127.0.0.1:{port}/mcp',
                             'headers': {'Authorization': f'Bearer {BEARER}'}}
        temporary = claude_json.with_suffix('.tmp')
        temporary.write_text(json.dumps({'mcpServers': listed}))
        temporary.replace(claude_json)
    servers()
    env = admin_env(scratch, runtime_dir)
    tmux = runtime_dir / 'tmux.sock'
    config = scratch / 'georgi.toml'
    config.write_text(owned_worker.tmux_table(tmux) + proxy_table(scratch, admin, claude_json))
    people = People(scratch, BINARY, env, config)
    own_skills = scratch / 'host-claude/skills'
    mcp_of = lambda plugin: (json.loads((plugin / '.mcp.json').read_text())['mcpServers']
                             if (plugin / '.mcp.json').exists() else None)
    skills_of = lambda plugin: (sorted(path.name for path in (plugin / 'skills').iterdir()
                                       if not path.name.startswith('.'))
                                if (plugin / 'skills').exists() else None)
    bridges = []
    stack = contextlib.ExitStack()
    try:
        subprocess.run(['tmux', '-S', str(tmux), '-f', '/dev/null', 'new-session', '-d', '-s',
                        'georgi', '-x', '120', '-y', '40', '-c', str(scratch)], env=env, check=True)
        stack.enter_context(owned_worker.worker(BINARY, tmux, config, env, scratch / 'georgi.log'))
        stack.callback(people.stop)
        ana_env = people.add('ana', 'Ana')
        bo_env = people.add('bo', 'Bo')
        georgi = owned_worker.Control(env, 'shared-test')
        ana = owned_worker.Control(ana_env, 'shared-test')
        bo = owned_worker.Control(bo_env, 'shared-test')
        log = lambda: (scratch / 'georgi.log').read_text(errors='replace')[-3000:]

        items = wait(lambda: (lambda listed: listed if listed['plugin'] == 'running' and listed['mcp'] else None)(
            georgi.call('share_items')), lambda: f'No inventory from the plugin:\n{log()}')
        text = json.dumps(items)
        assert [s['name'] for s in items['skills']] == ['leaky', 'linked', 'notes'], items['skills']
        leaky = next(s for s in items['skills'] if s['name'] == 'leaky')
        assert leaky['state'] == 'refused' and 'leaky/setup.md' in leaky['reason'], leaky
        assert {s['name']: s['state'] for s in items['mcp']} == {'old': 'refused', 'stand': 'ok', 'web': 'ok'}
        for secret in (MARK, BEARER, 'ghp_', str(STAND_IN), str(port)):
            assert secret not in text, f'{secret} reached the inventory'
        print('PASS the inventory lists names and states only; a skill holding a token and an SSE server '
              'cannot be shared')

        # A person has no host Claude: what is shared reaches their machines'
        # targets, which their worker asks the admin's proxy for.
        ana_shop = machine_target(ana, people, 'ana', 'shop')
        bo_shop = machine_target(bo, people, 'bo', 'shop')
        ana_plugin = ana_shop / 'shared/plugin'
        bo_plugin = bo_shop / 'shared/plugin'
        wait(lambda: mcp_of(ana_plugin) == {} and skills_of(ana_plugin) == [],
             lambda: f'ana\'s plugin is not empty before any pick:\n{log()}')
        for path in (ana_shop, ana_shop / 'shared', ana_plugin):
            assert path.stat().st_mode & 0o777 == 0o700, (path, oct(path.stat().st_mode))
        print('PASS nothing is shared until picked: a person\'s machine target, made through her worker\'s '
              'proxy_target, starts empty and private')

        for item in ('skill:notes', 'mcp:stand', 'mcp:web', 'skill:leaky'):
            georgi.call('instance_share_item', {'name': 'ana', 'item': item, 'on': True})
        wait(lambda: skills_of(ana_plugin) == ['notes'] and set(mcp_of(ana_plugin) or {}) == {'stand', 'web'},
             lambda: f'ana did not get her picks: {skills_of(ana_plugin)} {mcp_of(ana_plugin)}\n{log()}')
        assert 'Take notes well' in (ana_plugin / 'skills/notes/SKILL.md').read_text()
        plugin_text = ''.join(path.read_text() for path in ana_plugin.rglob('*') if path.is_file())
        for secret in (MARK, BEARER, str(STAND_IN), str(port)):
            assert secret not in plugin_text, f'{secret} reached ana\'s plugin'
        assert skills_of(bo_plugin) in (None, []), 'bo got ana\'s picks'
        entries = mcp_of(ana_plugin)
        assert all(entry['command'] == '/usr/local/bin/vendetta' and entry['args'][0] == 'mcp-bridge'
                   for entry in entries.values()), entries
        sockets = {name: inside(ana_shop, entry['args'][1]) for name, entry in entries.items()}
        wait(lambda: all(path.is_socket() for path in sockets.values()), 'the bridge sockets in ana\'s target')
        stand = Bridge(sockets['stand'], ana_env)
        bridges.append(stand)
        assert stand.start()['result']['serverInfo']['name'] == 'stand-in'
        assert stand.tools() == ['ping']
        called = stand.call('tools/call', {'name': 'ping', 'arguments': {}})
        assert called['result']['content'][0]['text'] == f'STAND-RESULT-ping-{MARK}', called
        webby = Bridge(sockets['web'], ana_env)
        bridges.append(webby)
        webby.start()
        assert webby.tools() == ['web_tool']
        called = webby.call('tools/call', {'name': 'web_tool', 'arguments': {}})
        assert called['result']['content'][0]['text'] == 'STAND-RESULT-web_tool-http', called
        target_text = b''.join(path.read_bytes() for path in ana_shop.rglob('*') if path.is_file())
        for secret in (MARK, BEARER):
            assert secret.encode() not in target_text, f'{secret} reached ana\'s target'
        print('PASS a picked skill is copied into ana\'s machine target and picked servers run as the admin, '
              'with the admin\'s environment and headers, which never reach her side')

        in_use = lambda: next((t.get('mcp_in_use') for t in georgi.call('claude_login')['targets']
                               if t['id'] == 'instance:ana/machine:shop'), None)
        wait(lambda: in_use() == {'stand': 1, 'web': 1}, lambda: f'in use: {in_use()}', timeout=15)
        second = Bridge(sockets['stand'], ana_env)
        bridges.append(second)
        second.start()
        wait(lambda: in_use() == {'stand': 2, 'web': 1}, lambda: f'in use: {in_use()}', timeout=15)
        second.close()
        bridges.remove(second)
        wait(lambda: in_use() == {'stand': 1, 'web': 1}, lambda: f'in use: {in_use()}', timeout=15)
        print('PASS the proxy counts each shared server\'s sessions in ana\'s machine, counts only')

        skill(skills, 'fresh', 'Written just now')
        wait(lambda: any(s['name'] == 'fresh' for s in georgi.call('share_items')['skills']),
             'a new skill never reached the picker', timeout=15)
        skill(skills, 'notes', 'Take notes better')
        wait(lambda: 'Take notes better' in (ana_plugin / 'skills/notes/SKILL.md').read_text(),
             'an edited skill was not copied again', timeout=15)
        print('PASS a new skill reaches the picker, and an edited one reaches ana, with no restart')

        servers(mark='SECOND-MARK')
        stand.until(lambda m: m.get('method') == 'notifications/tools/list_changed',
                    'list_changed after the definition changed', timeout=20)
        called = stand.call('tools/call', {'name': 'ping', 'arguments': {}})
        assert called['result']['content'][0]['text'] == 'STAND-RESULT-ping-SECOND-MARK', called
        print('PASS a changed server reaches ana\'s connected bridge, which lists it again with no restart')

        servers(mark='SECOND-MARK', broken='missing')
        wait(lambda: any(s['name'] == 'broken' for s in georgi.call('share_items')['mcp']),
             'the server that cannot start never reached the picker', timeout=15)
        for person in ('ana', '_machines'):
            georgi.call('instance_share_item', {'name': person, 'item': 'mcp:broken', 'on': True})
        wait(lambda: 'broken' in (mcp_of(ana_plugin) or {}), 'the server never reached ana\'s plugin', timeout=15)
        broken_socket = inside(ana_shop, mcp_of(ana_plugin)['broken']['args'][1])
        wait(lambda: broken_socket.is_socket(), 'the broken server\'s socket in ana\'s target')
        broken = Bridge(broken_socket, ana_env)
        bridges.append(broken)
        assert 'result' in broken.start(), 'the handshake was not answered'
        assert broken.tools() == []
        refused = broken.call('tools/call', {'name': 'ping', 'arguments': {}})
        assert refused['error']['message'] == 'broken couldn\'t start on Georgi\'s side', refused
        assert 'changed while' not in json.dumps(refused) and 'BROKEN-PATH' not in json.dumps(refused)
        wait(lambda: 'broken: start the server' in log(), 'the cause is not in the admin\'s log', timeout=15)
        item = wait(lambda: next((s for s in georgi.call('share_items')['mcp']
                                  if s['name'] == 'broken' and s['state'] == 'failed'), None),
                    'the picker never said the server would not start', timeout=15)
        assert item['reason'].startswith('Couldn\'t start') and 'BROKEN-PATH' not in item['reason'], item
        row = next(i for i in georgi.call('share_picker', {'name': '_machines'})['items'] if i['id'] == 'mcp:broken')
        assert row['status'] == 'unavailable' and row['detail'].startswith('Couldn\'t start'), row
        assert 'unshare' in row['actions'], 'a server that would not start can no longer be unshared'
        servers(mark='SECOND-MARK', broken='fixed')
        wait(lambda: any(s['name'] == 'broken' and s['state'] == 'ok' for s in georgi.call('share_items')['mcp']),
             'a fixed server still reads as failing', timeout=15)
        broken.close()
        bridges.remove(broken)
        for person in ('ana', '_machines'):
            georgi.call('instance_share_item', {'name': person, 'item': 'mcp:broken', 'on': False})
        print('PASS a server that cannot start is told as such on ana\'s side, its cause only in the admin\'s '
              'log, and the picker shows it unavailable until it can start')

        servers(mark='SECOND-MARK', with_web=False)
        wait(lambda: set(mcp_of(ana_plugin)) == {'stand'}, 'a removed server stayed in ana\'s plugin', timeout=15)
        webby.until(lambda m: m.get('method') == 'notifications/tools/list_changed',
                    'list_changed after the server went', timeout=20)
        assert webby.tools() == []
        refused = webby.call('tools/call', {'name': 'web_tool', 'arguments': {}})
        assert 'not shared' in refused['error']['message'], refused
        assert not any(s['name'] == 'web' for s in georgi.call('share_items')['mcp'])
        print('PASS a server the admin removes leaves ana: empty, refused, and gone from her plugin')

        picks_file = scratch / 'g/state/vendetta/shared-items.json'
        picked = lambda: json.loads(picks_file.read_text())['people'].get('ana', {}).get('mcp', [])
        wait(lambda: 'web' not in picked(), 'a deleted server stayed picked', timeout=45)
        assert 'stand' in picked(), picked()
        servers(mark='SECOND-MARK')
        wait(lambda: any(s['name'] == 'web' for s in georgi.call('share_items')['mcp']),
             'the server added back never reached the picker', timeout=15)

        def sentinel_skill(name):
            """A skill picked for ana, once in her plugin: the targets that brought it are the
            worker's from after anything done before."""
            skill(skills, name, 'A sentinel')
            wait(lambda: any(s['name'] == name for s in georgi.call('share_items')['skills']),
                 f'the skill {name} never reached the picker', timeout=15)
            georgi.call('instance_share_item', {'name': 'ana', 'item': f'skill:{name}', 'on': True})
            wait(lambda: name in (skills_of(ana_plugin) or []), f'ana never got {name}', timeout=15)

        def sentinel_gone(name):
            """Deletes the sentinel skill and waits for the status pass that unpicks it, past the
            grace, to reach ana's plugin: what that pass would unpick or leave out, it has."""
            shutil.rmtree(skills / name)
            wait(lambda: name not in json.loads(picks_file.read_text())['people'].get('ana', {}).get('skills', []),
                 f'the deleted skill {name} stayed picked', timeout=45)
            wait(lambda: name not in (skills_of(ana_plugin) or []), f'{name} stayed in ana\'s plugin', timeout=15)

        sentinel_skill('sentinel-one')
        assert set(mcp_of(ana_plugin)) == {'stand'}, 'a deleted server added back was shared again unasked'
        claude_json.write_text('{"mcpServers": {"sta')
        sentinel_gone('sentinel-one')
        assert picked() == ['stand'] and set(mcp_of(ana_plugin)) == {'stand'}, \
            'a config caught half-written unpicked or unshared a server'
        servers(mark='SECOND-MARK')
        print('PASS a deleted server is unpicked after the grace, so adding it back shares nothing; '
              'a config caught half-written unpicks nothing')

        # The host's Claude folders are the admin's: never a person's own, so a
        # skill there of the same name never holds the admin's pick back.
        sentinel_skill('sentinel-two')
        skill(own_skills, 'notes', 'The admin\'s own notes')
        # The pass that unpicks the sentinel asks ana what clashes after the skill was written.
        sentinel_gone('sentinel-two')
        assert skills_of(ana_plugin) == ['notes'], 'the host\'s skill was taken as hers'
        shutil.rmtree(own_skills / 'notes')
        # Her Connections list what she is given, from her machine's shared folder.
        given = wait(lambda: (lambda page: page['nodes']['provider'] if page else None)(
            next((ana.call('ui_page', {'plugin': 'vendetta', 'page': c['on']['page']})
                  for c in ana.call('ui_contributions')['contributions']
                  if c['plugin'] == 'vendetta' and c['id'] == 'shared-tools'), None)),
            'her Connections never listed what she is given', timeout=15)
        assert given and any(i['title'] == 'notes' for i in given['items']), given
        print('PASS the host\'s Claude folders are never hers; her Connections list what she is given')

        georgi.call('instance_share_item', {'everyone': True, 'item': 'skill:linked', 'on': True})
        wait(lambda: skills_of(ana_plugin) == ['linked', 'notes'] and skills_of(bo_plugin) == ['linked'],
             lambda: f'everyone\'s pick: {skills_of(ana_plugin)} {skills_of(bo_plugin)}', timeout=15)
        assert mcp_of(bo_plugin) == {}, 'bo got ana\'s servers'
        print('PASS everyone\'s picks reach every person\'s machines; ana\'s own picks never reach bo')

        reloaded = georgi.call('instance_reload', {'name': 'ana'}, timeout=60)
        assert reloaded['name'] == 'ana' and reloaded['sessions'] == [], reloaded
        print('PASS a reload asked for ana answers (no machine of hers runs a session)')

        georgi.call('instance_share_item', {'name': 'ana', 'item': 'mcp:stand', 'on': False})
        georgi.call('instance_share_item', {'name': 'ana', 'item': 'skill:notes', 'on': False})
        wait(lambda: mcp_of(ana_plugin) == {} and skills_of(ana_plugin) == ['linked'],
             'unsharing left something behind', timeout=15)
        stand.until(lambda m: m.get('method') == 'notifications/tools/list_changed',
                    'list_changed once unshared', timeout=20)
        assert stand.tools() == []
        print('PASS unsharing takes it away from ana, her connected bridge included')
        for control in (georgi, ana, bo):
            control.close()
    finally:
        for bridge in bridges:
            with contextlib.suppress(Exception):
                bridge.close()
        stack.close()
        web.terminate()
        subprocess.run(['tmux', '-S', str(tmux), 'kill-server'], capture_output=True)
        logs = ''.join(path.read_text(errors='replace') for path in scratch.rglob('*.log'))
        for secret in (MARK, BEARER, 'SECOND-MARK'):
            assert secret not in logs, f'{secret} reached a log'
        shutil.rmtree(runtime_dir, ignore_errors=True)
        if os.environ.get('SHARED_KEEP'):
            print('kept', scratch)
        else:
            shutil.rmtree(scratch, ignore_errors=True)
    print('PASS no mark or token reached a log')


if __name__ == '__main__':
    try:
        main()
    except AssertionError as error:
        print(f'FAIL {error}', file=sys.stderr)
        sys.exit(1)
