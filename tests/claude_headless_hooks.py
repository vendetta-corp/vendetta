#!/usr/bin/env python3
"""A real headless Claude Code: hooks, owner note, workflows, origins, and headless managers.

Tests on a synthetic loopback model with an isolated CLAUDE_CONFIG_DIR:
- `appendSystemPrompt` delivers the owner note and workflows (including manager instructions)
  at start.
- `--name` shows as the agent's title before any message is sent.
- `UserPromptSubmit` delivers updated workflows/role (over 20,000 characters whole across
  multiple hook slots) on the next prompt when a running agent becomes a manager, and does not
  repeat them on the prompt after.
- `PostToolUse` checks a written `vendetta.toml` and feeds its error back to the model.
- `Stop` sends back a final reply whose `vendetta://` link opens nothing, once per turn, and
  lets the fixed reply through.
- A headless manager (`--headless --manager`) starts without a terminal, creates both regular
  and headless members, runs `vendetta agent team` and `plan` from its
  tools (identified by its process), and is not ended for idleness while its team works.

Run after the itest build: python3 tests/claude_headless_hooks.py"""
import contextlib
import json
import os
from pathlib import Path
import shutil
import signal
import subprocess
import sys
import tempfile
import threading

sys.path.insert(0, str(Path(__file__).resolve().parent))
import owned_worker  # noqa: E402
from fixtures import anthropic_model, build, git_env, tmux_end  # noqa: E402
from fixtures.waiting import wait  # noqa: E402

PROGRAMS = ('vendetta', 'vendetta-harness-claude', 'vendetta-terminal-tmux')
KEY = 'sk-ant-api03-' + 'x' * 80
SYSTEMS = []
SEEN = []
LAST_TURN = []
HOLD = threading.Event()
TOOL_COMMANDS = {}


def reply(text, request):
    """Drives tool calls, bad links, and held replies for the headless hooks & manager test."""
    SYSTEMS.append(json.dumps(request.get('system', '')))
    said = [
        block if isinstance(block, str) else json.dumps(block)
        for turn in request['messages']
        if turn['role'] == 'user'
        for block in ([turn['content']] if isinstance(turn['content'], str) else turn['content'])
    ]
    # Whole: what a hook adds comes as a message of its own, not always the user's.
    SEEN.append(json.dumps(request['messages'][-3:]))
    last_asst = max(
        (i for i, m in enumerate(request['messages']) if m.get('role') == 'assistant'),
        default=-1,
    )
    LAST_TURN.append(json.dumps(request['messages'][last_asst + 1:]))

    # If the Stop hook sent back a broken link, fix it on the second attempt.
    if 'Vendetta: these links in your reply open nothing:' in json.dumps(request['messages'][-1]):
        return 'SYNTHETIC FIXED REPLY'

    words = [
        (at, word)
        for at, block in enumerate(said)
        for word in (
            'CHECK_SYSTEM', 'BAD_LINK', 'WRITE_TOML', 'HOLD_MEMBER',
            'CHECK_UPDATED_WF', 'CHECK_NO_REPEAT', *TOOL_COMMANDS,
        )
        if f'WORD {word}' in block
    ]
    if not words:
        return 'ok'
    at, word = words[-1]
    has_result = any('tool_result' in block for block in said[at + 1:])

    if word == 'BAD_LINK':
        return 'See [missing](vendetta://conversation/00000000000000000000000000000000).'
    if word == 'WRITE_TOML' and not has_result:
        return anthropic_model.tool(
            'toolu_write_toml',
            'Write',
            {'file_path': TOOL_COMMANDS['TOML_PATH'], 'content': 'not valid toml = = =\n'},
        )
    if word in TOOL_COMMANDS and word != 'TOML_PATH' and not has_result:
        return anthropic_model.tool(
            f'toolu_cmd_{word}',
            'Bash',
            {'command': TOOL_COMMANDS[word], 'description': f'Run {word}'},
        )
    if word == 'HOLD_MEMBER':
        return anthropic_model.held(f'SYNTHETIC REPLY {word}', HOLD)
    return f'SYNTHETIC REPLY {word}'


def alive(pid):
    said = subprocess.run(['ps', '-o', 'stat=', '-p', str(pid)], capture_output=True, text=True).stdout.strip()
    return bool(said) and not said.startswith('Z')


def main():
    if not shutil.which('claude'):
        print('SKIP claude is not installed')
        return
    root = Path(tempfile.mkdtemp(prefix='vhh-')).resolve()
    (root / 'bin').mkdir()
    for name in PROGRAMS:
        shutil.copy2(build.BIN / name, root / 'bin' / name)
    BINARY = root / 'bin' / 'vendetta'
    HARNESS = root / 'bin' / 'vendetta-harness-claude'
    server = anthropic_model.serve(reply)
    socket = str(root / 'tmux.sock')
    kept_pids = []
    try:
        with contextlib.ExitStack() as stack:
            config = root / 'claude-config'
            config.mkdir()
            project = root / 'project'
            subprocess.run(['git', 'init', '-q', str(project)], check=True, env=git_env.clean())
            (config / '.claude.json').write_text(json.dumps({
                'hasCompletedOnboarding': True,
                'theme': 'dark',
                'projects': {str(project): {'hasTrustDialogAccepted': True}},
                'customApiKeyResponses': {'approved': [KEY[-20:]], 'rejected': []},
            }))
            # What the regular member would ask of its terminal at its start.
            (config / 'settings.json').write_text(json.dumps({'skipDangerousModePermissionPrompt': True}))
            wf_dir = root / 'bigwf'
            wf_dir.mkdir()
            all_body = 'BIG_ALL_START\n' + ('all-rule-line-01234\n' * 500) + 'BIG_ALL_END\n'
            mgr_body = 'BIG_MGR_START\n' + ('mgr-rule-line-01234\n' * 520) + 'BIG_MGR_END\n'
            (wf_dir / 'vendetta-workflow.toml').write_text(
                'vendetta_workflow = 1\nname = "bigwf"\nversion = "1.0.0"\n\n'
                '[instructions]\nall = "all.md"\nmanager = "manager.md"\n'
            )
            (wf_dir / 'all.md').write_text(all_body)
            (wf_dir / 'manager.md').write_text(mgr_body)
            worker_config = root / 'config.toml'
            worker_config.write_text(
                owned_worker.tmux_table(socket)
                + '\n[plugins.harness-claude]\n'
                + '[harnesses.claude]\n'
                + 'args = ["--permission-mode", "bypassPermissions", "--allow-dangerously-skip-permissions"]\n'
                + f'\n[workflows.bigwf]\npath = "{wf_dir}"\n'
            )
            (root / 'run').mkdir(mode=0o700)
            env = {
                key: value
                for key, value in os.environ.items()
                if not key.startswith(('CLAUDE', 'ANTHROPIC', 'TMUX', 'VENDETTA_AGENT', 'VENDETTA_CHAT', 'VENDETTA_SESSION'))
            }
            env.update(
                CLAUDE_CONFIG_DIR=str(config),
                ANTHROPIC_API_KEY=KEY,
                ANTHROPIC_BASE_URL=server.base_url,
                XDG_STATE_HOME=str(root / 'state'),
                VENDETTA_CONFIG=str(worker_config),
                DISABLE_AUTOUPDATER='1',
                CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC='1',
            )
            if sys.platform == 'darwin':
                env['XDG_RUNTIME_DIR'] = str(root / 'run')
            owned_worker.own_data(env)
            owned_worker.own_harness_home(env)
            subprocess.run([str(HARNESS), 'install'], check=True, env=env, capture_output=True)
            log = root / 'worker.log'
            stack.enter_context(owned_worker.worker(BINARY, socket, worker_config, env, log))
            rpc = owned_worker.Control(env, 'headless-hooks-test')
            stack.callback(rpc.close)

            def tail():
                return log.read_text(errors='replace')[-3000:]

            def agents():
                return [a for a in rpc.call('list_agents')['agents'] if a['provider'] == 'claude']

            def by_title(title, state=None):
                for a in agents():
                    if a.get('title') == title and state in (None, a['state']):
                        return a
                return None

            def history_texts(agent_id):
                rows = rpc.call('read_agent_history', {'id': agent_id})['messages']
                return [row['text'] for row in rows]

            # 2. Create a headless manager.
            TOOL_COMMANDS['TOML_PATH'] = str(project / 'vendetta.toml')
            created = subprocess.run(
                [
                    str(BINARY), '--config', str(worker_config), 'agent', 'create',
                    '--provider', 'claude', '--headless', '--manager',
                    '--name', 'HeadlessMgr', '--cwd', str(project), '--project', 'hhooks',
                    '--task', 'WORD CHECK_SYSTEM',
                ],
                env=env,
                capture_output=True,
                text=True,
            )
            assert created.returncode == 0, f'{created}\n{tail()}'
            mgr = wait(lambda: by_title('HeadlessMgr', 'idle'), tail)
            kept_pids.append(mgr['pid'])
            assert mgr['headless'] is True and not mgr.get('pane'), mgr
            wait(lambda: any('SYNTHETIC REPLY CHECK_SYSTEM' in t for t in history_texts(mgr['id'])), tail)
            assert any('Read the `vendetta` skill' in s for s in SYSTEMS), 'Missing OWNER_NOTE in system prompt'
            assert any('vendetta agent team' in s for s in SYSTEMS), 'Missing manager workflow in system prompt'
            print('PASS headless manager starts and receives OWNER_NOTE + manager workflows', flush=True)

            # 3. PostToolUse checks a broken vendetta.toml and passes the error back to the model.
            SEEN.clear()
            got = rpc.call('send_message', {'id': mgr['id'], 'text': 'WORD WRITE_TOML'})
            assert got.get('submitted') is True, got
            wait(lambda: any('SYNTHETIC REPLY WRITE_TOML' in t for t in history_texts(mgr['id'])), tail)
            assert any('does not check' in u for u in SEEN), f'PostToolUse error missing: {SEEN[-4:]}'
            print('PASS PostToolUse checks written vendetta.toml', flush=True)

            # 4. Stop hook sends back a broken vendetta:// link once, then lets the fixed reply through.
            got = rpc.call('send_message', {'id': mgr['id'], 'text': 'WORD BAD_LINK'})
            assert got.get('submitted') is True, got
            wait(lambda: any('SYNTHETIC FIXED REPLY' in t for t in history_texts(mgr['id'])), tail)
            print('PASS Stop hook sends back broken vendetta:// link and accepts fixed reply', flush=True)

            # 5. Headless manager runs vendetta agent tools and creates both headless and regular members.
            out_file = root / 'mgr-tools.txt'
            TOOL_COMMANDS['MGR_TOOLS'] = (
                f'{BINARY} --config {worker_config} agent create --provider claude --headless '
                f'--name HeadlessSub --cwd {project} --project hhooks && '
                f'{BINARY} --config {worker_config} agent create --provider claude '
                f'--name RegularSub --cwd {project} --project hhooks'
            )
            TOOL_COMMANDS['MGR_TEAM'] = (
                f'{BINARY} --config {worker_config} agent team > {out_file} && '
                f'{BINARY} --config {worker_config} agent plan set "in_progress:Check team"'
            )
            got = rpc.call('send_message', {'id': mgr['id'], 'text': 'WORD MGR_TOOLS'})
            assert got.get('submitted') is True, got
            wait(lambda: any('SYNTHETIC REPLY MGR_TOOLS' in t for t in history_texts(mgr['id'])),
                 lambda: f'{SEEN[-1][-3000:]}\n{tail()}', timeout=60)

            def members():
                screen = subprocess.run(
                    ['tmux', '-S', socket, 'capture-pane', '-p', '-t', '%0'], capture_output=True, text=True).stdout
                listed = [(one['title'], one['state'], one['detail'], one['pane']) for one in rpc.call('list_agents')['agents']]
                return f'{listed}\n{screen}'

            sub_h = wait(lambda: by_title('HeadlessSub', 'idle'), members)
            sub_r = wait(lambda: by_title('RegularSub', 'idle'), members, timeout=60)
            kept_pids.extend([sub_h['pid'], sub_r['pid']])
            assert sub_h['headless'] is True and sub_r.get('headless', False) is False
            assert history_texts(sub_h['id']) == [], 'HeadlessSub should show its --name before any message'
            print('PASS --name shows on a headless agent before its first message', flush=True)
            got = rpc.call('send_message', {'id': mgr['id'], 'text': 'WORD MGR_TEAM'})
            assert got.get('submitted') is True, got
            wait(lambda: any('SYNTHETIC REPLY MGR_TEAM' in t for t in history_texts(mgr['id'])),
                 lambda: f'{SEEN[-1][-3000:]}\n{tail()}', timeout=60)
            team_out = out_file.read_text()
            assert 'HeadlessSub' in team_out and 'RegularSub' in team_out, team_out
            plan = rpc.call('read_agent_todos', {'id': mgr['id']})
            assert 'Check team' in json.dumps(plan), plan
            print('PASS headless manager creates headless & regular members and runs agent tools', flush=True)

            # 6. Headless manager is ineligible for idle stop while a member works, eligible once idle.
            HOLD.clear()
            got = rpc.call('send_message', {'id': sub_h['id'], 'text': 'WORD HOLD_MEMBER'})
            assert got.get('submitted') is True, got
            wait(lambda: by_title('HeadlessSub', 'running'), members)

            def idle():
                return rpc.call('idle_agent_status', {'id': mgr['id']})

            wait(lambda: 'team is working' in (idle()['reason'] or ''), idle)
            HOLD.set()
            wait(lambda: by_title('HeadlessSub', 'idle'), members)
            wait(lambda: idle()['eligible'], idle)
            print('PASS headless manager is never ended for idleness while its team works', flush=True)

            # 7. Promoting a running headless agent to manager delivers the new >20,000-char
            #    workflow text whole via UserPromptSubmit on the next prompt, and not again after.
            assigned = rpc.call(
                'assign_agents',
                {'manager': sub_h['id'], 'members': [sub_r['id']]},
            )
            assert assigned, assigned
            SEEN.clear()
            LAST_TURN.clear()
            got = rpc.call('send_message', {'id': sub_h['id'], 'text': 'WORD CHECK_UPDATED_WF'})
            assert got.get('submitted') is True, got
            wait(lambda: any('SYNTHETIC REPLY CHECK_UPDATED_WF' in t for t in history_texts(sub_h['id'])), tail)
            latest = LAST_TURN[-1]
            for marker in ('BIG_ALL_START', 'BIG_ALL_END', 'BIG_MGR_START', 'BIG_MGR_END'):
                assert marker in latest, f'Updated workflow marker {marker} missing from request'
            assert len(all_body) + len(mgr_body) > 20_000
            assert 'all-rule-line-01234' in latest and 'mgr-rule-line-01234' in latest
            LAST_TURN.clear()
            got = rpc.call('send_message', {'id': sub_h['id'], 'text': 'WORD CHECK_NO_REPEAT'})
            assert got.get('submitted') is True, got
            wait(lambda: any('SYNTHETIC REPLY CHECK_NO_REPEAT' in t for t in history_texts(sub_h['id'])), tail)
            assert 'BIG_MGR_START' not in LAST_TURN[-1], 'Unchanged workflow was re-sent on next prompt'
            print('PASS updated >20,000-char workflow arrives whole on next prompt and does not repeat', flush=True)
    finally:
        HOLD.set()
        for pid in kept_pids:
            with contextlib.suppress(ProcessLookupError):
                os.kill(pid, signal.SIGTERM)
        tmux_end.kill_server(['tmux', '-S', socket])
        server.shutdown()
        if '--keep' not in sys.argv:
            shutil.rmtree(root, ignore_errors=True)
        else:
            print(root)


if __name__ == '__main__':
    try:
        main()
    except AssertionError as error:
        print(f'FAIL {error}', file=sys.stderr)
        sys.exit(1)
