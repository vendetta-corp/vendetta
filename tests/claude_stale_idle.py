#!/usr/bin/env python3
"""A managed Claude Code agent whose Mod stops reporting is marked stale and can be
stopped for inactivity by the state its Mod last knew, unless its prompt holds
unsent text.

Uses an owned tmux server and worker, an isolated CLAUDE_CONFIG_DIR with the Mod
installed, and a synthetic loopback model. The idle agent's Mod is rewritten into
one that never reports, as a Mod whose timers Claude ended; the agent reads
unknown with `bridge_stale_ms`, `idle_agent_status` finds it safely idle, text
typed into its prompt and not sent makes it ineligible until cleared, and
`close_idle_agent` stops exactly that process. Then a Claude a trusted
vendetta.toml declares with an `idle_timeout`, its Mod quieted the same way, is
stopped by the project file's reconciler and shows as idle-stopped.
"""
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
import owned_worker  # noqa: E402
from fixtures import claude_mod, tmux_end  # noqa: E402
import tmux_control  # noqa: E402
from sandboxes import RELAY, Owner  # noqa: E402
from fixtures import anthropic_model, build  # noqa: E402
from fixtures.waiting import wait  # noqa: E402
from fixtures import git_env  # noqa: E402

BINARY = build.BIN / 'vendetta'
KEY = 'sk-ant-api03-' + 'x' * 80
PROMPT = 'SYNTHETIC STALE PROMPT about the owned fixture'
REPLY = 'SYNTHETIC STALE REPLY'
UNSENT = 'works now'
# The Mod's own title request, as plugins/harness-claude/integrations/hooks/titles.js asks it.
TITLE_ASK = 'Write a title of 3 to 6 words'


def reply(text, request):
    if TITLE_ASK in text:
        return 'Synthetic stale fixture'
    return REPLY if PROMPT in text else 'ok'


def main():
    if not shutil.which('claude'):
        print('SKIP claude is not installed')
        return
    # Short: the Mod's helper binds sockets under each state folder, and a Unix
    # socket's path holds at most 107 bytes.
    root = Path(tempfile.mkdtemp(prefix='vcs-'))
    server = anthropic_model.serve(reply)
    socket = str(root / 'tmux.sock')
    rpc = None
    try:
        config = root / 'claude-config'
        config.mkdir()
        (config / '.claude.json').write_text(json.dumps({
            'hasCompletedOnboarding': True, 'theme': 'dark', 'projects': {},
            'customApiKeyResponses': {'approved': [KEY[-20:]], 'rejected': []}}))
        project = root / 'project'
        subprocess.run(['git', 'init', '-q', str(project)], check=True, env=git_env.clean())
        (root / 'config.toml').write_text('')
        env = {key: value for key, value in os.environ.items()
               if not key.startswith(('CLAUDE', 'ANTHROPIC', 'TMUX'))}
        # Never override HOME; Claude's sessions and the Mod stay in the owned config.
        env.update(CLAUDE_CONFIG_DIR=str(config), ANTHROPIC_API_KEY=KEY,
                   ANTHROPIC_BASE_URL=server.base_url,
                   XDG_STATE_HOME=str(root / 'state'), XDG_CONFIG_HOME=str(root / 'xdg'),
                   VENDETTA_CONFIG=str(root / 'config.toml'),
                   # Under load Claude can take past the stop's 5 s to exit after
                   # its SIGTERM; the test asks that the stop ends it, not how fast.
                   VENDETTA_TEST_CLOSE_EXIT_MS='30000',
                   DISABLE_AUTOUPDATER='1', CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC='1')
        subprocess.run([str(BINARY.with_name('vendetta-harness-claude')), 'install'], check=True, env=env, capture_output=True)

        def tmux(*args):
            return subprocess.run(['tmux', '-f', '/dev/null', '-S', socket, *args],
                                  capture_output=True, text=True, env=env).stdout

        tmux('new-session', '-d', '-s', 'fixtures', '-x', '160', '-y', '40')
        rpc = tmux_control.Worker(socket, env)
        call = rpc.call
        receipt = call('create_agent', {'provider': 'claude', 'cwd': str(project), 'project': 'stale'},
                       timeout=120)
        target = receipt['target']
        screen = lambda: tmux('capture-pane', '-p', '-t', target)

        def listed():
            return next((a for a in call('list_agents')['agents'] if a['provider'] == 'claude'), None)

        agent = wait(lambda: (a := listed()) and a['state'] == 'idle' and a,
                     f'Claude never became ready for Vendetta:\n{screen()}', timeout=90)
        assert 'bridge_stale_ms' not in agent, agent
        sent = call('send_message', {'id': agent['id'], 'text': PROMPT})
        assert sent.get('submitted') is True, sent
        wait(lambda: f'● {REPLY}' in screen(), f'The prompt did not run:\n{screen()}', timeout=60)
        agent = wait(lambda: (a := listed()) and a['state'] == 'idle' and a,
                     f'Claude did not read idle after its turn:\n{screen()}', timeout=30)
        pid = agent['pid']

        # The Mod is replaced by one that binds but never reports, as one whose
        # timers Claude ended: Claude reloads it while idle.
        bridge = claude_mod.modules(config) / 'bridge.js'
        source = bridge.read_text()
        start = '  start(api) {\n    if (this.enabled) return;\n    this.enabled = true;\n'
        assert source.count(start) == 1, 'The Mod has no start to quiet'
        bridge.write_text(source.replace(start, start + '    return;\n'))
        stale = wait(lambda: (a := listed()) and a['state'] == 'unknown' and 'bridge_stale_ms' in a and a,
                     f'The quiet Mod was never marked stale: {listed()}\n{screen()}', timeout=90)
        print('PASS a Mod that stops reporting reads unknown, marked with when it last reported')

        def status():
            return call('idle_agent_status', {'id': stale['id']})

        eligible = wait(lambda: (s := status())['eligible'] and s,
                        f'A stale Mod that last read idle is not eligible: {status()}\n{screen()}',
                        timeout=30)
        print('PASS its last known idle state makes it eligible for an idle stop')

        tmux('send-keys', '-t', target, '-l', UNSENT)
        wait(lambda: UNSENT in screen(), f'The typed text never showed:\n{screen()}', timeout=15)
        refused = wait(lambda: not (s := status())['eligible'] and s,
                       f'Unsent text did not block the stop: {status()}\n{screen()}', timeout=15)
        assert 'unsent text' in refused['reason'], refused
        stopped = call('close_idle_agent', {'id': stale['id'], 'activity_key': eligible['activity_key']})
        assert stopped.get('terminated') is False, stopped
        print('PASS unsent text in its prompt blocks the stop')

        for _ in UNSENT:
            tmux('send-keys', '-t', target, 'BSpace')
        wait(lambda: UNSENT not in screen(), f'The typed text was not cleared:\n{screen()}', timeout=15)
        eligible = wait(lambda: (s := status())['eligible'] and s,
                        f'Cleared, it is not eligible again: {status()}\n{screen()}', timeout=30)
        stopped = call('close_idle_agent', {'id': stale['id'], 'activity_key': eligible['activity_key']})
        assert stopped.get('terminated') is True, stopped
        def running():
            try:
                return Path(f'/proc/{pid}/stat').read_text().rsplit(')', 1)[1].split()[0] != 'Z'
            except OSError:
                return False

        def why():
            try:
                lines = Path(f'/proc/{pid}/status').read_text().splitlines()
            except OSError:
                lines = []
            return 'The stopped Claude is still running: ' + ', '.join(
                line for line in lines if line.startswith(('State', 'PPid', 'Sig')))
        wait(lambda: not running(), why, timeout=15)
        print('PASS cleared, the stop goes through and ends exactly that Claude')
        rpc.close()
        rpc = None
        tmux_end.kill_server(['tmux', '-S', socket])
        bridge.write_text(source)
        declared(root, env, bridge, source.replace(start, start + '    return;\n'))
    finally:
        if rpc is not None:
            rpc.close()
        tmux_end.kill_server(['tmux', '-S', socket])
        tmux_end.kill_server(['tmux', '-S', str(root / 'declared.sock')])
        server.shutdown()
        shutil.rmtree(root, ignore_errors=True)


def declared(root, env, bridge, quiet):
    """A declared Claude whose Mod goes quiet stops by its last known idle state."""
    socket = root / 'declared.sock'
    state = root / 'ds'
    # The helper's control socket: its pid (7 digits at most) and start (20).
    longest = state / 'vendetta/interactive' / f'claude-control-{"9" * 7}-{"9" * 20}.sock'
    assert len(str(longest).encode()) <= 107, f'The state folder is too long for the helper\'s sockets: {longest}'
    (state / 'vendetta').mkdir(parents=True)
    (state / 'vendetta').chmod(0o700)
    project = root / 'declared'
    owned_worker.git_repo(project)
    owned_worker.Committed(project).write_text(f"""
[agents.quiet]
provider = "claude"
idle_timeout = "3s"
brief = "{PROMPT}"
""")
    (root / 'relay.py').write_text(RELAY)
    config = root / 'declared-config.toml'
    config.write_text(owned_worker.tmux_table(socket) + f"""
[plugins.relay]
command = ["{sys.executable}", "{root / 'relay.py'}"]
listen = "{root / 'relay.sock'}"
""")
    env = {**env, 'XDG_STATE_HOME': str(state), 'XDG_CONFIG_HOME': str(root / 'declared-xdg'),
           'VENDETTA_CONFIG': str(config), 'VENDETTA_TEST_FAST_RESTARTS': '1'}
    subprocess.check_call(['tmux', '-S', str(socket), '-f', '/dev/null', 'new-session', '-d', '-s', 'declared',
                           '-x', '160', '-y', '40', '-c', str(project), 'sleep', '100000'], env=env)
    log = root / 'declared-worker.log'
    try:
        with owned_worker.worker(BINARY, socket, config, env, log):
            owner = Owner(root / 'relay.sock')

            def ours():
                return next((f for f in owner.call('project_files')['files']
                             if f['folder'] == str(project)), None)

            def shown():
                return next((a['state'] for a in (ours() or {}).get('agents', []) if a['id'] == 'quiet'), None)

            def agent():
                return next((a for a in owner.call('list_agents')['agents']
                             if (a.get('declared') or {}).get('id') == 'quiet'), None)

            found = wait(lambda: (f := ours()) and f['agents'] and f, f'The project file was not found: {ours()}',
                         timeout=90)
            owned_worker.Control(env).call('trust_project', {'folder': str(project), 'trusted': True, 'hash': found['hash']})
            listed = wait(agent, 'The declared Claude was never listed', timeout=120)

            def screen():
                return subprocess.run(['tmux', '-S', str(socket), 'capture-pane', '-p', '-t', listed['pane']],
                                      capture_output=True, text=True, env=env).stdout

            def keys(*keys):
                subprocess.run(['tmux', '-S', str(socket), 'send-keys', '-t', listed['pane'], *keys],
                               capture_output=True, env=env, check=True)

            # Its brief runs first: quieted only once that turn has ended.
            wait(lambda: f'● {REPLY}' in screen(), lambda: f'The brief did not run:\n{screen()}', timeout=120)
            wait(lambda: (a := agent()) and a['state'] == 'idle' and a,
                 f'The declared Claude never read idle after its brief: {agent()}', timeout=60)
            # Unsent text holds it while its Mod goes quiet: its stop can only come after.
            keys('-l', UNSENT)
            wait(lambda: UNSENT in screen(), lambda: f'The typed text never showed:\n{screen()}', timeout=15)
            bridge.write_text(quiet)
            wait(lambda: (a := agent()) and a['state'] == 'unknown' and 'bridge_stale_ms' in a,
                 f'The declared Claude\'s quiet Mod was never marked stale: {agent()}', timeout=90)
            for _ in UNSENT:
                keys('BSpace')
            wait(lambda: UNSENT not in screen(), lambda: f'The typed text was not cleared:\n{screen()}', timeout=15)
            def why():
                listed = agent()
                status = owner.call('idle_agent_status', {'id': listed['id']}) if listed else None
                return f'{ours()}\n{listed}\n{status}'

            wait(lambda: shown() == 'idle_stopped', lambda: f'The declared Claude did not stop while idle: {why()}',
                 timeout=120)
            assert agent() is None, agent()
            print('PASS a declared Claude whose Mod went quiet stops by its last known idle state')
    except BaseException:
        print(log.read_text(errors='replace')[-6000:], file=sys.stderr)
        raise


if __name__ == '__main__':
    try:
        main()
    except AssertionError as error:
        print(f'FAIL {error}', file=sys.stderr)
        sys.exit(1)
