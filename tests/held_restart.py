#!/usr/bin/env python3
"""A worker restart while a new agent's first message is held (#251, #254),
through an owned worker on an owned tmux server.

- `create_agent` with a prompt, its agent still starting when the wait ends,
  holds the message, and `held.json` records the hold: its key and kind only.
- The worker restarts before the agent takes input: the new worker notes on
  that conversation that its first message was not sent, and forgets the hold.
- Once the agent takes input, it gets what is sent to it then, never the
  held message.

After cargo build --profile itest --locked:
    python3 tests/held_restart.py
The agent is an omp stand-in that reports no status until the test lets it.
Never touches the owner's agents or state.
"""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

import owned_worker
import teams
from fixtures import build  # noqa: E402

BINARY = build.BIN / 'vendetta'
PROMPT = 'HELD FIRST MESSAGE 7f3a'
LATER = 'SENT AFTER THE RESTART 9c1d'
wait_for = teams.wait_for

# The omp stand-in, starting until `ready` exists: no status record before then.
STANDIN = teams.FAKE.replace(
    'hook = dict(',
    '(temp / ("pid-" + pane)).write_text(str(pid))\n'
    'while not (temp / "ready").exists():\n    time.sleep(.05)\nhook = dict(', 1)
assert STANDIN != teams.FAKE


def main():
    with tempfile.TemporaryDirectory(prefix='vt-hr-', dir='/tmp') as temporary:
        temp = Path(temporary)
        state = temp / 'state'
        hooks = state / 'vendetta'
        hooks.mkdir(parents=True, mode=0o700)
        config_home = temp / 'config'
        (config_home / 'vendetta').mkdir(parents=True)
        runtime = temp / 'runtime'
        runtime.mkdir(mode=0o700)
        bin_dir = temp / 'bin'
        bin_dir.mkdir()
        fake = bin_dir / 'omp'
        fake.write_text(STANDIN.format(python=sys.executable, temp=str(temp), hooks=str(hooks)))
        fake.chmod(0o755)
        work = temp / 'work'
        work.mkdir()
        socket = str(temp / 'tmux.sock')
        env = {**os.environ, 'TERM': 'xterm-256color', 'XDG_STATE_HOME': str(state),
               'XDG_DATA_HOME': str(temp / 'data'), 'XDG_CONFIG_HOME': str(config_home),
               'XDG_RUNTIME_DIR': str(runtime), 'CLAUDE_CONFIG_DIR': str(temp / 'claude'),
               'PATH': str(bin_dir) + os.pathsep + os.environ['PATH'],
               'VENDETTA_TEST_AGENT_SCAN_MS': '200',
               # The launch's own wait for input ends at once: the message is held.
               'VENDETTA_TEST_FIRST_PROMPT_MS': '300'}
        for key in ('TMUX', 'TMUX_PANE', 'VENDETTA_CONFIG', 'VENDETTA_SESSION_PROFILE'):
            env.pop(key, None)
        config = config_home / 'vendetta/config.toml'
        config.write_text(owned_worker.tmux_table(socket))
        tmux = ['tmux', '-S', socket]
        subprocess.run([*tmux, '-f', '/dev/null', 'new-session', '-d', '-s', 'work', '-x', '160',
                        '-y', '40', '-c', str(work), 'sleep 900'], env=env, check=True)
        held = hooks / 'held.json'
        log = temp / 'worker.log'

        def holds():
            return json.loads(held.read_text()) if held.exists() else []

        def typed():
            return b''.join(path.read_bytes() for path in temp.glob('input-*')).decode(errors='replace')

        try:
            with owned_worker.worker(BINARY, socket, config, env, log):
                control = owned_worker.Control(env, 'held-restart-test')
                receipt = control.call('create_agent', {'provider': 'omp', 'cwd': str(work),
                                                        'project': 'work', 'prompt': PROMPT},
                                       timeout=90)
                key = receipt['conversation_key']
                pane = receipt['pane']
                pid = int(wait_for(lambda: (temp / f'pid-{pane}').exists()
                                   and (temp / f'pid-{pane}').read_text(), 'The stand-in did not start'))
                recorded = wait_for(holds, lambda: f'No hold recorded: {receipt}\n{log.read_text()[-3000:]}')
                assert recorded == [{'key': key, 'kind': 'prompt'}], (recorded, receipt)
                assert PROMPT not in held.read_text()
                print('PASS a first message held for a starting agent is recorded by key and kind only')
                control.close()

            assert Path(f'/proc/{pid}').exists(), 'The agent ended with the worker'
            with owned_worker.worker(BINARY, socket, config, env, log):
                control = owned_worker.Control(env, 'held-restart-test')

                def noted():
                    return [note for note in control.call('agent_notes')['notes']
                            if note['conversation_key'] == key and 'plugin' not in note]

                notes = wait_for(noted, lambda: f'No note on {key}: {control.call("agent_notes")}')
                assert [note['text'] for note in notes] == [
                    'Its first message was not sent: Vendetta restarted while it waited for the '
                    'agent to take input. Send it again.'], notes
                assert holds() == [], holds()
                print('PASS the restarted worker notes on the conversation that its first message was not sent')

                (temp / 'ready').write_text('')

                def agent():
                    return next((listed for listed in control.call('list_agents')['agents']
                                 if listed['pid'] == pid and listed['session_id']
                                 and listed['state'] == 'idle'), None)

                listed = wait_for(agent, 'The stand-in was not listed idle once ready')
                sent = control.call('send_message', {'id': listed['id'], 'text': LATER,
                                                     'require_idle': False}, timeout=60)
                assert sent, sent
                wait_for(lambda: LATER in typed(), lambda: f'The later message never arrived: {typed()!r}')
                assert PROMPT not in typed(), typed()
                assert len(noted()) == 1, noted()
                print('PASS the held message is never sent once the agent takes input')
                control.close()
        finally:
            subprocess.run([*tmux, 'kill-server'], env=env, capture_output=True)


if __name__ == '__main__':
    main()
