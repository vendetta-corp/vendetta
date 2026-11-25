#!/usr/bin/env python3
"""An added source end to end: an owned worker running the real apps plugin,
a source the test serves on loopback (http, which the plugin allows only to
loopback), and a fixture agent running `vendetta apps`.

Checks, with a source of two apps: the owner adds it through Apps' Add source and its
apps run at once (use fetches and checks their files, then caches them), their tiles
show previews, and a change reaches the next use; a file served unlike its hash is
refused; an agent can neither add a source nor change its review, by the command or
the page; with review turned on, the app in use stays allowed at its version and the
other waits, its refusal telling the agent to ask the owner to press Allow; an agent
cannot press Allow; the owner's Allow lets it run; a changed app, files or manifest
alone, waits as Review update while use keeps the allowed version; review turned off
runs everything current; a source added with the ask's review switch on reviews each
app; removing a source drops what was allowed.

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
        subprocess.run([str(apps), 'cli', 'new', str(served / 'notes')], check=True, capture_output=True)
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

            def press(page, node, **extra):
                """The owner's press of a page's button, through the worker as the apps make it."""
                control.call('ui_page', {'plugin': 'apps', 'page': page})
                return control.receive(control.send('ui_call', {'plugin': 'apps', 'page': page, 'node': node,
                                                                **extra}))

            def refresh():
                # The source's row on Apps: Refresh is its first action.
                control.call('ui_page', {'plugin': 'apps', 'page': 'apps'})
                control.call('ui_call', {'plugin': 'apps', 'page': 'apps', 'node': 's:ana', 'item': 0})

            def tile(full):
                return control.call('ui_page', {'plugin': 'apps', 'page': 'apps'})['nodes'][f'a:{full}']

            # The owner adds the source through Add source, its review switch left off.
            added = press('apps', 'add-source', choice=0,
                          context={'fields': {'name': 'ana', 'url': url, 'review': 'false'}})
            assert 'Added' in json.dumps(added.get('result')), added
            sources = {s['name']: s for s in owner('source_list', {})['sources']}
            assert sources['ana']['url'] == url and sources['ana']['error'] is None, sources
            assert sources['ana']['apps'] == 2 and sources['ana']['review'] is False, sources
            wait_for(lambda: 'media' in tile('ana/tracker'), 'the tracker\'s tile showing its preview')
            assert 'Waiting for you' not in json.dumps(tile('ana/notes')), tile('ana/notes')
            listed = {a['app'] for a in apps_as_agent('list')['result']['apps']}
            assert {'ana/tracker', 'ana/notes'} <= listed, listed
            used = apps_as_agent('use', 'ana/tracker')
            assert 'result' in used, used
            used = used['result']
            html = Path(used['file']).read_text()
            assert first.strip()[:40] in html, 'the served script is not in the page'
            checked = subprocess.run([str(BINARY), 'page', 'check', used['file']], env=env,
                                     capture_output=True, text=True, timeout=20)
            assert checked.returncode == 0, checked.stdout + checked.stderr
            print('PASS the owner adds a source; its apps run at once and their tiles show previews')

            assert 'Only the owner adds a source' in apps_as_agent(
                'source', 'add', 'evil', url).get('error', '')
            assert 'Only the owner changes a source\'s review' in apps_as_agent(
                'source', 'review', 'ana', 'on').get('error', '')
            control.call('ui_page', {'plugin': 'apps', 'page': 'apps'})
            agent_press = as_agent(sys.executable, root / 'agent_call.py', TESTS, json.dumps(
                {'plugin': 'apps', 'page': 'apps', 'node': 's:ana', 'item': 1, 'choice': 0}))
            frame = json.loads(agent_press['out'])
            assert 'Only the owner changes' in json.dumps(frame.get('error')), frame
            assert owner('source_list', {})['sources'][-1]['review'] is False
            print('PASS an agent can neither add a source nor change its review, by command or page')

            # The publisher changes the script: the next use takes it.
            script.write_text(first + '\n// second version\n')
            publish()
            refresh()
            again = apps_as_agent('use', 'ana/tracker')['result']
            assert again['updated'] and not again['update_waits'], again
            assert 'second version' in Path(again['file']).read_text()
            asked = len(Served.asked)
            apps_as_agent('use', 'ana/tracker')
            assert len(Served.asked) == asked, ('use fetched cached files again', Served.asked[asked:])
            # Served unlike its hash, at its listed size: refused, the page kept. Served so
            # before the plugin reads the index, so no preview fetches the listed file first.
            script.write_text(first + '\n// third version\n')
            publish()
            script.write_text(first + '\n// THIRD VERSION\n')
            refresh()
            tampered = apps_as_agent('use', 'ana/tracker')
            assert 'hash differs' in tampered.get('error', ''), tampered
            assert 'second version' in Path(again['file']).read_text()
            script.write_text(first + '\n// third version\n')
            third = apps_as_agent('use', 'ana/tracker')['result']
            assert 'third version' in Path(third['file']).read_text(), third
            print('PASS a change reaches the next use, files cached by hash; one served unlike its hash is refused')

            # Review on: the app in use stays allowed at its version; the other waits.
            on = press('apps', 's:ana', item=1, choice=0)
            assert 'waits for your Allow' in json.dumps(on.get('result')), on
            assert {s['name']: s for s in owner('source_list', {})['sources']}['ana']['review'] is True
            kept = apps_as_agent('use', 'ana/tracker')['result']
            assert not kept['update_waits'] and 'third version' in Path(kept['file']).read_text(), kept
            refused = apps_as_agent('use', 'ana/notes')
            assert 'Ask the owner to open Apps, find ana/notes' in refused.get('error', ''), refused
            assert 'press Allow' in refused['error'], refused
            assert 'ana/notes' not in {a['app'] for a in apps_as_agent('list')['result']['apps']}
            assert 'Waiting for you' in json.dumps(tile('ana/notes')), tile('ana/notes')
            assert 'media' not in tile('ana/notes'), tile('ana/notes')
            page = control.call('ui_page', {'plugin': 'apps', 'page': 'app-ana_notes'})
            assert page['nodes']['allow']['label'] == 'Allow', page['nodes']['allow']
            agent_press = as_agent(sys.executable, root / 'agent_call.py', TESTS,
                                   json.dumps({'plugin': 'apps', 'page': 'app-ana_notes', 'node': 'allow'}))
            frame = json.loads(agent_press['out'])
            assert 'Only the owner allows' in json.dumps(frame.get('error')), frame
            allowed = press('app-ana_notes', 'allow')
            assert 'Allowed' in json.dumps(allowed.get('result')), allowed
            assert 'result' in apps_as_agent('use', 'ana/notes')
            print('PASS review on keeps the app in use allowed; the other waits for the owner\'s Allow, which an agent cannot press')

            # The publisher changes the script: an update waits; use keeps the allowed one.
            script.write_text(first + '\n// fourth version\n')
            publish()
            refresh()
            again = apps_as_agent('use', 'ana/tracker')['result']
            assert again['update_waits'] and 'fourth version' not in Path(again['file']).read_text(), again
            review = control.call('ui_page', {'plugin': 'apps', 'page': 'app-ana_tracker'})
            assert review['nodes']['allow']['label'] == 'Review update', review['nodes']['allow']
            script.write_text(first + '\n// FOURTH VERSION\n')
            tampered = press('app-ana_tracker', 'allow')
            assert 'hash differs' in json.dumps(tampered.get('error')), tampered
            assert 'fourth version' not in Path(apps_as_agent('use', 'ana/tracker')['result']['file']).read_text()
            script.write_text(first + '\n// fourth version\n')
            assert 'Allowed' in json.dumps(press('app-ana_tracker', 'allow').get('result'))
            updated = apps_as_agent('use', 'ana/tracker')['result']
            assert updated['updated'] and 'fourth version' in Path(updated['file']).read_text(), updated
            print('PASS a changed file waits as Review update, one served unlike its hash is refused, and Allow takes it')

            # The manifest alone changes: review again, while use keeps the allowed version.
            manifest = json.loads((served / 'tracker/app.json').read_text())
            manifest['version'] = '0.2.0'
            (served / 'tracker/app.json').write_text(json.dumps(manifest))
            publish()
            refresh()
            kept = apps_as_agent('use', 'ana/tracker')['result']
            assert kept['update_waits'] and kept['version'] == '0.1.0', kept
            review = control.call('ui_page', {'plugin': 'apps', 'page': 'app-ana_tracker'})
            assert review['nodes']['allow']['label'] == 'Review update', review['nodes']['allow']
            print('PASS a manifest-only change asks for review again while use keeps the allowed version')

            # Review off: everything current runs at once.
            off = owner('source_review', {'name': 'ana', 'review': False})
            assert off['review'] is False, off
            current = apps_as_agent('use', 'ana/tracker')['result']
            assert current['version'] == '0.2.0' and not current['update_waits'], current
            assert 'Waiting for you' not in json.dumps(tile('ana/notes'))
            print('PASS review off runs every app at its current version')

            # A source added with the ask's review switch on reviews each app.
            added = press('apps', 'add-source', choice=0,
                          context={'fields': {'name': 'bo', 'url': url, 'review': 'true'}})
            assert 'Added' in json.dumps(added.get('result')), added
            assert {s['name']: s for s in owner('source_list', {})['sources']}['bo']['review'] is True
            assert 'press Allow' in apps_as_agent('use', 'bo/tracker').get('error', '')
            assert 'Waiting for you' in json.dumps(tile('bo/tracker'))
            listing = subprocess.run([str(BINARY), 'apps', 'source', 'list'], env=env, capture_output=True,
                                     text=True, timeout=20)
            assert 'reviews each app' in listing.stdout, listing.stdout + listing.stderr
            owner('source_remove', {'name': 'bo'})
            print('PASS Add source\'s review switch adds a reviewed source; source list shows it')

            removed = owner('source_remove', {'name': 'ana'})
            assert removed['removed'], removed
            gone = apps_as_agent('use', 'ana/tracker')
            assert 'No source ana' in gone.get('error', ''), gone
            assert 'ana' not in {s['name'] for s in owner('source_list', {})['sources']}
            print('PASS removing the source drops it')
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
