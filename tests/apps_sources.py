#!/usr/bin/env python3
"""An added source end to end: an owned worker running the real apps plugin,
a source the test serves on loopback (http, which the plugin allows only to
loopback), and a fixture agent running `vendetta apps`.

Checks: the owner adds the source and its index is listed; an agent's use
of its app is refused before install, saying what to tell the owner; an
agent can neither install nor add a source; the owner installs through the
app page's action; the agent's use then works, reading nothing from the
source; a file served unlike its hash is refused; a changed app, files or
manifest alone, waits for the owner's review while use keeps the installed
version; removing the source drops its installs.

Usage, after cargo build --profile itest --locked: tests/apps_sources.py
"""
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
import functools
import json
import os
from pathlib import Path
import signal
import subprocess
import sys
import tempfile
import threading
from fixtures import build  # noqa: E402

sys.path.insert(0, str(Path(__file__).resolve().parent))
import owned_worker  # noqa: E402
from app_transport import LAUNCHER, wait_for  # noqa: E402

ROOT = Path(__file__).resolve().parents[1]
BINARY = build.BIN / 'vendetta'
TESTS = Path(__file__).resolve().parent

# What the agent runs to press a page's button: a ui_call from its own process.
AGENT_CALL = '''
import json, os, sys
sys.path.insert(0, sys.argv[1])
import owned_worker
control = owned_worker.Control(dict(os.environ), 'agent-call')
frame = control.receive(control.send('ui_call', json.loads(sys.argv[2])))
print(json.dumps(frame))
'''


class Served(SimpleHTTPRequestHandler):
    """Serves the source's folder, counting what it is asked for."""
    asked = []

    def do_GET(self):
        Served.asked.append(self.path)
        super().do_GET()

    def log_message(self, *args):
        pass


def main():
    assert BINARY.exists(), 'Build first: cargo build --profile itest --locked'
    apps = BINARY.parent / 'vendetta-apps'
    assert apps.is_file(), 'Build vendetta-apps beside vendetta'
    with tempfile.TemporaryDirectory(prefix='vt-src-', dir='/tmp') as temporary:
        root = Path(temporary)
        env = {key: value for key, value in os.environ.items() if not key.startswith(('TMUX', 'VENDETTA'))}
        for variable in ('XDG_STATE_HOME', 'XDG_CONFIG_HOME', 'XDG_CACHE_HOME', 'XDG_DATA_HOME', 'XDG_RUNTIME_DIR'):
            directory = root / variable.lower()
            directory.mkdir(mode=0o700)
            env[variable] = str(directory)
        tmux = root / 'tmux.sock'
        (Path(env['XDG_CONFIG_HOME']) / 'vendetta').mkdir()
        (Path(env['XDG_CONFIG_HOME']) / 'vendetta/config.toml').write_text(
            f'[plugins.host-tmux]\nsocket = "{tmux}"\n[master]\nproject = "sources-master"\n[plugins.apps]\n')
        project = root / 'sources-project'
        project.mkdir()

        # The source: one app, its index written as a publisher would.
        served = root / 'served'
        served.mkdir()
        subprocess.run([str(apps), 'cli', 'new', str(served / 'tracker')], check=True, capture_output=True)
        script = served / 'tracker/app.js'
        first = script.read_text()

        def publish():
            subprocess.run([str(apps), 'cli', 'index', str(served), '--name', 'Ana'], check=True,
                           capture_output=True)
        publish()
        server = ThreadingHTTPServer(('127.0.0.1', 0), functools.partial(Served, directory=str(served)))
        threading.Thread(target=server.serve_forever, daemon=True).start()
        url = f'http://127.0.0.1:{server.server_address[1]}/index.json'

        command = [str(BINARY), '--socket', str(tmux), 'notify']
        log = (root / 'worker.log').open('w')
        worker = subprocess.Popen(command + ['run'], env=env, stdin=subprocess.DEVNULL,
                                  stdout=log, stderr=subprocess.STDOUT)
        fixture = None
        try:
            wait_for(lambda: 'apps=running' in subprocess.run(
                command + ['status'], env=env, capture_output=True, text=True, timeout=20).stdout,
                'the apps plugin running', timeout=60)
            control = owned_worker.Control(env, 'sources-test')

            hooks = Path(env['XDG_STATE_HOME']) / 'vendetta'
            hooks.mkdir(mode=0o700, exist_ok=True)
            ready = root / 'fixture-ready'
            launcher = root / 'launcher.py'
            launcher.write_text(LAUNCHER)
            subprocess.run([sys.executable, str(launcher), str(hooks), str(ready)], cwd=project, env=env,
                           check=True, timeout=10)
            fixture = int(wait_for(lambda: ready.exists() and ready.read_text(), 'the fixture agent did not start'))
            wait_for(lambda: any(str(fixture) in a.get('conversation_key', '')
                                 for a in control.call('list_agents')['agents']), 'the fixture agent listed')
            (root / 'agent_call.py').write_text(AGENT_CALL)

            def as_agent(*argv):
                (root / 'agent-command.json').write_text(json.dumps([str(a) for a in argv]))
                result = root / 'agent-result.json'
                wait_for(result.exists, f'the agent running {argv[1:3]}')
                ran = json.loads(result.read_text())
                result.unlink()
                return ran

            def apps_as_agent(*args):
                ran = as_agent(BINARY, 'apps', '--json', *args)
                if ran['code'] != 0:
                    return {'error': ran['err'] + ran['out']}
                return {'result': json.loads(ran['out'])}

            def owner(action, args, error=False):
                return control.call('plugin_call', {'plugin': 'apps', 'action': action, 'args': args}, error=error)

            def press(page, node):
                """The owner's press of a page's button, through the worker as the apps make it."""
                control.call('ui_page', {'plugin': 'apps', 'page': page})
                return control.receive(control.send('ui_call', {'plugin': 'apps', 'page': page, 'node': node}))

            def refresh():
                # The source's row on Apps: Refresh is its first action.
                control.call('ui_page', {'plugin': 'apps', 'page': 'apps'})
                control.call('ui_call', {'plugin': 'apps', 'page': 'apps', 'node': 's:ana', 'item': 0})

            # The owner adds the source; its index is listed, its app not yet runnable.
            added = owner('source_add', {'name': 'ana', 'url': url})
            assert added['apps'] == 1, added
            sources = {s['name']: s for s in owner('source_list', {})['sources']}
            assert sources['ana']['url'] == url and sources['ana']['error'] is None, sources
            page = control.call('ui_page', {'plugin': 'apps', 'page': 'apps'})
            row = page['nodes']['a:ana/tracker']
            assert 'Not installed' in json.dumps(row['spans']), row
            print('PASS the owner adds a source on loopback; its index is listed, its app not installed')

            refused = apps_as_agent('use', 'ana/tracker')
            assert 'Ask the owner to open Apps, find ana/tracker' in refused.get('error', ''), refused
            assert 'Install' in refused['error'], refused
            assert 'Only the owner adds a source' in apps_as_agent(
                'source', 'add', 'evil', url).get('error', '')
            control.call('ui_page', {'plugin': 'apps', 'page': 'app-ana_tracker'})
            agent_press = as_agent(sys.executable, root / 'agent_call.py', TESTS,
                                   json.dumps({'plugin': 'apps', 'page': 'app-ana_tracker', 'node': 'install'}))
            frame = json.loads(agent_press['out'])
            assert 'Only the owner installs' in json.dumps(frame.get('error')), frame
            print('PASS an agent\'s use is refused before install with what to tell the owner; it cannot install or add a source')

            installed = press('app-ana_tracker', 'install')
            assert 'Installed' in json.dumps(installed.get('result')), installed
            before = len(Served.asked)
            used = apps_as_agent('use', 'ana/tracker')
            assert 'result' in used, used
            used = used['result']
            assert len(Served.asked) == before, ('use read the source', Served.asked[before:])
            html = Path(used['file']).read_text()
            assert first.strip()[:40] in html, 'the installed script is not in the page'
            checked = subprocess.run([str(BINARY), 'page', 'check', used['file']], env=env,
                                     capture_output=True, text=True, timeout=20)
            assert checked.returncode == 0, checked.stdout + checked.stderr
            print('PASS the owner installs through the page\'s action; the agent\'s use then works, reading nothing from the source')

            # The publisher changes the script: an update waits; use keeps the installed one.
            script.write_text(first + '\n// second version\n')
            publish()
            refresh()
            again = apps_as_agent('use', 'ana/tracker')['result']
            assert again['update_waits'] and 'second version' not in Path(again['file']).read_text(), again
            review = control.call('ui_page', {'plugin': 'apps', 'page': 'app-ana_tracker'})
            assert review['nodes']['install']['label'] == 'Review update', review['nodes']['install']
            # Served unlike its hash, at its listed size: refused by the hash, nothing changes.
            script.write_text(first + '\n// SECOND VERSION\n')
            tampered = press('app-ana_tracker', 'install')
            assert 'hash differs' in json.dumps(tampered.get('error')), tampered
            assert 'second version' not in Path(apps_as_agent('use', 'ana/tracker')['result']['file']).read_text()
            # Served as listed: the owner's review installs it.
            script.write_text(first + '\n// second version\n')
            assert 'Installed' in json.dumps(press('app-ana_tracker', 'install').get('result'))
            updated = apps_as_agent('use', 'ana/tracker')['result']
            assert updated['updated'] and 'second version' in Path(updated['file']).read_text(), updated
            print('PASS a changed file waits for review, one served unlike its hash is refused, and the review installs it')

            # The manifest alone changes: review again, while use keeps the installed version.
            manifest = json.loads((served / 'tracker/app.json').read_text())
            manifest['version'] = '0.2.0'
            (served / 'tracker/app.json').write_text(json.dumps(manifest))
            publish()
            refresh()
            kept = apps_as_agent('use', 'ana/tracker')['result']
            assert kept['update_waits'] and kept['version'] == '0.1.0', kept
            review = control.call('ui_page', {'plugin': 'apps', 'page': 'app-ana_tracker'})
            assert review['nodes']['install']['label'] == 'Review update', review['nodes']['install']
            print('PASS a manifest-only change asks for review again while use keeps the installed version')

            removed = owner('source_remove', {'name': 'ana'})
            assert removed['removed'], removed
            gone = apps_as_agent('use', 'ana/tracker')
            assert 'No source ana' in gone.get('error', ''), gone
            assert 'ana' not in {s['name'] for s in owner('source_list', {})['sources']}
            print('PASS removing the source drops its installs')
            control.close()
        except BaseException:
            log.flush()
            text = (root / 'worker.log').read_text()
            print('\n'.join(line for line in text.splitlines() if 'apps' in line)[-3000:])
            raise
        finally:
            server.shutdown()
            if fixture:
                try:
                    os.kill(fixture, signal.SIGTERM)
                except ProcessLookupError:
                    pass
            subprocess.run(command + ['stop'], env=env, capture_output=True, timeout=30)
            try:
                worker.wait(timeout=30)
            except subprocess.TimeoutExpired:
                worker.kill()
            log.close()
    print('apps_sources passed')


if __name__ == '__main__':
    try:
        main()
    except AssertionError as error:
        print(f'FAIL {error}', file=sys.stderr)
        sys.exit(1)
