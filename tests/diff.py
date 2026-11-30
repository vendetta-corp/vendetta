#!/usr/bin/env python3
"""Changes end to end: an owned worker running the real messaging and diff
plugins, a fixture agent in a fixture repo, and a paired device.

Checks: a command the agent runs opens a change through `plugin_call`, owned
by that agent as the worker found it; the device gets the Changes nav entry
and opens the Changes page and the change, built on request, with its files,
hunks, marks, and chat; a new commit becomes revision 2 by patch while it is
open, with revision 1 still opening; page marks on the change reach the chat
as the owner's message with them, and a mark on a node the page lacks is
refused; a fast-forward shows the change merged; a deleted branch keeps
every revision; the repo's hooks and fsmonitor never run; and a turn ending
with commits on a branch in no change opens one, which later turns update.

Usage, after cargo build --profile itest --locked: tests/diff.py
"""
import hashlib
import json
import os
from pathlib import Path
import re
import signal
import subprocess
import sys
import tempfile
import time
from fixtures import build  # noqa: E402

sys.path.insert(0, str(Path(__file__).resolve().parent))
import owned_worker  # noqa: E402
from app_transport import LAUNCHER, Client, wait_for  # noqa: E402
from fixtures.waiting import free_port  # noqa: E402
from fixtures import git_env  # noqa: E402

ROOT = Path(__file__).resolve().parents[1]
BINARY = build.BIN / 'vendetta'

def git(repo, *args):
    return subprocess.run(['git', '-C', str(repo), '-c', 'user.name=T', '-c', 'user.email=t@example.invalid',
                           '-c', 'commit.gpgsign=false', *args], check=True, capture_output=True,
                          text=True, env={**git_env.clean(), 'GIT_CONFIG_GLOBAL': '/dev/null'}).stdout.strip()


def commit(repo, name, text, message):
    (repo / name).write_text(text)
    git(repo, 'add', name)
    git(repo, 'commit', '-q', '-m', message)


def main():
    assert BINARY.exists(), 'Build first: cargo build --profile itest --locked'
    for name in ('app', 'diff'):
        assert (BINARY.parent / f'vendetta-{name}').is_file(), f'Build vendetta-{name} beside vendetta'
    with tempfile.TemporaryDirectory(prefix='vendetta-diff-', dir='/tmp') as temporary:
        root = Path(temporary)
        env = {key: value for key, value in os.environ.items() if not key.startswith(('TMUX', 'VENDETTA'))}
        for variable in ('XDG_STATE_HOME', 'XDG_CONFIG_HOME', 'XDG_CACHE_HOME', 'XDG_DATA_HOME', 'XDG_RUNTIME_DIR'):
            directory = root / variable.lower()
            directory.mkdir(mode=0o700)
            env[variable] = str(directory)
        port = free_port()
        tmux = root / 'tmux.sock'
        (Path(env['XDG_CONFIG_HOME']) / 'vendetta').mkdir()
        (Path(env['XDG_CONFIG_HOME']) / 'vendetta/config.toml').write_text(
            f'[plugins.host-tmux]\nsocket = "{tmux}"\n'
            f'[plugins.app]\nlisten = "127.0.0.1:{port}"\n'
            f'public_url = "wss://example.invalid:{port}/v1"\n'
            f'[plugins.diff]\n')

        # The fixture repo: a branch of two commits off main, and a hook and
        # monitor that leave a witness if anything runs them.
        project = root / 'diff-project'
        project.mkdir()
        git(project, 'init', '-q', '-b', 'main')
        commit(project, 'app.rs', 'fn main() {\n    run();\n}\n', 'Start')
        git(project, 'checkout', '-q', '-b', 'retry')
        commit(project, 'app.rs', 'fn main() {\n    let tries = 3;\n    run(tries);\n}\n', 'Retry three times')
        commit(project, 'Cargo.lock', 'version = 4\n' * 30, 'Lock')
        witness = root / 'hook-ran'
        script = root / 'hook.sh'
        script.write_text(f'#!/bin/sh\ntouch {witness}\n')
        script.chmod(0o755)
        git(project, 'config', 'core.fsmonitor', str(script))
        for hook in ('reference-transaction', 'post-checkout', 'post-merge'):
            (project / '.git/hooks' / hook).write_bytes(script.read_bytes())
            (project / '.git/hooks' / hook).chmod(0o755)

        command = [str(BINARY), '--socket', str(tmux), 'notify']
        log = (root / 'worker.log').open('w')
        worker = subprocess.Popen(command + ['run'], env=env, stdin=subprocess.DEVNULL,
                                  stdout=log, stderr=subprocess.STDOUT)
        fixture = None
        try:
            wait_for(lambda: all(f'{name}=running' in subprocess.run(
                command + ['status'], env=env, capture_output=True, text=True, timeout=20).stdout
                for name in ('app', 'diff')), 'the plugins running', timeout=60)
            control = owned_worker.Control(env, 'diff-test')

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

            def as_agent(*args):
                # `vendetta diff ARGS`, as the agent's tool would run it.
                (root / 'agent-command.json').write_text(json.dumps([str(BINARY), 'diff', '--json', *args]))
                result = root / 'agent-result.json'
                wait_for(result.exists, f'the agent running {args[0]}')
                ran = json.loads(result.read_text())
                result.unlink()
                return {'result': json.loads(ran['out'])} if ran['code'] == 0 else {'error': ran['err']}

            witness.unlink(missing_ok=True)
            opened = as_agent('open', 'Retry the run')
            assert 'result' in opened, opened
            change = opened['result']
            assert change['owner'] == key and change['branch'] == 'retry' and change['base'] == 'main', change
            assert change['commits'] == 2 and change['revision'] == 1, change
            assert change['link'] == f'vendetta://page/diff/change-{change["id"]}', change
            again = as_agent('open', 'Twice')
            assert 'already has your open change' in again.get('error', ''), again
            listed = control.call('plugin_call', {'plugin': 'diff', 'action': 'list', 'args': {'all': True}})
            assert [c['id'] for c in listed['changes']] == [change['id']], listed
            refused = control.call('plugin_call', {'plugin': 'diff', 'action': 'open', 'args': {'title': 'x'}},
                                   error=True)
            assert 'agent' in refused, refused
            mine = as_agent('list')
            assert [c['id'] for c in mine['result']['changes']] == [change['id']], mine
            print('PASS an agent opens a change with vendetta diff, owned by the agent the worker found')

            pairing = subprocess.run([str(BINARY.parent / 'vendetta-app'), 'pair'], env=env,
                                     capture_output=True, text=True, timeout=20, check=True).stdout
            code = re.search(r'Pairing code: ([A-Z0-9-]+)', pairing).group(1)
            device = Client(port)
            device.send({'type': 'pair', 'code': code, 'device_name': 'Diff test'})
            device.until(lambda f: f['type'] == 'paired', 'paired')
            device.until(lambda f: f['type'] == 'snapshot', 'snapshot')
            device.until(lambda f: f['type'] == 'ui' and any(
                c['plugin'] == 'diff' and c['id'] == 'changes' and c['slot'] == 'nav' for c in f['contributions']),
                'the Changes nav entry')
            device.send({'type': 'ui_open', 'request': 'list', 'plugin': 'diff', 'page': 'changes'})
            listing = device.until(lambda f: f['type'] == 'ui_page' and f.get('request') == 'list', 'Changes')
            row = listing['nodes'][f'c:{change["id"]}']
            assert row['title'] == 'Retry the run' and row['facets']['agent'] == [key], row

            page_id = f'change-{change["id"]}'
            device.send({'type': 'ui_open', 'request': 'change', 'plugin': 'diff', 'page': page_id})
            page = device.until(lambda f: f['type'] == 'ui_page' and f.get('request') == 'change', 'the change')
            assert not page.get('gone'), page
            nodes = dict(page['nodes'])
            files = {n['path']: k for k, n in nodes.items() if n['kind'] == 'diff_file'}
            assert set(files) == {'app.rs', 'Cargo.lock'}, files
            lock = nodes[files['Cargo.lock']]
            assert lock.get('collapsed') and lock['reason'] == 'lockfile', lock
            hunk_key = nodes[files['app.rs']]['children'][0]
            hunk = nodes[hunk_key]
            assert hunk['kind'] == 'diff_hunk' and ['+', '    let tries = 3;'] in hunk['lines'], hunk
            assert 'new 2' in hunk['mark']['labels'], hunk['mark']
            tree = next(n for n in nodes.values() if n['kind'] == 'file_tree')
            assert {e['path'] for e in tree['entries']} == {'app.rs', 'Cargo.lock'}, tree
            print('PASS the device opens Changes and the change, built on request, with files, hunks, and marks')

            rev = page['rev']
            commit(project, 'app.rs', 'fn main() {\n    let tries = 5;\n    run(tries);\n}\n', 'Five tries')

            def follow(predicate, description, timeout=30):
                nonlocal rev
                deadline = time.monotonic() + timeout
                while not predicate(nodes):
                    left = deadline - time.monotonic()
                    assert left > 0, description
                    frame = device.until(lambda f: f['type'] in ('ui_patch', 'ui_page')
                                         and f.get('plugin') == 'diff' and f.get('page') == page_id,
                                         description, timeout=left)
                    if frame['type'] == 'ui_page':
                        nodes.clear()
                        nodes.update(frame['nodes'])
                    else:
                        assert frame['rev'] == rev + 1, ('a gap in patches', rev, frame['rev'])
                        for k, node in frame['set'].items():
                            if node is None:
                                nodes.pop(k, None)
                            else:
                                nodes[k] = node
                    rev = frame['rev']

            def picked(n):
                options = n.get('revisions', {}).get('options', [])
                return [o['label'] for o in options] == ['Revision 2 · latest', 'Revision 1'] and options[0].get('selected')
            follow(picked, 'revision 2 by patch, picked in the revision picker')
            assert nodes['revisions']['options'][1]['on'] == {'page': f'{page_id}-r1'}, nodes['revisions']
            device.send({'type': 'ui_open', 'request': 'r1', 'plugin': 'diff', 'page': f'{page_id}-r1'})
            first = device.until(lambda f: f['type'] == 'ui_page' and f.get('request') == 'r1', 'revision 1')
            assert any(['+', '    let tries = 3;'] in n.get('lines', []) for n in first['nodes'].values()), first
            assert any(n.get('kind') == 'notice' and 'newer' in n.get('kicker', '') for n in first['nodes'].values())
            # Its Commits says so too, opening the newer revision's Commits.
            commits_id = page_id.replace('change-', 'commits-', 1)
            device.send({'type': 'ui_open', 'request': 'r1-commits', 'plugin': 'diff', 'page': f'{commits_id}-r1'})
            old = device.until(lambda f: f['type'] == 'ui_page' and f.get('request') == 'r1-commits', 'revision 1 commits')
            newer = old['nodes']['newer']
            assert newer['kicker'] == 'r2 is newer' and newer['on'] == {'page': f'{commits_id}-r2'}, newer
            print('PASS a new commit becomes revision 2 by patch, and revision 1 still opens, saying r2 is newer')

            follow(lambda n: n[page['root']].get('chat'), 'the change page naming the agent\'s chat', timeout=40)
            chat = nodes[page['root']]['chat']
            file_key = next(k for k, n in nodes.items() if n['kind'] == 'diff_file' and n['path'] == 'app.rs')
            hunk_key = nodes[file_key]['children'][0]
            device.send({'type': 'send', 'client_id': 'forged', 'topic': chat, 'page_marks': [
                {'number': 1, 'plugin': 'diff', 'page': page_id, 'node': 'h:9:9:9:9', 'note': 'x'}]})
            failed = device.until(lambda f: f.get('client_id') == 'forged' and f['type'] in ('sent', 'send_failed'),
                                  'the forged mark')
            assert failed['type'] == 'send_failed' and 'changed' in failed.get('message', ''), failed
            device.send({'type': 'send', 'client_id': 'marked', 'topic': chat, 'text': 'Two things', 'page_marks': [
                {'number': 1, 'plugin': 'diff', 'page': page_id, 'node': hunk_key, 'line': 1, 'end_line': 2,
                 'note': 'Read tries from the config'},
                {'number': 2, 'plugin': 'diff', 'page': page_id, 'node': file_key, 'note': 'Split this file'}]})
            sent = device.until(lambda f: f.get('client_id') == 'marked' and f['type'] in ('sent', 'send_failed'),
                                'the marked send')
            assert sent['type'] == 'sent', sent
            shown = device.until(lambda f: f['type'] == 'message' and f['message'].get('client_id') == 'marked',
                                 'the owner message')
            message = shown['message']
            marks = message['page_marks']
            assert [m['number'] for m in marks] == [1, 2] and marks[0]['note'] == 'Read tries from the config', marks
            assert marks[0]['item'].endswith('· app.rs') and marks[0]['where'].startswith('old 2'), marks
            assert message['text'] == 'Two things', message
            print('PASS page marks reach the chat as the owner\'s message; a mark off the page is refused')

            def opened(page_name, request):
                device.send({'type': 'ui_open', 'request': request, 'plugin': 'diff', 'page': page_name})
                got = device.until(lambda f: f['type'] == 'ui_page' and f.get('request') == request, page_name)
                assert not got.get('gone'), got
                return got

            # Branch vs base has the views' control, and says how far the base moved on.
            views = next(n for n in nodes.values() if n['kind'] == 'segmented')
            assert [o['label'] for o in views['options']] == ['Branch vs main', 'Commits', 'Uncommitted'], views
            assert views['options'][0]['short'] == 'Branch', views
            assert views['options'][0].get('selected') and views['options'][1]['on'] == {'page': f'commits-{change["id"]}'}, views
            assert views['options'][1]['count'] == 3, views
            # Commits, newest first; one opens its own diff, marks on it name that commit.
            commits = opened(f'commits-{change["id"]}', 'commits')
            rows = [commits['nodes'][k] for k in commits['nodes'][next(k for k, n in commits['nodes'].items()
                                                                      if n['kind'] == 'list')]['children']]
            assert [r['title'] for r in rows] == ['Five tries', 'Lock', 'Retry three times'], rows
            first = rows[0]['on']['page']
            assert first.startswith(f'commit-{change["id"]}-'), first
            one = opened(first, 'commit')
            hunks = [n for n in one['nodes'].values() if n['kind'] == 'diff_hunk']
            assert len(hunks) == 1 and ['+', '    let tries = 5;'] in hunks[0]['lines'], hunks
            assert ' commit ' in hunks[0]['mark']['item'], hunks[0]['mark']
            # A commit is a page of its own, reached from Commits: no views' control, and its way back is marked one.
            assert not any(n['kind'] == 'segmented' for n in one['nodes'].values()), one['nodes'].keys()
            back = one['nodes']['back']
            assert back.get('back') and back['on'] == {'page': f'commits-{change["id"]}'}, back
            # Each row reads subject, then short hash, counts, and age.
            assert rows[0]['spans'][0].get('mono') and len(rows[0]['spans'][0]['text']) == 8, rows[0]
            print('PASS the Branch view has the views control; Commits lists them newest first; a commit opens its own diff')

            # A lockfile starts collapsed with its hunks off the page; opening it patches in only its nodes.
            lock_key = next(k for k, n in nodes.items() if n['kind'] == 'diff_file' and n['path'] == 'Cargo.lock')
            assert nodes[lock_key].get('lazy') and nodes[lock_key]['children'] == [], nodes[lock_key]
            device.send({'type': 'ui_action', 'request': 'load', 'plugin': 'diff', 'page': page_id, 'node': lock_key, 'item': 0})
            done = device.until(lambda f: f['type'] == 'ui_action_result' and f['request'] == 'load', 'the load')
            assert done['ok'], done
            before = set(nodes)
            follow(lambda n: n[lock_key]['children'], 'the lockfile\'s hunks')
            # What arrived is the file's hunks, nothing else of the page.
            added = set(nodes) - before
            assert added and all(k.startswith('h:') for k in added), sorted(added)
            assert set(nodes[lock_key]['children']) == added, nodes[lock_key]
            print('PASS opening a lazy file patches in only its hunks')

            # Uncommitted: staged, unstaged, and untracked, read when opened, marked like any page.
            (project / 'app.rs').write_text('fn main() {\n    let tries = 5;\n    run(tries); // not yet\n}\n')
            (project / 'notes.txt').write_text('an untracked note\n')
            work = opened(f'work-{change["id"]}', 'work')
            notice = next(n for n in work['nodes'].values() if n['kind'] == 'notice')
            assert notice['kicker'] == 'Not committed yet', notice
            tree = next(n for n in work['nodes'].values() if n['kind'] == 'file_tree')
            assert {(e['path'], e['status']) for e in tree['entries']} == {('app.rs', 'unstaged'), ('notes.txt', 'untracked')}, tree
            work_hunk = next(k for k, n in work['nodes'].items() if n['kind'] == 'diff_hunk'
                             and ['+', '    run(tries); // not yet'] in n['lines'])
            assert ' uncommitted ' in work['nodes'][work_hunk]['mark']['item'], work['nodes'][work_hunk]
            line = work['nodes'][work_hunk]['lines'].index(['+', '    run(tries); // not yet'])
            device.send({'type': 'send', 'client_id': 'work-mark', 'topic': chat, 'page_marks': [
                {'number': 1, 'plugin': 'diff', 'page': f'work-{change["id"]}', 'node': work_hunk, 'line': line,
                 'note': 'Commit this with a test'}]})
            sent = device.until(lambda f: f.get('client_id') == 'work-mark' and f['type'] in ('sent', 'send_failed'), 'the work mark')
            assert sent['type'] == 'sent', sent
            # Closed and opened again, it reads the work tree again.
            device.send({'type': 'ui_close', 'plugin': 'diff', 'page': f'work-{change["id"]}'})
            (project / 'notes.txt').unlink()
            time.sleep(3)
            again = opened(f'work-{change["id"]}', 'work-again')
            tree = next(n for n in again['nodes'].values() if n['kind'] == 'file_tree')
            assert [e['path'] for e in tree['entries']] == ['app.rs'], tree
            git(project, 'checkout', '--', 'app.rs')
            print('PASS Uncommitted shows staged, unstaged, and untracked work, takes marks, and reads again when opened')

            git(project, 'checkout', '-q', 'main')
            git(project, 'merge', '-q', '--ff-only', 'retry')
            follow(lambda n: n.get('merged', {}).get('kicker') == 'Merged', 'the change merged')
            git(project, 'branch', '-q', '-D', 'retry')
            time.sleep(3)
            device.send({'type': 'ui_open', 'request': 'r1-again', 'plugin': 'diff', 'page': f'{page_id}-r1'})
            kept = device.until(lambda f: f['type'] == 'ui_page' and f.get('request') == 'r1-again', 'r1 again')
            assert not kept.get('gone') and any(n.get('kind') == 'diff_hunk' for n in kept['nodes'].values()), kept
            print('PASS a fast-forward shows the change merged; a deleted branch keeps its revisions')

            witness.unlink(missing_ok=True)
            commit(project, 'other.rs', 'x\n', 'Later work')
            witness.unlink(missing_ok=True)
            control.call('plugin_call', {'plugin': 'diff', 'action': 'update', 'args': {'id': change['id']}})
            time.sleep(3)
            assert not witness.exists(), 'a hook or fsmonitor of the repo ran'
            print('PASS reading the repo runs none of its hooks or monitors')

            # The agent commits during a turn on a branch no change of its holds.
            record = hooks / f'{fixture}.json'

            def turn(work):
                for state in ('running', 'idle'):
                    hook = json.loads(record.read_text())
                    hook.update(state=state, detail=state, updated_ms=int(time.time() * 1000))
                    record.with_suffix('.tmp').write_text(json.dumps(hook))
                    record.with_suffix('.tmp').replace(record)
                    wait_for(lambda: any(a.get('conversation_key') == key and a.get('state') == state
                                         for a in control.call('list_agents')['agents']), f'the agent {state}')
                    time.sleep(1)
                    if state == 'running':
                        work()
            git(project, 'checkout', '-q', '-b', 'solo')
            turn(lambda: commit(project, 'solo.rs', 'solo\n', 'Solo work'))
            device.send({'type': 'ui_open', 'request': 'mine', 'plugin': 'diff',
                         'page': f'agent-{hashlib.sha256(key.encode()).hexdigest()[:16]}'})
            mine = device.until(lambda f: f['type'] == 'ui_page' and f.get('request') == 'mine', 'the agent page')
            nodes = dict(mine['nodes'])
            page_id = mine['page']
            rev = mine['rev']
            # It opens itself, titled by the commit, as the agent has no title, and is the
            # agent's annotated current change, which its team updates link.
            solo = wait_for(lambda: next((c for c in as_agent('list')['result']['changes']
                                          if c['branch'] == 'solo'), None), 'the change opened at turn end')
            assert solo['title'] == 'Solo work' and solo['commits'] == 1 and solo['owner'] == key, solo
            wait_for(lambda: next(a for a in control.call('list_agents')['agents'] if a['conversation_key'] == key)
                     .get('annotations', {}).get('diff', {}).get('change') == solo['link'],
                     'the agent annotated with its change')
            follow(lambda n: 'uncovered' not in n and any('Solo work' in json.dumps(v) for v in n.values()),
                   'the agent page listing the change, nothing uncovered')
            print('PASS a turn ending with commits on a branch in no change opens one, which the agent is annotated with')

            # A commit on that branch next turn updates it; none opens.
            turn(lambda: commit(project, 'solo.rs', 'solo 2\n', 'More solo work'))
            wait_for(lambda: next(c for c in as_agent('list')['result']['changes'] if c['id'] == solo['id'])
                     ['revision'] == 2, 'the change following the branch')
            assert [c['branch'] for c in as_agent('list')['result']['changes']].count('solo') == 1
            print('PASS a later commit on the branch is a new revision of that change')
            device.close()
            control.close()
        except BaseException:
            log.flush()
            text = (root / 'worker.log').read_text()
            print('\n'.join(line for line in text.splitlines() if 'vendetta-diff' in line)[-3000:])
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
    print('diff passed')


if __name__ == '__main__':
    try:
        main()
    except AssertionError as error:
        print(f'FAIL {error}', file=sys.stderr)
        sys.exit(1)
