#!/usr/bin/env python3
"""A Claude Code session takes Vendetta input again after Vendetta is reinstalled
and its worker restarted, as a deploy does; after its bridge helper is killed;
and after its records could not be written for a while, as on a full disk. A
dialog open as a deploy changes the Mod stays told, and frees input once
answered. While idle it keeps its activity time across the reinstall and the killed helper, and
the records the replaced helpers left are removed.

Uses an owned tmux server, an isolated CLAUDE_CONFIG_DIR with the Mod installed
from a copy of the binaries in the test's own folder, and a synthetic loopback
model. The copies are replaced the way install.sh replaces them (a new file
moved over the old), then the owned worker restarts. Nothing touches the
terminal.

Usage: tests/claude_upgrade.py [NEW_BINARY_DIR [OLD_BINARY_DIR]]
(both default to this tree's target/itest).
"""
import json
import os
from pathlib import Path
import shutil
import signal
import subprocess
import sys
import tempfile
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
import owned_worker  # noqa: E402
from fixtures import tmux_end  # noqa: E402
import tmux_control  # noqa: E402
from fixtures import anthropic_model, build, claude_mod  # noqa: E402
from fixtures.waiting import wait  # noqa: E402
from fixtures import git_env  # noqa: E402

RELEASE = build.BIN
BINARIES = ('vendetta', 'vendetta-terminal-tmux', 'vendetta-harness-claude')
KEY = 'sk-ant-api03-' + 'x' * 80
BEFORE = 'SYNTHETIC PROMPT before the reinstall'
AFTER = 'SYNTHETIC PROMPT after the reinstall'
AGAIN = 'SYNTHETIC PROMPT after the records recovered'
LAST = 'SYNTHETIC PROMPT after the dialog'


def reply(text, request):
    """What the stand-in model says to each request."""
    if 'Write a title' in text or 'Write the title' in text:
        return 'Synthetic upgrade title'
    if LAST in text:
        return 'SYNTHETIC REPLY LAST'
    if AGAIN in text:
        return 'SYNTHETIC REPLY AGAIN'
    if AFTER in text:
        return 'SYNTHETIC REPLY AFTER'
    if BEFORE in text:
        return 'SYNTHETIC REPLY BEFORE'
    return 'ok'


def install(source, bin_dir):
    """As install.sh's install_binary: a new file moved over the old."""
    for name in BINARIES:
        temporary = bin_dir / f'.{name}.new'
        shutil.copy2(source / name, temporary)
        temporary.chmod(0o755)
        os.replace(temporary, bin_dir / name)


def main():
    if not shutil.which('claude'):
        print('SKIP claude is not installed')
        return
    new = Path(sys.argv[1]).resolve() if len(sys.argv) > 1 else RELEASE
    old = Path(sys.argv[2]).resolve() if len(sys.argv) > 2 else new
    for directory in {new, old}:
        for name in BINARIES:
            assert (directory / name).is_file(), f'Build the test binaries first: {directory / name}'
    root = Path(tempfile.mkdtemp(prefix='vt-cu-'))
    server = anthropic_model.serve(reply)
    socket = str(root / 'tmux.sock')
    rpc = None
    try:
        bin_dir = root / 'bin'
        bin_dir.mkdir()
        install(old, bin_dir)
        tmux_control.BINARY = bin_dir / 'vendetta'
        config = root / 'claude-config'
        config.mkdir()
        (config / '.claude.json').write_text(json.dumps({
            'hasCompletedOnboarding': True, 'theme': 'dark', 'projects': {},
            'customApiKeyResponses': {'approved': [KEY[-20:]], 'rejected': []}}))
        ask = json.dumps({'hookSpecificOutput': {
            'hookEventName': 'PreModelSwitch', 'permissionDecision': 'ask', 'permissionDecisionReason': 'The fixture asks'}})
        (config / 'settings.json').write_text(json.dumps({'hooks': {'PreModelSwitch': [
            {'hooks': [{'type': 'command', 'command': f"echo '{ask}'"}]}]}}))
        project = root / 'project'
        subprocess.run(['git', 'init', '-q', str(project)], check=True, env=git_env.clean())
        (root / 'config.toml').write_text('')
        env = {key: value for key, value in os.environ.items()
               if not key.startswith(('CLAUDE', 'ANTHROPIC', 'TMUX'))}
        # Never override HOME; Claude's sessions and the Mod stay in the owned config.
        env.update(CLAUDE_CONFIG_DIR=str(config), ANTHROPIC_API_KEY=KEY,
                   ANTHROPIC_BASE_URL=server.base_url,
                   XDG_STATE_HOME=str(root / 'state'), VENDETTA_CONFIG=str(root / 'config.toml'),
                   DISABLE_AUTOUPDATER='1', CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC='1',
                   # Helpers prune the records gone helpers left each second, not each minute.
                   VENDETTA_TEST_CLAUDE_PRUNE_MS='1000')
        subprocess.run([str(bin_dir / 'vendetta-harness-claude'), 'install'], check=True, env=env, capture_output=True)
        projects = json.loads((config / '.claude.json').read_text())
        projects['projects'][str(project)] = {'hasTrustDialogAccepted': True}
        (config / '.claude.json').write_text(json.dumps(projects))

        def tmux(*args):
            return subprocess.run(['tmux', '-f', '/dev/null', '-S', socket, *args],
                                  capture_output=True, text=True, env=env).stdout

        tmux('new-session', '-d', '-s', 'upgrade', '-x', '160', '-y', '40', '-c', str(project), 'claude')
        screen = lambda: tmux('capture-pane', '-p', '-t', 'upgrade')
        wait(lambda: '❯' in screen(), f'Claude did not start:\n{screen()}')
        rpc = tmux_control.Worker(socket, env)

        def claude():
            return next((agent for agent in rpc.call('list_agents')['agents']
                         if agent['provider'] == 'claude'), None)

        def idle():
            agent = claude()
            return agent if agent and agent['state'] == 'idle' else None

        records = lambda: sorted(owned_worker.native_records(env).glob('claude-native-*.json'))
        helpers = lambda: {int(path.name[:-5].split('-')[4]) for path in records()}

        def settled(text, reply):
            """Sends `text`; the idle agent once its reply ran, and the time it settled at,
            a while before what comes next, so a reset activity time would show."""
            agent = wait(idle, f'Claude was not idle before {text}:\n{screen()}', timeout=60)
            receipt = rpc.call('send_message', {'id': agent['id'], 'text': text})
            assert receipt.get('submitted') is True, receipt
            wait(lambda: reply in screen(), f'{text} did not run:\n{screen()}', timeout=60)
            agent = wait(idle, f'Claude did not settle after {text}:\n{screen()}', timeout=60)
            time.sleep(1)  # sleep-ok: time passes, so a reset activity time would show
            return agent['updated_ms']

        wait(idle, f'Claude never became ready for Vendetta:\n{screen()}', timeout=60)
        at = settled(BEFORE, 'SYNTHETIC REPLY BEFORE')

        # The deploy: new binaries over the old, then the worker restarts.
        first = helpers()
        rpc.close()
        rpc = None
        tmux_control.stop_tmux_terminal(env)
        install(new, bin_dir)
        rpc = tmux_control.Worker(socket, env)
        wait(lambda: helpers() - first, f'No new helper started after the reinstall: {records()}', timeout=60)
        agent = wait(lambda: (agent := idle()) and helpers() - first and agent,
                     lambda: f'Claude did not take input again after the reinstall: {claude()}\n{screen()}',
                     timeout=60)
        assert agent['updated_ms'] == at, (at, agent)
        wait(lambda: len(records()) == 1, lambda: f'Replaced helpers left records: {records()}', timeout=90)
        at = settled(AFTER, 'SYNTHETIC REPLY AFTER')
        print('PASS a Claude session takes Vendetta input again after a reinstall and a worker restart, '
              'untouched; idle, it keeps its activity time, and old records go')

        # A helper killed outright leaves its record behind; the Mod starts another.
        second = helpers()
        for helper in second:
            try:
                os.kill(helper, signal.SIGKILL)
            except ProcessLookupError:
                pass
        wait(lambda: (agent := claude()) and agent['state'] != 'idle', 'The killed helper still read idle',
             timeout=15, every=.05)
        wait(lambda: helpers() - second, f'No helper replaced the killed one: {records()}', timeout=30)
        agent = wait(idle, lambda: f'Claude did not take input again after its helper was killed: {claude()}',
                     timeout=30)
        assert agent['updated_ms'] == at, (at, agent)
        wait(lambda: len(records()) == 1, lambda: f'The killed helper left its record: {records()}', timeout=90)
        print('PASS a helper killed outright is replaced, the session takes input again, '
              'and keeps its activity time')

        # Records that cannot be written (a full disk) leave the session unknown,
        # never idle, and it takes input again once they can.
        records_dir = owned_worker.native_records(env)
        records_dir.chmod(0o500)
        try:
            wait(lambda: (agent := claude()) and agent['state'] == 'unknown',
                 lambda: f'Unwritable records did not leave the session unknown: {claude()}', timeout=30)
        finally:
            records_dir.chmod(0o700)
        agent = wait(idle, lambda: f'Claude did not take input again once records could be written: {claude()}',
                     timeout=30)
        receipt = rpc.call('send_message', {'id': agent['id'], 'text': AGAIN})
        assert receipt.get('submitted') is True, receipt
        wait(lambda: 'SYNTHETIC REPLY AGAIN' in screen(), f'The prompt after recovery did not run:\n{screen()}',
             timeout=60)
        print('PASS unwritable records leave the session unknown, and it takes input again once they can be written')

        # A settings hook asks before the switch; Claude reloads the Mod a release changed meanwhile.
        agent = wait(idle, f'Claude did not settle:\n{screen()}', timeout=60)
        refused = rpc.call('set_agent_choice', {'id': agent['id'], 'model': 'haiku'}, timeout=30)
        assert refused.get('reason') == 'terminal_prompt', f'{refused}\n{screen()}'

        def told():
            agent = claude()
            return agent and agent['state'] == 'input' and \
                rpc.call('read_agent_dialog', {'id': agent['id']})['dialog'] or None

        before = wait(told, lambda: f'The dialog was not told:\n{screen()}', timeout=15)
        third = helpers()
        mod = claude_mod.modules(config) / 'bridge.js'
        changed = mod.with_name('.bridge.new')
        changed.write_text(mod.read_text() + '\n// Another release.\n')
        os.replace(changed, mod)
        wait(lambda: helpers() - third and len(records()) == 1, lambda: f'The Mod was not reloaded: {records()}', timeout=60)
        dialog = wait(told, lambda: f'The reloaded Mod lost the dialog: {claude()}\n{screen()}', timeout=15)
        assert dialog == before, (before, dialog)
        agent = claude()
        sent = rpc.call('send_message', {'id': agent['id'], 'text': 'under the dialog'})
        assert sent.get('reason') == 'terminal_prompt', sent
        tmux('send-keys', '-t', 'upgrade', 'Enter')
        wait(idle, lambda: f'The answered dialog did not close: {claude()}\n{screen()}', timeout=20)
        settled(LAST, 'SYNTHETIC REPLY LAST')
        print('PASS a dialog open as a deploy changes the Mod is told on, the same, until it is answered')
    finally:
        if rpc is not None:
            rpc.close()
        tmux_control.stop_tmux_terminals()
        tmux_end.kill_server(['tmux', '-S', socket])
        server.shutdown()
        shutil.rmtree(root, ignore_errors=True)


if __name__ == '__main__':
    try:
        main()
    except AssertionError as error:
        print(f'FAIL {error}', file=sys.stderr)
        sys.exit(1)
