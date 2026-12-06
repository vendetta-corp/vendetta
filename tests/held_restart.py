#!/usr/bin/env python3
"""A worker restart while a new agent's first message or a new manager's
brief is held (#251, #254, #270),
through an owned worker on an owned tmux server.

- `create_agent` with a prompt, its agent still starting when the wait ends,
  holds the message, and a new manager's brief is held so too; `held.json`
  records each hold: its key and kind only.
- The worker restarts before the agent takes input: the new worker notes on
  each conversation that its first message or brief was not sent, and forgets
  the holds.
- Once the agents take input, each gets what is sent to it then, never the
  held message or brief.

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
TASK = 'HELD BRIEF TASK 5e2b'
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
               # The launch's own wait for input ends at once: the message and brief are held.
               'VENDETTA_TEST_FIRST_PROMPT_MS': '300', 'VENDETTA_TEST_BRIEF_MS': '300'}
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

        member = bin_dir / 'member'
        member.write_text(teams.FAKE.format(python=sys.executable, temp=str(temp), hooks=str(hooks)))
        member.chmod(0o755)

        def typed_at(pane):
            path = temp / f'input-{pane}'
            return path.read_bytes().decode(errors='replace') if path.exists() else ''

        def started(receipt):
            pane = receipt['pane']
            return int(wait_for(lambda: (temp / f'pid-{pane}').exists() and (temp / f'pid-{pane}').read_text(),
                                f'The stand-in in {pane} did not start'))

        try:
            with owned_worker.worker(BINARY, socket, config, env, log):
                control = owned_worker.Control(env, 'held-restart-test')
                receipt = control.call('create_agent', {'provider': 'omp', 'cwd': str(work),
                                                        'project': 'work', 'prompt': PROMPT},
                                       timeout=90)
                key = receipt['conversation_key']
                pid = started(receipt)
                recorded = wait_for(holds, lambda: f'No hold recorded: {receipt}\n{log.read_text()[-3000:]}')
                assert recorded == [{'key': key, 'kind': 'prompt'}], (recorded, receipt)
                assert PROMPT not in held.read_text()
                print('PASS a first message held for a starting agent is recorded by key and kind only')

                # A ready member, and a new manager of it that stays starting.
                member_pane = subprocess.check_output(
                    [*tmux, 'new-window', '-d', '-t', 'work:', '-P', '-F', '#{pane_id}', '-c', str(work),
                     str(member)], env=env, text=True).strip()
                member_pid = int(wait_for(lambda: (temp / f'pid-{member_pane}').exists()
                                          and (temp / f'pid-{member_pane}').read_text(), 'The member did not start'))
                member_key = wait_for(lambda: next((listed['conversation_key']
                                                    for listed in control.call('list_agents')['agents']
                                                    if listed['pid'] == member_pid and listed['session_id']), None),
                                      'The member was not listed')
                lead = control.call('create_agent', {'provider': 'omp', 'cwd': str(work), 'project': 'work',
                                                     'manager': True, 'members': [member_key], 'task': TASK},
                                    timeout=90)
                assert lead['manager'] is True and not lead.get('briefed'), lead
                lead_key = lead['conversation_key']
                lead_pid = started(lead)
                recorded = wait_for(lambda: len(holds()) == 2 and holds(),
                                    lambda: f'No brief hold recorded: {holds()}\n{log.read_text()[-3000:]}')
                assert recorded == [{'key': key, 'kind': 'prompt'}, {'key': lead_key, 'kind': 'brief'}], recorded
                assert TASK not in held.read_text()
                print('PASS a brief held for a starting manager is recorded by key and kind only')
                control.close()

            assert Path(f'/proc/{pid}').exists() and Path(f'/proc/{lead_pid}').exists(), \
                'An agent ended with the worker'
            with owned_worker.worker(BINARY, socket, config, env, log):
                control = owned_worker.Control(env, 'held-restart-test')

                def noted(conversation):
                    return [note['text'] for note in control.call('agent_notes')['notes']
                            if note['conversation_key'] == conversation and 'plugin' not in note]

                for conversation, text in (
                        (key, 'Its first message was not sent: Vendetta restarted while it waited for the '
                              'agent to take input. Send it again.'),
                        (lead_key, 'Its brief was not sent: Vendetta restarted while it waited for the '
                                   'manager to take input. Tell it what to do.')):
                    notes = wait_for(lambda: noted(conversation),
                                     lambda: f'No note on {conversation}: {control.call("agent_notes")}')
                    assert notes == [text], notes
                assert holds() == [], holds()
                print('PASS the restarted worker notes on each conversation that its first message or brief '
                      'was not sent')

                (temp / 'ready').write_text('')

                def idle(process):
                    return next((listed for listed in control.call('list_agents')['agents']
                                 if listed['pid'] == process and listed['session_id']
                                 and listed['state'] == 'idle'), None)

                for process, receipt, held_text in ((pid, receipt, PROMPT), (lead_pid, lead, TASK)):
                    listed = wait_for(lambda: idle(process), f'The stand-in {process} was not listed idle once ready')
                    sent = control.call('send_message', {'id': listed['id'], 'text': LATER,
                                                         'require_idle': False}, timeout=60)
                    assert sent, sent
                    pane = receipt['pane']
                    wait_for(lambda: LATER in typed_at(pane),
                             lambda: f'The later message never reached {pane}: {typed_at(pane)!r}')
                    assert held_text not in typed_at(pane), typed_at(pane)
                assert TASK not in typed(), typed()
                assert len(noted(key)) == 1 and len(noted(lead_key)) == 1
                print('PASS neither the held message nor the held brief is sent once the agents take input')
                control.close()
        finally:
            subprocess.run([*tmux, 'kill-server'], env=env, capture_output=True)


if __name__ == '__main__':
    main()
