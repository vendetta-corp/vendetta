#!/usr/bin/env python3
"""MCP gateways chained across the fleet, on an owned coordinator and two
owned workers, stand-ins only.

The coordinator runs the real `vendetta-tools` with a stand-in stdio server
`cstand`; worker `arch` runs it with a stand-in `stand` and a skill `notes`;
worker `box` runs it with nothing of its own. Both join the coordinator. On
box, the owner picks for its own agents (`host`): one tool of arch's
(`tool:stand@arch/ping`), every tool of the coordinator's (`mcp:cstand@coordinator`),
and arch's skill (`skill:notes@arch`).

Checks: box's own agents' plugin folder gets the one `vendetta` server and
arch's skill, copied; box's gateway lists exactly what was picked, calls each
on its provider's side (each server's mark, which only that side's
environment holds); a tool the coordinator's server adds reaches box's
running session through `list_changed` along the chain; with arch stopped
its tool stays listed and a call says arch is offline, its skill's copy
kept; back, it answers again; and no mark reaches box's state or any log
of box's.

Usage: tests/fleet_tools.py
"""
import contextlib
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
from fixtures import build, waiting  # noqa: E402
from people import short_runtime  # noqa: E402
from shared_tools import Bridge, skill, wait  # noqa: E402

BINARY = build.BIN / 'vendetta'
TOOLS = build.BIN / 'vendetta-tools'
STAND_IN = Path(__file__).resolve().parent / 'stand_in_mcp.py'
MARKS = {'arch': 'ARCH-SIDE-MARK', 'coordinator': 'COORD-SIDE-MARK'}


def env_for(home, runtime):
    env = {key: value for key, value in os.environ.items()
           if key not in ('TMUX', 'TMUX_PANE', 'VENDETTA_CONTROL_SOCKET', 'VENDETTA_CONFIG')
           and not key.startswith(('CLAUDE', 'ANTHROPIC'))}
    env.update(XDG_STATE_HOME=str(home / 'state'), XDG_CONFIG_HOME=str(home / 'config'),
               XDG_RUNTIME_DIR=str(runtime), CLAUDE_CONFIG_DIR=str(home / 'claude'),
               VENDETTA_TEST_SHARE_REREAD_MS='500', VENDETTA_TEST_TOOLS_REPORT_MS='250',
               VENDETTA_TEST_COORDINATOR_POLL_MS='200', VENDETTA_TEST_BRIDGE_GONE_MS='2000',
               # A gateway asked before its provider served retries soon.
               VENDETTA_TEST_GATEWAY_RETRY_MS='1000')
    (home / 'state/vendetta').mkdir(parents=True, mode=0o700)
    (home / 'state').chmod(0o700)
    (home / 'config/vendetta').mkdir(parents=True)
    (home / 'claude/skills').mkdir(parents=True)
    return env


def tools_table(home, servers):
    claude_json = home / 'claude.json'
    claude_json.write_text(json.dumps({'mcpServers': servers}))
    return f'''
[plugins.tools]
credentials = "{home / 'no-credentials.json'}"
claude_dir = "{home / 'claude'}"
agents_dir = "{home / 'agents'}"
claude_json = "{claude_json}"
'''


def stand(tools_file, mark):
    return {'command': sys.executable, 'args': [str(STAND_IN), 'stdio', str(tools_file)],
            'env': {'STAND_MARK': mark}}


def cli(env, config, *arguments):
    return subprocess.run([str(BINARY), '--config', str(config), *arguments], env=env,
                          capture_output=True, text=True, timeout=60, stdin=subprocess.DEVNULL)


def main():
    for binary in (BINARY, TOOLS):
        assert binary.is_file(), f'Build the test binaries first: {binary}'
    scratch = Path(tempfile.mkdtemp(prefix='mf'))
    runtimes = {name: short_runtime(f'mxf{name[0]}-') for name in ('coordinator', 'arch', 'box')}
    homes = {name: scratch / name[0] for name in runtimes}
    envs = {name: env_for(homes[name], runtimes[name]) for name in runtimes}
    tools = {name: scratch / f'{name}-tools.json' for name in ('arch', 'coordinator')}
    tools['arch'].write_text(json.dumps(['ping', 'other']))
    tools['coordinator'].write_text(json.dumps(['cping']))
    skill(homes['arch'] / 'claude/skills', 'notes', 'NOTES-FROM-ARCH')
    port = waiting.free_port()
    (homes['coordinator'] / 'config/vendetta/coordinator.toml').write_text(
        f'[coordinator]\nlisten = "127.0.0.1:{port}"\n'
        + tools_table(homes['coordinator'], {'cstand': stand(tools['coordinator'], MARKS['coordinator'])}))
    configs = {}
    for name, servers in (('arch', {'stand': stand(tools['arch'], MARKS['arch'])}), ('box', {})):
        configs[name] = scratch / f'{name}.toml'
        configs[name].write_text(owned_worker.tmux_table(runtimes[name] / 'tmux.sock')
                                 + tools_table(homes[name], servers))
    stack = contextlib.ExitStack()
    bridges = []
    try:
        coordinator_log = scratch / 'coordinator.log'
        with open(coordinator_log, 'ab') as log:
            coordinator = subprocess.Popen([str(BINARY), 'coordinator', 'run'], env=envs['coordinator'],
                                           stdout=log, stderr=log)

        def stop_coordinator():
            coordinator.terminate()
            coordinator.wait(timeout=30)
        stack.callback(stop_coordinator)
        wait(lambda: 'Coordinator running' in coordinator_log.read_text(), 'the coordinator did not start')
        workers = {}

        def start(name):
            subprocess.run(['tmux', '-S', str(runtimes[name] / 'tmux.sock'), '-f', '/dev/null', 'new-session',
                            '-d', '-s', name, '-x', '120', '-y', '40', '-c', str(scratch)],
                           env=envs[name], check=True)
            context = owned_worker.worker(BINARY, runtimes[name] / 'tmux.sock', configs[name], envs[name],
                                          scratch / f'{name}.log')
            workers[name] = (context, context.__enter__())

        def stop(name):
            context, _ = workers.pop(name)
            context.__exit__(None, None, None)
            subprocess.run(['tmux', '-S', str(runtimes[name] / 'tmux.sock'), 'kill-server'], capture_output=True)

        for name in ('arch', 'box'):
            start(name)
            stack.callback(lambda name=name: name in workers and stop(name))
            invited = subprocess.run([str(BINARY), 'coordinator', 'invite'], env=envs['coordinator'],
                                     capture_output=True, text=True, timeout=30)
            joined = cli(envs[name], configs[name], 'coordinator', 'join', f'http://127.0.0.1:{port}',
                         invited.stdout.strip(), '--name', name)
            assert joined.returncode == 0, joined
        box = owned_worker.Control(envs['box'], 'fleet-test')
        wait(lambda: (homes['box'] / 'state/vendetta/coordinator/tools.sock').is_socket(),
             'box never served its fleet socket')
        for what in ('tool:stand@arch/ping', 'mcp:cstand@coordinator', 'skill:notes@arch'):
            box.call('sharing_set', {'to': 'host', 'what': what, 'on': True}, timeout=60)
        plugin = homes['box'] / 'state/vendetta/tools/host/shared/plugin'
        mcp_of = lambda: (json.loads((plugin / '.mcp.json').read_text())['mcpServers']
                          if (plugin / '.mcp.json').exists() else {})
        log = lambda: (scratch / 'box.log').read_text(errors='replace')[-3000:]
        wait(lambda: set(mcp_of()) == {'vendetta'}, lambda: f'box\'s agents never got the gateway\n{log()}')
        wait(lambda: (plugin / 'skills/notes/SKILL.md').exists(),
             lambda: f'arch\'s skill never reached box\n{log()}', timeout=60)
        assert 'NOTES-FROM-ARCH' in (plugin / 'skills/notes/SKILL.md').read_text()
        print('PASS box\'s own agents get one gateway and arch\'s skill, copied')

        socket = Path(mcp_of()['vendetta']['args'][1])
        session = Bridge(socket, envs['box'])
        bridges.append(session)
        session.start()
        wait(lambda: session.tools() == ['cping', 'ping'], lambda: f'box lists {session.tools()}\n{log()}',
             timeout=60)
        called = session.call('tools/call', {'name': 'ping', 'arguments': {}})
        assert called['result']['content'][0]['text'] == f'STAND-RESULT-ping-{MARKS["arch"]}', called
        called = session.call('tools/call', {'name': 'cping', 'arguments': {}})
        assert called['result']['content'][0]['text'] == f'STAND-RESULT-cping-{MARKS["coordinator"]}', called
        print('PASS box\'s gateway lists exactly what was picked from arch and the coordinator, '
              'each called on its provider\'s side')

        tools['coordinator'].write_text(json.dumps(['cping', 'cpong']))
        session.until(lambda m: m.get('method') == 'notifications/tools/list_changed',
                      'list_changed along the chain', timeout=60)
        wait(lambda: session.tools() == ['cping', 'cpong', 'ping'], lambda: f'box lists {session.tools()}')
        print('PASS a tool the coordinator\'s server adds reaches box\'s running session along the chain')

        stop('arch')
        refused = wait(lambda: (lambda answer: answer if answer['result'].get('isError') else None)(
            session.call('tools/call', {'name': 'ping', 'arguments': {}})), 'a call to arch kept answering')
        assert 'offline' in refused['result']['content'][0]['text'], refused
        assert 'ping' in session.tools(), 'arch\'s tool left the list while it was away'
        assert (plugin / 'skills/notes/SKILL.md').exists(), 'arch\'s skill went while it was away'
        print('PASS with arch stopped its tool stays listed, a call says it is offline, its skill is kept')

        start('arch')
        answers = []

        # A call in flight while the gateway's server changes fails once and
        # is not sent again: an error answer here means not yet.
        def answered():
            answers.append(session.call('tools/call', {'name': 'ping', 'arguments': {}}))
            content = (answers[-1].get('result') or {}).get('content') or [{}]
            return content[0].get('text') == f'STAND-RESULT-ping-{MARKS["arch"]}'
        wait(answered, lambda: f'arch never answered again: {answers[-3:]}\n{log()}', timeout=60)
        print('PASS arch back, its tool answers again')
        box.close()
    finally:
        for bridge in bridges:
            with contextlib.suppress(Exception):
                bridge.close()
        stack.close()
        box_side = b''.join(path.read_bytes() for path in (homes['box'] / 'state').rglob('*')
                            if path.is_file() and not path.is_socket())
        box_side += (scratch / 'box.log').read_bytes() if (scratch / 'box.log').exists() else b''
        for mark in MARKS.values():
            assert mark.encode() not in box_side, f'{mark} reached box'
        for runtime in runtimes.values():
            shutil.rmtree(runtime, ignore_errors=True)
        if os.environ.get('FLEET_KEEP'):
            print('kept', scratch)
        else:
            shutil.rmtree(scratch, ignore_errors=True)
    print('PASS no provider\'s mark reached box\'s state or log')


if __name__ == '__main__':
    try:
        main()
    except AssertionError as error:
        print(f'FAIL {error}', file=sys.stderr)
        sys.exit(1)
