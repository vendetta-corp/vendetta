#!/usr/bin/env python3
"""What goes on around a headless Claude's turns, against a real Claude Code and a stand-in model:

- Background shell: shown as running with background.jobs == 1; when it finishes, its own turn runs
  and its notification is not shown as a prompt of the owner's.
- Server: a background shell listening steadily on TCP does not keep the agent running and lets
  idle close proceed.
- Sub-agent: shown in read_agent_progress while working (description, kind, status), gone when done.
- Wake-up (ScheduleWakeup): agent is idle, idle_agent_status refuses with "goes on".
- Context use, cost, model, effort: agent_info reports context (used, window), cost_usd, model and
  effort.
- Login refused (401): auth_failed is set on the agent, cleared on the next turn.
- Plan (`vendetta agent plan set -`): read_agent_todos returns the agent's Progress.

Run after the itest build: python3 tests/claude_headless_work.py"""
import contextlib
import json
import os
from pathlib import Path
import shutil
import signal
import subprocess
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
import owned_worker  # noqa: E402
from fixtures import anthropic_model, build, git_env, tmux_end  # noqa: E402
from fixtures.waiting import wait  # noqa: E402

PROGRAMS = ('vendetta', 'vendetta-harness-claude', 'vendetta-terminal-tmux')
KEY = 'sk-ant-api03-' + 'x' * 80
FAIL_AUTH = []
PLAN_CMD = []


def reply(text, request):
    said = [block if isinstance(block, str) else json.dumps(block)
            for turn in request['messages'] if turn['role'] == 'user'
            for block in ([turn['content']] if isinstance(turn['content'], str) else turn['content'])]
    if any('SUBAGENT_BODY' in block for block in said) and not any('tool_result' in block for block in said):
        return anthropic_model.tool('toolu_sub_wait', 'Bash', {
            'command': 'until [ -e owned-sub-go ]; do sleep 0.1; done',
            'description': 'Wait for subagent release',
        })
    words = [(at, word) for at, block in enumerate(said)
             for word in ('HELLO', 'BG', 'SERVER', 'SUB', 'WAKE', 'PLAN', 'AUTH_BAD', 'AUTH_OK')
             if f'WORD {word}' in block]
    if not words:
        return 'SYNTHETIC REPLY BG_DONE'
    at, word = words[-1]
    has_result = any('tool_result' in block for block in said[at + 1:])
    if word == 'BG' and not has_result:
        return anthropic_model.tool('toolu_bg', 'Bash', {
            'command': 'until [ -e owned-bg-go ]; do sleep 0.1; done; echo bgdone',
            'description': 'Owned background job',
            'run_in_background': True,
        })
    if word == 'SERVER' and not has_result:
        py = sys.executable
        cmd = (
            f"{py} -c \"import socket, time; s=socket.socket(); s.bind(('127.0.0.1', 0)); "
            "s.listen(1); open('owned-srv-up', 'w').write('1'); "
            "import os; "
            "[time.sleep(0.1) for _ in iter(lambda: not os.path.exists('owned-srv-stop'), False)]\""
        )
        return anthropic_model.tool('toolu_srv', 'Bash', {
            'command': cmd,
            'description': 'Owned server',
            'run_in_background': True,
        })
    if word == 'SUB' and not has_result:
        return anthropic_model.tool('toolu_sub', 'Agent', {
            'description': 'Owned subagent task',
            'prompt': 'SUBAGENT_BODY',
            'subagent_type': 'general-purpose',
            'run_in_background': True,
        })
    if word == 'WAKE' and not has_result:
        return anthropic_model.tool('toolu_wake', 'ScheduleWakeup', {
            'delaySeconds': 60,
            'prompt': 'Owned wakeup',
            'reason': 'Owned test',
            'noop': False,
        })
    if word == 'PLAN' and not has_result:
        return anthropic_model.tool('toolu_plan', 'Bash', {
            'command': PLAN_CMD[0],
            'description': 'Set agent plan',
        })
    return f'SYNTHETIC REPLY {word}'


def main():
    if not shutil.which('claude'):
        print('SKIP claude is not installed')
        return
    root = Path(tempfile.mkdtemp(prefix='vhw-')).resolve()
    (root / 'bin').mkdir()
    for name in PROGRAMS:
        shutil.copy2(build.BIN / name, root / 'bin' / name)
    BINARY, HARNESS = (root / 'bin' / name for name in PROGRAMS[:2])

    server = anthropic_model.serve(reply)
    handler = server.RequestHandlerClass
    orig_post = handler.do_POST

    def post(self):
        if FAIL_AUTH:
            self.rfile.read(int(self.headers.get('content-length', 0)))
            body = json.dumps({
                'type': 'error',
                'error': {'type': 'authentication_error', 'message': 'invalid x-api-key'},
            }).encode()
            self.send_response(401)
            self.send_header('content-type', 'application/json')
            self.send_header('content-length', str(len(body)))
            self.end_headers()
            self.wfile.write(body)
        else:
            orig_post(self)

    handler.do_POST = post
    socket = str(root / 'tmux.sock')
    kept = []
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
            worker_config = root / 'config.toml'
            worker_config.write_text(
                owned_worker.tmux_table(socket)
                + '\n[plugins.harness-claude]\n'
                + '[harnesses.claude]\n'
                + 'args = ["--permission-mode", "bypassPermissions", "--allow-dangerously-skip-permissions"]\n'
            )
            (root / 'run').mkdir(mode=0o700)
            env = {key: value for key, value in os.environ.items()
                   if not key.startswith(('CLAUDE', 'ANTHROPIC', 'TMUX', 'VENDETTA_AGENT', 'VENDETTA_CHAT', 'VENDETTA_SESSION'))}
            env.update(
                CLAUDE_CONFIG_DIR=str(config),
                ANTHROPIC_API_KEY=KEY,
                ANTHROPIC_BASE_URL=server.base_url,
                XDG_STATE_HOME=str(root / 'state'),
                VENDETTA_CONFIG=str(worker_config),
                DISABLE_AUTOUPDATER='1',
                CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC='1',
                # A refused login is tried again up to ten times, for minutes, before the turn ends.
                CLAUDE_CODE_MAX_RETRIES='1',
            )
            if sys.platform == 'darwin':
                env['XDG_RUNTIME_DIR'] = str(root / 'run')
            owned_worker.own_data(env)
            owned_worker.own_harness_home(env)
            subprocess.run([str(HARNESS), 'install'], check=True, env=env, capture_output=True)
            log = root / 'worker.log'
            stack.enter_context(owned_worker.worker(BINARY, socket, worker_config, env, log))
            rpc = owned_worker.Control(env, 'headless-work-test')
            stack.callback(rpc.close)

            def tail():
                return log.read_text(errors='replace')[-3000:]

            def agent(state=None):
                listed = [one for one in rpc.call('list_agents')['agents'] if one['provider'] == 'claude']
                return listed[0] if listed and state in (None, listed[0]['state']) else None

            def now():
                return f'{agent()}\n{tail()}'

            def history():
                return rpc.call('read_agent_history', {'id': agent()['id']})['messages']

            def send(word):
                got = rpc.call('send_message', {'id': wait(lambda: agent('idle'), now)['id'], 'text': f'WORD {word}'})
                assert got.get('submitted') is True, got

            def answered(word):
                wait(lambda: any(f'SYNTHETIC REPLY {word}' in row['text'] for row in history()), now)

            created = subprocess.run(
                [str(BINARY), '--config', str(worker_config), 'agent', 'create', '--provider',
                 'claude', '--headless', '--name', 'Headless Work', '--cwd', str(project), '--project', 'headless'],
                env=env, capture_output=True, text=True,
            )
            assert created.returncode == 0, f'{created}\n{tail()}'
            first = wait(lambda: agent('idle'), now)
            kept.append(first['pid'])

            # 1a. Before the first turn, agent_info already names model and effort (not as provider).
            fresh = wait(
                lambda: (lambda x: x if (x.get('model') or {}).get('effort') else None)(
                    rpc.call('agent_info', {'id': agent()['id']})
                ),
                now,
            )
            assert fresh['model']['name'] and fresh['model']['effort'], fresh
            assert fresh['model'].get('provider') != fresh['model']['effort'], fresh

            # 1b. Context use, cost, model, effort via agent_info after a turn.
            send('HELLO')
            answered('HELLO')
            info = wait(
                lambda: (lambda x: x if x.get('context') and (x.get('session') or {}).get('cost_usd') is not None else None)(
                    rpc.call('agent_info', {'id': agent()['id']})
                ),
                now,
            )
            assert info['context']['used'] > 0 and info['context']['window'] > 0, info
            assert info['model'] and info['model']['name'] and info['model'].get('effort'), info
            print('PASS context use, cost, model and effort in agent_info', flush=True)

            # 2. Plan via `vendetta agent plan set -` shown in read_agent_todos.
            plan_json = json.dumps({
                'phases': [{
                    'name': 'Plan',
                    'items': [
                        {'text': 'First owned step', 'status': 'in_progress'},
                        {'text': 'Second owned step', 'status': 'pending'},
                    ],
                }],
            })
            PLAN_CMD[:] = [f"{BINARY} --config {worker_config} agent plan set - <<'E'\n{plan_json}\nE"]
            send('PLAN')
            answered('PLAN')
            todos = wait(
                lambda: (lambda x: x if x.get('supported') and x.get('todos') else None)(
                    rpc.call('read_agent_todos', {'id': agent()['id']})
                ),
                now,
            )
            items = todos['todos']['phases'][0]['items']
            assert len(items) == 2 and items[0]['text'] == 'First owned step' and items[0]['status'] == 'in_progress', todos
            print('PASS vendetta agent plan set shown in read_agent_todos', flush=True)

            # 3. Background shell: shown as running with background.jobs == 1, end is not owner's prompt.
            send('BG')
            answered('BG')
            wait(lambda: (agent() or {}).get('background', {}).get('jobs') == 1, now)
            assert agent()['state'] == 'running', now()
            owner_before = [row for row in history() if row.get('owner')]
            (project / 'owned-bg-go').touch()
            wait(lambda: agent('idle'), now)
            owner_after = [row for row in history() if row.get('owner')]
            assert len(owner_after) == len(owner_before), (owner_before, owner_after)
            print('PASS background shell shown as running; its end is not an owner prompt', flush=True)

            # 4. Server: background shell listening steadily on TCP does not keep the agent running.
            send('SERVER')
            answered('SERVER')
            wait(lambda: (project / 'owned-srv-up').exists(), now)
            wait(lambda: agent('idle') and not agent().get('background'), now, timeout=20)
            assert rpc.call('idle_agent_status', {'id': agent()['id']})['eligible'] is True
            (project / 'owned-srv-stop').touch()
            print('PASS listening background server does not keep agent running', flush=True)

            # 5. Sub-agent: shown in read_agent_progress while working, gone when done.
            send('SUB')
            answered('SUB')
            progress = wait(
                lambda: (lambda x: x if x.get('subagents') else None)(
                    rpc.call('read_agent_progress', {'id': agent()['id']})
                ),
                now,
            )
            [sub] = progress['subagents']
            assert sub['description'] == 'Owned subagent task' and sub['kind'] == 'general-purpose', sub
            (project / 'owned-sub-go').touch()
            wait(lambda: agent('idle') and not rpc.call('read_agent_progress', {'id': agent()['id']}).get('subagents'), now)
            print('PASS sub-agent shown in read_agent_progress and cleared when done', flush=True)

            # 6. Wake-up (ScheduleWakeup): agent is idle, idle_agent_status refuses with "goes on".
            send('WAKE')
            answered('WAKE')
            wait(lambda: agent('idle'), now)
            idle = rpc.call('idle_agent_status', {'id': agent()['id']})
            assert idle['eligible'] is False and 'goes on' in idle['reason'], idle
            print('PASS ScheduleWakeup holds idle_agent_status while idle', flush=True)

            # 7. Login refused (401): auth_failed set, cleared on next turn.
            FAIL_AUTH.append(1)
            got = rpc.call('send_message', {'id': agent()['id'], 'text': 'WORD AUTH_BAD'})
            assert got.get('submitted') is True, got
            wait(lambda: (agent() or {}).get('auth_failed') is not None, now, timeout=60)
            FAIL_AUTH.clear()
            send('AUTH_OK')
            answered('AUTH_OK')
            wait(lambda: agent('idle') and agent().get('auth_failed') is None, now)
            print('PASS auth_failed set on 401 and cleared on next turn', flush=True)
    finally:
        for pid in kept:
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
