#!/usr/bin/env python3
"""A real Claude Code with no terminal: created, written to, asked, stopped and resumed through Vendetta.

`vendetta agent create --provider claude --headless` starts it under a keeper
(`vendetta-harness-claude keep`), with an isolated CLAUDE_CONFIG_DIR, the Mod installed there and
a synthetic loopback model. The worker runs as a service of its own (systemd's user manager on
Linux, a process group elsewhere) that ends with everything in it, as an update or a crash ends it:

- A message is answered, and is one row of the conversation.
- Its permission prompt is the owner's to answer: declined, the command never runs; approved, once.
- The worker's service ends with a prompt open. Claude and its keeper stay, and the next worker
  lists the same agent, with the prompt, which is answered.
- An interrupted turn ends; what a terminal is needed for is refused in a sentence.
- No second Claude starts on the conversation.
- Restarted, or stopped and resumed, nothing of the old one runs on, and the new one has no
  terminal either and knows the conversation.
- Its keeper killed, Claude goes on; a message waits until a forced restart, and is given once.
- With its keeper and its record gone it is still listed, and Stop ends it.

Run after the itest build: python3 tests/claude_headless.py"""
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

BINARY = build.BIN / 'vendetta'
HARNESS = BINARY.with_name('vendetta-harness-claude')
KEY = 'sk-ant-api03-' + 'x' * 80
CALLS = {word: {'command': f'echo {word} >> owned-runs.txt', 'description': 'Owned fixture file'}
         for word in ('DECLINE', 'APPROVE', 'ACROSS')}
HOLD = threading.Event()

# The worker as a service: what ends it ends all that is in it.
SERVICE = r'''#!{python}
import os, sys
real, arguments = {real!r}, sys.argv[1:]
if arguments[-1] == 'run' and {unit!r}:
    names = [f'--setenv={{name}}' for name in os.environ if name.isidentifier()]
    os.execvp('systemd-run', ['systemd-run', '--user', '--quiet', '--collect', '--wait', '--pipe',
                              '--unit={unit}', *names, real, *arguments])
if arguments[-1] == 'run':
    os.setsid()
os.execv(real, [real, *arguments])
'''

# Stands in for the chooser: a program in the owner's terminal answers the prompt.
APPROVER = r'''
import json, pathlib, sys, time
directory = pathlib.Path(sys.argv[1])
sys.path.insert(0, sys.argv[2])
import owned_worker
env = json.loads((directory / "env.json").read_text())
(directory / "ready").write_text("ready")
while True:
    request = directory / "request.json"
    if not request.exists():
        time.sleep(0.05)
        continue
    asked = json.loads(request.read_text())
    request.unlink()
    control = owned_worker.Control(env, "owner")
    [agent] = control.call("list_agents")["agents"]
    read = control.call("read_agent_approval", {"id": agent["id"]})
    approval = next(a for a in read["approvals"] if a["input"]["command"] == asked["command"])
    answer = control.frame("answer_agent_approval", {"id": agent["id"], "approval_id": approval["id"],
                                                     "allow": asked["allow"]})
    control.close()
    (directory / "response.tmp").write_text(json.dumps(answer))
    (directory / "response.tmp").replace(directory / "response.json")
'''


def reply(text, request):
    """What the stand-in model says: a call for a word that has one, else the word again."""
    said = [block if isinstance(block, str) else json.dumps(block)
            for turn in request['messages'] if turn['role'] == 'user'
            for block in ([turn['content']] if isinstance(turn['content'], str) else turn['content'])]
    words = [(at, word) for at, block in enumerate(said)
             for word in ('FIRST', 'HOLD', 'AGAIN', 'LAST', 'LATER', *CALLS) if f'WORD {word}' in block]
    if not words:
        return 'ok'
    at, word = words[-1]
    if word in CALLS and not any('tool_result' in block for block in said[at + 1:]):
        return anthropic_model.tool(f'toolu_owned_{word}', 'Bash', CALLS[word])
    if word == 'HOLD':
        return anthropic_model.held('SYNTHETIC REPLY HOLD', HOLD)
    return f'SYNTHETIC REPLY {word}'


def alive(pid):
    try:
        os.kill(pid, 0)
    except ProcessLookupError:
        return False
    return True


def main():
    if not shutil.which('claude'):
        print('SKIP claude is not installed')
        return
    root = Path(tempfile.mkdtemp(prefix='vh-')).resolve()
    server = anthropic_model.serve(reply)
    socket = str(root / 'tmux.sock')
    systemd = subprocess.run(['systemctl', '--user', 'show-environment'], capture_output=True).returncode == 0 \
        if shutil.which('systemctl') else False
    unit = f'vendetta-test-headless-{os.getpid()}' if systemd else ''
    kept = []
    try:
        with contextlib.ExitStack() as stack:
            config = root / 'claude-config'
            config.mkdir()
            project = root / 'project'
            subprocess.run(['git', 'init', '-q', str(project)], check=True, env=git_env.clean())
            (config / '.claude.json').write_text(json.dumps({
                'hasCompletedOnboarding': True, 'theme': 'dark',
                'projects': {str(project): {'hasTrustDialogAccepted': True}},
                'customApiKeyResponses': {'approved': [KEY[-20:]], 'rejected': []}}))
            worker_config = root / 'config.toml'
            worker_config.write_text(owned_worker.tmux_table(socket) + '\n[plugins.harness-claude]\n')
            service = root / 'service'
            service.write_text(SERVICE.format(python=sys.executable, real=str(BINARY), unit=unit))
            service.chmod(0o755)
            (root / 'run').mkdir(mode=0o700)
            env = {key: value for key, value in os.environ.items()
                   if not key.startswith(('CLAUDE', 'ANTHROPIC', 'TMUX', 'VENDETTA_AGENT'))}
            # Never override HOME; Claude's sessions and the Mod stay in the owned config.
            env.update(CLAUDE_CONFIG_DIR=str(config), ANTHROPIC_API_KEY=KEY, ANTHROPIC_BASE_URL=server.base_url,
                       XDG_STATE_HOME=str(root / 'state'), VENDETTA_CONFIG=str(worker_config),
                       DISABLE_AUTOUPDATER='1', CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC='1')
            if sys.platform == 'darwin':
                # Not under /tmp, a link there; on Linux systemd's user manager is in the owner's.
                env['XDG_RUNTIME_DIR'] = str(root / 'run')
            owned_worker.own_data(env)
            owned_worker.own_harness_home(env)
            subprocess.run([str(HARNESS), 'install'], check=True, env=env, capture_output=True)
            log = root / 'worker.log'

            def tail():
                return log.read_text(errors='replace')[-3000:]

            def serve():
                running = contextlib.ExitStack()
                process = running.enter_context(owned_worker.worker(service, socket, worker_config, env, log))
                rpc = owned_worker.Control(env, 'headless-test')
                running.callback(rpc.close)
                return running, process, rpc

            def tmux(*args):
                return subprocess.run(['tmux', '-f', '/dev/null', '-S', socket, *args],
                                      capture_output=True, text=True, env=env).stdout

            running, process, rpc = serve()
            stack.push(lambda *_: running.close())
            approver = root / 'approver'
            approver.mkdir()
            (approver / 'env.json').write_text(json.dumps(env))
            (root / 'approver.py').write_text(APPROVER)
            tmux('new-session', '-d', '-s', 'owner', '-x', '160', '-y', '45', sys.executable, str(root / 'approver.py'),
                 str(approver), str(Path(__file__).resolve().parent))
            stack.callback(owned_worker.attach(socket, 'owner', env).close)
            wait(lambda: (approver / 'ready').exists(), "The owner's terminal did not start")

            def agent(state=None):
                listed = [one for one in rpc.call('list_agents')['agents'] if one['provider'] == 'claude']
                assert len(listed) < 2, f'More than one Claude: {listed}'
                return listed[0] if listed and state in (None, listed[0]['state']) else None

            def now():
                return f'{agent()}\n{tail()}'

            def said():
                rows = rpc.call('read_agent_history', {'id': agent()['id']})['messages']
                return [row['text'] for row in rows]

            def send(word):
                got = rpc.call('send_message', {'id': wait(lambda: agent('idle'), now)['id'], 'text': f'WORD {word}'})
                assert got.get('submitted') is True, got

            def answered(word):
                wait(lambda: any(f'SYNTHETIC REPLY {word}' in row for row in said()), lambda: f'{said()}\n{now()}')
                assert sum(f'WORD {word}' in row for row in said()) == 1, said()

            def approve(word, allow):
                wait(lambda: agent('approval'), now)
                [open_] = rpc.call('read_agent_approval', {'id': agent()['id']})['approvals']
                assert open_['tool'] == 'Bash' and open_['full'] == CALLS[word] and open_['whole'] is True, open_
                refused = owned_worker.call_without_terminal(
                    env, 'answer_agent_approval', {'approval_id': open_['id'], 'allow': True},
                    process_key=agent()['process_key']).get('error') or ''
                assert 'owner_only' in refused, refused
                (approver / 'request.tmp').write_text(json.dumps({**CALLS[word], 'allow': allow}))
                (approver / 'request.tmp').replace(approver / 'request.json')
                response = approver / 'response.json'
                answer = wait(lambda: response.exists() and json.loads(response.read_text()), 'No answer was given')
                response.unlink()
                assert (answer.get('result') or {}).get('answered') is True, answer

            def ran():
                runs = project / 'owned-runs.txt'
                return runs.read_text().split() if runs.exists() else []

            def keeper(pid):
                parent = subprocess.run(['ps', '-o', 'ppid=', '-p', str(pid)], capture_output=True, text=True).stdout
                return int(parent)

            created = subprocess.run([str(BINARY), '--config', str(worker_config), 'agent', 'create', '--provider',
                                      'claude', '--headless', '--name', 'Owned name', '--cwd', str(project), '--project', 'headless'],
                                     env=env, capture_output=True, text=True)
            assert created.returncode == 0, f'{created}\n{tail()}'
            first = wait(lambda: agent('idle'), now)
            kept += [first['pid'], keeper(first['pid'])]
            assert first['headless'] is True and not first.get('pane'), first
            send('FIRST')
            answered('FIRST')
            wait(lambda: agent()['title'] == 'Owned name', now)
            print('PASS created without a terminal, it answers a message', flush=True)

            send('DECLINE')
            approve('DECLINE', False)
            answered('DECLINE')
            send('APPROVE')
            approve('APPROVE', True)
            answered('APPROVE')
            assert ran() == ['APPROVE'], ran()
            print("PASS the owner's answer runs a command once, or not at all", flush=True)

            send('ACROSS')
            wait(lambda: agent('approval'), now)
            rpc.close()
            if unit:
                subprocess.run(['systemctl', '--user', 'stop', f'{unit}.service'], check=True, timeout=60)
            else:
                os.killpg(process.pid, signal.SIGKILL)
            process.wait(timeout=30)
            running.close()
            assert all(map(alive, kept)), f'{kept} ended with the worker'
            running, process, rpc = serve()
            same = wait(lambda: agent('approval'), now)
            assert (same['pid'], same['process_key'], same['conversation_key'], same['headless']) == \
                (first['pid'], first['process_key'], wait(agent, now)['conversation_key'], True), (first, same)
            approve('ACROSS', True)
            answered('ACROSS')
            assert ran() == ['APPROVE', 'ACROSS'], ran()
            print(f"PASS it outlives the worker's service ({unit or 'a process group'}), its open prompt too", flush=True)

            send('HOLD')
            wait(lambda: agent('running'), now)
            rpc.call('interrupt_agent', {'id': agent()['id']})
            wait(lambda: agent('idle'), now)
            HOLD.set()
            why = rpc.call('send_message', {'id': agent()['id'], 'text': '/memory'})
            assert why['rejected'] is True and 'no /memory without a terminal' in why['message'], why
            second = subprocess.run([str(HARNESS), 'keep', '--', 'claude', '--resume', same['session_id']],
                                    cwd=project, env=env, capture_output=True, text=True, timeout=30)
            assert 'conversation' in second.stdout + second.stderr and agent()['pid'] == first['pid'], second
            print('PASS an interrupted turn ends; a command and a second Claude are refused', flush=True)

            key = same['conversation_key']
            restarted = rpc.call('restart_agent', {'id': agent()['id']}, timeout=90)
            assert restarted.get('restarted') is True, restarted
            wait(lambda: not any(map(alive, kept)), f'{kept} still run')
            again = wait(lambda: agent('idle'), now)
            kept[:] = [again['pid'], keeper(again['pid'])]
            assert again['headless'] is True and again['conversation_key'] == key, again
            print('PASS restarted, it has no terminal again', flush=True)

            closed = rpc.call('close_agent', {'id': agent()['id']})
            assert closed.get('terminated') is True, closed
            wait(lambda: not any(map(alive, kept)), f'{kept} still run')
            ended = wait(lambda: next((one for one in rpc.call('list_history')['entries']
                                       if one['conversation_key'] == key and one['exited']), None), tail)
            rpc.call('resume_agent', {'id': ended['id']})
            back = wait(lambda: agent('idle'), now)
            kept[:] = [back['pid'], keeper(back['pid'])]
            assert back['headless'] is True and back['conversation_key'] == key, back
            send('LAST')
            answered('LAST')
            answered('FIRST')
            print('PASS stopped, nothing of it runs; resumed, it has no terminal again', flush=True)

            os.kill(kept[1], signal.SIGKILL)
            wait(lambda: not alive(kept[1]), 'The keeper still runs')
            waits = rpc.call('send_message', {'id': agent()['id'], 'text': 'WORD LATER'})
            assert waits.get('delivery') == 'waiting' and alive(kept[0]), waits
            restarted = rpc.call('restart_agent', {'id': agent()['id'], 'force': True}, timeout=90)
            assert restarted.get('restarted') is True and not alive(kept[0]), restarted
            last = wait(lambda: agent('idle'), now)
            kept[:] = [last['pid'], keeper(last['pid'])]
            answered('LATER')
            print('PASS it outlives its keeper; a message waits, and a forced restart gives it once', flush=True)

            wait(lambda: agent('idle'), now)
            os.kill(kept[1], signal.SIGKILL)
            for record in owned_worker.native_records(env).glob(f'claude-native-{kept[0]}-*.json'):
                record.unlink()
            left = wait(lambda: agent('unknown'), now)
            assert left['pid'] == kept[0] and left['headless'] is True, left
            closed = rpc.call('close_agent', {'id': agent()['id']})
            assert closed.get('terminated') is True, closed
            wait(lambda: not any(map(alive, kept)), f'{kept} still run')
            print('PASS with its keeper and its record gone it is still listed, and Stop ends it', flush=True)
    finally:
        HOLD.set()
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
