#!/usr/bin/env python3
"""Shared settings, on owned processes only: an owned coordinator and two owned workers,
A and B, each with its own folders and tmux server. The coordinator's untargeted
[[shared]] reaches both workers' shared.toml and `config show` marks it `coordinator`;
an `os` selector matching Linux applies and one naming macOS does not, as does a
`worker` selector, a harness's `args` and `env` among its settings; A's own config.toml wins over a shared value; a key removed from
coordinator.toml leaves both workers; with the coordinator down each keeps its
shared.toml; leaving deletes it. Plugin keys: a shipped plugin's declared key reaches
both; a plugin the coordinator does not ship reaches A, which installed it, with only the
keys its manifest declares, and B not at all; the coordinator refuses a never-list key; a
shared `source`, `commit`, and `secret_approvals` start pictures and keep terminal-tmux
running, both refusing unknown keys. A shared key tmux doesn't have is left out alone and
logged, and a changed one is bound with no restart."""
import contextlib
import os
from pathlib import Path
import subprocess
import sys
import tempfile

import coordinator as coordinated
import owned_worker
from fixtures import build, waiting

BINARY = build.BIN / 'vendetta'
THIS_OS = 'macos' if sys.platform == 'darwin' else 'linux'
OTHER_OS = 'linux' if sys.platform == 'darwin' else 'macos'

SHARED = f'''
# The fleet's settings.
[[shared]]
settings.auto_delete.after = "3d"
settings.notifications.include_title = true

[[shared]]
on = {{ os = "{THIS_OS}" }}
settings.schedules.keep_finished = 7

[[shared]]
on = {{ os = "{OTHER_OS}" }}
settings.icons = "text"

[[shared]]
on = {{ worker = "b" }}
settings.harnesses.resume_after_limit = true
settings.harnesses.claude.args = ["--shared-flag"]
settings.harnesses.claude.env.SHARED_SWITCH = "1"
settings.vms.dir = "/srv/vms-b"

[[shared]]
settings.plugins.terminal-tmux.tab_label_width = 30
settings.plugins.notes.theme = "dark"
settings.plugins.notes.width = 3
settings.plugins.terminal-tmux.keys.chooser = "nonsense"
settings.plugins.terminal-tmux.keys.history = "alt+d"

# The keys the core reads, which plugins that refuse unknown keys never see.
[[shared]]
settings.plugins.terminal-tmux.source = "shipped"
settings.plugins.terminal-tmux.commit = "0123456789abcdef0123456789abcdef01234567"
settings.plugins.pictures.enabled = true
settings.plugins.pictures.source = "shipped"
settings.plugins.pictures.commit = "0123456789abcdef0123456789abcdef01234567"
settings.plugins.pictures.secret_approvals = false
'''


def main():
    assert BINARY.is_file(), f'Build the test binary first: {BINARY}'
    with tempfile.TemporaryDirectory(prefix='vt-ss-') as temporary, contextlib.ExitStack() as stack:
        temp = Path(temporary)
        base = {key: value for key, value in os.environ.items()
                if (not key.startswith(('TMUX', 'VENDETTA', 'ANTHROPIC', 'CLAUDE', 'OPENAI')) or key == 'VENDETTA_TEST_HARNESS_HOME')}

        def environment(name):
            env = {**base, 'TERM': 'xterm-256color', 'XDG_STATE_HOME': str(temp / name / 's'),
                   'XDG_CONFIG_HOME': str(temp / name / 'c'), 'XDG_DATA_HOME': str(temp / name / 'd'),
                   'CLAUDE_CONFIG_DIR': str(temp / name / 'claude'),
                   'PI_CODING_AGENT_DIR': str(temp / name / 'omp'),
                   'VENDETTA_TEST_COORDINATOR_POLL_MS': '200'}
            (temp / name / 'c/vendetta').mkdir(parents=True)
            return env

        coordinator_env = environment('coordinator')
        port = waiting.free_port()
        coordinator_config = temp / 'coordinator/c/vendetta/coordinator.toml'
        coordinator_config.write_text(f'[coordinator]\nlisten = "127.0.0.1:{port}"\n' + SHARED)
        checked = subprocess.run([str(BINARY), 'config', 'check'], env={**coordinator_env,
                                 'VENDETTA_CONFIG': str(temp / 'coordinator/c/vendetta/config.toml')},
                                 capture_output=True, text=True, timeout=60)
        assert checked.returncode == 0, checked
        # Local tables and raw credentials are refused on the coordinator.
        for bad, want in (
            ('settings.worker.tags = ["x"]', 'never shared'),
            ('settings.plugins.ntfy.token = "raw-secret"', 'credential'),
        ):
            refused_env = environment(f'refused-{len(bad)}')
            refused_dir = Path(refused_env['XDG_CONFIG_HOME']) / 'vendetta'
            (refused_dir / 'coordinator.toml').write_text(f'[coordinator]\nlisten = "127.0.0.1:1"\n[[shared]]\n{bad}\n')
            refused = subprocess.run([str(BINARY), 'config', 'check'], env={**refused_env,
                                     'VENDETTA_CONFIG': str(refused_dir / 'config.toml')},
                                     capture_output=True, text=True, timeout=60)
            assert refused.returncode != 0 and want in refused.stderr, (bad, refused)

        log = open(temp / 'coordinator.log', 'ab')
        coordinator = subprocess.Popen([str(BINARY), 'coordinator', 'run'], env=owned_worker.guarded(coordinator_env),
                                       stdout=log, stderr=log)
        stack.callback(lambda: coordinator.poll() is None and (coordinator.terminate(), coordinator.wait(timeout=30)))

        def answers():
            try:
                coordinated.Coordinator(coordinator_env, 'shared-test').call('list_workers')
                return True
            except OSError:
                return False
        waiting.wait(answers, 'The coordinator did not start', 30)
        url = f'http://127.0.0.1:{port}'

        workers = {}
        for name in ('a', 'b'):
            env = environment(name)
            (temp / name / 's/vendetta').mkdir(parents=True)
            (temp / name / 's/vendetta').chmod(0o700)
            socket = str(temp / name / 'tmux.sock')
            config = temp / name / 'worker.toml'
            config.write_text(owned_worker.tmux_table(socket))
            if name == 'a':
                # A has the `notes` plugin installed, its manifest sharing `theme`.
                record = temp / name / 'd/vendetta/plugins/notes'
                record.mkdir(parents=True)
                (record / 'install.json').write_text('{"name": "notes", "shared": ["theme"]}')
                config.write_text(config.read_text() + '\n[plugins.notes]\ncommand = ["/bin/true"]\nenabled = false\n')
            env['VENDETTA_CONFIG'] = str(config)
            tmux = ['tmux', '-S', socket]
            subprocess.run([*tmux, '-f', '/dev/null', 'new-session', '-d', '-s', 'Work', 'sleep 900'],
                           env=env, check=True)
            stack.callback(lambda tmux=tmux, env=env: subprocess.run([*tmux, 'kill-server'], env=env,
                                                                    capture_output=True))
            stack.enter_context(owned_worker.worker(BINARY, socket, config, env, temp / f'{name}.log'))
            workers[name] = dict(env=env, config=config, shared=temp / name / 'shared.toml',
                                 control=owned_worker.Control(env, f'shared-{name}'), tmux=tmux)
        for name in ('a', 'b'):
            invited = subprocess.run([str(BINARY), 'coordinator', 'invite'], env=coordinator_env,
                                     capture_output=True, text=True, timeout=30)
            joined = coordinated.cli(workers[name]['env'], workers[name]['config'], 'coordinator', 'join',
                                     url, invited.stdout.strip(), '--name', name)
            assert joined.returncode == 0, joined
        a, b = workers['a'], workers['b']

        def shared(worker):
            try:
                return worker['shared'].read_text()
            except OSError:
                return ''

        def show(worker, key):
            shown = subprocess.run([str(BINARY), '--config', str(worker['config']), 'config', 'show', key],
                                   env=worker['env'], capture_output=True, text=True, timeout=30)
            assert shown.returncode == 0, shown
            return shown.stdout.strip()

        for name in ('a', 'b'):
            waiting.wait(lambda: 'after = "3d"' in shared(workers[name]),
                         lambda: f'{name} has no shared.toml: {shared(workers[name])!r}', 30)
        for worker in (a, b):
            text = shared(worker)
            assert text.startswith('#') and 'keep_finished = 7' in text and 'icons' not in text, text
            assert show(worker, 'auto_delete.after') == 'auto_delete.after = "3d"  # coordinator', \
                show(worker, 'auto_delete.after')
            assert 'resume_after_limit' not in text or worker is b, text
        assert 'resume_after_limit = true' in shared(b) and 'resume_after_limit' not in shared(a), \
            (shared(a), shared(b))
        assert '"auto"' in show(a, 'icons') and '# default' in show(a, 'icons'), show(a, 'icons')
        # Confirmed settings wait for the owner on the worker they reach.
        assert '--shared-flag' not in shared(b) and 'SHARED_SWITCH' not in shared(b) and '/srv/vms-b' not in shared(b) and 'notes' not in shared(b), shared(b)

        def confirm_shared(shows):
            waiting.wait(lambda: b['control'].call('owner_agents').get('shared'),
                         'b has no confirmed shared settings that wait', 30)
            changes = b['control'].call('owner_agents')['shared']['changes']
            assert all(any(text in change['detail'] or text in change['title'] for change in changes) for text in shows), changes
            # B raised the card itself, with those rows; another worker of the owner's shows it too.
            for worker in (a, b):
                waiting.wait(lambda: [request for request in worker['control'].call('secret_requests')['requests']
                                      if request['requester']['kind'] == 'worker'
                                      and request['requester'].get('name') == 'b'
                                      and changes[0] in request['confirm']['changes']],
                             lambda: worker['control'].call('secret_requests'), 30)
            state = b['control'].call('owner_agents_confirm', {
                'agents_may': [], 'shared': b['control'].call('owner_agents')['shared']['hash']})
            assert 'shared' not in state, state

        confirm_shared(['--shared-flag', 'SHARED_SWITCH', '/srv/vms-b'])
        confirmed_keys = {
            'harnesses.claude.args': '["--shared-flag"]',
            'harnesses.claude.env.SHARED_SWITCH': '"1"',
            'vms.dir': '"/srv/vms-b"',
        }
        for key, value in confirmed_keys.items():
            assert show(b, key) == f'{key} = {value}  # coordinator', show(b, key)
        assert '--shared-flag' not in shared(a) and 'SHARED_SWITCH' not in shared(a) and '/srv/vms-b' not in shared(a), shared(a)
        print('PASS the untargeted entry reaches both workers, the Linux entry applies, the macOS one does not, '
              'and a worker selector picks B alone')

        for worker in (a, b):
            assert show(worker, 'plugins.terminal-tmux.tab_label_width') == \
                'plugins.terminal-tmux.tab_label_width = 30  # coordinator', \
                show(worker, 'plugins.terminal-tmux.tab_label_width')
        assert 'theme = "dark"' in shared(a) and '\nwidth = 3' not in shared(a), shared(a)
        assert show(a, 'plugins.notes.theme') == 'plugins.notes.theme = "dark"  # coordinator', \
            show(a, 'plugins.notes.theme')
        assert 'width = 3' in shared(b), shared(b)
        print('PASS a shipped plugin\'s declared key reaches both workers; an installed plugin\'s '
              'declared key applies at once while undeclared keys wait for confirmation')

        # Shared `source`, `commit`, and `secret_approvals` reach plugins that refuse unknown
        # keys: pictures, which the same entry turns on, starts, and terminal-tmux keeps running.
        def status(worker):
            return subprocess.run([str(BINARY), '--config', str(worker['config']), 'notify', 'status'],
                                  env=worker['env'], capture_output=True, text=True, timeout=30).stdout
        for name, worker in workers.items():
            assert 'source = "shipped"' in shared(worker), shared(worker)
            waiting.wait(lambda: 'pictures=running' in status(worker),
                         lambda: f'{name}: pictures did not start: {status(worker)}\n'
                                 f'{(temp / f"{name}.log").read_text(errors="replace")[-3000:]}', 30)
            assert 'terminal-tmux=running' in status(worker), status(worker)
            logged = (temp / f'{name}.log').read_text(errors='replace')
            assert 'unknown field' not in logged, logged[-3000:]
        print('PASS a shared source, commit, and secret_approvals start plugins that refuse unknown keys')

        # tmux has no key `nonsense`: that one alone is left out, and said once.
        def bound(worker):
            keys = subprocess.run([*worker['tmux'], 'list-keys', '-T', 'root'], env=worker['env'],
                                  capture_output=True, text=True, timeout=30).stdout
            return {key for key in ('M-d', 'M-g') for line in keys.splitlines()
                    if key in line.split() and 'vendetta' in line}

        def logged(name):
            return (temp / f'{name}.log').read_text(errors='replace')
        refused = 'a shared setting ignored: plugins.terminal-tmux.keys.chooser does not apply here'
        for name, worker in workers.items():
            waiting.wait(lambda: bound(worker) == {'M-d'},
                         lambda: f'{name}: {bound(worker)}\n{logged(name)[-3000:]}', 30)
            after_restart = logged(name).rsplit('Plugin terminal-tmux: config changed; restarted', 1)[-1]
            assert after_restart.count(refused) == 1, logged(name)[-3000:]
        # A changed one is bound by the running plugin.
        coordinator_config.write_text(coordinator_config.read_text().replace('"alt+d"', '"alt+g"'))
        for name, worker in workers.items():
            waiting.wait(lambda: bound(worker) == {'M-g'},
                         lambda: f'{name}: {bound(worker)}\n{logged(name)[-3000:]}', 30)
            assert 'terminal-tmux=running' in status(worker), status(worker)
        print('PASS a shared key tmux does not have is left out alone, and a changed one is bound with no restart')

        # A's own value wins over the shared one, which stays in shared.toml.
        a['config'].write_text(a['config'].read_text() + '\n[auto_delete]\nafter = "1h"\n')
        waiting.wait(lambda: show(a, 'auto_delete.after') == 'auto_delete.after = "1h"  # this worker',
                     lambda: show(a, 'auto_delete.after'), 30)
        assert 'after = "3d"' in shared(a), shared(a)
        assert show(b, 'auto_delete.after').endswith('# coordinator'), show(b, 'auto_delete.after')
        print('PASS a worker\'s own config.toml overrides a shared value')

        # A key removed from coordinator.toml leaves both workers.
        before = coordinator_config.read_text()
        coordinator_config.write_text(before.replace('settings.notifications.include_title = true\n', ''))
        for name in ('a', 'b'):
            waiting.wait(lambda: 'include_title' not in shared(workers[name]),
                         lambda: f'{name} kept a removed key: {shared(workers[name])!r}', 30)
            assert show(workers[name], 'notifications.include_title').endswith('# default'), \
                show(workers[name], 'notifications.include_title')
        print('PASS a key removed from coordinator.toml leaves both workers')

        # So do B's confirmed settings.
        coordinator_config.write_text(''.join(
            line for line in coordinator_config.read_text().splitlines(True)
            if not line.startswith(('settings.harnesses.claude.', 'settings.vms.dir'))
        ))
        confirm_shared(['removed'])
        waiting.wait(lambda: '--shared-flag' not in shared(b) and 'SHARED_SWITCH' not in shared(b) and '/srv/vms-b' not in shared(b),
                     lambda: f'b kept removed confirmed settings: {shared(b)!r}', 30)
        for key in confirmed_keys:
            if key == 'vms.dir':
                assert '# default' in show(b, key) or show(b, key) == f'{key} is unset', show(b, key)
            else:
                assert show(b, key) == f'{key} is unset', show(b, key)
        print('PASS confirmed settings reach B alone, and leave it once removed, '
              'each time once the owner confirmed')

        # The coordinator down: each worker keeps its shared.toml and its values.
        kept = {name: shared(worker) for name, worker in workers.items()}
        coordinator.terminate()
        coordinator.wait(timeout=30)
        waiting.wait(lambda: not answers(), 'The coordinator still answers', 30)
        for name, worker in workers.items():
            waiting.wait(lambda: worker['control'].call('coordinator_status').get('state') == 'unreachable',
                         lambda: f'{name} did not notice the coordinator went', 30)
            assert shared(worker) == kept[name], (name, shared(worker))
            assert show(worker, 'schedules.keep_finished') == 'schedules.keep_finished = 7  # coordinator', \
                show(worker, 'schedules.keep_finished')
        print('PASS with the coordinator down each worker keeps its shared.toml')

        # Leaving without --keep-settings deletes shared.toml and drops its settings.
        left = coordinated.cli(b['env'], b['config'], 'coordinator', 'leave')
        assert left.returncode == 0, left
        assert '--keep-settings' in left.stdout, left.stdout
        waiting.wait(lambda: not b['shared'].exists(), 'B kept shared.toml after leaving', 30)
        assert show(b, 'schedules.keep_finished').endswith('# default'), show(b, 'schedules.keep_finished')

        # Leaving with --keep-settings copies the shared settings in force into config.toml first.
        kept_leave = coordinated.cli(a['env'], a['config'], 'coordinator', 'leave', '--keep-settings')
        assert kept_leave.returncode == 0, kept_leave
        waiting.wait(lambda: not a['shared'].exists(), 'A kept shared.toml after leaving', 30)
        assert show(a, 'schedules.keep_finished') == 'schedules.keep_finished = 7  # this worker', \
            show(a, 'schedules.keep_finished')
        assert show(a, 'auto_delete.after') == 'auto_delete.after = "1h"  # this worker', \
            show(a, 'auto_delete.after')
        print('PASS leaving drops shared settings by default, and --keep-settings copies those in force into config.toml')


if __name__ == '__main__':
    main()
