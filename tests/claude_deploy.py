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

Then, in the idle session: a Mod rewritten mid-turn reloads at the turn's end and
the session takes input; a helper held stopped with the Mod's requests waiting
while the binary is replaced, and the binary replaced and the Mod rewritten while
the terminal shows the transcript view, each leave it reading idle on a new helper;
after those (#407), with a background subagent's call in flight on the old Mod, the
reloaded Mod's helper takes over, the session never left reading unknown (#189). Last,
its folder deleted, its helper replaced and the worker restarted, it still reads idle (#286).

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
import signal
import subprocess
import sys
import tempfile
import threading
import time
import uuid

sys.path.insert(0, str(Path(__file__).resolve().parent))
import owned_worker  # noqa: E402
from fixtures import tmux_end  # noqa: E402
import tmux_control  # noqa: E402
from fixtures import anthropic_model, build, claude_mod  # noqa: E402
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
# Some agent scans long, so that the worker sees it run and tells its end.
IDLE_TURN = 1
AFTER = 'SYNTHETIC PROMPT AFTER THE DEPLOY to'
release = threading.Event()
# The reload turns, last, in the idle session.
PROMPT = 'SYNTHETIC RELOAD PROMPT held while the Mod changes'
REPLY = 'SYNTHETIC RELOAD REPLY'
SECOND = 'SYNTHETIC SECOND PROMPT after the reload'
SECOND_REPLY = 'SYNTHETIC SECOND REPLY'
BACKGROUND = 'SYNTHETIC BACKGROUND PROMPT before another reload'
TASK = 'SYNTHETIC RELOAD TASK for the owned fixture'
REPORT = 'SYNTHETIC RELOAD REPORT'
BACKGROUND_REPLY = 'SYNTHETIC BACKGROUND REPLY'
SPAWN_ID = 'toolu_owned_reload_spawn'
WAIT_ID = 'toolu_owned_reload_wait'
# The longest a session may read unknown as Claude reloads the Mod.
TAKEOVER_S = int(os.environ.get('VENDETTA_TEST_RELOAD_TAKEOVER_MS', '8000')) / 1000
kinds = []
held = threading.Event()
# The file the subagent's command waits for.
GATE = GO.with_name('gate')


def reply(text, request):
    """What the stand-in model says to each request."""
    if TITLE_ASK in text:
        return 'Synthetic deploy fixture'
    # The reload turns come last in the idle session, its history holding the deploy's.
    if WAIT_ID in text:
        kinds.append('report')
        return REPORT
    if SPAWN_ID in text:
        kinds.append('spawned')
        return BACKGROUND_REPLY
    if TASK in text:
        # Only the subagent's own requests: the main loop's carry the task in its spawn call.
        kinds.append('task')
        # Bounded: the command ends within a minute whatever the test does.
        command = f'for i in $(seq 600); do [ -e {GATE} ] && break; sleep 0.1; done'
        return anthropic_model.tool(WAIT_ID, 'Bash', {'command': command, 'description': 'Owned fixture wait'})
    if BACKGROUND in text:
        kinds.append('spawn')
        tools = {tool.get('name') for tool in request.get('tools', [])}
        spawn = next((name for name in ('Agent', 'Task') if name in tools), None)
        assert spawn, f'No subagent tool offered: {sorted(tools)}'
        return anthropic_model.tool(SPAWN_ID, spawn, {
            'description': 'Owned fixture wait', 'prompt': TASK,
            'subagent_type': 'general-purpose', 'run_in_background': True})
    if SECOND in text and 'Write the title' not in text:
        return SECOND_REPLY
    if PROMPT in text and 'Write the title' not in text:
        kinds.append('turn')
        # The turn stays open while the Mod changes.
        held.wait(60)
        return REPLY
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
    if IDLE in text:
        time.sleep(IDLE_TURN)  # sleep-ok: the model's turn lasts some agent scans, so the worker sees it run
    return 'ok'


# A Mod from another release: what it reports holds a field this build does not
# know, and a usage reading in another shape. Without `snapshot` it reports nothing,
# and no session reads idle.
SKEW = """
const { snapshot } = NativeBridge.prototype;
NativeBridge.prototype.snapshot = function () {
  const told = snapshot.call(this);
  return { ...told, usage: told.usage && { ...told.usage, limits_at_ms: null, windows: {} }, release: 'another' };
};
"""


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
        (config / 'settings.json').write_text(json.dumps({'permissions': {'allow': ['Bash(python3:*)', 'Bash', 'Agent', 'Task']}}))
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
        if old is None:
            bridge = claude_mod.modules(config) / 'bridge.js'
            bridge.write_text(bridge.read_text() + SKEW)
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
        helpers = lambda: set(owned_worker.native_records(env).glob('claude-native-*.json'))

        def replace(binary):
            fresh = binary.with_name(binary.name + '.new')
            shutil.copy2(BINARY.with_name(binary.name), fresh)
            fresh.replace(binary)

        before = helpers()
        replace(harness)
        if old is None:
            # Read throughout: none reads unknown while its new helper takes over (#200).
            unknown = []

            def known(path):
                try:
                    return json.loads(path.read_text()).get('state') != 'unknown'
                except FileNotFoundError:
                    return True

            def taken_over():
                now = states()
                if 'unknown' in now.values():
                    unknown.append(now)
                fresh = helpers() - before
                # Until each new helper's own record holds what its Mod reported.
                reported = len(fresh) >= 3 and all(known(path) for path in fresh)
                return reported and now == running

            wait(taken_over, lambda: f'A session did not read its state on the new helper: {states()}',
                 timeout=30, every=.05)
            assert not unknown, f'A session read unknown while its helper was replaced: {unknown}'
        before = helpers()
        subprocess.run([str(harness), 'install'], check=True, env=env, capture_output=True)
        bridge = claude_mod.modules(config) / 'bridge.js'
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

        def settled():
            now = json.loads(kept.read_text()) if kept.exists() else {'processes': (), 'untold': ()}
            # The idle turn's end is told by now: were it not, telling it would be the next worker's.
            return {keys['model'], keys['tool']} <= set(now['processes']) \
                and keys['idle'] not in (*now['processes'], *now['untold']) and now

        now = wait(settled, 'The worker did not keep the running turns')
        assert old is not None or keys['idle'] in now['told'], f'The idle turn was not told: {now}'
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
        assert not told('idle'), f'A turn the last worker told is told again: {rpc.call("notifications")}'
        print('PASS turns that end while the worker is down and after it is back are told, and none told before is again')

        # Each session reloads its Mod at its turn's end and takes prompts.
        settled = {'idle': 'idle', 'model': 'idle', 'tool': 'idle'}
        listed = wait(reads(settled), f'The sessions did not read idle: {states()}', timeout=30)
        def send(agent, text, request=True):
            # Saved first, so a helper replaced meanwhile only has it wait; the app names it a request.
            named = {'request': str(uuid.uuid4())} if request else {}
            return rpc.call('send_message', {'id': agent, 'text': text, **named})

        # Agent ids are the worker's own; this one names them anew.
        ids = {name: agent['id'] for name, agent in listed.items()}
        for name in names:
            receipt = send(ids[name], f'{AFTER} {name}')
            assert receipt.get('submitted') is True, (name, receipt)
            wait(lambda: f'SYNTHETIC AFTER REPLY {name}' in screen(name),
                 f'The prompt after the deploy did not run:\n{screen(name)}', timeout=60)
        print('PASS every session takes prompts after the deploy, untouched')

        # The idle session's own helpers: their records name its Claude's PID.
        own = lambda: set(owned_worker.native_records(env).glob(f'claude-native-{pids["idle"]}-*.json'))
        idle = lambda: (agent := agents()['idle']) and agent['state'] == 'idle' and agent

        # A Mod rewritten mid-turn reloads once the turn ends; the session takes input.
        agent = wait(idle, f'Claude was not idle before the reload turn: {states()}', timeout=30)
        receipt = send(agent['id'], PROMPT)
        assert receipt.get('submitted') is True, receipt
        wait(lambda: 'turn' in kinds, f'The reload turn never ran:\n{screen("idle")}', timeout=60)
        before = own()
        bridge.write_text(bridge.read_text() + '\n// Another owned test change.\n')
        held.set()
        wait(lambda: REPLY in screen('idle'), f'The reload turn did not finish:\n{screen("idle")}', timeout=60)
        wait(lambda: own() - before, f'The Mod did not reload at the turn\'s end:\n{screen("idle")}', timeout=60)
        agent = wait(idle, f'Claude did not take input after the Mod reloaded mid-turn:\n{screen("idle")}',
                     timeout=30)
        receipt = send(agent['id'], SECOND, request=False)
        assert receipt.get('submitted') is True, receipt
        wait(lambda: SECOND_REPLY in screen('idle'), f'The second prompt did not run:\n{screen("idle")}', timeout=60)
        print('PASS a Claude session takes Vendetta input again after its Mod reloads mid-turn, untouched')

        # Its helper exits while the Mod's requests wait on it unanswered: held still, then replaced.
        before = own()
        helper = int(sorted(before, key=lambda path: path.stat().st_mtime)[-1].stem.split('-')[4])
        os.kill(helper, signal.SIGSTOP)
        time.sleep(2)  # sleep-ok: the helper held stopped while the Mod's requests wait on it
        replace(harness)
        os.kill(helper, signal.SIGCONT)
        wait(lambda: own() - before, f'No new helper after one exited with requests waiting:\n{screen("idle")}',
             timeout=60)
        wait(idle, f'Claude did not read idle after its helper exited with requests waiting: {states()}', timeout=30)
        print('PASS a helper that exits with the Mod\'s requests unanswered is replaced, and the session reads idle')

        # The terminal shows another view than the prompt (the transcript), as a pane left
        # that way does, while the binary is replaced and the Mod rewritten.
        tmux('send-keys', '-t', 'idle', 'C-o')
        wait(lambda: 'Showing detailed transcript' in screen('idle'),
             f'The transcript view did not show:\n{screen("idle")}')
        before = own()
        replace(harness)
        bridge.write_text(bridge.read_text() + '\n// An owned test change.\n')
        try:
            wait(lambda: own() - before, f'No new helper while the transcript view shows:\n{screen("idle")}',
                 timeout=60)
            wait(idle, f'Claude did not read idle while the transcript view shows: {states()}', timeout=30)
        finally:
            tmux('send-keys', '-t', 'idle', 'Escape')
        print('PASS with another view showing, a replaced helper comes back and the session reads idle')

        # A background subagent's command waits on the test while the Mod changes again: Claude
        # keeps the old Mod for the call in flight; the reloaded one reports regardless. Last, as
        # a helper replaced before it, or another view shown, must not keep Claude from it (#407).
        agent = wait(idle, f'Claude was not idle before the background turn:\n{screen("idle")}', timeout=30)
        receipt = send(agent['id'], BACKGROUND)
        assert receipt.get('submitted') is True, receipt
        wait(lambda: 'task' in kinds, f'The background subagent never ran its command:\n{screen("idle")}\n{kinds}',
             timeout=60)
        before = own()
        bridge.write_text(bridge.read_text() + '\n// A last owned test change.\n')
        wait(lambda: BACKGROUND_REPLY in screen('idle'), f'The background turn did not finish:\n{screen("idle")}',
             timeout=60)
        ended = time.monotonic()
        # When Claude reloads the Mod is its own, 9 s late at times, the old one at work until
        # then: what counts is how long nobody reports the session.
        unread = []

        def reported(path):
            """Whether a helper's own record holds what its Mod told it; the worker shows the old one's until then."""
            try:
                return json.loads(path.read_text()).get('state') not in (None, 'unknown')
            except FileNotFoundError:
                return False

        def taken_over():
            if states()['idle'] in (None, 'unknown'):
                unread.append(time.monotonic())
                assert unread[-1] - unread[0] < TAKEOVER_S, \
                    f'The session read unknown for {TAKEOVER_S:g}s after the reload:\n{screen("idle")}'
                return False
            unread.clear()
            return any(reported(path) for path in own() - before)

        wait(taken_over, lambda: 'The reloaded Mod\'s helper did not take over while the old Mod held a call:\n'
             + screen('idle'), timeout=60, every=.05)
        took = time.monotonic() - ended
        assert not GATE.exists() and 'report' not in kinds, kinds
        GATE.touch()
        wait(lambda: 'report' in kinds, f'The subagent never reported:\n{screen("idle")}\n{kinds}', timeout=60)
        wait(idle, f'Claude did not read idle once the subagent ended:\n{screen("idle")}', timeout=60)
        print(f'PASS a reloaded Mod reports {took:.1f}s after the turn it was rewritten in, while the old one holds a '
              'background call')

        # Its folder deleted, as a removed worktree's is, a session still gets its next helper (#286).
        shutil.rmtree(project)
        before = own()
        replace(harness)
        wait(lambda: any(reported(path) for path in own() - before),
             lambda: f'No new helper once the session\'s folder was deleted:\n{screen("idle")}', timeout=60)
        listener.close()
        rpc.close()
        listener = rpc = None
        tmux_control.stop_tmux_terminal(env)
        rpc = tmux_control.Worker(socket, env)
        agent = wait(idle, lambda: f'A session whose folder was deleted did not read idle: {states()}', timeout=30)
        assert not Path(agent['cwd']).exists(), agent
        print('PASS a session whose folder was deleted reads idle on its next helper and a restarted worker')

    finally:
        release.set()
        held.set()
        GATE.touch()
        for control in (listener, rpc):
            if control is not None:
                control.close()
        if env is not None:
            tmux_control.stop_tmux_terminal(env)
        tmux_end.kill_server(['tmux', '-S', socket])
        server.shutdown()
        # The tools' store is read-only, folders too, which keeps their files.
        for folder, _, _ in os.walk(root):
            os.chmod(folder, 0o700)
        shutil.rmtree(root)
        shutil.rmtree(GO.parent, ignore_errors=True)


if __name__ == '__main__':
    try:
        main()
    except AssertionError as error:
        print(f'FAIL {error}', file=sys.stderr)
        sys.exit(1)
