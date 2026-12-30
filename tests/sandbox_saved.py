#!/usr/bin/env python3
"""No message to a Claude in a sandbox is lost and none runs twice, whatever dies on its way.

claude_saved.py's checks for an agent in an owned container, in the real image: an owned host worker
with the app plugin links it, and its Claude runs on the owned worker's proxy and a synthetic
loopback model. A new chat is made there from a paired device, with its first message. Then numbered
messages go to it, some a command or like one, from the owner over the host's worker and from the
device. Meanwhile the host's worker, the link, the app plugin, the Mod's helper, Claude and the
sandbox's own worker (its container ends with it) are killed at random moments, and the sandbox is
stopped. Nothing here starts any of them again but the host's worker: a message does. In the end
every message is in Claude's transcript once and in the host's log as read. One that was given as
Claude died may be told as "may have arrived", and is there once or not at all.

Everything it creates is removed by exact name; nothing is pruned.

Usage: tests/sandbox_saved.py [COUNT [SEED [fake|docker|podman]]]; the seed of a run is printed.
"""
import collections
import contextlib
import json
import os
from pathlib import Path
import re
import shutil
import signal
import subprocess
import sys
import tempfile
import threading
import time
import uuid

sys.path.insert(0, str(Path(__file__).resolve().parent))
from app_transport import Client, free_port  # noqa: E402
from claude_saved import COUNT, SEED, Device, chance, children, heard, log_rows, wait, words  # noqa: E402
from fixtures.boxes import Boxes, host_binary  # noqa: E402
import owned_worker  # noqa: E402
from sandboxes import BINARY, proxy_fixture, run  # noqa: E402

RUNTIME = sys.argv[3] if len(sys.argv) > 3 else 'podman'
NAME = 'saved'
FIRST = 9000
# What runs in the container, by a pattern only it has.
INSIDE = {'link': 'vendetta sandbox-report', 'helper': 'vendetta-harness-claude.*bridge', 'claude': None,
          'crash': 'vendetta notify run'}


def main():
    binary = host_binary(RUNTIME, BINARY)
    assert binary.is_file(), f'Build the test binaries first, then python3 tests/fixtures/sandbox_build.py: {binary}'
    assert RUNTIME == 'fake' or shutil.which(RUNTIME), f'{RUNTIME} is not installed'
    print(f'{COUNT} messages, seed {SEED}, {RUNTIME}', flush=True)
    prefix = f'vendetta-test-{os.getpid()}-'
    container = prefix + NAME
    scratch = Path(tempfile.mkdtemp(prefix='vt-ss-', dir=os.environ.get('VENDETTA_TEST_TMP')))
    # Unix socket paths are short.
    runtime_dir = Path(tempfile.mkdtemp(prefix='mxs-'))
    env = {key: value for key, value in os.environ.items()
           if not key.startswith(('TMUX', 'VENDETTA')) or key == 'VENDETTA_TEST_HARNESS_HOME'}
    env.update(XDG_STATE_HOME=str(scratch / 'state'), XDG_CONFIG_HOME=str(scratch / 'config'),
               XDG_RUNTIME_DIR=str(runtime_dir), VENDETTA_TEST_FAST_RESTARTS='1',
               VENDETTA_TEST_LINK_SILENCE_MS='6000', VENDETTA_TEST_IMAGE_CHECK='claude',
               VENDETTA_TEST_MESSAGE_LOG_FIRST_MS='1', VENDETTA_TEST_LOG_ROOM='1')
    boxes = Boxes(RUNTIME, scratch, env)
    tmux_socket = runtime_dir / 'tmux.sock'
    repo, state, log = scratch / NAME, scratch / 'state', scratch / 'worker.log'
    model, proxy_table = proxy_fixture(scratch)
    config, port = scratch / 'config.toml', free_port()
    config.write_text(owned_worker.tmux_table(tmux_socket) + proxy_table + f'''
[sandboxes]
runtime = "{RUNTIME}"
image = "{prefix}sandbox"
registry = ""
prefix = "{prefix}"
memory = "2g"

[plugins.app]
listen = "127.0.0.1:{port}"
public_url = "wss://example.invalid:{port}/v1"

''')
    owned_worker.sandbox_projects(env, {NAME: repo})
    cli = [str(binary), '--config', str(config), 'sandbox']
    base = 'quay.io/fedora/fedora-bootc:45'
    had_base = boxes.fake or run([RUNTIME, 'image', 'inspect', base], check=False).returncode == 0
    inside = boxes.enter(container)
    tag, device, workers = None, None, []

    def start_worker():
        owned = owned_worker.worker(binary, tmux_socket, config, env, log)
        workers.append((owned, owned.__enter__()))

    @contextlib.contextmanager
    def owner():
        # As the owner at their terminal: a plugin's message starts no agent that ended.
        control = owned_worker.Control(env, 'sandbox-saved')
        try:
            yield control
        finally:
            control.socket.close()

    def ask(key, method, args, timeout=120):
        """Asks about the chat `key`, by its agent's handle or that of the past one."""
        with owner() as control:
            for listed in (control.call('list_agents')['agents'],
                           control.call('list_history', {'conversation_key': key})['entries']):
                entry = next((entry for entry in listed if entry['conversation_key'] == key), None)
                if entry:
                    return entry, control.call(method, {'id': entry['id'], **args}, timeout=timeout)
        raise AssertionError(f'{key} is not listed')

    def say(key, request, text):
        """Sends it again under the same id until it is accepted, as the CLI and the chooser do."""
        deadline, last = time.monotonic() + 240, None
        while time.monotonic() < deadline:
            try:
                entry, answer = ask(key, 'send_message', {'text': text, 'request': request})
                # Listed before its sandbox said what it is, it would go the way without the log.
                assert entry.get('saves_messages'), 'the host does not save its messages'
                if answer.get('submitted'):
                    assert answer['prompt'] == request, answer
                    return
                last = answer
            except (AssertionError, OSError, ValueError, KeyError) as error:
                last = error
            time.sleep(.3)
        raise AssertionError(f'{text} was never accepted: {last}')

    def running():
        return boxes.state(container) == 'running'

    def transcript():
        read = run([*inside, 'sh', '-c', 'cat "$CLAUDE_CONFIG_DIR"/projects/*/*.jsonl'])
        # Vendetta names each new chat after its first message, with a command of its own. The renames
        # among the numbered messages are the device's.
        return [line for line in read.stdout.splitlines()
                if not ('<command-name>/rename' in line and re.search(rf'SAVEDMSG {FIRST // 100}\d\d', line))]

    def records(numbers):
        """What the transcripts have of these messages, which are this test's own."""
        uuids = set().union(*numbers.values())
        return '\n'.join(line[:1500] for line in transcript() if any(uuid in line for uuid in uuids))

    def told():
        """What to say of a wait that ended: the log, the agents, the screens."""
        said = [f'state {boxes.state(container)!r}', f'rows {log_rows(state, scratch / "log-told")}']
        with contextlib.suppress(Exception):
            with owner() as control:
                said.append(f'agents {control.call("list_agents")["agents"]}')
        if running():
            said.append(run([*inside, 'sh', '-c', 'for pane in $(tmux -L vendetta list-panes -a -F "#{pane_id}"); '
                             'do tmux -L vendetta capture-pane -p -t "$pane"; done'], check=False).stdout)
        lines = log.read_text(errors='replace').splitlines()
        said += [line for line in lines if not line.startswith('Load over') and 'not installed' not in line][-60:]
        return '\n'.join(said)

    def kill_inside(what):
        """Ends the container's own processes of a kind, by their PIDs there."""
        if not running():
            return False
        find = ['pgrep', '-x', 'claude'] if INSIDE[what] is None else ['pgrep', '-f', INSIDE[what]]
        pids = run([*inside, *find], check=False).stdout.split()
        return bool(pids) and run([*inside, 'kill', '-KILL', *pids], check=False).returncode == 0

    def kill(what):
        if what == 'worker':
            workers[-1][1].send_signal(signal.SIGKILL)
            workers[-1][1].wait()
            time.sleep(chance.random())  # sleep-ok: a worker that is away for a moment
            start_worker()
        elif what == 'app':
            for pid, command in children(workers[-1][1].pid):
                if 'vendetta-app' in command:
                    with contextlib.suppress(ProcessLookupError):
                        os.kill(pid, signal.SIGKILL)
        elif what == 'stop':
            return running() and run([*cli, 'stop', NAME], env=env, check=False).returncode == 0
        else:
            return kill_inside(what)
        return True

    try:
        run(['git', 'init', '-q', '-b', 'main', str(repo)])
        run(['git', '-C', str(repo), '-c', 'user.name=o', '-c', 'user.email=o@x', 'commit', '-q',
             '--allow-empty', '-m', 'init'])
        run([*cli, 'image', 'build'], env=env, timeout=1800)
        tag = json.loads((state / 'vendetta/sandboxes/image.json').read_text())['tag']
        run([*cli, 'create', NAME], env=env)
        run(['tmux', '-S', str(tmux_socket), '-f', '/dev/null', 'new-session', '-d', '-s', NAME,
             '-x', '160', '-y', '45', '-c', str(scratch)], env=env)
        start_worker()

        def linked():
            with contextlib.suppress(Exception), owner() as control:
                return any(sandbox['state'] == 'running' for sandbox in control.call('list_sandboxes')['sandboxes'])
        wait(linked, told, timeout=120)
        print('PASS a sandbox of the real image runs and is linked', flush=True)

        # A new chat of the app, its first message in the host's log before anything starts there.
        plugin = binary.with_name('vendetta-app')
        pairing = wait(lambda: (lambda ran: ran.returncode == 0 and ran.stdout)(subprocess.run(
            [str(plugin), 'pair'], env={**env, 'VENDETTA_CONFIG': str(config)}, capture_output=True, text=True,
            timeout=20)), lambda: 'no pairing')
        pair = Client(port)
        pair.send({'type': 'pair', 'device_name': 'Owned test device',
                   'code': re.search(r'Pairing code: ([A-Z0-9-]+)', pairing).group(1)})
        token = pair.until(lambda frame: frame['type'] == 'paired', 'paired')['token']
        pair.send({'type': 'agents', 'request': 'new', 'action': 'create',
                   'args': {'provider': 'claude', 'cwd': str(repo), 'project': NAME, 'prompt': f'SAVEDMSG {FIRST}'}})
        made = pair.until(lambda frame: frame['type'] == 'agents_result', 'the new chat', timeout=240)
        assert made['ok'], made
        topic = made['value']['topic']
        pair.close()

        def first_row():
            rows = log_rows(state, scratch / 'log-first') or ()
            return next((row for row in rows if row[1] == f'SAVEDMSG {FIRST}'), None)
        wait(lambda: (first_row() or ('',) * 4)[2] == 'read', told, timeout=240, step=1)

        def chat():
            with contextlib.suppress(Exception), owner() as control:
                return next((agent for agent in control.call('list_agents')['agents'] if agent.get('sandbox')
                             and agent['provider'] == 'claude' and agent.get('saves_messages')), None)
        key = wait(chat, told, timeout=60)['conversation_key']
        print('PASS a chat made from the app starts there with its first message, saved on the host', flush=True)

        # Its first message was read, so the chat takes the next: it is no longer starting.
        def started():
            client = Client(port)
            with contextlib.closing(client):
                client.send({'type': 'hello', 'token': token})
                snapshot = client.until(lambda frame: frame['type'] == 'snapshot', 'snapshot')
            shown.append(next((listed for listed in snapshot['topics'] if listed['id'] == topic), None))
            return shown[-1] and not shown[-1].get('start')
        shown = []
        wait(started, lambda: f'the chat still starts: {shown[-1:]}\n{told()}', timeout=60)

        accepted, failures, killed = {}, [], collections.Counter()
        device = Device(port, token, topic, accepted)
        wait(lambda: device.client, lambda: 'The device did not connect')

        def send_all():
            try:
                for number in range(COUNT):
                    request, text = str(uuid.uuid4()), words(number)
                    # Some turns are long enough that messages come during them.
                    text = f'{text} slow' if number % 4 == 1 and text.startswith('SAVEDMSG') else text
                    accepted[request] = number
                    if number % 3 == 0:
                        device.send(request, text)
                    else:
                        say(key, request, text)
                    time.sleep(chance.choice((0, 0, .2, 1)))  # sleep-ok: messages close together and apart
            except BaseException as error:  # noqa: BLE001  (told by the main thread)
                failures.append(error)
        sender = threading.Thread(target=send_all)
        sender.start()
        # Each kind once, whatever chance says, and what keeps Claude alive more often: only there is
        # a message asked for again whose Claude knows it.
        order = ['link', 'worker', 'stop', 'helper', 'claude', 'app', 'crash']
        while sender.is_alive():
            time.sleep(chance.uniform(.5, 5))  # sleep-ok: anywhere from the row to the message taken
            what = order.pop(0) if order else chance.choice(('worker', 'worker', 'link', 'link', 'app', 'helper',
                                                            'claude', 'stop', 'crash'))
            if kill(what):
                killed[what] += 1
                print(f'killed: {what}', flush=True)
        sender.join()
        if failures:
            raise AssertionError(f'{failures[0]}\n{told()}')

        # What waited as its Claude ended waits for the owner's next message, which this is.
        last = str(uuid.uuid4())
        accepted[last] = COUNT
        say(key, last, f'SAVEDMSG {COUNT:04d}')

        def settled():
            if device.unsent:
                return None
            asked = dict(accepted)
            rows = {request: (stands, why) for request, _, stands, why in log_rows(state, scratch / 'log-copy') or ()
                    if request in asked}
            return rows if len(rows) == len(asked) and \
                not any(stands in ('waiting', 'given') for stands, _ in rows.values()) else None
        rows = wait(settled, lambda: f'{device.unsent} {dict(device.failed)}\n{told()}', timeout=300, step=1)
        seen = heard(transcript())
        states = collections.Counter(stands for stands, _ in rows.values())
        print(f'accepted {len(accepted)}; killed {dict(killed)}; in the log {dict(states)}; '
              f'the device sent {device.resent} again, and as new after {dict(device.refused)}; '
              f'not taken at first {dict(device.failed)}', flush=True)
        twice = {number: records for number, records in seen.items() if len(records) > 1}
        lost = sorted(accepted[request] for request, (stands, _) in rows.items()
                      if stands == 'read' and not seen[accepted[request]])
        assert not twice and not lost and not set(states) - {'read', 'may_have_arrived'}, \
            f'twice: {twice}; lost: {lost}; {states}\n{records(twice)}\n{told()}'
        # A link or a host's worker that died is asked again, and Claude's Mod says how it stands.
        ended = killed['claude'] + killed['stop'] + killed['crash']
        assert states['may_have_arrived'] <= ended, f'{states} {killed}\n{told()}'
        assert len(seen[FIRST]) == 1, f'{seen[FIRST]}\n{records(seen)}'
        print(f'PASS {len(accepted)} messages went once each, whatever died meanwhile', flush=True)

        # Closed, a chat goes on with the owner's next message, also in a sandbox that was stopped.
        for number, stop in ((FIRST + 1, False), (FIRST + 2, True)):
            wait(chat, told, timeout=120)
            assert ask(key, 'close_agent', {})[1]['terminated']
            if stop:
                assert kill('stop'), boxes.state(container)
            request = str(uuid.uuid4())
            say(key, request, f'SAVEDMSG {number}')
            wait(lambda: {row[0]: row[2] for row in log_rows(state, scratch / 'log-closed') or ()}.get(request)
                 == 'read', told, timeout=240, step=1)
            assert len(heard(transcript())[number]) == 1, number
        print('PASS a closed chat goes on with a message, also where its sandbox was stopped', flush=True)

        # Stopped while a message waits, the sandbox stays so until the next one, which takes both there.
        assert ask(key, 'close_agent', {})[1]['terminated']
        held, after = str(uuid.uuid4()), str(uuid.uuid4())
        say(key, held, f'SAVEDMSG {FIRST + 9}')
        # No worker is there to give it to the Claude it may have started.
        workers[-1][1].send_signal(signal.SIGKILL)
        workers[-1][1].wait()
        assert kill('stop'), boxes.state(container)
        start_worker()

        def stands(request):
            rows = log_rows(state, scratch / 'log-stopped') or ()
            return next((row[2:4] for row in rows if row[0] == request), (None, None))
        wait(lambda: stands(held) == ('waiting', 'sandbox_stopped'), lambda: f'{stands(held)}\n{told()}', timeout=90)
        time.sleep(5)  # sleep-ok: nothing is to happen
        assert not running() and stands(held)[0] == 'waiting', f'{stands(held)}\n{told()}'
        say(key, after, f'SAVEDMSG {FIRST + 10}')
        wait(lambda: stands(held)[0] == stands(after)[0] == 'read', lambda: f'{stands(held)}\n{told()}', timeout=240,
             step=1)
        taken = heard(transcript())
        assert len(taken[FIRST + 9]) == len(taken[FIRST + 10]) == 1, taken
        print('PASS a stopped sandbox stays stopped until the next message, which brings the one that waited', flush=True)

        # Taken back before it went, it reaches none.
        assert ask(key, 'close_agent', {})[1]['terminated']
        request = str(uuid.uuid4())
        say(key, request, f'SAVEDMSG {FIRST + 3}')
        with owner() as control:
            back = control.call('cancel_prompt', {'prompt': request})['cancelled']
        after = str(uuid.uuid4())
        say(key, after, f'SAVEDMSG {FIRST + 4}')
        wait(lambda: {row[0]: row[2] for row in log_rows(state, scratch / 'log-back') or ()}.get(after) == 'read',
             told, timeout=240, step=1)
        taken = heard(transcript())
        assert len(taken[FIRST + 3]) == (0 if back else 1) and len(taken[FIRST + 4]) == 1, (back, taken)
        print(f'PASS a message taken back reaches none (cancelled: {back}), and the next one goes', flush=True)

        # An agent there creates another, and the command ends while that one starts.
        cut = (f"before=$(pgrep -cx claude); vendetta agent create --provider claude --cwd \"$PWD\" --prompt 'SAVEDMSG {FIRST + 5}' >/tmp/cut.log 2>&1 & "
               'made=$!; while [ "$(pgrep -cx claude)" -le "$before" ]; do sleep .02; done; '
               'kill -9 $made && echo cut >>/tmp/cut.log')
        say(key, str(uuid.uuid4()), f'run: {cut}')

        def by_another():
            read = run([*inside, 'sh', '-c', 'for file in "$CLAUDE_CONFIG_DIR"/projects/*/*.jsonl; do case "$file" in '
                        f'*{key[-36:]}*) ;; *) cat "$file";; esac; done'], check=False)
            return len(heard(line for line in read.stdout.splitlines() if '<command-name>/rename' not in line)[FIRST + 5])

        def cut_log():
            return run([*inside, 'cat', '/tmp/cut.log'], check=False).stdout
        wait(lambda: 'cut' in cut_log().splitlines(), lambda: f'{cut_log()}\n{told()}', timeout=120)
        wait(by_another, lambda: f'the new agent got no message: {cut_log()}\n{told()}', timeout=120, step=1)
        assert by_another() == 1, by_another()
        print('PASS an agent created there gets its first message when the command that made it ends first', flush=True)

        # The owner's own command makes a chat and a manager there; the host's worker dies once each
        # one's message is in its log, before anything took it.
        making = [str(binary), '--config', str(config), 'agent', 'create', '--provider', 'claude', '--cwd', str(repo),
                  '--project', NAME]
        for number, asked in ((FIRST + 6, ('--prompt',)), (FIRST + 7, ('--manager', '--task'))):
            def saved_as():
                rows = log_rows(state, scratch / 'log-made') or ()
                return next((row[2] for row in rows if f'SAVEDMSG {number}' in row[1]), None)
            command = subprocess.Popen([*making, *asked, f'SAVEDMSG {number}'], env=env, stdout=subprocess.PIPE,
                                       stderr=subprocess.STDOUT, text=True)
            try:
                wait(saved_as, told, timeout=120, step=.02)
                kill('worker')
                said = command.communicate(timeout=120)[0]
            finally:
                if command.poll() is None:
                    command.kill()
            # The launch may have ended with the worker: then it says so, and nothing got it.
            end = wait(lambda: saved_as() if saved_as() not in ('waiting', 'given') else None,
                       lambda: f'{number}: {saved_as()} {said}\n{told()}', timeout=240, step=1)
            taken = len(heard(transcript())[number])
            right = {'read': taken == 1, 'may_have_arrived': taken <= 1, 'refused': taken == 0}
            assert right.get(end), (number, end, taken, said)
            print(f'PASS a create by command there, cut short: {end}, taken {taken}', flush=True)
        made = run([*making, '--manager', '--task', f'SAVEDMSG {FIRST + 8}'], env=env, timeout=240)
        receipt = json.loads(made.stdout)
        assert receipt['saved'] and (receipt.get('briefed') or receipt.get('brief_held')), receipt
        wait(lambda: len(heard(transcript())[FIRST + 8]) == 1, told, timeout=120, step=1)
        print('PASS a manager made there by command gets its brief, saved on the host', flush=True)
    except BaseException:
        print(told(), flush=True)
        raise
    finally:
        if device:
            device.over = True
        if workers:
            workers[-1][0].__exit__(None, None, None)
        model.terminate()
        model.wait()
        boxes.remove(prefix, tag)
        if not had_base:
            run([RUNTIME, 'image', 'rm', base], check=False)
        run(['tmux', '-S', str(tmux_socket), 'kill-server'], check=False)
        shutil.rmtree(runtime_dir, ignore_errors=True)
        shutil.rmtree(scratch, ignore_errors=True)
        assert container not in boxes.containers(), f'{container} was left behind'
    print('sandbox_saved: ok')


if __name__ == '__main__':
    try:
        main()
    except AssertionError as error:
        print(f'FAIL {error}', file=sys.stderr)
        sys.exit(1)
