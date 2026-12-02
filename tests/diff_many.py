#!/usr/bin/env python3
"""The diff plugin with many changes, on an owned worker: 400 merged changes by as
many agents, whose branches and base are gone, beside one open change in the same
repo. The Changes page is accepted (its filter bar within the worker's 16 KiB a
node), the plugin keeps running, and the merged changes log nothing. Then a change
whose page the worker refuses: the plugin says so once and keeps serving its
commands.

Usage, after cargo build --profile itest --locked: tests/diff_many.py
"""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
import owned_worker  # noqa: E402
from app_transport import wait_for  # noqa: E402
from fixtures import build  # noqa: E402
from fixtures import git_env  # noqa: E402

BINARY = build.BIN / 'vendetta'
MANY = 400


def git(repo, *args):
    return subprocess.run(['git', '-C', str(repo), '-c', 'user.name=T', '-c', 'user.email=t@example.invalid',
                           '-c', 'commit.gpgsign=false', *args], check=True, capture_output=True,
                          text=True, env={**git_env.clean(), 'GIT_CONFIG_GLOBAL': '/dev/null'}).stdout.strip()


def change(n, common, top, tip, **fields):
    """A change as the plugin keeps it: merged by agent `n`, its branch and base gone."""
    return {
        'id': f'{n:08x}', 'title': f'Change {n}', 'repo': {'common': str(common), 'top': str(top)},
        'branch': f'gone-{n}', 'base': 'gone-base',
        'owner': f'vendetta:conversation:v1/6:claude/36:{n:08}-aaaa-bbbb-cccc-dddddddddddd',
        'owner_title': f'Agent number {n} on a long-named feature', 'project': f'project-{n % 50}',
        'created_ms': 1_700_000_000_000 + n, 'state': 'merged',
        'merged': {'how': 'ancestor', 'at_ms': 1_700_000_000_000 + n, 'landed': 1},
        'revisions': [{'n': 1, 'tip': tip, 'merge_base': tip, 'base_tip': tip, 'commits': [],
                       'seen_ms': 1_700_000_000_000 + n}],
        'active_ms': 1_700_000_000_000 + n, **fields,
    }


def main():
    assert (BINARY.parent / 'vendetta-diff').is_file(), 'Build first: cargo build --profile itest --locked'
    with tempfile.TemporaryDirectory(prefix='vdm-', dir='/tmp') as temporary:
        root = Path(temporary)
        env = {key: value for key, value in os.environ.items() if not key.startswith(('TMUX', 'VENDETTA'))}
        for variable in ('XDG_STATE_HOME', 'XDG_CONFIG_HOME', 'XDG_CACHE_HOME', 'XDG_DATA_HOME', 'XDG_RUNTIME_DIR'):
            directory = root / variable.lower()
            directory.mkdir(mode=0o700)
            env[variable] = str(directory)
        tmux = root / 'tmux.sock'
        (Path(env['XDG_CONFIG_HOME']) / 'vendetta').mkdir()
        (Path(env['XDG_CONFIG_HOME']) / 'vendetta/config.toml').write_text(
            f'[plugins.terminal-tmux]\nsocket = "{tmux}"\n[plugins.diff]\n')

        # The repo: main, and an open change's branch; every merged change's branch and base are gone.
        project = root / 'project'
        project.mkdir()
        git(project, 'init', '-q', '-b', 'main')
        (project / 'a.txt').write_text('one\n')
        git(project, 'add', 'a.txt')
        git(project, 'commit', '-q', '-m', 'Start')
        tip = git(project, 'rev-parse', 'HEAD')
        git(project, 'checkout', '-q', '-b', 'live')
        (project / 'a.txt').write_text('one\ntwo\n')
        git(project, 'commit', '-q', '-am', 'Two')
        common = project / '.git'
        changes = {f'{n:08x}': change(n, common, project, tip) for n in range(MANY)}
        changes['open0001'] = change(MANY, common, project, tip, id='open0001', branch='live', base='main',
                                     state='open', merged=None, revisions=[])
        store = Path(env['XDG_STATE_HOME']) / 'vendetta/diff'
        store.mkdir(parents=True)
        (Path(env['XDG_STATE_HOME']) / 'vendetta').chmod(0o700)
        (store / 'changes.json').write_text(json.dumps({'changes': changes}))

        command = [str(BINARY), '--socket', str(tmux), 'notify']
        log_path = root / 'worker.log'

        def start():
            log = log_path.open('a')
            process = subprocess.Popen(command + ['run'], env=env, stdin=subprocess.DEVNULL,
                                       stdout=log, stderr=subprocess.STDOUT)
            wait_for(lambda: 'diff=running' in subprocess.run(
                command + ['status'], env=env, capture_output=True, text=True, timeout=20).stdout,
                'the diff plugin running', timeout=60)
            return process

        def stop(process):
            process.terminate()
            process.wait(timeout=30)

        def logged():
            return log_path.read_text(errors='replace')

        worker = start()
        try:
            control = owned_worker.Control(env, 'diff-many')
            def changes_page():
                try:
                    page = control.call('ui_page', {'plugin': 'diff', 'page': 'changes'})
                except AssertionError:
                    return None
                return page if (page.get('nodes') or page.get('page', {}).get('nodes')) else None

            page = wait_for(changes_page, 'the Changes page published', timeout=30)
            nodes = page.get('nodes') or page.get('page', {}).get('nodes')
            assert nodes, page
            filters = len(json.dumps(nodes['filters']).encode())
            assert filters <= 16 * 1024, filters
            agents = nodes['filters']['facets'][2]['options']
            assert 20 < len(agents) < MANY, len(agents)
            listed = sum(len(node['children']) for key, node in nodes.items()
                         if key.startswith('list') and node['kind'] == 'list')
            assert listed == MANY + 1, listed
            # Steady: no restart over a few of its loops, and the merged changes said nothing.
            time.sleep(6)
            text = logged()
            assert 'Plugin diff exited' not in text, text[-3000:]
            assert 'is over 16 KiB' not in text, text[-3000:]
            quiet = [line for line in text.splitlines() if 'vendetta-diff: change' in line and 'open0001' not in line]
            assert not quiet, quiet[:5]
            print(f'PASS {MANY} merged changes by as many agents: the Changes page is accepted, its filter '
                  f'{filters} bytes, and nothing is logged of the gone branches')

            # A change whose row the worker refuses: said once, and the plugin keeps going.
            stop(worker)
            changes['huge0001'] = change(MANY + 1, common, project, tip, id='huge0001', title='x' * 20_000)
            (store / 'changes.json').write_text(json.dumps({'changes': changes}))
            worker = start()
            control = owned_worker.Control(env, 'diff-many-2')
            wait_for(lambda: 'vendetta-diff: page changes' in logged(), 'the refusal said', timeout=30)
            # From the refusal on (the restart itself may race the old worker's host).
            time.sleep(6)
            after = logged()[logged().index('vendetta-diff: page changes'):]
            assert 'Plugin diff exited' not in after, after[-3000:]
            assert after.count('vendetta-diff: page changes') == 1, after[-3000:]
            answered = control.call('plugin_call', {'plugin': 'diff', 'action': 'list', 'args': {'all': True}})
            assert len(answered['changes']) == MANY + 2, len(answered['changes'])
            print('PASS a page the worker refuses is said once; the plugin keeps running and answering')
        except BaseException:
            sys.stderr.write(logged()[-4000:])
            raise
        finally:
            stop(worker)


if __name__ == '__main__':
    main()
