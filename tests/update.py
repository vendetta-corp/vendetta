#!/usr/bin/env python3
"""Releases and updates on owned installs (VENDETTA_INSTALL_PREFIX): a publisher's install
packed as a signed release, an owned worker and scheduler updated to it and restarted
healthy, releases with an untrusted publisher, a broken signature, or a changed archive
refused untouched, and one whose worker never becomes healthy rolled back."""
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

import owned_worker
from fixtures import build, waiting

BINARY = build.BIN / 'vendetta'

BROKEN = '''#!/bin/sh
# Answers --version and starts nothing: the install never becomes healthy.
case "$*" in
  *describe*) echo '{"version":"0.0.0","build":"broken"}' ;;
esac
exit 0
'''


def harness(marker, text):
    return f'#!/bin/sh\n[ "$1" = install ] && echo {text} >> {marker}\nexit 0\n'


def install(prefix, vendetta, app, harness_script=None):
    (prefix / 'bin').mkdir(parents=True)
    target = prefix / 'bin/vendetta'
    if isinstance(vendetta, Path):
        shutil.copy2(vendetta, target)
    else:
        target.write_text(vendetta)
        target.chmod(0o755)
    if harness_script:
        (prefix / 'bin/vendetta-harness-claude').write_text(harness_script)
        (prefix / 'bin/vendetta-harness-claude').chmod(0o755)
    (prefix / 'share/vendetta/marketplace/vendetta/gym/pages').mkdir(parents=True)
    (prefix / 'share/vendetta/marketplace/vendetta/gym/app.json').write_text(app)
    (prefix / 'share/vendetta/marketplace/vendetta/gym/pages/app.js').write_text(f'// {app}\n')


def run(env, *arguments, check=True, timeout=120, binary=None):
    binary = binary or Path(env['VENDETTA_INSTALL_PREFIX']) / 'bin/vendetta'
    result = subprocess.run([str(binary), *arguments],
                            env=env, capture_output=True, text=True, timeout=timeout)
    if check and result.returncode != 0:
        raise AssertionError(f'vendetta {" ".join(arguments)} failed:\n{result.stdout}\n{result.stderr}')
    return result


def digest(path):
    return hashlib.sha256(Path(path).read_bytes()).hexdigest()


def worker_pid(env):
    status = Path(env['XDG_STATE_HOME']) / 'vendetta/notifications/status.json'
    try:
        state = json.loads(status.read_text())
    except (OSError, ValueError):
        return None
    return state['pid'] if state.get('ready') else None


def scheduler_pid(env, live):
    status = json.loads(run(env, '--socket', live['socket'], 'schedule', 'status').stdout)
    return status['worker']['pid'] if status['running'] else None


def main():
    assert BINARY.is_file(), f'Build the test binary first: {BINARY}'
    base = {key: value for key, value in os.environ.items() if key not in ('TMUX', 'TMUX_PANE')}
    with tempfile.TemporaryDirectory(prefix='vt-u-') as temporary:
        temp = Path(temporary)
        releases = temp / 'releases'
        marker = temp / 'harness-installs'

        # The publisher: its own install and state, so its own identity key.
        publisher = {**base, 'XDG_STATE_HOME': str(temp / 'publisher/state'),
                     'XDG_CONFIG_HOME': str(temp / 'publisher/config'),
                     'VENDETTA_INSTALL_PREFIX': str(temp / 'publisher/prefix')}
        install(temp / 'publisher/prefix', BINARY, 'v2', harness(marker, 'v2'))
        key = run(publisher, 'release', 'key').stdout.strip()
        assert key == run(publisher, 'release', 'key').stdout.strip(), 'the key changed'
        good = Path(run(publisher, 'release', 'publish', '--to', str(releases),
                        '--revision', 'test-good').stdout.strip())
        assert good.name.startswith('test-good-') and (good / 'release.json').is_file(), good
        manifest = json.loads((good / 'release.json').read_text())['manifest']
        paths = sorted(file['path'] for file in manifest['files'])
        assert paths == ['bin/vendetta', 'bin/vendetta-harness-claude',
                         'share/vendetta/marketplace/vendetta/gym/app.json',
                         'share/vendetta/marketplace/vendetta/gym/pages/app.js'], paths
        assert manifest['publisher'] == key and manifest['revision'] == 'test-good', manifest
        assert run(publisher, 'release', 'publish', '--to', str(releases), '--revision', 'test-good',
                   check=False).returncode != 0, 'a release was published twice'
        print('PASS publish packs the install\'s units, signed with its identity key')

        # The live install, its worker and scheduler started from it.
        live_prefix = temp / 'live/prefix'
        install(live_prefix, BINARY, 'v1', harness(marker, 'v1'))
        live = {**base, 'XDG_STATE_HOME': str(temp / 'live/state'),
                'XDG_CONFIG_HOME': str(temp / 'live/config'),
                'VENDETTA_INSTALL_PREFIX': str(live_prefix),
                'VENDETTA_TEST_UPDATE_HEALTH_MS': '4000'}
        owned_worker.own_data(live)
        live['socket'] = str(temp / 'tmux.sock')
        config = temp / 'live/config.toml'
        untrusted = temp / 'live/untrusted.toml'
        table = f'icons = "text"\n[plugins.terminal-tmux]\nsocket = {live["socket"]!r}\n'
        untrusted.write_text(table)
        config.write_text(table + f'[updates]\nrelease_keys = [{json.dumps(key)}]\n')
        env = {key: value for key, value in live.items() if key != 'socket'}
        run(env, '--socket', live['socket'], '--config', str(config), 'notify', 'start')
        try:
            run(env, '--socket', live['socket'], '--config', str(config), 'schedule', 'start')
            first_worker = worker_pid(env)
            first_scheduler = scheduler_pid(env, live)
            assert first_worker and first_scheduler, (first_worker, first_scheduler)
            app = live_prefix / 'share/vendetta/marketplace/vendetta/gym/app.json'

            def refused(release, config, why):
                result = run(env, '--config', str(config), 'update', 'apply', str(release), check=False)
                assert result.returncode != 0 and 'release_refused' in result.stderr \
                    and why in result.stderr, result.stderr
                assert app.read_text() == 'v1' and digest(live_prefix / 'bin/vendetta') == digest(BINARY)
                assert worker_pid(env) == first_worker, 'a refused release restarted the worker'

            refused(good, untrusted, 'release_keys')
            signed = temp / 'signed'
            shutil.copytree(good, signed)
            changed = json.loads((signed / 'release.json').read_text())
            changed['manifest']['files'][0]['sha256'] = '0' * 64
            (signed / 'release.json').write_text(json.dumps(changed))
            refused(signed, config, 'signature')
            archive = temp / 'archive'
            shutil.copytree(good, archive)
            with open(archive / 'files.tar.gz', 'ab') as extra:
                extra.write(b'\0')
            refused(archive, config, 'digest')
            print('PASS an untrusted publisher, a broken signature, and a changed archive are refused untouched')

            result = run(env, '--config', str(config), 'update', 'apply', str(good), check=False)
            assert result.returncode == 0, result.stdout + result.stderr
            assert app.read_text() == 'v2', app.read_text()
            assert (live_prefix / 'share/vendetta/marketplace/vendetta/gym/pages/app.js').read_text() == '// v2\n'
            assert marker.read_text().split() == ['v2'], marker.read_text()
            assert (live_prefix / 'lib/vendetta/releases/current').read_text().strip() == 'test-good'
            assert (live_prefix / 'bin/vt').is_symlink()
            second_worker = worker_pid(env)
            second_scheduler = scheduler_pid(env, live)
            assert second_worker and second_worker != first_worker, (first_worker, second_worker)
            assert second_scheduler and second_scheduler != first_scheduler
            # The restarted worker keeps the flags it was started with.
            words = Path(f'/proc/{second_worker}/cmdline').read_bytes().split(b'\0')
            assert [b'--socket', str(live['socket']).encode()] in [words[i:i + 2] for i in range(len(words))], words
            assert [b'--config', str(config).encode()] in [words[i:i + 2] for i in range(len(words))], words
            control = owned_worker.Control(env)
            control.call('list_agents')
            print('PASS apply places the release, runs harness installs, and restarts both workers healthy')

            # The sandboxes follow in the worker's own job, recorded with the apply.
            last = json.loads((live_prefix / 'lib/vendetta/releases/last.json').read_text())
            sandboxes = last.get('sandboxes') or {}
            assert last['state'] == 'applied' and sandboxes.get('state') == 'started' and sandboxes.get('job'), last
            assert 'sandbox update-all --wait' in result.stdout, result.stdout

            def job():
                return next((job for job in owned_worker.Control(env).call('jobs')['jobs']
                             if job['id'] == sandboxes['job']), None)
            ended = waiting.wait(lambda: (lambda found: found if found and found['state'] != 'running'
                                          else None)(job()), 'The sandboxes\' job did not end', 60)
            assert ended['state'] == 'done' and ended['kind'] == 'sandboxes_update', ended
            print('PASS once healthy, the update starts the worker\'s sandboxes job and records it')

            broken = temp / 'broken/prefix'
            install(broken, BROKEN, 'v3')
            # A real vendetta packs the broken install.
            bad = Path(run({**publisher, 'VENDETTA_INSTALL_PREFIX': str(broken)}, 'release', 'publish',
                           '--to', str(releases), '--revision', 'test-bad',
                           binary=BINARY).stdout.strip())
            assert bad.name.startswith('test-bad-'), bad
            result = run(env, '--config', str(config), 'update', 'apply', str(bad), check=False)
            assert result.returncode != 0 and 'update_failed' in result.stderr \
                and 'previous install is back' in result.stderr, result.stderr
            assert digest(live_prefix / 'bin/vendetta') == digest(BINARY), 'the broken vendetta stayed'
            assert app.read_text() == 'v2', app.read_text()
            assert (live_prefix / 'lib/vendetta/releases/current').read_text().strip() == 'test-good'
            last = json.loads((live_prefix / 'lib/vendetta/releases/last.json').read_text())
            assert last['revision'] == 'test-bad' and last['state'] == 'rolled_back', last
            third = waiting.wait(lambda: worker_pid(env), 'the worker did not come back', 30, every=.1)
            assert third not in (first_worker, second_worker), third
            assert scheduler_pid(env, live), 'the scheduler did not come back'
            owned_worker.Control(env).call('list_agents')
            print('PASS a release that never becomes healthy is rolled back, its workers running again')
        finally:
            run(env, '--socket', live['socket'], 'schedule', 'stop', check=False)
            run(env, 'notify', 'stop', check=False)


if __name__ == '__main__':
    sys.exit(main())
