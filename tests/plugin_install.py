#!/usr/bin/env python3
"""Plugins installed from a Git repository, end to end on owned folders: the
example plugin (examples/plugins/alert-log, the same script as docs/plugin-authoring.md)
in a local repository's subfolder.

Checks: install is refused without a terminal or --yes; --yes installs it off,
its command in its own folder, its record naming the commit; search reads the
index; once turned on, an owned worker runs it and it logs an alert to the
owner's path; a new commit is updated from Settings' Plugins page, which shows
what is new among what it asks for, keeps the owner's settings and keeps it
on, and removes the old folder; Remove on the page drops its table and
folder, and the worker stops it.

Usage, after cargo build --profile itest --locked: tests/plugin_install.py
"""
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import tomllib

sys.path.insert(0, str(Path(__file__).resolve().parent))
from fixtures import build, waiting  # noqa: E402
import owned_worker  # noqa: E402

ROOT = Path(__file__).resolve().parents[1]
BINARY = build.BIN / 'vendetta'
EXAMPLE = ROOT / 'examples/plugins/alert-log'


def wait_for(predicate, description, timeout=30):
    return waiting.wait(predicate, description, timeout, every=.1)


def git(folder, *args):
    subprocess.run(['git', '-C', str(folder), *args], check=True, capture_output=True,
                   env={**os.environ, 'GIT_AUTHOR_NAME': 't', 'GIT_AUTHOR_EMAIL': 't@t',
                        'GIT_COMMITTER_NAME': 't', 'GIT_COMMITTER_EMAIL': 't@t'})


def main():
    assert BINARY.exists(), 'Build first: cargo build --profile itest --locked'
    # The docs' example and the published one are the same script.
    docs = (ROOT / 'docs/plugin-authoring.md').read_text()
    script = (EXAMPLE / 'alert-log.py').read_text()
    assert f'```python\n{script}```' in docs, 'examples/plugins/alert-log/alert-log.py differs from docs/plugin-authoring.md'

    with tempfile.TemporaryDirectory(prefix='vt-plugin-', dir='/tmp') as temporary:
        root = Path(temporary)
        env = {key: value for key, value in os.environ.items() if not key.startswith(('TMUX', 'VENDETTA'))}
        for variable in ('XDG_STATE_HOME', 'XDG_CONFIG_HOME', 'XDG_CACHE_HOME', 'XDG_DATA_HOME', 'XDG_RUNTIME_DIR'):
            directory = root / variable.lower()
            directory.mkdir(mode=0o700)
            env[variable] = str(directory)
        config = Path(env['XDG_CONFIG_HOME']) / 'vendetta/config.toml'
        config.parent.mkdir()
        config.write_text('# the owner\'s\n[master]\n')
        data = Path(env['XDG_DATA_HOME']) / 'vendetta/plugins'

        # A repository holding the plugin in a subfolder.
        repo = root / 'repo'
        shutil.copytree(EXAMPLE, repo / 'plugins/alert-log')
        git(repo, 'init', '-q', '-b', 'main')
        git(repo, 'add', '.')
        git(repo, 'commit', '-q', '-m', 'first')
        source = f'{repo}//plugins/alert-log'
        index = root / 'index.json'
        index.write_text(json.dumps({'plugins': [
            {'name': 'alert-log', 'description': 'Logs alerts', 'source': source, 'tags': ['alerts']},
            {'name': 'other', 'description': 'Another', 'source': 'me/other'}]}))
        env['VENDETTA_PLUGIN_INDEX'] = str(index)

        def vendetta(*args, check=True):
            ran = subprocess.run([str(BINARY), '--config', str(config), *args], env=env, capture_output=True,
                                 text=True, stdin=subprocess.DEVNULL, timeout=120)
            assert not check or ran.returncode == 0, (args, ran.stdout, ran.stderr)
            return ran

        def table():
            return tomllib.loads(config.read_text()).get('plugins', {}).get('alert-log')

        refused = vendetta('plugin', 'install', source, check=False)
        assert refused.returncode != 0 and '--yes' in refused.stderr, refused.stderr
        assert table() is None and not (data / 'alert-log').exists()

        installed = vendetta('plugin', 'install', source, '--yes')
        assert 'Runs `python3 ./alert-log.py` as you' in installed.stderr, installed.stderr
        first = json.loads(vendetta('plugin', 'list', '--json').stdout)
        assert [entry['name'] for entry in first] == ['alert-log'] and first[0]['enabled'] is False, first
        commit = first[0]['commit']
        checkout = data / 'alert-log' / commit[:12]
        settings = table()
        assert settings['enabled'] is False, settings
        assert settings['command'] == ['python3', str(checkout / 'plugins/alert-log/alert-log.py')], settings
        assert settings['path'] == '~/vendetta-alerts.log', settings
        assert config.read_text().startswith('# the owner\'s\n[master]\n'), config.read_text()

        found = vendetta('plugin', 'search', 'alerts').stdout
        assert 'alert-log (installed)' in found and 'other' not in found, found

        # Vendetta's own: with no checkout recorded by install.sh, the rerun that adds it.
        own = vendetta('plugin', 'install', 'discord', '--yes', check=False)
        assert own.returncode != 0 and 'bash install.sh --plugins discord' in own.stderr, own.stderr
        # A group that needs another names both.
        own = vendetta('plugin', 'install', 'voice-calls', '--yes', check=False)
        assert 'bash install.sh --plugins app,voice-calls' in own.stderr, own.stderr

        # Removing one: a copy of the binary beside stand-ins for the plugins'.
        bin_dir = root / 'bin'
        bin_dir.mkdir()
        shutil.copy2(BINARY, bin_dir / 'vendetta')
        for name in ('vendetta-dictation', 'vendetta-shortcuts', 'vendetta-speech', 'vendetta-app',
                     'vendetta-voice-elevenlabs', 'vendetta-voice-brain'):
            (bin_dir / name).write_text('')
        web = Path(env['XDG_DATA_HOME']) / 'vendetta/web'
        web.mkdir(parents=True)

        def remove(name, check=True):
            ran = subprocess.run([str(bin_dir / 'vendetta'), '--config', str(config), 'plugin', 'remove', name, '--yes'],
                                 env=env, capture_output=True, text=True, stdin=subprocess.DEVNULL, timeout=60)
            assert not check or ran.returncode == 0, (name, ran.stdout, ran.stderr)
            return ran

        # What it needs stays.
        remove('dictation')
        assert not (bin_dir / 'vendetta-dictation').exists() and not (bin_dir / 'vendetta-shortcuts').exists()
        assert (bin_dir / 'vendetta-speech').exists()
        # One an installed group needs is refused, naming both.
        refused = remove('app', check=False)
        assert refused.returncode != 0 and 'voice-calls needs app' in refused.stderr, refused.stderr
        assert (bin_dir / 'vendetta-app').exists() and web.exists()
        remove('voice-calls')
        # Its data folder goes with it.
        remove('app')
        assert not (bin_dir / 'vendetta-app').exists() and not web.exists()
        refused = remove('core', check=False)
        assert refused.returncode != 0 and 'The core stays' in refused.stderr, refused.stderr

        # The owner's own setting, then on.
        log_file = root / 'alerts.log'
        config.write_text(config.read_text().replace('"~/vendetta-alerts.log"', json.dumps(str(log_file))))
        vendetta('plugin', 'enable', 'alert-log')
        assert table()['enabled'] is True

        socket = root / 'no-tmux.sock'
        notify = [str(BINARY), '--socket', str(socket), '--config', str(config), 'notify']

        def status():
            return subprocess.run([*notify, 'status'], env=env, capture_output=True, text=True, timeout=20).stdout

        with owned_worker.worker(BINARY, socket, config, env, root / 'worker.log'):
            wait_for(lambda: 'alert-log=running' in status(), 'the installed plugin running')
            subprocess.run([*notify, 'test'], env=env, check=True, capture_output=True, timeout=30)
            wait_for(lambda: log_file.exists() and 'test' in log_file.read_text().lower(), 'the alert logged')

            control = owned_worker.Control(env, 'plugin-install-test')

            def page():
                return control.call('ui_page', {'plugin': 'vendetta', 'page': 'plugins'})

            def press(node, item=None, choice=None, fields=None):
                params = {'plugin': 'vendetta', 'page': 'plugins', 'node': node}
                if item is not None:
                    params['item'] = item
                if choice is not None:
                    params['choice'] = choice
                if fields is not None:
                    params['context'] = {'fields': fields}
                return control.call('ui_call', params)

            def nodes():
                try:
                    return page()['nodes']
                except AssertionError:
                    return {}
            wait_for(lambda: 'installed:alert-log' in nodes(), 'the Plugins page')
            wait_for(lambda: 'index:other' in nodes(), 'the index on the page')
            shown = nodes()
            assert shown['installed:alert-log']['value'] is True, shown['installed:alert-log']
            # Vendetta's own groups, each with its state (the build's folder holds every binary).
            assert shown['own']['title'] == "Vendetta's own", shown['own']
            assert shown['own:discord']['status'] == 'Installed', shown['own:discord']
            assert shown['index:alert-log']['status'] == 'Installed', shown['index:alert-log']

            # A new commit, asking for more.
            manifest = repo / 'plugins/alert-log/vendetta-plugin.toml'
            manifest.write_text(manifest.read_text().replace('version = "0.1.0"', 'version = "0.2.0"')
                                .replace('[config]', 'services = ["alert-log"]\n\n[config]'))
            git(repo, 'commit', '-q', '-am', 'second')
            press('installed:alert-log', item=0)

            def ready():
                return next((key for key, node in nodes().items()
                             if key.startswith('job:') and node.get('status') == 'Waiting for you'), None)
            job = wait_for(ready, 'the update to confirm')
            asks = nodes()[job]['actions'][0]['ask']['text']
            assert 'New: Serves: alert-log' in asks, asks
            press(job, item=0, choice=0)

            def updated():
                listed = json.loads(vendetta('plugin', 'list', '--json').stdout)
                return listed[0]['commit'] != commit and listed[0]
            second = wait_for(updated, 'the update installed', timeout=60)
            assert second['version'] == '0.2.0', second
            assert not checkout.exists(), 'the old folder stays'
            settings = table()
            assert settings['enabled'] is True and settings['path'] == str(log_file), settings
            assert str(data / 'alert-log' / second['commit'][:12]) in settings['command'][1], settings
            wait_for(lambda: not any(key.startswith('job:') for key in nodes()), 'the job done')
            wait_for(lambda: 'alert-log=running' in status(), 'the updated plugin running')

            # Remove, from the page.
            press('installed:alert-log', item=1, choice=0)
            assert table() is None and not (data / 'alert-log').exists()
            assert config.read_text() == '# the owner\'s\n[master]\n', config.read_text()
            wait_for(lambda: 'alert-log' not in status(), 'the plugin stopped')
            control.close()
    print('plugin install: ok')


if __name__ == '__main__':
    main()
