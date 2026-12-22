#!/usr/bin/env python3
"""A sandbox's link that is cut comes back without losing or doubling a prompt.

An owned host worker links an owned sandbox of the fake provisioner's, through a relay
(tests/fixtures/cut_link.py) that cuts the link at an exact point of a prompt's way: before it,
halfway through it, after it, and between its run and its answer; by killing, freezing and
half-closing the exec. Inside runs the installed Claude Code against the stand-in model.
Checks: each prompt is answered as sent and reaches the agent exactly once, also when the
second link is cut as well; an agent created, and one closed, over a cut link is so once; a turn
the cut catches goes on once the link is back; a reporter nothing told of its link's end ends by
itself, and the next one's sockets stay; a shell whose command here died is hung up with what
is on its terminal, one still open and what runs under nohup are not.
Everything it creates is removed by exact name; nothing is pruned.

Usage: tests/sandbox_link_cut.py [--keep]
"""
import argparse
import fcntl
import itertools
import json
import os
from pathlib import Path
import pty
import shutil
import signal
import subprocess
import sys
import tempfile
import termios
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
from fixtures import cut_link  # noqa: E402
from fixtures.boxes import FAKE, Boxes, host_binary, remove_scratch  # noqa: E402
import owned_worker  # noqa: E402
from sandboxes import RELAY, Owner, proxy_fixture, run, sandbox_agents, wait  # noqa: E402

NAME = 'demo'


def shell(cli, env):
    """`vendetta sandbox shell` on a terminal whose session outlives it, and that terminal."""
    ours, theirs = pty.openpty()

    def own():
        os.setsid()
        fcntl.ioctl(theirs, termios.TIOCSCTTY, 0)
    process = subprocess.Popen(['sh', '-c', '"$@"; sleep 600', 'sh', *cli, 'shell', NAME], env=env, stdin=theirs,
                               stdout=theirs, stderr=theirs, preexec_fn=own)
    os.close(theirs)
    return process, ours


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--keep', action='store_true', help='keep the scratch folder')
    options = parser.parse_args()
    binary = host_binary('fake', None)
    assert binary.is_file() and FAKE.is_file(), f'Build the test binaries first: {binary}, {FAKE}'
    for program in ('bwrap', 'nsenter', 'claude'):
        assert shutil.which(program), f'{program} is not installed'
    prefix = f'vendetta-test-{os.getpid()}-'
    container = prefix + NAME
    scratch = Path(tempfile.mkdtemp(prefix='vt-lc-', dir=os.environ.get('VENDETTA_TEST_TMP')))
    runtime_dir = Path(tempfile.mkdtemp(prefix='mxl-'))
    env = {key: value for key, value in os.environ.items()
           if not key.startswith(('TMUX', 'VENDETTA')) or key == 'VENDETTA_TEST_HARNESS_HOME'}
    env.update(XDG_STATE_HOME=str(scratch / 'state'), XDG_CONFIG_HOME=str(scratch / 'config'),
               XDG_RUNTIME_DIR=str(runtime_dir), VENDETTA_TEST_FAST_RESTARTS='1',
               VENDETTA_TEST_SKIP_IMAGE_CHECKS='1',
               # Paces, shorter: the pings, the supervisor's reads, a quiet link's, the shells'.
               VENDETTA_TEST_LINK_PING_MS='500', VENDETTA_TEST_SANDBOX_POLL_MS='500',
               VENDETTA_TEST_LINK_REFRESH_MS='1000', VENDETTA_TEST_LINK_SHELLS_MS='500',
               # How long a frozen link is waited on, and by a reporter that hears nothing.
               VENDETTA_TEST_LINK_SILENCE_MS='4000', VENDETTA_TEST_LINK_REPORTER_SILENCE_MS='8000')
    boxes = Boxes('fake', scratch, env)
    cuts = cut_link.install(scratch / 'cut', env, FAKE)
    tmux_socket = runtime_dir / 'tmux.sock'
    relay_socket = runtime_dir / 'relay.sock'
    repo = scratch / NAME
    (scratch / 'relay.py').write_text(RELAY)
    model, proxy_table = proxy_fixture(scratch)
    config = scratch / 'config.toml'
    config.write_text(owned_worker.tmux_table(tmux_socket) + proxy_table + f'''
[sandboxes]
runtime = "cut"
image = "{prefix}sandbox"
registry = ""
prefix = "{prefix}"
memory = "1g"

[plugins.relay]
command = ["{sys.executable}", "{scratch / 'relay.py'}"]
listen = "{relay_socket}"
''')
    owned_worker.sandbox_projects(env, {NAME: repo})
    cli = [str(binary), '--config', str(config), 'sandbox']
    inside = boxes.enter(container)
    shells = []
    try:
        run(['git', 'init', '-q', '-b', 'main', str(repo)])
        run(['git', '-C', str(repo), '-c', 'user.name=o', '-c', 'user.email=o@x', 'commit', '-q',
             '--allow-empty', '-m', 'init'])
        run([*cli, 'image', 'build'], env=env, timeout=300)
        run([*cli, 'create', NAME], env=env)
        run(['tmux', '-S', str(tmux_socket), '-f', '/dev/null', 'new-session', '-d', '-s', NAME,
             '-x', '160', '-y', '45', '-c', str(scratch)], env=env)
        with owned_worker.worker(binary, tmux_socket, config, env, scratch / 'worker.log'):
            owner = Owner(relay_socket)

            def linked():
                return any(s['state'] == 'running' for s in owner.call('list_sandboxes')['sandboxes'])
            wait(linked, lambda: f'the sandbox to link: {owner.call("list_sandboxes")}', timeout=120)

            def launch():
                return owner.frame('create_agent', {'project': NAME, 'provider': 'claude', 'cwd': str(repo)}, 240)

            def idle(keys):
                return [a for a in sandbox_agents(owner) if a['process_key'] in keys and a['state'] == 'idle']

            # An agent whose create was cut before its answer is there once.
            wait((scratch / 'state/vendetta/sandboxes' / NAME / 'claude/claude.sock').exists, 'the proxy\'s socket')
            cuts.plan('create_agent', 'answered', 'kill')
            made = launch()
            assert made.get('error') is None and cuts.left() == [], (made, cuts.left())
            agent = wait(lambda: next((a for a in sandbox_agents(owner) if a['state'] == 'idle'), None),
                         'the sandbox\'s agent to idle', timeout=120)
            assert len(sandbox_agents(owner)) == 1, sandbox_agents(owner)
            print('PASS an agent whose create lost its answer is made once, and its caller hears of it')

            handle = agent['id']

            def heard(text):
                """The prompts of the agent's that hold `text`."""
                history = owner.call('read_agent_history', {'id': handle})['messages']
                return [m['text'] for m in history if m['owner'] and text in m['text']]

            def said(text):
                """Sends `text`, and waits until the agent took it and answered."""
                started = time.monotonic()
                sent = owner.frame('send_message', {'id': handle, 'text': text}, 170)
                took = time.monotonic() - started
                assert (sent.get('result') or {}).get('submitted') is True and cuts.left() == [], (
                    text, sent, cuts.left())
                wait(lambda: heard(text) and idle([agent['process_key']]),
                     lambda: f'{text} to reach the agent and be answered: {heard("cut")}', timeout=60)
                return took

            slowest, told = 0, []
            for how, when in itertools.product(cut_link.HOWS, cut_link.WHENS):
                text = f'cut {how} {when}.'
                cuts.plan('send_message', when, how, text)
                slowest = max(slowest, said(text))
                told.append(text)
            # The next link is cut as well.
            for first, second in (('half', 'answered'), ('answered', 'before'), ('after', 'after')):
                text = f'cut twice {first} {second}.'
                cuts.plan('send_message', first, 'kill', text)
                cuts.plan('send_message', second, 'kill', text)
                slowest = max(slowest, said(text))
                told.append(text)
            counts = {text: len(heard(text)) for text in told}
            assert set(counts.values()) == {1}, counts
            print(f'PASS {len(told)} prompts, each over a link cut on its way, reach the agent once each '
                  f'(the slowest answered in {slowest:.1f} s)')

            # Each reporter nothing told of its link's end ended by itself; the last one serves.
            wait(lambda: len(boxes.links(container)) == 1,
                 lambda: f'one reporter to be left: {boxes.links(container)}', timeout=30)
            said('after the lost ones.')
            print('PASS a reporter that hears nothing more ends, and the next one\'s sockets stay')

            # A turn the cut catches: Claude's own request to the model goes through the link too.
            log = scratch / 'model.log'
            text = 'a slow turn, caught.'
            owner.call('send_message', {'id': handle, 'text': text})
            wait(lambda: text in log.read_text(), 'the turn to reach the model', every=.05)
            asked = log.read_text().count(text)
            os.kill(cuts.relay(), signal.SIGKILL)
            wait(lambda: log.read_text().count(text) > asked, 'the turn to ask the model again', timeout=90)
            wait(lambda: idle([agent['process_key']]), 'the caught turn to end', timeout=90)
            history = owner.call('read_agent_history', {'id': handle})['messages']
            assert 'SYNTHETIC REPLY' in history[-1]['text'] and not history[-1]['owner'], history[-3:]
            assert len(heard(text)) == 1, heard(text)
            print('PASS a turn whose link is cut goes on once it is back')

            # Closed once, though its answer was lost and the agent is gone when asked again.
            second = launch()
            assert second.get('error') is None, second
            key = wait(lambda: next((a for a in sandbox_agents(owner)
                                     if a['process_key'] != agent['process_key'] and a['state'] == 'idle'), None),
                       'the second agent to idle', timeout=120)
            cuts.plan('close_agent', 'answered', 'kill')
            closed = owner.frame('close_agent', {'id': key['id']}, 170)
            assert closed.get('error') is None and cuts.left() == [], (closed, cuts.left())
            wait(lambda: len(sandbox_agents(owner)) == 1, lambda: f'it to be gone: {sandbox_agents(owner)}')
            print('PASS an agent whose close lost its answer reads closed')

            # Shells: one whose command here dies, and one that stays.
            def programs(count):
                found = run([*inside, 'pgrep', '-x', '-f', f'sleep {count}'], check=False).stdout.split()
                return len(found)
            cut, kept = shell(cli, env), shell(cli, env)
            shells = [cut, kept]
            os.write(cut[1], b'nohup sleep 9001 >/dev/null 2>&1 &\nsleep 9002 &\nsleep 9003\n')
            os.write(kept[1], b'sleep 9004\n')
            for count in (9001, 9002, 9003, 9004):
                wait(lambda: programs(count) == 1, f'sleep {count} inside')
            for pid in host_ends(container, cut[0].pid):
                os.kill(pid, signal.SIGKILL)
            wait(lambda: programs(9002) == programs(9003) == 0, 'the cut shell\'s programs to end', timeout=30)
            # Looked at again since: what is to stay was there to be ended.
            time.sleep(1.5)  # sleep-ok: three more of the 500 ms looks
            assert programs(9001) == 1 and programs(9004) == 1, (programs(9001), programs(9004))
            print('PASS a shell whose command here died is hung up; an open one and what nohup runs stay')
    finally:
        for process, terminal in shells:
            process.kill()
            process.wait()
            os.close(terminal)
        model.terminate()
        model.wait()
        boxes.remove(prefix)
        run(['tmux', '-S', str(tmux_socket), 'kill-server'], check=False)
        shutil.rmtree(runtime_dir, ignore_errors=True)
        if options.keep:
            print(f'kept {scratch}')
        else:
            remove_scratch(scratch)
        left = boxes.containers() if options.keep else []
        assert container not in left, f'{container} was left behind'
    print('sandbox_link_cut: ok')


def host_ends(container, ancestor):
    """The execs here of the shell that `ancestor` runs."""
    found = []
    for entry in Path('/proc').iterdir():
        if not entry.name.isdigit():
            continue
        try:
            argv = (entry / 'cmdline').read_bytes().decode(errors='replace').split('\0')
        except OSError:
            continue
        if argv[:2] == [str(FAKE), 'enter'] and container in argv and '--terminal' in argv \
                and descends(int(entry.name), ancestor):
            found.append(int(entry.name))
    assert found, 'no exec of the shell here'
    return found


def descends(pid, ancestor):
    while pid > 1:
        if pid == ancestor:
            return True
        try:
            pid = int(Path(f'/proc/{pid}/stat').read_text().rsplit(')', 1)[1].split()[1])
        except OSError:
            return False
    return False


if __name__ == '__main__':
    main()
