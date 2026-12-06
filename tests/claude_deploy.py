#!/usr/bin/env python3
"""A deploy never unlinks a running Claude Code session.

Sessions idle, waiting on the model, and running a tool, each on a Mod from
another release than the helper it will meet. A deploy, in install.sh's order,
replaces the binary (each helper restarts on the new one), installs the Mod
(Claude reloads it at once when idle, at the turn's end otherwise), and restarts
the worker. Every session keeps reading its state, never unknown while its
helper is replaced; a turn that ends while the
worker is down is told once it is back; a send while it is down fails cleanly,
and each session takes prompts after.

`python3 tests/claude_deploy.py [OLD_DIR]`: the sessions and the worker start on
the release built in OLD_DIR (its `target/release/vendetta` and the Mod it
installs), whose worker the deploy restarts once before the restart the turn
ends in; without it, on this build with a Mod that sends a field this build does not
know and a usage reading of another shape, as a Mod from another release does.

Uses an owned tmux server, an isolated CLAUDE_CONFIG_DIR, an owned worker, and a
synthetic loopback model. Nothing touches the owner's sessions.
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
import owned_worker  # noqa: E402
import tmux_control  # noqa: E402
from fixtures import anthropic_model, build  # noqa: E402
from fixtures.waiting import wait  # noqa: E402
from fixtures import git_env  # noqa: E402

BINARY = build.BIN / 'vendetta'
KEY = 'sk-ant-api03-' + 'x' * 80
TITLE_ASK = 'Write a title of 3 to 6 words'
MODEL = 'SYNTHETIC MODEL TURN held while the deploy runs'
MODEL_REPLY = 'SYNTHETIC MODEL TURN DONE'
TOOL = 'SYNTHETIC TOOL TURN running a command through the deploy'
TOOL_REPLY = 'SYNTHETIC TOOL TURN DONE'
# The tool's command runs until the test lets it end, once the worker is back (2 min at most).
GO = Path(tempfile.mkdtemp(prefix='vt-cdg-')) / 'go'
SLEEP = f'python3 -c "import os, time; [time.sleep(.1) for _ in range(1200) if not os.path.exists(\'{GO}\')]"'
IDLE = 'SYNTHETIC IDLE TURN'
AFTER = 'SYNTHETIC PROMPT AFTER THE DEPLOY to'
release = threading.Event()


def reply(text, request):
    """What the stand-in model says to each request."""
    if TITLE_ASK in text:
        return 'Synthetic deploy fixture'
    for name in ('model', 'tool', 'idle'):
        if f'{AFTER} {name}' in text:
            return f'SYNTHETIC AFTER REPLY {name}'
    if TOOL in text:
        if 'toolu_owned_deploy_sleep' in text:
            return TOOL_REPLY
        return anthropic_model.tool('toolu_owned_deploy_sleep', 'Bash',
                                    {'command': SLEEP, 'description': 'Owned fixture wait'})
    if MODEL in text:
        release.wait(120)
        return MODEL_REPLY
    return 'ok'


# A Mod from another release: a field this build does not know, and a usage
# reading in another shape.
SKEW = ('usage: this.usage, stopped: this.stopped,',
        "usage: this.usage && { ...this.usage, limits_at_ms: null, windows: {} }, stopped: this.stopped, "
        "release: 'another',")


def main():
    if not shutil.which('claude'):
        print('SKIP claude is not installed')
        return
    old = Path(sys.argv[1]).resolve() / 'target/release/vendetta' if len(sys.argv) > 1 else None
    assert old is None or old.is_file(), f'No release build at {old}'
    root = Path(tempfile.mkdtemp(prefix='vt-cd-'))
    server = anthropic_model.serve(reply)
    socket = str(root / 'tmux.sock')
    rpc = listener = None
    env = None
    try:
        config = root / 'claude-config'
        config.mkdir()
        project = root / 'project'
        subprocess.run(['git', 'init', '-q', str(project)], check=True, env=git_env.clean())
        (config / '.claude.json').write_text(json.dumps({
            'hasCompletedOnboarding': True, 'theme': 'dark',
            'projects': {str(project): {'hasTrustDialogAccepted': True}},
            'customApiKeyResponses': {'approved': [KEY[-20:]], 'rejected': []}}))
        (config / 'settings.json').write_text(json.dumps({'permissions': {'allow': ['Bash(python3:*)']}}))
        (root / 'config.toml').write_text('')
        env = {key: value for key, value in os.environ.items()
               if not key.startswith(('CLAUDE', 'ANTHROPIC', 'TMUX'))}
        # Never override HOME; Claude's sessions and the Mod stay in the owned config.
        env.update(CLAUDE_CONFIG_DIR=str(config), ANTHROPIC_API_KEY=KEY,
                   ANTHROPIC_BASE_URL=server.base_url,
                   XDG_STATE_HOME=str(root / 'state'), VENDETTA_CONFIG=str(root / 'config.toml'),
                   DISABLE_AUTOUPDATER='1', CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC='1',
                   # The 3 s a turn's end is held before it is told, and the 2 s agent scan.
                   VENDETTA_TEST_ALERT_HOLD_MS='300', VENDETTA_TEST_AGENT_SCAN_MS='250')
        # The Mod runs its helper from this copy, which the deploy replaces.
        installed = root / 'bin/vendetta'
        installed.parent.mkdir()
        shutil.copy2(old or BINARY, installed)
        for plugin in BINARY.parent.glob('vendetta-*'):
            if plugin.is_file() and os.access(plugin, os.X_OK) and not plugin.suffix:
                shutil.copy2(plugin, installed.parent / plugin.name)
        harness = installed.with_name('vendetta-harness-claude')
        if old is None:
            subprocess.run([str(harness), 'install'], check=True, env=env, capture_output=True)
        else:
            subprocess.run([str(installed), 'install-claude'], check=True, env=env, capture_output=True)
        bridge = config / 'skills/vendetta/hooks/bridge.js'
        if old is None:
            text = bridge.read_text()
            assert SKEW[0] in text, 'The Mod no longer sends usage where this test changes it'
            bridge.write_text(text.replace(SKEW[0], SKEW[1]))
        tmux_control.BINARY = installed

        def tmux(*args):
            return subprocess.run(['tmux', '-f', '/dev/null', '-S', socket, *args],
                                  capture_output=True, text=True, env=env).stdout

        names = ('idle', 'model', 'tool')
        for name in names:
            tmux('new-session', '-d', '-s', name, '-x', '160', '-y', '40', '-c', str(project),
                 'claude', '--permission-mode', 'default')
        screen = lambda name: tmux('capture-pane', '-p', '-t', name)
        for name in names:
            wait(lambda: '❯' in screen(name), f'Claude did not start:\n{screen(name)}')
        pids = {name: int(tmux('display', '-p', '-t', name, '#{pane_pid}').strip()) for name in names}
        panes = {name: tmux('display', '-p', '-t', name, '#{pane_id}').strip() for name in names}
        rpc = tmux_control.Worker(socket, env)

        def agents():
            listed = {agent['pid']: agent for agent in rpc.call('list_agents')['agents']
                      if agent['provider'] == 'claude'}
            return {name: listed.get(pid) for name, pid in pids.items()}

        def states():
            return {name: agent and agent['state'] for name, agent in agents().items()}

        def reads(expected):
            return lambda: states() == expected and agents()

        listed = wait(reads({'idle': 'idle', 'model': 'idle', 'tool': 'idle'}),
                      f'The sessions never read idle: {states()}', timeout=60)
        keys = {name: agent['process_key'] for name, agent in listed.items()}
        ids = {name: agent['id'] for name, agent in listed.items()}
        receipt = rpc.call('send_message', {'id': ids['idle'], 'text': IDLE})
        assert receipt.get('submitted') is True, receipt
        wait(reads({'idle': 'idle', 'model': 'idle', 'tool': 'idle'}), f'The idle turn did not end: {states()}')
        for name, text in (('model', MODEL), ('tool', TOOL)):
            receipt = rpc.call('send_message', {'id': ids[name], 'text': text})
            assert receipt.get('submitted') is True, receipt
        running = {'idle': 'idle', 'model': 'running', 'tool': 'running'}
        wait(reads(running), f'The turns did not start: {states()}', timeout=30)
        print('PASS sessions idle, waiting on the model, and running a tool, on a Mod from another release')

        # The deploy, in install.sh's order: the harness's binary, each helper
        # it runs restarting on it; the Mod, which Claude reloads at once in the
        # idle session; then `vendetta`.
        helpers = lambda: set((root / 'state/vendetta').glob('claude-native-*.json'))

        def replace(binary):
            fresh = binary.with_name(binary.name + '.new')
            shutil.copy2(BINARY.with_name(binary.name), fresh)
            fresh.replace(binary)

        def known(path):
            try:
                return json.loads(path.read_text()).get('state') != 'unknown'
            except FileNotFoundError:
                return True

        def never_unknown(before, count, what):
            """Reads every session at 50 ms until `count` new helpers' own records hold
            what their Mods reported: none may read unknown meanwhile."""
            unknown = []

            def taken_over():
                now = states()
                if 'unknown' in now.values():
                    unknown.append(now)
                fresh = helpers() - before
                reported = len(fresh) >= count and all(known(path) for path in fresh)
                return reported and now == running

            wait(taken_over, lambda: f'A session did not read its state {what}: {states()}', timeout=30, every=.05)
            assert not unknown, f'A session read unknown {what}: {unknown}'

        before = helpers()
        replace(harness)
        if old is None:
            # None reads unknown while its new helper takes over (#200).
            never_unknown(before, 3, 'while its helper was replaced')
        before = helpers()
        # The idle session's live helper, which its reloaded Mod's helper retires.
        def live(path):
            try:
                return not json.loads(path.read_text()).get('replaced')
            except FileNotFoundError:
                return False

        retiring = [path for path in before
                    if path.name.startswith(f'claude-native-{pids["idle"]}-') and live(path)]
        subprocess.run([str(harness), 'install'], check=True, env=env, capture_output=True)
        if old is None:
            # What the retired one last reported reads until the new Mod reports, never
            # unknown (#273): its record stays, marked for the next helper.
            def retired():
                fresh = [path for path in helpers() - before
                         if path.name.startswith(f'claude-native-{pids["idle"]}-')]
                return fresh and ([json.loads(path.read_text()) for path in retiring if path.exists()],)

            left, = wait(retired, 'The idle session\'s reloaded Mod started no helper', timeout=30, every=.02)
            assert len(retiring) == 1, f'The idle session had no single live helper: {retiring}'
            assert [(record.get('replaced'), record['state']) for record in left] == [(True, 'idle')], \
                f'The retired helper left no state for the next: {left}'
            never_unknown(before, 1, 'while its reloaded Mod\'s helper took over')
        wait(lambda: helpers() - before, 'The idle session did not reload its Mod')
        wait(reads(running), f'A session did not read its state after the Mod changed: {states()}', timeout=15)
        replace(installed)
        if old is not None:
            # The old worker keeps no running turns: its own restart comes first.
            rpc.close()
            tmux_control.stop_tmux_terminal(env)
            rpc = tmux_control.Worker(socket, env)
            wait(reads(running), f'A session did not read its state on the new worker: {states()}', timeout=30)
        print('PASS every session reads its state through the new helper and the new Mod')

        # The worker restarts once it has seen the turns; the model's ends while it is down.
        kept = root / 'state/vendetta/notifications/running.json'
        wait(lambda: kept.exists() and {keys['model'], keys['tool']} <= set(json.loads(kept.read_text())['processes']),
             'The worker did not keep the running turns')
        rpc.close()
        rpc = None
        tmux_control.stop_tmux_terminal(env)
        sent = subprocess.run([str(installed), 'agent', 'send', keys['idle'], f'{AFTER} idle'],
                              env=env, capture_output=True, text=True, timeout=30)
        assert sent.returncode != 0 and 'worker is not running' in sent.stderr \
            and 'panicked' not in sent.stderr, sent
        release.set()
        wait(lambda: MODEL_REPLY in screen('model'), f'The model turn did not end:\n{screen("model")}', timeout=60)
        rpc = tmux_control.Worker(socket, env)
        # Workers keep notifications only while a connection subscribes to them.
        listener = owned_worker.Control(env)
        listener.call('subscribe', {'topics': ['notifications']})
        print(f'PASS a send while the worker is down fails cleanly: {sent.stderr.strip().splitlines()[0]}')

        def told(name):
            return [n for n in rpc.call('notifications')['notifications'] if n.get('pane') == panes[name]]

        wait(lambda: told('model'), 'The turn that ended while the worker was down was not told: '
             f'{rpc.call("notifications")}', timeout=30)
        assert TOOL_REPLY not in screen('tool'), 'The tool turn ended before the worker was back'
        GO.write_text('')
        wait(lambda: TOOL_REPLY in screen('tool'), f'The tool turn did not end:\n{screen("tool")}', timeout=60)
        wait(lambda: told('tool'), f'The tool turn was not told: {rpc.call("notifications")}', timeout=30)
        assert not told('idle'), rpc.call('notifications')
        print('PASS turns that end while the worker is down and after it is back are told once each')

        # Each session reloads its Mod at its turn's end and takes prompts.
        settled = {'idle': 'idle', 'model': 'idle', 'tool': 'idle'}
        listed = wait(reads(settled), f'The sessions did not read idle: {states()}', timeout=30)
        # Agent ids are the worker's own; this one names them anew.
        ids = {name: agent['id'] for name, agent in listed.items()}
        for name in names:
            receipt = rpc.call('send_message', {'id': ids[name], 'text': f'{AFTER} {name}'})
            assert receipt.get('submitted') is True, (name, receipt)
            wait(lambda: f'SYNTHETIC AFTER REPLY {name}' in screen(name),
                 f'The prompt after the deploy did not run:\n{screen(name)}', timeout=60)
        print('PASS every session takes prompts after the deploy, untouched')
    finally:
        release.set()
        for control in (listener, rpc):
            if control is not None:
                control.close()
        if env is not None:
            tmux_control.stop_tmux_terminal(env)
        subprocess.run(['tmux', '-S', socket, 'kill-server'], capture_output=True)
        server.shutdown()
        shutil.rmtree(root, ignore_errors=True)
        shutil.rmtree(GO.parent, ignore_errors=True)


if __name__ == '__main__':
    try:
        main()
    except AssertionError as error:
        print(f'FAIL {error}', file=sys.stderr)
        sys.exit(1)
