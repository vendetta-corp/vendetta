#!/usr/bin/env python3
"""A Claude Code session whose state is lost comes back by itself, in its conversation.

Uses an owned tmux server and worker, an isolated CLAUDE_CONFIG_DIR with the Mod
installed, and a synthetic loopback model. The idle session's Mod is rewritten into
one that takes up nothing the Mod before it kept, as a reload that loses the state:
it asks Claude, reads idle in the same process, and takes a prompt. Then one that
cannot ask either: the session stays unknown, is left alone while its prompt holds
unsent text, and once cleared is restarted by the worker, its conversation going on;
so is one whose Mod goes silent, in a worktree it went into too, but not before the transcript
shows that the subagent it last named ended, and the subagent and the shell started since, and not
one started by hand in a terminal, whose chat is told, and which the owner's restart brings back.
"""
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import threading

sys.path.insert(0, str(Path(__file__).resolve().parent))
from fixtures import claude_mod, tmux_end  # noqa: E402
import owned_worker  # noqa: E402
from fixtures import anthropic_model, build  # noqa: E402
from fixtures.waiting import soon, wait  # noqa: E402
from fixtures import git_env  # noqa: E402

BINARY = build.BIN / 'vendetta'
KEY = 'sk-ant-api03-' + 'x' * 80
PROMPTS = FIRST, ASKED, RESTARTED, WORKING, MOVED, SILENT, BY_HAND = tuple(
    f'SYNTHETIC {name} PROMPT about the owned fixture'
    for name in ('FIRST', 'ASKED', 'RESTARTED', 'WORKING', 'MOVED', 'SILENT', 'BY HAND'))
SUBAGENT = 'SYNTHETIC SUBAGENT TASK of the owned fixture'
LATER = 'SYNTHETIC LATER TASK of the owned fixture'
UNSENT = 'half a thought'
TITLE_ASK = 'Write a title of 3 to 6 words'
# What each prompt's request held, by prompt.
seen = {}
# Set once the subagent may answer.
subagent_ends = threading.Event()
# The same for the one started as the first ended, and once that turn answered.
later_ends = threading.Event()
later_started = threading.Event()
# The file the shell started with it waits for.
shell_ends = []


def subagent(call, prompt, request):
    tools = {tool['name'] for tool in request.get('tools', [])}
    spawn = next((name for name in ('Agent', 'Task') if name in tools), None)
    assert spawn, f'Claude offers no subagent tool: {sorted(tools)}'
    return anthropic_model.tool(call, spawn, {
        'description': 'Owned subagent', 'prompt': prompt,
        'subagent_type': 'general-purpose', 'run_in_background': True})


def reply(text, request):
    if TITLE_ASK in text:
        return 'Synthetic unknown fixture'
    first = json.dumps(next((m for m in request.get('messages', []) if m['role'] == 'user'), ''))
    if SUBAGENT in first:
        return anthropic_model.held('The subagent is done.', subagent_ends)
    if LATER in first:
        return anthropic_model.held('The later one is done.', later_ends)
    newest = max(PROMPTS, key=text.rfind)
    if newest not in text:
        return 'ok'
    seen[newest] = text
    if newest == WORKING and SUBAGENT not in text:
        return subagent('toolu_unknown_subagent', SUBAGENT, request)
    if newest == WORKING and 'The subagent is done.' in text:
        if 'toolu_unknown_later' not in text:
            return [subagent('toolu_unknown_later', LATER, request),
                    anthropic_model.tool('toolu_unknown_shell', 'Bash', {
                        'command': f'until [ -e {shell_ends[0]} ]; do sleep 0.2; done',
                        'description': 'Owned shell', 'run_in_background': True}),
                    anthropic_model.tool('toolu_unknown_mcp', 'mcp__slow__wait', {})]
        later_started.set()
    if newest == MOVED and 'toolu_unknown_worktree' not in text:
        return anthropic_model.tool('toolu_unknown_worktree', 'EnterWorktree', {'name': 'owned'})
    return newest.replace('PROMPT', 'REPLY')


def main():
    if not shutil.which('claude'):
        print('SKIP claude is not installed')
        return
    root = Path(tempfile.mkdtemp(prefix='vcu-')).resolve()
    server = anthropic_model.serve(reply)
    socket = str(root / 'tmux.sock')
    rpc = None
    try:
        config, project = root / 'claude-config', root / 'project'
        config.mkdir()
        (config / '.claude.json').write_text(json.dumps({
            'hasCompletedOnboarding': True, 'theme': 'dark',
            'projects': {str(project): {'hasTrustDialogAccepted': True}},
            'mcpServers': {'slow': {'type': 'stdio', 'command': sys.executable, 'args': [
                str(Path(__file__).resolve().parent / 'fixtures/slow_mcp.py'), str(root / 'call-ends')]}},
            'customApiKeyResponses': {'approved': [KEY[-20:]], 'rejected': []}}))
        (config / 'settings.json').write_text(json.dumps({
            'permissions': {'disableAutoMode': 'disable', 'allow': [
                'Agent', 'Task', 'Bash', 'EnterWorktree', 'mcp__slow']}}))
        subprocess.run(['git', 'init', '-q', str(project)], check=True, env=git_env.clean())
        subprocess.run(['git', '-C', str(project), '-c', 'user.name=Owned', '-c', 'user.email=owned@example.invalid',
                        'commit', '-q', '--allow-empty', '-m', 'Owned'], check=True, env=git_env.clean())
        (root / 'config.toml').write_text(owned_worker.tmux_table(socket))
        env = {key: value for key, value in os.environ.items()
               if not key.startswith(('CLAUDE', 'ANTHROPIC', 'TMUX'))}
        # Never override HOME; Claude's sessions and the Mod stay in the owned config.
        env.update(CLAUDE_CONFIG_DIR=str(config), ANTHROPIC_API_KEY=KEY, ANTHROPIC_BASE_URL=server.base_url,
                   XDG_STATE_HOME=str(root / 'state'), XDG_CONFIG_HOME=str(root / 'xdg'),
                   VENDETTA_CONFIG=str(root / 'config.toml'),
                   # Longer than the Mod takes to ask Claude, so only what it can't tell is restarted.
                   VENDETTA_TEST_UNKNOWN_FOR_MS='8000', VENDETTA_TEST_UNKNOWN_QUIET_MS='1000',
                   VENDETTA_TEST_AGENT_RESTARTS_CHECK_MS='500', VENDETTA_TEST_UNKNOWN_BACKOFF_MS='1000',
                   # A call to an MCP server goes to the background this soon.
                   CLAUDE_CODE_MCP_AUTO_BACKGROUND_MS='1000',
                   DISABLE_AUTOUPDATER='1', CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC='1')
        subprocess.run([str(BINARY.with_name('vendetta-harness-claude')), 'install'], check=True, env=env,
                       capture_output=True)

        def tmux(*args):
            return subprocess.run(['tmux', '-f', '/dev/null', '-S', socket, *args],
                                  capture_output=True, text=True, env=env).stdout

        tmux('new-session', '-d', '-s', 'fixtures', '-x', '160', '-y', '40')
        with owned_worker.worker(BINARY, socket, root / 'config.toml', env, root / 'worker.log'):
            rpc = owned_worker.Control(env, 'claude-unknown-test')
            rpc.call('create_agent', {'provider': 'claude', 'cwd': str(project), 'project': 'unknown'}, timeout=120)

            def listed(state=None):
                found = next((a for a in rpc.call('list_agents')['agents'] if a['provider'] == 'claude'), None)
                return found if found and state in (None, found['state']) else None

            def screen():
                agent = listed()
                return tmux('capture-pane', '-p', '-t', agent['pane']) if agent else 'no agent'

            def ask(prompt, then='idle'):
                agent = wait(lambda: listed('idle'), lambda: f'Never idle before {prompt}: {listed()}\n{screen()}',
                             timeout=90)
                sent = rpc.call('send_message', {'id': agent['id'], 'text': prompt})
                assert sent.get('submitted') is True, f'{sent}\n{screen()}'
                wait(lambda: prompt.replace('PROMPT', 'REPLY') in screen(), lambda: f'{prompt} did not run:\n{screen()}',
                     timeout=60)
                return wait(lambda: listed(then), lambda: f'Not {then} after {prompt}: {listed()}', timeout=30)

            before = ask(FIRST)
            bridge = claude_mod.modules(config) / 'bridge.js'
            # Claude draws its prompt anew at this reload, which says idle too: in this process alone,
            # the Mod goes by it no more, as when nothing draws it.
            register = bridge.with_name('register.js')
            drawn = "bridge.state === 'unknown') {"
            assert register.read_text().count(drawn) == 2, 'The Mod reads the drawn prompt elsewhere'
            register.write_text(register.read_text().replace(
                drawn, f"bridge.state === 'unknown' && bridge.root && !bridge.root.startsWith('{before['pid']}:')) {{"))
            source = bridge.read_text()

            def without(source, call):
                assert source.count(call) == 1, f'The Mod has no {call}'
                return source.replace(call, '')

            def helpers(agent):
                return {path.name for path in
                        owned_worker.native_records(env).glob(f'claude-native-{agent["pid"]}-*.json')}

            def reload(agent, changed):
                """Installs that Mod under `agent` and waits until its own helper serves it. A Claude just
                started reads its Mods before it watches them, and never sees a change made in between:
                it is written again, differently, until one is taken up."""
                old = helpers(agent)
                for again in range(12):
                    bridge.write_text(changed + '// again\n' * again)
                    if soon(lambda: helpers(agent) - old, timeout=5):
                        return
                raise AssertionError(f'Claude did not reload the Mod: {listed()}\n{screen()}')

            def restarted_from(agent):
                return wait(lambda: (a := listed()) and a['pid'] != agent['pid'] and helpers(a) and a,
                            lambda: f'It was not restarted: {listed()}\n{screen()}', timeout=120)

            keeps_nothing = without(source, '      await this.restoreLoop(api);\n')
            bridge.write_text(keeps_nothing)
            wait(lambda: listed('unknown'), lambda: f'The reloaded Mod lost nothing: {listed()}', timeout=60, every=.05)
            after = ask(ASKED)
            assert after['pid'] == before['pid'], (before, after)
            print('PASS a reloaded Mod that lost the state asks Claude for it, and the session takes prompts')

            tmux('send-keys', '-t', after['pane'], '-l', UNSENT)
            wait(lambda: UNSENT in screen(), lambda: f'The typed text never showed:\n{screen()}', timeout=15)
            bridge.write_text(without(keeps_nothing, '      await this.askState(api);\n'))
            wait(lambda: listed('unknown'), lambda: f'The Mod that cannot ask lost nothing: {listed()}', timeout=60)
            refused = rpc.call('restart_agent', {'id': listed()['id']})
            assert refused.get('rejected') is True and refused['reason'].startswith('busy'), refused
            assert listed('unknown')['pid'] == before['pid'], listed()
            print('PASS unsent text in its prompt holds the restart')

            for _ in UNSENT:
                tmux('send-keys', '-t', after['pane'], 'BSpace')
            fresh = restarted_from(before)
            assert fresh['conversation_key'] == before['conversation_key'], (before, fresh)
            # Claude keeps a Mod while a subagent works, so this one goes quiet by a file.
            quiet = root / 'quiet'
            post = '  async post(api, socket, path, body) {\n'
            assert source.count(post) == 1, 'The Mod posts elsewhere'
            reload(fresh, source.replace(post, post + '    if (await api.fs.read('
                                         f"{json.dumps(str(quiet))}).then(() => true, () => false)) throw new Error('quiet');\n"))
            ask(RESTARTED)
            assert FIRST in seen[RESTARTED] and ASKED in seen[RESTARTED], 'The restarted session lost its conversation'
            print('PASS a session that stays unknown is restarted by the worker, its conversation going on')

            # A Mod that says nothing any more, not even that it is there.
            start = '  start(api) {\n    if (this.enabled) return;\n    this.enabled = true;\n'
            assert source.count(start) == 1, 'The Mod has no start to quiet'
            silent = source.replace(start, start + '    return;\n')
            working = ask(WORKING, 'running')
            quiet.write_text('quiet')
            wait(lambda: listed('unknown'), lambda: f'The silent Mod is still known: {listed()}', timeout=120)
            refused = rpc.call('restart_agent', {'id': listed()['id']})
            assert refused.get('rejected') is True and refused['reason'].startswith('busy'), refused
            assert listed('unknown')['pid'] == working['pid'] == fresh['pid'], listed()
            print('PASS the subagent a silent Mod last named holds the restart')

            # It ends while the Mod says nothing, and Claude starts more: the transcript tells.
            def replaced():
                return soon(lambda: (a := listed()) and a['pid'] != fresh['pid'], timeout=8)

            shell_ends.append(root / 'shell-ends')
            subagent_ends.set()
            assert later_started.wait(60), f'Its end started nothing:\n{screen()}'
            assert not replaced(), 'Restarted over a subagent and a shell started since'
            later_ends.set()
            assert not replaced(), 'Restarted over a shell started since'
            shell_ends[0].touch()
            assert not replaced(), 'Restarted over an MCP call that went to the background'
            print('PASS so do the subagent, the shell and the MCP call started while it was silent, each until it ends')

            (root / 'call-ends').touch()
            again = restarted_from(fresh)
            assert again['conversation_key'] == before['conversation_key'], (before, again)
            quiet.unlink()
            print('PASS once the transcript shows their ends, the session is restarted')

            moving = ask(MOVED)
            assert moving['cwd'] != before['cwd'], f'It did not go to its worktree: {moving}\n{screen()}'
            bridge.write_text(silent)
            # The new one's Mod is silent too: its conversation is known by its start alone.
            again = wait(lambda: (a := listed()) and a['pid'] != moving['pid'] and a['session_id'] and a,
                         lambda: f'The silent one was not restarted: {listed()}\n{screen()}', timeout=120)
            assert again['conversation_key'] == before['conversation_key'], (before, again)
            reload(again, source)
            ask(SILENT)
            assert MOVED in seen[SILENT], 'The restarted session lost its conversation'
            print('PASS one that went into a worktree, and whose Mod went silent, is restarted too')

            closed = rpc.call('close_agent', {'id': listed()['id']})
            assert closed['terminated'] is True, closed
            tmux('new-window', '-t', 'fixtures', '-c', str(project), 'claude')
            hand = ask(BY_HAND)
            assert hand['managed'] is False and hand['pid'] != again['pid'], hand
            bridge.write_text(silent)

            def notes():
                return [note['text'] for note in rpc.call('agent_notes')['notes']
                        if note['conversation_key'] == hand['conversation_key']]

            wait(notes, lambda: f'Its chat was not told: {listed()}\n{screen()}', timeout=60)
            assert len(notes()) == 1 and 'Started by hand' in notes()[0], notes()
            assert listed('unknown')['pid'] == hand['pid'], listed()
            restarted = wait(lambda: (r := rpc.call('restart_agent', {'id': listed()['id']}, timeout=90))['restarted'] and r,
                             lambda: f'The owner could not restart it: {listed()}\n{screen()}', timeout=60)
            assert restarted['conversation_key'] == hand['conversation_key'], restarted
            print('PASS one started by hand is left alone, its chat told once, and the owner restarts it')
    finally:
        if rpc is not None:
            rpc.socket.close()
        tmux_end.kill_server(['tmux', '-S', socket])
        server.shutdown()
        # The tools plugin's store is read-only.
        subprocess.run(['chmod', '-R', 'u+w', str(root)], check=False)
        shutil.rmtree(root)


if __name__ == '__main__':
    try:
        main()
    except AssertionError as error:
        print(f'FAIL {error}', file=sys.stderr)
        sys.exit(1)
