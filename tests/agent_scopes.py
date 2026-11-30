#!/usr/bin/env python3
"""Agents an owned worker starts run in their own systemd user scope with
`[launch.scope]`'s limits, keeping the pane's process; once the agent exits the
worker stops the scope, and a `setsid` daemon the agent left goes with it.
Without a scope to be had (a `systemd-run` that fails), the agent starts bare and
the worker says why. Needs systemd's user manager; never touches the owner's
agents or state."""
import os
from pathlib import Path
import subprocess
import sys
import tempfile
from fixtures import build  # noqa: E402

sys.path.insert(0, str(Path(__file__).resolve().parent))
import owned_worker  # noqa: E402
import teams  # noqa: E402

os.environ.pop('VENDETTA_SESSION_PROFILE', None)
BINARY = build.BIN / 'vendetta'
wait_for = teams.wait_for

# The fixture agent: records itself as omp does, starts a daemon in its own
# session, and exits when the test says.
FAKE = '''#!{python}
import ctypes, json, os, pathlib, subprocess, time
ctypes.CDLL(None).prctl(15, b"omp", 0, 0, 0)
temp = pathlib.Path({temp!r})
pane = os.environ["TMUX_PANE"]
pid = os.getpid()
start = pathlib.Path(f"/proc/{{pid}}/stat").read_text().rsplit(")", 1)[1].split()[19]
hook = dict(provider="omp", pid=pid, process_start=start, session_id="scope-" + str(pid),
            state="idle", detail="Fixture ready", updated_ms=int(time.time() * 1000))
path = pathlib.Path({hooks!r}) / (str(pid) + ".json")
path.with_suffix(".tmp").write_text(json.dumps(hook))
path.with_suffix(".tmp").replace(path)
daemon = subprocess.Popen(["sleep", "900"], start_new_session=True,
                          stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
(temp / ("daemon-" + pane)).write_text(str(daemon.pid))
(temp / ("pid-" + pane)).write_text(str(pid))
while not (temp / ("exit-" + str(pid))).exists():
    time.sleep(.1)
'''

FAILING_SYSTEMD_RUN = '#!/bin/sh\necho "no user manager here" >&2\nexit 1\n'


def alive(pid):
    return Path(f'/proc/{pid}').exists()


def scope_of(pid):
    line = Path(f'/proc/{pid}/cgroup').read_text().strip().splitlines()[-1]
    return line.rsplit('/', 1)[-1]


def show(unit, *properties):
    out = subprocess.run(['systemctl', '--user', 'show', unit, *[f'-p{name}' for name in properties]],
                         capture_output=True, text=True, timeout=10).stdout
    return dict(line.split('=', 1) for line in out.splitlines() if '=' in line)


def main():
    assert BINARY.is_file(), f'Build the test binary first: {BINARY}'
    if subprocess.run(['systemctl', '--user', 'show-environment'], capture_output=True).returncode != 0:
        print('SKIP no systemd user manager')
        return
    with tempfile.TemporaryDirectory(prefix='vendetta-scopes-') as temporary:
        temp = Path(temporary)
        socket = str(temp / 'tmux.sock')
        state = temp / 'state'
        hooks = state / 'vendetta'
        (hooks / 'history').mkdir(parents=True)
        hooks.chmod(0o700)
        (hooks / 'history').chmod(0o700)
        bin_dir = temp / 'bin'
        bin_dir.mkdir()
        fake = bin_dir / 'omp'
        fake.write_text(FAKE.format(python=sys.executable, temp=str(temp), hooks=str(hooks)))
        fake.chmod(0o755)
        workdir = temp / 'work'
        workdir.mkdir()
        env = {**os.environ, 'TERM': 'xterm-256color', 'XDG_STATE_HOME': str(state),
               'XDG_CONFIG_HOME': str(temp / 'config'), 'XDG_DATA_HOME': str(temp / 'data'),
               'CLAUDE_CONFIG_DIR': str(temp / 'claude'),
               # The sweep keeps its real 5 s: the agent exits before it looks.
               'PATH': str(bin_dir) + os.pathsep + os.environ['PATH']}
        for name in ('TMUX', 'TMUX_PANE'):
            env.pop(name, None)
        tmux = ['tmux', '-S', socket]
        config = temp / 'worker.toml'
        config.write_text(owned_worker.tmux_table(socket)
                          + '[harnesses.omp]\nargs = ["--", "$HOME $$ ${X}"]\n'
                          + '[launch.scope]\nmemory_high = "768M"\nmemory_max = "1G"\ntasks_max = 256\n')
        units = set()
        subprocess.run([*tmux, '-f', '/dev/null', 'new-session', '-d', '-s', 'work', '-x', '160',
                        '-y', '40', '-c', str(workdir), 'sleep 900'], env=env, check=True)

        def launch(rpc):
            receipt = rpc.call('create_agent', {'provider': 'omp', 'cwd': str(workdir), 'project': 'work'},
                               timeout=90)
            pid = int(wait_for(lambda: (temp / f'pid-{receipt["pane"]}').exists()
                               and (temp / f'pid-{receipt["pane"]}').read_text(), 'The fixture agent did not start'))
            daemon = int((temp / f'daemon-{receipt["pane"]}').read_text())
            return receipt, pid, daemon

        try:
            # A systemd-run that fails: the agent starts bare, and the log says why.
            failing = bin_dir / 'systemd-run'
            failing.write_text(FAILING_SYSTEMD_RUN)
            failing.chmod(0o755)
            log = temp / 'bare.log'
            with owned_worker.worker(BINARY, socket, config, env, log):
                rpc = owned_worker.Control(env, 'scopes-test')
                _, pid, daemon = launch(rpc)
                assert not scope_of(pid).startswith('vendetta-agent-'), scope_of(pid)
                assert 'without its own systemd scope' in log.read_text(errors='replace'), \
                    log.read_text(errors='replace')[-3000:]
                (temp / f'exit-{pid}').write_text('')
                wait_for(lambda: not alive(pid), 'The bare agent did not exit')
                os.kill(daemon, 9)
            failing.unlink()
            print('PASS without a scope to be had, the agent starts bare and the worker logs why')

            log = temp / 'worker.log'
            with owned_worker.worker(BINARY, socket, config, env, log):
                rpc = owned_worker.Control(env, 'scopes-test')
                receipt, pid, daemon = launch(rpc)
                unit = scope_of(pid)
                units.add(unit)
                assert unit.startswith('vendetta-agent-') and unit.endswith('.scope'), unit
                assert scope_of(daemon) == unit, (scope_of(daemon), unit)
                # Its arguments reach it as given: systemd-run expands no `$`.
                assert '$HOME $$ ${X}' in teams.argv(pid), teams.argv(pid)
                # systemd-run execs the agent: the pane's process is the agent.
                pane_pid = subprocess.run([*tmux, 'display', '-p', '-t', receipt['pane'], '#{pane_pid}'],
                                          env=env, capture_output=True, text=True, check=True).stdout.strip()
                assert int(pane_pid) == pid, (pane_pid, pid)
                limits = show(unit, 'MemoryHigh', 'MemoryMax', 'TasksMax', 'CPUWeight', 'IOWeight')
                assert limits == {'MemoryHigh': str(768 << 20), 'MemoryMax': str(1 << 30), 'TasksMax': '256',
                                  'CPUWeight': '50', 'IOWeight': '50'}, limits
                print('PASS the agent and what it starts run in its own scope with [launch.scope] limits')

                (temp / f'exit-{pid}').write_text('')
                wait_for(lambda: not alive(pid), 'The agent did not exit')
                wait_for(lambda: not alive(daemon), lambda: 'The scope outlived its agent:\n'
                         + log.read_text(errors='replace')[-3000:], timeout=30)
                wait_for(lambda: show(unit, 'ActiveState').get('ActiveState') == 'inactive',
                         f'{unit} stayed active', timeout=30)
                assert f'{unit}\'s agent has exited' in log.read_text(errors='replace')
                print('PASS once the agent exits, the worker stops its scope and the setsid daemon goes with it')
        finally:
            for unit in units:
                subprocess.run(['systemctl', '--user', 'stop', unit], capture_output=True, timeout=30)
            subprocess.run([*tmux, 'kill-server'], env=env, capture_output=True, timeout=10)


if __name__ == '__main__':
    main()
