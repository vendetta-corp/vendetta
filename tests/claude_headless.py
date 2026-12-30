#!/usr/bin/env python3
"""A real Claude Code with no terminal: created, written to, asked, stopped and resumed through Vendetta.

`vendetta agent create --provider claude --headless` starts it under a keeper
(`vendetta-harness-claude keep`), with an isolated CLAUDE_CONFIG_DIR, the Mod installed there and
a synthetic loopback model, through a wrapper script as its configured command. The worker runs as a service of its own (systemd's user manager on
Linux, a process group elsewhere) that ends with everything in it, as an update or a crash ends it:

- A message is answered, and is one row of the conversation.
- Its permission prompt is the owner's to answer: declined, the command never runs; approved, once.
- The worker's service ends with a prompt open. Claude and its keeper stay, and the next worker
  lists the same agent, with the prompt, which is answered.
- An interrupted turn ends; what a terminal is needed for is refused in a sentence.
- No second Claude starts on the conversation.
- Restarted, or stopped and resumed, nothing of the old one runs on, and the new one has no
  terminal either and knows the conversation.
- Its keeper killed with a turn, a message or a prompt open, or replaced by a new build, it goes on
  with another, and the chat says nothing.
- Ended by half a line, or killed in its turn, the chat says so, and what waited is given once.
- It changes to a terminal and back in one conversation, while idle.
- Opened by hand, no second one starts on it.
- Idle it can be ended, unless something runs in the background, and a message starts it again.

Run after the itest build: python3 tests/claude_headless.py"""
import contextlib
import fcntl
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

sys.path.insert(0, str(Path(__file__).resolve().parent))
import owned_worker  # noqa: E402
from fixtures import anthropic_model, build, git_env, tmux_end  # noqa: E402
from fixtures.waiting import wait  # noqa: E402

PROGRAMS = ('vendetta', 'vendetta-harness-claude', 'vendetta-terminal-tmux')
KEY = 'sk-ant-api03-' + 'x' * 80
CALLS = {word: {'command': f'echo {word} >> owned-runs.txt', 'description': 'Owned fixture file'}
         for word in ('DECLINE', 'APPROVE', 'ACROSS', 'KILLED')}
CALLS['BACKGROUND'] = {'command': 'until [ -e owned-go ]; do sleep 0.1; done >> owned-go.txt', 'description': 'Owned background', 'run_in_background': True}
HOLD = threading.Event()
ASKED = []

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
             for word in ('FIRST', 'HOLD', 'HELD', 'LATER', 'QUEUED', 'AFTER', 'REGULAR', 'BACK', 'FINAL', 'BYHAND', 'LAST', *CALLS) if f'WORD {word}' in block]
    if not words:
        return 'ok'
    at, word = words[-1]
    ASKED.append(word)
    if word in CALLS and not any('tool_result' in block for block in said[at + 1:]):
        return anthropic_model.tool(f'toolu_owned_{word}', 'Bash', CALLS[word])
    if word in ('HOLD', 'HELD'):
        return anthropic_model.held(f'SYNTHETIC REPLY {word}', HOLD)
    return f'SYNTHETIC REPLY {word}'


def alive(pid):
    """Whether it runs: one that ended and waits for its parent to notice does not."""
    said = subprocess.run(['ps', '-o', 'stat=', '-p', str(pid)], capture_output=True, text=True).stdout.strip()
    return bool(said) and not said.startswith('Z')


def main():
    if not shutil.which('claude'):
        print('SKIP claude is not installed')
        return
    root = Path(tempfile.mkdtemp(prefix='vh-')).resolve()
    # Its own copies: one is replaced, as a deploy does.
    (root / 'bin').mkdir()
    for name in PROGRAMS:
        shutil.copy2(build.BIN / name, root / 'bin' / name)
    BINARY, HARNESS = (root / 'bin' / name for name in PROGRAMS[:2])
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
            # Its program is a script of the owner's, under a name no harness has.
            wrapper = root / 'owned-wrapper'
            wrapper.write_text(f'#!/bin/sh\nexec {shutil.which("claude")} "$@"\n')
            wrapper.chmod(0o755)
            worker_config.write_text(owned_worker.tmux_table(socket) + '\n[plugins.harness-claude]\n'
                                     f'[harnesses.claude]\ncommand = ["{wrapper}"]\n')
            service = root / 'service'
            service.write_text(SERVICE.format(python=sys.executable, real=str(BINARY), unit=unit))
            service.chmod(0o755)
            (root / 'run').mkdir(mode=0o700)
            env = {key: value for key, value in os.environ.items()
                   if not key.startswith(('CLAUDE', 'ANTHROPIC', 'TMUX', 'VENDETTA_AGENT', 'VENDETTA_CHAT', 'VENDETTA_SESSION'))}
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
                full = {name: 'true' if value is True else value for name, value in CALLS[word].items()}
                assert open_['tool'] == 'Bash' and open_['full'] == full and open_['whole'] is True, open_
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

            def notes():
                return [note['text'] for note in rpc.call('agent_notes')['notes']]

            def replaced(old, how):
                """The Claude goes on, with another keeper than `old`."""
                wait(lambda: not alive(old), f'The keeper stays after {how}')
                wait(lambda: keepers(kept[0]), lambda: f'No keeper came after {how}: {now()}')
                kept[1] = keepers(kept[0])[0]
                assert alive(kept[0]) and kept[1] != old, (kept, old)

            def keepers(pid):
                """Who holds the lock beside its pipes, but Claude itself."""
                [lock] = [path.with_suffix('.lock') for path in keep.glob('*.json')
                          if json.loads(path.read_text())['pid'] == pid]
                said = subprocess.run(['lsof', '-t', str(lock)], capture_output=True, text=True).stdout
                return [int(one) for one in said.split() if int(one) != os.getpid()]

            def held_turn(word):
                """A turn that writes until HOLD is set."""
                HOLD.clear()
                ASKED.clear()
                send(word)
                wait(lambda: agent('running'), now)
                wait(lambda: word in ASKED, now)

            keep = owned_worker.native_records(env) / 'keep'
            held_turn('HOLD')
            os.kill(kept[1], signal.SIGKILL)
            replaced(kept[1], 'kill -9 in a turn')
            waits = rpc.call('send_message', {'id': agent()['id'], 'text': 'WORD LATER'})
            assert waits.get('submitted') is True, waits
            os.kill(kept[1], signal.SIGKILL)
            replaced(kept[1], 'kill -9 with a message waiting')
            assert agent()['state'] == 'running', now()
            HOLD.set()
            answered('LATER')
            assert sum('SYNTHETIC REPLY HOLD' in row for row in said()) == 1, said()
            print('PASS its keeper killed in a turn, twice, it goes on; a waiting message is given once', flush=True)

            send('KILLED')
            wait(lambda: agent('approval'), now)
            os.kill(kept[1], signal.SIGKILL)
            replaced(kept[1], 'kill -9 with a prompt open')
            approve('KILLED', True)
            answered('KILLED')
            assert ran() == ['APPROVE', 'ACROSS', 'KILLED'], ran()
            print('PASS an open prompt outlives the keeper, and is answered once', flush=True)

            held_turn('HELD')
            was = kept[1]
            shutil.copy2(HARNESS, HARNESS.with_suffix('.new'))
            os.replace(HARNESS.with_suffix('.new'), HARNESS)
            replaced(was, 'a deploy')
            HOLD.set()
            answered('HELD')
            assert agent()['pid'] == kept[0] and notes() == [], notes()
            print('PASS a new build takes over in a turn, and the chat says nothing', flush=True)

            wait(lambda: agent('idle'), now)
            [noted] = [path for path in keep.glob('*.json') if json.loads(path.read_text())['pid'] == kept[0]]
            with open(noted.with_suffix('.lock'), 'r+') as lock:
                # In the queue for it before the keeper goes, so that no next one is first.
                queue = threading.Thread(target=fcntl.flock, args=(lock, fcntl.LOCK_EX), daemon=True)
                queue.start()
                time.sleep(0.2)  # sleep-ok: nothing shows that a thread waits for a lock
                os.kill(kept[1], signal.SIGKILL)
                queue.join(30)
                assert not queue.is_alive(), 'The keeper kept the lock'
                noted.write_text(json.dumps({**json.loads(noted.read_text()), 'half': True}))
                pipe = os.open(noted.with_suffix('.in'), os.O_WRONLY)
                os.write(pipe, b'{"type":"user","message":{"role":"us')
                os.close(pipe)
            wait(lambda: not alive(kept[0]), 'Claude outlived half a line')
            wait(lambda: any('while a message was being handed over' in note for note in notes()), notes)
            print('PASS ended by half a line, the chat says so', flush=True)

            def resumed(state='idle'):
                back = wait(lambda: agent(state), now)
                wait(lambda: keepers(back['pid']), now)
                kept[:] = [back['pid'], *keepers(back['pid'])[:1]]
                assert back['headless'] is True and back['conversation_key'] == key, back

            def send_ended(word):
                got = subprocess.run([str(BINARY), '--config', str(worker_config), 'agent', 'send', key,
                                      f'WORD {word}'], env=env, capture_output=True, text=True, timeout=120)
                assert got.returncode == 0 and json.loads(got.stdout).get('submitted') is True, got

            wait(lambda: agent() is None, now)
            HOLD.clear()
            send_ended('HOLD')
            resumed('running')
            waits = rpc.call('send_message', {'id': agent()['id'], 'text': 'WORD QUEUED'})
            assert waits.get('submitted') is True, waits
            wait(lambda: any(json.loads(path.read_text())['unread'] for path in keep.glob('*.json')), now)
            os.kill(kept[0], signal.SIGKILL)
            wait(lambda: any('in the middle of its turn' in note for note in notes()), notes)
            assert notes()[-1].endswith('What waited for it goes with your next message.'), notes()
            HOLD.set()
            wait(lambda: agent() is None, now)
            send_ended('AFTER')
            resumed()
            answered('QUEUED')
            answered('AFTER')
            assert len(notes()) == 2, notes()
            print('PASS killed in its turn, the chat says so; what waited goes with the next message, once', flush=True)

            wait(lambda: agent('idle'), now)
            held_turn('HELD')
            busy = rpc.call('restart_agent', {'id': agent()['id'], 'headless': False}, timeout=90)
            assert busy.get('rejected') is True and busy['reason'].startswith('busy'), busy
            HOLD.set()
            wait(lambda: agent('idle'), now)
            for headless in (False, True):
                before = agent()['pid']
                switch = subprocess.run([str(BINARY), '--config', str(worker_config), 'agent', 'restart', key,
                                         '--headless' if headless else '--regular'],
                                        env=env, capture_output=True, text=True, timeout=120)
                assert switch.returncode == 0 and json.loads(switch.stdout).get('restarted') is True, switch
                assert not alive(before), 'Both ran'
                there = wait(lambda: agent('idle'), now)
                assert there.get('headless', False) is headless and bool(there.get('pane')) is not headless, there
                assert there['conversation_key'] == key and there['pid'] != before, there
                word = 'BACK' if headless else 'REGULAR'
                send(word)
                answered(word)
            resumed()
            print('PASS idle, it changes to a terminal and back, in one conversation; busy, it refuses', flush=True)

            def idle_status():
                return rpc.call('idle_agent_status', {'id': agent()['id']})

            send('BACKGROUND')
            wait(lambda: agent('approval'), now)
            approve('BACKGROUND', True)
            answered('BACKGROUND')
            wait(lambda: (agent() or {}).get('background', {}).get('jobs') == 1, now)
            assert agent()['state'] == 'running' and idle_status()['eligible'] is False, (agent(), idle_status())
            stays = rpc.call('restart_agent', {'id': agent()['id']}, timeout=90)
            assert stays.get('rejected') is True and 'background' in stays['reason'], stays
            (project / 'owned-go').touch()
            wait(lambda: idle_status()['eligible'], lambda: f'{idle_status()}\n{now()}')
            ended = rpc.call('close_idle_agent', {'id': agent()['id'], 'activity_key': idle_status()['activity_key']})
            assert ended.get('terminated') is True, ended
            wait(lambda: not any(map(alive, kept)), f'{kept} still run')
            wait(lambda: not list(keep.iterdir()), lambda: f'Left behind: {list(keep.iterdir())}')
            send_ended('FINAL')
            resumed()
            answered('FINAL')
            assert len(notes()) == 2, notes()
            print('PASS idle it can be ended, but not while something runs in the background; a message starts it', flush=True)

            os.kill(kept[1], signal.SIGSTOP)
            closed = rpc.call('close_agent', {'id': agent()['id']}, timeout=60)
            assert closed.get('terminated') is True, closed
            os.kill(kept[1], signal.SIGCONT)
            wait(lambda: not any(map(alive, kept)), f'{kept} still run')
            assert len(notes()) == 2, notes()
            print('PASS stopped while its keeper hangs, it ends, and the chat says nothing', flush=True)

            ended = wait(lambda: next((one for one in rpc.call('list_history')['entries']
                                       if one['conversation_key'] == key and one['exited']), None), tail)
            tmux('new-window', '-d', '-t', 'owner:', '-n', 'by-hand', '-c', str(project), 'claude', '--resume',
                 ended['session_id'])
            by_hand = wait(lambda: agent('idle'), now)
            kept[:] = [by_hand['pid']]
            assert by_hand.get('headless', False) is False and by_hand['conversation_key'] == key, by_hand
            listed = next(one for one in rpc.call('list_history')['entries'] if one['conversation_key'] == key)
            started = rpc.frame('resume_agent', {'id': listed['id']})
            assert 'already running' in json.dumps(started) and agent()['pid'] == by_hand['pid'], started
            second = subprocess.run([str(HARNESS), 'keep', '--', 'claude', '--resume', ended['session_id']],
                                    cwd=project, env=env, capture_output=True, text=True, timeout=30)
            assert 'has this conversation open' in second.stdout + second.stderr, second
            send_ended('BYHAND')
            answered('BYHAND')
            assert agent()['pid'] == by_hand['pid'], now()
            print('PASS opened by hand, no second Claude starts on it, and a message goes there', flush=True)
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
