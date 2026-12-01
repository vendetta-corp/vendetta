#!/usr/bin/env python3
"""The scopes plugin: an owned worker on an owned tmux server starts a fixture agent
and the plugin, told by `agent_started`, moves it and the `setsid` daemon it started
into one systemd user scope with `[plugins.scopes]`' limits, leaving its argv,
environment, and pane process as launched; a daemon it double-forks later lands
there too. Once the agent exits, `agent_exited` stops the scope and its daemons go
with it, leaving no unit behind. Needs systemd's user manager; never touches the
owner's agents, scopes, or state.

Run after the itest build: python3 tests/agent_scopes.py"""
import os
from pathlib import Path
import subprocess
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
from fixtures import build  # noqa: E402
import owned_worker  # noqa: E402
import teams  # noqa: E402

os.environ.pop('VENDETTA_SESSION_PROFILE', None)
BINARY = build.BIN / 'vendetta'
wait_for = teams.wait_for

# The fixture agent: records itself as omp does, starts a daemon in its own
# session, double-forks another once told, and exits when told.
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
quiet = dict(stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
daemon = subprocess.Popen(["sleep", "900"], start_new_session=True, **quiet)
(temp / ("daemon-" + pane)).write_text(str(daemon.pid))
(temp / ("pid-" + pane)).write_text(str(pid))
late = temp / ("late-" + str(pid))
while not (temp / ("exit-" + str(pid))).exists():
    if late.exists() and not (temp / ("orphan-" + str(pid))).exists():
        # Double-forked: its parent exits, so it is the agent's no more.
        subprocess.run(["sh", "-c", "setsid sleep 900 </dev/null >/dev/null 2>&1 & echo $! > " + str(temp / ("orphan-" + str(pid)))])
    time.sleep(.1)
'''


def alive(pid):
    stat = Path(f'/proc/{pid}/stat')
    try:
        return stat.read_text().rsplit(')', 1)[1].split()[0] != 'Z'
    except OSError:
        return False


def scope_of(pid):
    line = Path(f'/proc/{pid}/cgroup').read_text().strip().splitlines()[-1]
    return line.rsplit('/', 1)[-1]


def show(unit, *properties):
    out = subprocess.run(['systemctl', '--user', 'show', unit, *[f'-p{name}' for name in properties]],
                         capture_output=True, text=True, timeout=10).stdout
    return dict(line.split('=', 1) for line in out.splitlines() if '=' in line)


def units(prefix):
    out = subprocess.run(['systemctl', '--user', 'list-units', '--all', '--plain', '--no-legend',
                          '--type=scope', f'{prefix}*'], capture_output=True, text=True, timeout=10).stdout
    return [line.split()[0] for line in out.splitlines() if line.strip()]


def main():
    assert BINARY.is_file() and (BINARY.parent / 'vendetta-scopes').is_file(), \
        f'Build the test binaries first: {BINARY.parent}'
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
               'PATH': str(bin_dir) + os.pathsep + os.environ['PATH']}
        for name in ('TMUX', 'TMUX_PANE'):
            env.pop(name, None)
        tmux = ['tmux', '-S', socket]
        config = temp / 'worker.toml'
        config.write_text(owned_worker.tmux_table(socket)
                          + '[plugins.scopes]\nmemory_high = "768M"\nmemory_max = "1G"\ntasks_max = 256\n')
        seen = set()
        leftovers = []
        subprocess.run([*tmux, '-f', '/dev/null', 'new-session', '-d', '-s', 'work', '-x', '160',
                        '-y', '40', '-c', str(workdir), 'sleep 900'], env=env, check=True)
        log = temp / 'worker.log'
        try:
            with owned_worker.worker(BINARY, socket, config, env, log):
                rpc = owned_worker.Control(env, 'scopes-test')
                receipt = rpc.call('create_agent', {'provider': 'omp', 'cwd': str(workdir), 'project': 'work'},
                                   timeout=90)
                marker = temp / f'pid-{receipt["pane"]}'
                pid = int(wait_for(lambda: marker.exists() and marker.read_text(),
                                   'The fixture agent did not start'))
                daemon = int((temp / f'daemon-{receipt["pane"]}').read_text())
                leftovers += [pid, daemon]
                unit = wait_for(lambda: scope_of(pid).startswith('vendetta-agent-') and scope_of(pid),
                                lambda: f'The agent never moved into a scope: {scope_of(pid)}\n'
                                + log.read_text(errors='replace')[-3000:], timeout=30)
                seen.add(unit)
                prefix = unit.rsplit('-', 2)[0] + '-'
                assert unit.endswith('.scope'), unit
                assert scope_of(daemon) == unit, (scope_of(daemon), unit)
                limits = show(unit, 'MemoryHigh', 'MemoryMax', 'TasksMax', 'CPUWeight', 'IOWeight')
                assert limits == {'MemoryHigh': str(768 << 20), 'MemoryMax': str(1 << 30), 'TasksMax': '256',
                                  'CPUWeight': '50', 'IOWeight': '50'}, limits
                # Launched as it was: the pane's process is the agent, its argv and
                # environment the launch's own.
                pane_pid = subprocess.run([*tmux, 'display', '-p', '-t', receipt['pane'], '#{pane_pid}'],
                                          env=env, capture_output=True, text=True, check=True).stdout.strip()
                assert int(pane_pid) == pid, (pane_pid, pid)
                argv = Path(f'/proc/{pid}/cmdline').read_bytes().split(b'\0')
                assert argv[:2] == [sys.executable.encode(), str(fake).encode()], argv
                environ = Path(f'/proc/{pid}/environ').read_bytes().split(b'\0')
                assert f'TMUX_PANE={receipt["pane"]}'.encode() in environ
                assert f'XDG_STATE_HOME={state}'.encode() in environ
                print('PASS the agent and its setsid daemon move into one scope with the limits, launched as they were')

                (temp / f'late-{pid}').write_text('')
                orphan_file = temp / f'orphan-{pid}'
                orphan = int(wait_for(lambda: orphan_file.exists() and orphan_file.read_text().strip(),
                                      'The fixture never double-forked'))
                leftovers.append(orphan)
                assert scope_of(orphan) == unit, (scope_of(orphan), unit)
                print('PASS what the agent starts later stays in its scope')

                (temp / f'exit-{pid}').write_text('')
                wait_for(lambda: not alive(pid), 'The agent did not exit')
                for left in (daemon, orphan):
                    wait_for(lambda: not alive(left), lambda: 'The scope outlived its agent:\n'
                             + log.read_text(errors='replace')[-3000:], timeout=30)
                wait_for(lambda: show(unit, 'ActiveState').get('ActiveState') != 'active',
                         f'{unit} stayed active', timeout=30)
                wait_for(lambda: units(prefix) == [], lambda: f'Units left behind: {units(prefix)}', timeout=30)
                print('PASS once the agent exits its scope stops, its daemons go with it, and no unit is left')
            logged = log.read_text(errors='replace')
            assert 'stays outside a scope' not in logged, logged[-3000:]
        finally:
            for unit in seen:
                subprocess.run(['systemctl', '--user', 'stop', unit], capture_output=True, timeout=30)
            for pid in leftovers:
                # Only the processes this test started, still in its scope.
                if alive(pid) and scope_of(pid) in seen:
                    os.kill(pid, 9)
            subprocess.run([*tmux, 'kill-server'], env=env, capture_output=True, timeout=10)


if __name__ == '__main__':
    main()
