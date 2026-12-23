#!/usr/bin/env python3
"""An agent at its usage limit through an owned worker on an owned tmux server, with
`[harnesses] resume_after_limit` on. Its record says limited with a reset a moment ahead:
it is listed limited, its detail saying when, and reads idle once the reset has passed;
after the grace the worker types the continue prompt into it, once. An agent the owner
moved on before its reset is not prompted for that limit. Every agent is team_relay's harmless fixture,
which logs its input."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
import owned_worker  # noqa: E402
import team_relay  # noqa: E402

BINARY = team_relay.BINARY
wait_for = team_relay.wait_for
PROMPT = 'Vendetta usage limit: it has reset. Continue where you left off'
SCAN = .25
# How far ahead each limit resets, and the worker's grace after it.
AHEAD_MS = 3000
GRACE_MS = 500


def main():
    assert BINARY.is_file(), f'Build the test binary first: {BINARY}'
    with tempfile.TemporaryDirectory(prefix='vt-limit-') as temporary:
        temp = Path(temporary)
        socket = str(temp / 'tmux.sock')
        state = temp / 'state'
        hooks = state / 'vendetta'
        (hooks / 'history').mkdir(parents=True)
        hooks.chmod(0o700)
        config_home = temp / 'config'
        (config_home / 'vendetta').mkdir(parents=True)
        bin_dir = temp / 'bin'
        bin_dir.mkdir()
        fake = bin_dir / 'omp'
        fake.write_text(team_relay.FAKE.format(python=sys.executable, temp=str(temp), hooks=str(hooks)))
        fake.chmod(0o755)
        workdir = temp / 'work'
        workdir.mkdir()
        config = temp / 'config.toml'
        config.write_text('[harnesses]\nresume_after_limit = true\n\n' + owned_worker.tmux_table(socket))
        env = {key: value for key, value in os.environ.items() if (not key.startswith(('TMUX', 'VENDETTA')) or key == 'VENDETTA_TEST_HARNESS_HOME')}
        env.update({'TERM': 'xterm-256color', 'XDG_STATE_HOME': str(state),
                    'XDG_CONFIG_HOME': str(config_home), 'CLAUDE_CONFIG_DIR': str(temp / 'claude'),
                    'PI_CODING_AGENT_DIR': str(temp / 'omp'), 'VENDETTA_CONFIG': str(config),
                    'PATH': str(bin_dir) + os.pathsep + os.environ['PATH'],
                    'VENDETTA_TEST_ALERT_HOLD_MS': '250',
                    'VENDETTA_TEST_LIMIT_RESUME_CHECK_MS': '250',
                    'VENDETTA_TEST_LIMIT_RESUME_GRACE_MS': str(GRACE_MS),
                    'VENDETTA_TEST_AGENT_SCAN_MS': str(int(SCAN * 1000))})
        tmux = ['tmux', '-S', socket]
        fixtures = {}

        def start(name):
            command = (['-f', '/dev/null', 'new-session', '-d', '-s', 'work', '-x', '160', '-y', '40']
                       if not fixtures else ['new-window', '-d', '-t', 'work:'])
            pane = subprocess.check_output([*tmux, *command, '-n', name, '-P', '-F', '#{pane_id}',
                                            '-c', str(workdir), str(fake)], env=env, text=True).strip()
            pid = int(wait_for(lambda: (temp / f'pid-{pane}').exists() and (temp / f'pid-{pane}').read_text(),
                               f'Fixture {name} did not start'))
            return pane, pid

        def set_state(name, **changes):
            (temp / f'state-{fixtures[name][1]}').write_text(json.dumps(changes))

        def typed(name):
            path = temp / f'input-{fixtures[name][0]}'
            return path.read_bytes().decode(errors='replace') if path.exists() else ''

        log = temp / 'worker.log'
        try:
            for name in ('waits', 'moved'):
                fixtures[name] = start(name)
            with owned_worker.worker(BINARY, socket, config, env, log):
                rpc = owned_worker.Control(env, 'limit-resume-test')
                pids = {name: pid for name, (_, pid) in fixtures.items()}

                def listed():
                    agents = {agent['pid']: agent for agent in rpc.call('list_agents')['agents']}
                    return {name: agents.get(pid) for name, pid in pids.items()}

                wait_for(lambda: all(listed().values()), 'The fixture agents were not listed')
                resets = int(time.time() * 1000) + AHEAD_MS
                for name in fixtures:
                    set_state(name, state='limited', detail='Usage limit reached', limit_resets_ms=resets)
                agents = wait_for(lambda: (lambda found: all(a['state'] == 'limited' for a in found.values())
                                           and found)(listed()), 'The agents were not listed limited')
                waits = agents['waits']
                assert waits['limit_resets_ms'] == resets, waits
                assert waits['detail'].startswith('Usage limit reached · resets '), waits
                print('PASS an agent at its usage limit is listed limited, with when it resets')

                # The owner sends the other something before its reset: it runs.
                set_state('moved', state='running', detail='Working', limit_resets_ms=None)
                wait_for(lambda: listed()['moved']['state'] == 'running', 'The moved agent did not run')

                reset = wait_for(lambda: (lambda agent: agent['state'] == 'idle' and agent)(listed()['waits']),
                                 'The agent did not read idle after its reset', timeout=30)
                assert reset['detail'] == 'Usage limit reset' and 'limit_resets_ms' not in reset, reset
                assert time.time() * 1000 >= resets, 'idle before its reset'
                print('PASS once its reset has passed it reads idle')

                wait_for(lambda: PROMPT in typed('waits'),
                         lambda: f'The worker did not prompt it:\n{typed("waits")!r}\n{log.read_text()[-2000:]}',
                         timeout=30)
                print('PASS after the grace the worker prompts it to continue')

                # Later checks see it idle on its reset again: no second prompt. They have run
                # once the agent the owner moved on, never prompted for its first limit, is
                # prompted for a second one.
                assert PROMPT not in typed('moved'), typed('moved')
                set_state('waits', state='idle', detail='Usage limit reset')
                set_state('moved', state='limited', detail='Usage limit reached',
                          limit_resets_ms=int(time.time() * 1000) + 1000)
                wait_for(lambda: PROMPT in typed('moved'), 'The second limit was not resumed', timeout=30)
                assert typed('waits').count(PROMPT) == 1, typed('waits')
                assert typed('moved').count(PROMPT) == 1, typed('moved')
                print('PASS it is prompted once, and one the owner moved on is not')
        except BaseException:
            if log.exists():
                sys.stderr.write(log.read_text()[-4000:])
            raise
        finally:
            subprocess.run([*tmux, 'kill-server'], capture_output=True)


if __name__ == '__main__':
    owned_worker.own_terminal()
    try:
        main()
    except AssertionError as error:
        print(f'FAIL {error}', file=sys.stderr)
        sys.exit(1)
