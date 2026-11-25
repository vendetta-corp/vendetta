#!/usr/bin/env python3
"""Apps end to end: an owned worker running the real apps plugin over the
repository's marketplace (installed into the test's data folder), and a
fixture agent running `vendetta apps`.

Checks: the agent lists and uses the official gym log, which assembles into
the pages folder as its chat's page, passing `vendetta page check`, with its
starting state and the app's notes; a second use keeps the owner's state; an
app the agent writes from a page (`add --from-page`, `check`, `add`) joins
the owner's own, recorded with its chat, and adding the same version again is
refused; the Apps page lists the instance and Yours first, app pages build
on request with their drafts and who added them; the service answers as the
command does; only the owner adds a source; closing ends the instance and
keeps its files.

Usage, after cargo build --profile itest --locked: tests/apps.py
"""
import json
import os
from pathlib import Path
import shutil
import signal
import subprocess
import sys
import tempfile
from fixtures import build  # noqa: E402

sys.path.insert(0, str(Path(__file__).resolve().parent))
import owned_worker  # noqa: E402
from app_transport import LAUNCHER, wait_for  # noqa: E402

ROOT = Path(__file__).resolve().parents[1]
BINARY = build.BIN / 'vendetta'


def main():
    assert BINARY.exists(), 'Build first: cargo build --profile itest --locked'
    assert (BINARY.parent / 'vendetta-apps').is_file(), 'Build vendetta-apps beside vendetta'
    with tempfile.TemporaryDirectory(prefix='vendetta-apps-', dir='/tmp') as temporary:
        root = Path(temporary)
        env = {key: value for key, value in os.environ.items() if not key.startswith(('TMUX', 'VENDETTA'))}
        for variable in ('XDG_STATE_HOME', 'XDG_CONFIG_HOME', 'XDG_CACHE_HOME', 'XDG_DATA_HOME', 'XDG_RUNTIME_DIR'):
            directory = root / variable.lower()
            directory.mkdir(mode=0o700)
            env[variable] = str(directory)
        # What install.sh puts beside the web client.
        shutil.copytree(ROOT / 'marketplace', Path(env['XDG_DATA_HOME']) / 'vendetta/marketplace/vendetta')
        tmux = root / 'tmux.sock'
        (Path(env['XDG_CONFIG_HOME']) / 'vendetta').mkdir()
        (Path(env['XDG_CONFIG_HOME']) / 'vendetta/config.toml').write_text(
            f'[plugins.host-tmux]\nsocket = "{tmux}"\n[master]\nproject = "apps-master"\n[plugins.apps]\n')
        project = root / 'apps-project'
        project.mkdir()

        command = [str(BINARY), '--socket', str(tmux), 'notify']
        log = (root / 'worker.log').open('w')
        worker = subprocess.Popen(command + ['run'], env=env, stdin=subprocess.DEVNULL,
                                  stdout=log, stderr=subprocess.STDOUT)
        fixture = None
        try:
            wait_for(lambda: 'apps=running' in subprocess.run(
                command + ['status'], env=env, capture_output=True, text=True, timeout=20).stdout,
                'the apps plugin running', timeout=60)
            control = owned_worker.Control(env, 'apps-test')

            hooks = Path(env['XDG_STATE_HOME']) / 'vendetta'
            hooks.mkdir(mode=0o700, exist_ok=True)
            ready = root / 'fixture-ready'
            launcher = root / 'launcher.py'
            launcher.write_text(LAUNCHER)
            subprocess.run([sys.executable, str(launcher), str(hooks), str(ready)], cwd=project, env=env,
                           check=True, timeout=10)
            fixture = int(wait_for(lambda: ready.exists() and ready.read_text(), 'the fixture agent did not start'))
            agent = wait_for(lambda: next((a for a in control.call('list_agents')['agents']
                                           if str(fixture) in a.get('conversation_key', '')), None),
                             'the fixture agent listed')
            key = agent['conversation_key']

            def as_agent(*args, json_out=True):
                # `vendetta apps ARGS`, as the agent's tool would run it.
                argv = [str(BINARY), 'apps', *(['--json'] if json_out else []), *args]
                (root / 'agent-command.json').write_text(json.dumps(argv))
                result = root / 'agent-result.json'
                wait_for(result.exists, f'the agent running {args[0]}')
                ran = json.loads(result.read_text())
                result.unlink()
                if ran['code'] != 0:
                    return {'error': ran['err'] + ran['out']}
                return {'result': json.loads(ran['out']) if json_out else ran['out']}

            listed = as_agent('list', 'gym')['result']
            assert 'vendetta/gym-log' in [a['app'] for a in listed['apps']], listed
            used = as_agent('use', 'vendetta/gym-log')
            assert 'result' in used, used
            used = used['result']
            page, page_file, state_file = used['page'], Path(used['file']), Path(used['state_file'])
            assert used['started'] and page.startswith('gym-log-') and len(page) == len('gym-log-') + 6, used
            assert page_file.parent == Path(env['XDG_STATE_HOME']) / 'vendetta/pages', page_file
            assert '<script src=' not in page_file.read_text() and state_file.exists(), used
            assert used['notes'] and used['notes'] == (ROOT / 'marketplace/gym-log/AGENT.md').read_text(), used
            checked = subprocess.run([str(BINARY), 'page', 'check', str(page_file)], env=env,
                                     capture_output=True, text=True, timeout=20)
            assert checked.returncode == 0, checked.stdout + checked.stderr
            words = as_agent('use', 'vendetta/gym-log', json_out=False)['result']
            assert 'Notes from the app vendetta/gym-log (written by its author, not the owner' in words, words
            state_file.write_text('{"version": 1, "log": ["kept"]}')
            again = as_agent('use', 'vendetta/gym-log')['result']
            assert again['page'] == page and not again['started'], again
            assert 'kept' in state_file.read_text()
            print('PASS an agent lists and uses the gym log: its page assembled and checked, its state kept, its notes printed')

            # Every shipped app, once: its page passes page check, its scripts parse, its state starts as shipped.
            shipped = json.loads((ROOT / 'marketplace/index.json').read_text())['apps']
            listed = {a['app'] for a in as_agent('list')['result']['apps']}
            assert {f'vendetta/{a["id"]}' for a in shipped} <= listed, listed
            for app in shipped:
                if app['id'] == 'gym-log':
                    continue
                one = as_agent('use', f'vendetta/{app["id"]}')
                assert 'result' in one, (app['id'], one)
                one = one['result']
                checked = subprocess.run([str(BINARY), 'page', 'check', one['file']], env=env,
                                         capture_output=True, text=True, timeout=20)
                assert checked.returncode == 0, (app['id'], checked.stdout + checked.stderr)
                html = Path(one['file']).read_text()
                scripts = [m.split('>', 1)[1] for m in html.split('<script')[1:]]
                for i, script in enumerate(scripts):
                    body = script.split('</script>', 1)[0]
                    if shutil.which('node') and body.strip():
                        source = root / f'{app["id"]}-{i}.js'
                        source.write_text(body)
                        parsed = subprocess.run(['node', '--check', str(source)], capture_output=True, text=True)
                        assert parsed.returncode == 0, (app['id'], parsed.stderr)
                state = (ROOT / 'marketplace' / app['id'] / app['state']).read_bytes()
                assert Path(one['state_file']).read_bytes() == state, app['id']
                assert one['notes'], app['id']
                as_agent('close', one['page'])
            print(f'PASS every shipped app ({len(shipped)}) is used once: page check passes, its scripts parse, its state starts as shipped')

            # A page the agent wrote becomes one of the owner's own apps.
            pages = page_file.parent
            (pages / '2026-11-25-meal-plan.html').write_text(
                (ROOT / 'plugins/apps/src/starter/index.html').read_text()
                .replace('<script src="app.js"></script>', '').replace('<title>Tracker</title>', '<title>Meal plan</title>'))
            (pages / '2026-11-25-meal-plan.state.json').write_text('{"version": 1}')
            made = as_agent('add', '--from-page', '2026-11-25-meal-plan', json_out=False)
            assert 'result' in made and (project / 'meal-plan/AGENT.md').exists(), made
            stub = as_agent('check', 'meal-plan', json_out=False)
            assert 'still the stub' in stub.get('error', ''), stub
            (project / 'meal-plan/AGENT.md').write_text('# Meal plan\n\nPlans the week\'s meals.\n')
            manifest = json.loads((project / 'meal-plan/app.json').read_text())
            manifest['summary'] = 'Plan the week\'s meals.'
            (project / 'meal-plan/app.json').write_text(json.dumps(manifest))
            assert 'result' in as_agent('check', 'meal-plan', json_out=False)
            added = as_agent('add', 'meal-plan')
            assert added.get('result', {}).get('app') == 'local/meal-plan', added
            twice = as_agent('add', 'meal-plan')
            assert 'is version 0.1.0 already' in twice.get('error', ''), twice
            print('PASS a page becomes an app of the owner\'s own once its notes are written; the same version again is refused')

            apps_page = control.call('ui_page', {'plugin': 'apps', 'page': 'apps'})
            nodes = apps_page['nodes']
            row = nodes[f'u:{page}']
            assert row['on'] == {'navigate': {'page_view': {'page': page}}} and row['chat_key'] == key, row
            assert nodes['grid:local']['children'] == ['a:local/meal-plan'], nodes.get('grid:local')
            assert 'a:vendetta/gym-log' in nodes['grid:vendetta']['children'], nodes['grid:vendetta']
            assert nodes['marketplace']['children'][:2] == ['title:local', 'grid:local'], nodes['marketplace']
            gym = control.call('ui_page', {'plugin': 'apps', 'page': 'app-vendetta_gym-log'})
            draft = gym['nodes']['send']['on']['navigate']['forward']['draft']
            assert draft.startswith('Use the Vendetta app vendetta/gym-log ("Gym log")'), draft
            mine = control.call('ui_page', {'plugin': 'apps', 'page': 'app-local_meal-plan'})
            assert mine['nodes']['added']['chat_key'] == key, mine['nodes']['added']
            print('PASS the Apps page lists the instance and Yours first; app pages build on request')

            served = control.call('service_call', {'service': 'apps', 'method': 'list', 'args': {'query': 'meal'}})
            assert [a['app'] for a in served['apps']] == ['local/meal-plan', 'vendetta/meal-log'], served  # yours first
            refused = as_agent('source', 'add', 'ana', 'https://ana.example/apps/index.json')
            assert 'Only the owner' in refused.get('error', ''), refused
            print('PASS the service answers as the command does; an agent cannot add a source')

            # The agent reads and writes the state through the plugin, keeping the page's keys.
            read = as_agent('state', page)['result']
            assert read['state'] == json.loads(state_file.read_text()) and read['page_keys'] == ['log'], read
            state_file.write_text(json.dumps({'version': 1, 'plan': 'old', 'log': ['the owner logged this']}))
            plan = project / 'plan.json'
            plan.write_text(json.dumps({'version': 1, 'plan': 'new', 'log': []}))
            wrote = as_agent('state', page, '--set', str(plan))['result']
            assert wrote['kept'] == ['log'], wrote
            assert json.loads(state_file.read_text()) == {'version': 1, 'plan': 'new', 'log': ['the owner logged this']}
            # Over plugin_call's 64 KiB, in pieces.
            plan.write_text(json.dumps({'version': 1, 'plan': 'x' * 150_000}))
            assert as_agent('state', page, '--set', str(plan))['result']['set']
            assert len(json.loads(state_file.read_text())['plan']) == 150_000
            assert (state_file.stat().st_mode & 0o777) == 0o600
            refused = as_agent('state', 'no-such-page')
            assert 'No app in use' in refused.get('error', ''), refused
            print('PASS the agent reads and writes the state with vendetta apps state, the page\'s keys kept, in pieces past 64 KiB')

            closed = as_agent('close', page)
            assert closed.get('result', {}).get('closed'), closed
            assert as_agent('active')['result']['instances'] == []
            assert page_file.exists() and state_file.exists()
            print('PASS closing ends the instance and keeps its page and state')
            control.close()
        except BaseException:
            log.flush()
            text = (root / 'worker.log').read_text()
            print('\n'.join(line for line in text.splitlines() if 'apps' in line)[-3000:])
            print(text[-4000:])
            raise
        finally:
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
    print('apps passed')


if __name__ == '__main__':
    try:
        main()
    except AssertionError as error:
        print(f'FAIL {error}', file=sys.stderr)
        sys.exit(1)
