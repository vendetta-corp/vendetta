#!/usr/bin/env python3
"""`vendetta coordinator setup` on owned config and state, with a stand-in
`systemctl` first on PATH that logs its calls: never the user's service manager.
Checked: the config it writes (loopback listen, public_url, master_worker) runs an
owned coordinator; the unit is placed when missing, then reloaded, enabled, and
restarted; an existing config is refused without --force and replaced with it;
with no user manager it says to run the coordinator by hand and starts nothing.
Where a worker's service is enabled, agents may start on it: `agents = true`, and it says so;
a `config.toml` alone, which install.sh always writes, is no worker.
`vendetta web setup` does the same for `vendetta-web`, and says how to get it while missing."""
import contextlib
import os
import socket
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

from coordinator import BINARY, Coordinator
import owned_worker
from fixtures import waiting

ROOT = Path(__file__).resolve().parents[1]
STAND_IN = '''#!/bin/sh
echo "$*" >> {log}
case "$*" in
*show-environment*) exit {manager} ;;
*is-enabled*) test -e {enabled}; exit ;;
esac
exit 0
'''


def main():
    assert sys.platform == 'linux', 'Linux only: stand-in replaces systemctl, not macOS launchd'
    assert BINARY.is_file(), f'Build the test binary first: {BINARY}'
    with tempfile.TemporaryDirectory(prefix='vt-cs-') as temporary, \
            contextlib.ExitStack() as stack:
        temp = Path(temporary)
        fake = temp / 'bin'
        fake.mkdir()
        log = temp / 'systemctl.log'
        systemctl = fake / 'systemctl'
        # There while the worker's service is enabled.
        enabled = temp / 'worker-enabled'
        looks = ['--user show-environment', '--user is-enabled --quiet vendetta-notify.service']

        def stand_in(manager):
            systemctl.write_text(STAND_IN.format(log=log, manager=0 if manager else 1, enabled=enabled))
            systemctl.chmod(0o755)
            log.write_text('')
        env = {key: value for key, value in os.environ.items() if key not in ('TMUX', 'TMUX_PANE')}
        env.update(XDG_STATE_HOME=str(temp / 'state'), XDG_CONFIG_HOME=str(temp / 'config'),
                   PATH=f'{fake}{os.pathsep}{env["PATH"]}')
        config = temp / 'config/vendetta/coordinator.toml'
        unit = temp / 'config/systemd/user/vendetta-coordinator.service'

        def setup(*arguments):
            return subprocess.run([str(BINARY), 'coordinator', 'setup', *arguments], env=env,
                                  capture_output=True, text=True, timeout=30, stdin=subprocess.DEVNULL)

        stand_in(manager=True)
        port = waiting.free_port()
        done = setup('--listen', f'127.0.0.1:{port}', '--public-url', 'https://fleet.example.ts.net/',
                     '--master-worker', 'desk')
        assert done.returncode == 0, done
        text = config.read_text()
        assert f'listen = "127.0.0.1:{port}"' in text and 'public_url = "https://fleet.example.ts.net"' in text \
            and 'master_worker = "desk"' in text, text
        assert unit.read_text() == (ROOT / 'integrations/vendetta-coordinator.service').read_text()
        assert log.read_text().splitlines() == [
            *looks, '--user show-environment', '--user daemon-reload',
            '--user enable vendetta-coordinator.service', '--user restart vendetta-coordinator.service',
        ], log.read_text()
        said = done.stdout
        assert 'vendetta coordinator invite' in said and \
            'vendetta coordinator join https://fleet.example.ts.net CODE' in said, said
        # No worker here, so nothing about agents.
        assert 'agents' not in text and 'agents' not in said, (text, said)
        print('PASS setup writes listen, public_url, and master_worker, places the unit, and enables and restarts it')

        # The config it wrote runs a coordinator, as the unit would.
        coord_log = temp / 'coordinator.log'
        coordinator = subprocess.Popen([str(BINARY), 'coordinator', 'run'], env=owned_worker.guarded(env),
                                       stdout=open(coord_log, 'ab'), stderr=subprocess.STDOUT)
        stack.callback(lambda: (coordinator.terminate(), coordinator.wait(timeout=30)))
        assert Coordinator(env, 'setup-test').call('list_workers') == {'workers': []}
        def listening():
            with contextlib.suppress(OSError), socket.create_connection(('127.0.0.1', port), 1):
                return True
        waiting.wait(listening, 'The coordinator does not listen where setup said', 30)
        print('PASS the written config runs a coordinator on its listen address')

        # An existing config stays without --force.
        unit.write_text(unit.read_text() + '# kept\n')
        log.write_text('')
        refused = setup('--master-worker', 'other')
        assert refused.returncode != 0 and '--force' in refused.stderr, refused
        assert config.read_text() == text and log.read_text() == '', 'a refused setup changed something'
        forced = setup('--force', '--listen', f'127.0.0.1:{port}')
        assert forced.returncode == 0, forced
        replaced = config.read_text()
        assert 'master_worker' not in replaced and 'public_url' not in replaced, replaced
        assert unit.read_text().endswith('# kept\n'), 'setup replaced a placed unit'
        assert '--user restart vendetta-coordinator.service' in log.read_text(), log.read_text()
        print('PASS an existing config is refused without --force and replaced with it; a placed unit stays')

        # No user service manager: nothing started, and how to run it said.
        stand_in(manager=False)
        alone = setup('--force')
        assert alone.returncode == 0, alone
        assert 'vendetta coordinator run' in alone.stdout, alone.stdout
        assert log.read_text().splitlines() == ['--user show-environment'] * 2, log.read_text()
        print('PASS with no user service manager, setup starts nothing and says how to run it')

        # The web app's service: only with its program there.
        stand_in(manager=True)
        env['VENDETTA_INSTALL_PREFIX'] = str(temp / 'prefix')
        web = lambda: subprocess.run([str(BINARY), 'web', 'setup'], env=env, capture_output=True, text=True,
                                     timeout=30, stdin=subprocess.DEVNULL)
        missing = web()
        assert missing.returncode and 'vendetta plugin install web' in missing.stderr, missing
        assert log.read_text() == '', log.read_text()
        (temp / 'prefix/bin').mkdir(parents=True)
        (temp / 'prefix/bin/vendetta-web').write_text('')
        done = web()
        assert done.returncode == 0 and '[plugins.tailscale] web' in done.stdout, done
        assert unit.with_name('vendetta-web.service').read_text() == \
            (ROOT / 'integrations/vendetta-web.service').read_text()
        assert log.read_text().splitlines()[1:] == [
            '--user daemon-reload', '--user enable vendetta-web.service', '--user restart vendetta-web.service',
        ], log.read_text()
        # Removed again, its service no longer starts either.
        shutil.copy2(BINARY, temp / 'prefix/bin/vendetta')
        log.write_text('')
        gone = subprocess.run([str(temp / 'prefix/bin/vendetta'), 'plugin', 'remove', 'web', '--yes'],
                              env=dict(env, XDG_DATA_HOME=str(temp / 'data')), capture_output=True, text=True,
                              timeout=30, stdin=subprocess.DEVNULL)
        assert gone.returncode == 0 and not (temp / 'prefix/bin/vendetta-web').exists(), gone
        assert '--user disable --now vendetta-web.service' in log.read_text().splitlines(), log.read_text()
        print("PASS web setup places, enables, and starts the web app's unit, once its program is there; removing web disables it")

        # Installed, and its worker declined: nothing about agents.
        (temp / 'config/vendetta/config.toml').write_text('')
        log.write_text('')
        declined = setup('--force', '--listen', f'127.0.0.1:{port}')
        assert declined.returncode == 0 and log.read_text().splitlines()[:2] == looks, (declined, log.read_text())
        assert 'agents' not in config.read_text() and 'agents' not in declined.stdout, (config.read_text(), declined)
        # A worker is here already, so its agents stay allowed.
        enabled.write_text('')
        log.write_text('')
        beside = setup('--force', '--listen', f'127.0.0.1:{port}')
        assert beside.returncode == 0 and 'Remove that line to keep them off' in beside.stdout, beside
        assert 'agents = true' in config.read_text(), config.read_text()
        assert '--user restart vendetta-coordinator.service' in log.read_text(), log.read_text()
        print('PASS where a worker is already, setup lets agents start on it and says so; its config alone is none')


if __name__ == '__main__':
    sys.exit(main())
