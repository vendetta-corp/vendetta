#!/usr/bin/env python3
"""Workflows through an owned worker, on owned folders and a local repository.

Checks: review prints a workflow whole and installs nothing; install pins the
commit reviewed, writes its files and table, and is refused when the source
moved, without --yes or a terminal, and to a caller that is not the owner; a
local folder installs live and is read as it changes; workflows stack global
first, then those scoped to a project, by order then name, the owner's text
after each workflow's, params filled in, with a line to ask on conflicts; team
settings take the later workflow's and the owner's over the workflow's, each
with its origin; scope, roles, enable and disable; an edit by hand reloads; an
update shows its diff, keeps the owner's settings, and removes the old commit's
files; remove takes the files and the table; an invalid table is refused by
`vendetta config check`.

Usage, after cargo build --profile itest --locked: tests/workflows.py
"""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import tomllib

sys.path.insert(0, str(Path(__file__).resolve().parent))
from fixtures import build, waiting  # noqa: E402
import owned_worker  # noqa: E402

BINARY = build.BIN / 'vendetta'

MANIFEST = '''vendetta_workflow = 1
name = "careful"
version = "1.0.0"
description = "Reviewed changes."

[instructions]
all = "all.md"
manager = "manager.md"
member = "member.md"

[params]
review_rounds = 10

[roles.reviewer]
description = "Reviews each change on its own"
instructions = "reviewer.md"
harness = "codex"

[team]
harness = "omp"
omp = { model = "fixture-model", effort = "low" }

[manager]
max_members = 4
'''

LOCAL = '''vendetta_workflow = 1
name = "shop-rules"
version = "0.1.0"

[instructions]
manager = "manager.md"

[team]
omp = { effort = "high" }
'''


def wait_for(predicate, description, timeout=30):
    return waiting.wait(predicate, description, timeout, every=.1)


def git(folder, *args):
    return subprocess.run(['git', '-C', str(folder), *args], check=True, capture_output=True, text=True,
                          env={**os.environ, 'GIT_AUTHOR_NAME': 't', 'GIT_AUTHOR_EMAIL': 't@t',
                               'GIT_COMMITTER_NAME': 't', 'GIT_COMMITTER_EMAIL': 't@t'}).stdout


def main():
    assert BINARY.exists(), 'Build first: cargo build --profile itest --locked'
    with tempfile.TemporaryDirectory(prefix='vt-workflows-', dir='/tmp') as temporary:
        root = Path(temporary)
        env = {key: value for key, value in os.environ.items() if not key.startswith(('TMUX', 'VENDETTA'))}
        for variable in ('XDG_STATE_HOME', 'XDG_CONFIG_HOME', 'XDG_CACHE_HOME', 'XDG_DATA_HOME', 'XDG_RUNTIME_DIR'):
            directory = root / variable.lower()
            directory.mkdir(mode=0o700)
            env[variable] = str(directory)
        config = Path(env['XDG_CONFIG_HOME']) / 'vendetta/config.toml'
        config.parent.mkdir()
        # Vendetta's own default workflow is off, so only the installed ones stack.
        config.write_text("# the owner's\n[master]\n\n[workflows.default]\nenabled = false\n")
        data = Path(env['XDG_DATA_HOME']) / 'vendetta/workflows'

        repo = root / 'repo'
        folder = repo / 'workflows/careful'
        folder.mkdir(parents=True)
        (folder / 'vendetta-workflow.toml').write_text(MANIFEST)
        (folder / 'all.md').write_text('Commit as you go.\n')
        (folder / 'manager.md').write_text('Merge after at most {{review_rounds}} review rounds.\n')
        (folder / 'member.md').write_text('Report with the result first.\n')
        (folder / 'reviewer.md').write_text('Approve or list fixes.\n')
        git(repo, 'init', '-q', '-b', 'main')
        git(repo, 'add', '.')
        git(repo, 'commit', '-q', '-m', 'first')
        first = git(repo, 'rev-parse', 'HEAD').strip()
        source = f'{repo}//workflows/careful'
        # The index the Settings page reads: one workflow from the same repository.
        plain = repo / 'workflows/plain'
        plain.mkdir()
        (plain / 'vendetta-workflow.toml').write_text(
            'vendetta_workflow = 1\nname = "plain"\nversion = "0.1.0"\n\n[instructions]\nagent = "agent.md"\n')
        (plain / 'agent.md').write_text('Say what you changed.\n')
        git(repo, 'add', '.')
        git(repo, 'commit', '-q', '-m', 'plain')
        first = git(repo, 'rev-parse', 'HEAD').strip()
        index = root / 'index.json'
        index.write_text(json.dumps({'plugins': [], 'workflows': [
            {'name': 'plain', 'description': 'Plain rules', 'source': f'{repo}//workflows/plain'}]}))
        env['VENDETTA_PLUGIN_INDEX'] = str(index)

        def vendetta(*args, check=True, stdin=subprocess.DEVNULL):
            ran = subprocess.run([str(BINARY), '--config', str(config), *args], env=env,
                                 capture_output=True, text=True, stdin=stdin, timeout=180)
            assert not check or ran.returncode == 0, (args, ran.stdout, ran.stderr)
            return ran

        def table(name):
            return tomllib.loads(config.read_text()).get('workflows', {}).get(name)

        socket = root / 'tmux.sock'
        log = root / 'worker.log'
        with owned_worker.worker(BINARY, socket, config, env, log):
            control = owned_worker.Control(env)

            # Review: the whole text and settings; nothing written.
            review = json.loads(vendetta('workflow', 'review', source, '--json').stdout)
            assert review['name'] == 'careful' and review['commit'] == first, review
            assert review['instructions']['manager'] == 'Merge after at most {{review_rounds}} review rounds.', review
            assert review['roles']['reviewer']['instructions'] == 'Approve or list fixes.', review
            assert review['params'] == {'review_rounds': 10}, review
            assert review['team'] == {'harness': 'omp', 'omp': {'model': 'fixture-model', 'effort': 'low'}}, review
            shown = vendetta('workflow', 'review', source).stdout
            assert 'Commit as you go.' in shown and 'role reviewer (as member)' in shown, shown
            assert table('careful') is None and not (data / 'careful').exists()

            # Install: refused without a terminal's yes, then pinned to the commit seen.
            refused = vendetta('workflow', 'install', source, check=False)
            assert refused.returncode != 0 and '--yes' in refused.stderr, refused.stderr
            assert table('careful') is None
            # Not the owner: a detached caller with no terminal.
            frame = owned_worker.call_without_terminal(
                env, 'workflow_install', {'source': source, 'commit': first})
            assert 'owner' in json.dumps(frame.get('error')), frame
            assert table('careful') is None
            # A commit other than the source's is refused as changed.
            stale = control.call('workflow_install', {'source': source, 'commit': '0' * 40}, error=True,
                                 timeout=180)
            assert 'changed' in json.dumps(stale), stale
            vendetta('workflow', 'install', source, '--yes')
            careful = table('careful')
            assert careful == {'source': source}, careful
            assert config.read_text().startswith("# the owner's\n[master]\n"), config.read_text()
            assert '[workflows.default]\nenabled = false' in config.read_text(), config.read_text()
            record = json.loads((data / 'careful/install.json').read_text())
            assert record['commit'] == first, record
            assert (data / 'careful' / first[:12] / 'reviewer.md').read_text() == 'Approve or list fixes.\n'

            listed = json.loads(vendetta('workflow', 'list', '--json').stdout)
            default = listed[0]
            assert default['name'] == 'default' and default['builtin'] and not default['enabled'], default
            assert [(e['name'], e['enabled'], e['commit']) for e in listed[1:]] == [('careful', True, first)], listed

            # Applied: params filled in, the role's text, the team's settings.
            effective = control.call('workflow_effective', {'project': 'shop', 'roles': ['manager']})
            text = effective['text']
            assert 'Merge after at most 10 review rounds.' in text, text
            assert 'Commit as you go.' in text and 'Report with' not in text, text
            assert f'## careful ({source} at {first[:12]})' in text, text
            assert 'conflict' not in text, text
            settings = effective['settings']
            assert settings['harness'] == {'value': 'omp', 'from': 'careful'}, settings
            assert settings['efforts']['omp'] == {'value': 'low', 'from': 'careful'}, settings
            assert settings['max_members'] == {'value': 4, 'from': 'careful'}, settings
            agent = control.call('workflow_effective', {'project': 'shop', 'roles': ['agent']})
            assert agent['text'].count('Commit as you go.') == 1 and 'Merge' not in agent['text'], agent

            # A local folder, live, for one project, after the global one.
            local = root / 'mine'
            local.mkdir()
            (local / 'vendetta-workflow.toml').write_text(LOCAL)
            (local / 'manager.md').write_text('Ship the shop on Fridays.\n')
            vendetta('workflow', 'install', str(local), '--live', '--project', 'shop')
            assert table('shop-rules') == {'path': str(local), 'projects': ['shop']}, table('shop-rules')
            text = control.call('workflow_effective', {'project': 'shop', 'roles': ['manager']})['text']
            assert text.index('## careful') < text.index('## shop-rules'), text
            assert 'ask the owner which holds' in text, text
            member = control.call('workflow_effective', {'project': 'shop', 'roles': ['member']})['text']
            assert 'ask your managers' not in member or 'shop-rules' not in member, member
            other = control.call('workflow_effective', {'project': 'other', 'roles': ['manager']})['text']
            assert 'shop-rules' not in other and 'careful' in other, other
            settings = control.call('workflow_effective', {'project': 'shop', 'roles': ['manager']})['settings']
            assert settings['efforts']['omp'] == {'value': 'high', 'from': 'shop-rules'}, settings
            assert settings['models']['omp'] == {'value': 'fixture-model', 'from': 'careful'}, settings
            # Read live: an edit shows within seconds, with no reload.
            (local / 'manager.md').write_text('Ship the shop on Mondays.\n')
            wait_for(lambda: 'Mondays' in control.call(
                'workflow_effective', {'project': 'shop', 'roles': ['manager']})['text'], 'the live edit')

            # The owner's own text, params, scope, roles, order, and switch.
            owner_text = root / 'add.md'
            owner_text.write_text('Ask before force-pushing.\n')
            vendetta('workflow', 'add', 'careful', 'manager', str(owner_text))
            vendetta('workflow', 'param', 'careful', 'review_rounds', '3')
            careful = table('careful')
            assert careful['add'] == {'manager': 'Ask before force-pushing.\n'}, careful
            assert careful['params'] == {'review_rounds': 3}, careful
            text = control.call('workflow_effective', {'project': 'shop', 'roles': ['manager']})['text']
            assert 'at most 3 review rounds.\n\nAsk before force-pushing.' in text, text
            refused = vendetta('workflow', 'param', 'careful', 'nothing', '1', check=False)
            assert refused.returncode != 0 and 'no param nothing' in refused.stderr, refused.stderr
            vendetta('workflow', 'scope', 'careful', '--role', 'member')
            text = control.call('workflow_effective', {'project': 'shop', 'roles': ['manager']})['text']
            assert 'careful' not in text and 'Mondays' in text, text
            vendetta('workflow', 'scope', 'careful', '--role', 'manager', '--role', 'member', '--order', '-1')
            vendetta('workflow', 'scope', 'shop-rules', '--all', '--order', '-5')
            text = control.call('workflow_effective', {'project': 'other', 'roles': ['manager']})['text']
            assert text.index('## shop-rules') < text.index('## careful'), text
            vendetta('workflow', 'disable', 'shop-rules')
            assert table('shop-rules')['enabled'] is False
            text = control.call('workflow_effective', {'project': 'shop', 'roles': ['manager']})['text']
            assert 'shop-rules' not in text, text
            vendetta('workflow', 'enable', 'shop-rules')
            assert 'enabled' not in table('shop-rules'), table('shop-rules')

            # An edit by hand reloads.
            config.write_text(config.read_text().replace('[workflows.shop-rules]\n',
                                                         '[workflows.shop-rules]\nenabled = false\n'))
            wait_for(lambda: not next(e for e in control.call('workflows')['workflows']
                                      if e['name'] == 'shop-rules')['enabled'], 'the reload')

            # An update: its diff, the owner's settings kept, the old files gone.
            (folder / 'member.md').write_text('Report with the result first, then the risk.\n')
            git(repo, 'commit', '-q', '-am', 'second')
            second = git(repo, 'rev-parse', 'HEAD').strip()
            check = vendetta('workflow', 'update', 'careful', '--check').stdout
            assert '+Report with the result first, then the risk.' in check, check
            assert '-Report with the result first.' in check, check
            assert json.loads((data / 'careful/install.json').read_text())['commit'] == first
            stale = control.call('workflow_update', {'name': 'careful', 'commit': first}, error=True, timeout=180)
            assert 'changed' in json.dumps(stale), stale
            vendetta('workflow', 'update', 'careful', '--yes')
            assert json.loads((data / 'careful/install.json').read_text())['commit'] == second
            assert not (data / 'careful' / first[:12]).exists() and (data / 'careful' / second[:12]).exists()
            careful = table('careful')
            assert careful['add'] and careful['params'] == {'review_rounds': 3}, careful
            assert careful['roles'] == ['manager', 'member'] and careful['order'] == -1, careful
            member = control.call('workflow_effective', {'project': 'x', 'roles': ['member']})['text']
            assert 'then the risk' in member, member

            # Settings → Workflows: the same, from the apps.
            def page():
                return control.call('ui_page', {'plugin': 'vendetta', 'page': 'workflows'})

            def nodes():
                try:
                    return page()['nodes']
                except AssertionError:
                    return {}

            def press(node, item=None, choice=None, fields=None):
                params = {'plugin': 'vendetta', 'page': 'workflows', 'node': node}
                if item is not None:
                    params['item'] = item
                if choice is not None:
                    params['choice'] = choice
                if fields is not None:
                    params['context'] = {'fields': fields}
                return control.call('ui_call', params, timeout=180)

            shown = wait_for(lambda: 'index:plain' in nodes() and nodes(), 'the Workflows page and its index')
            row = shown['installed:careful']
            assert row['value'] is True and 'manager, member' in row['detail'], row
            assert shown['installed:careful:manager:text:0']['text'].startswith('Merge after at most'), shown
            assert shown['index:plain']['actions'][0]['label'] == 'Review', shown['index:plain']
            # The owner's text for a part, many lines, from its edit.
            press('installed:careful:member', item=0, choice=0, fields={'text': 'Line one.\nLine two.'})
            assert table('careful')['add']['member'] == 'Line one.\nLine two.', table('careful')
            member = control.call('workflow_effective', {'project': 'x', 'roles': ['member']})['text']
            assert 'Line one.\nLine two.' in member, member
            # Scope and order from its fields.
            press('installed:careful', item=0, choice=0,
                  fields={'projects': 'shop, web', 'skip': '', 'roles': 'manager', 'order': '2'})
            careful = table('careful')
            assert careful['projects'] == ['shop', 'web'] and careful['roles'] == ['manager'], careful
            assert careful['order'] == 2, careful
            # Off and on.
            press('installed:careful')
            assert table('careful')['enabled'] is False
            press('installed:careful')
            assert 'enabled' not in table('careful')
            # Review from the index: the whole text shown, then installed at that commit, to a project.
            press('index:plain', item=0)

            def waiting():
                return next((key for key, node in nodes().items()
                             if key.startswith('job:') and node.get('status') == 'Waiting for you'), None)
            job = wait_for(waiting, 'the review to confirm', timeout=120)
            shown = nodes()
            assert any(node.get('text') == 'Say what you changed.\n'
                       for key, node in shown.items() if key.startswith(job + ':file:')), shown
            press(job, item=0, choice=0, fields={'projects': 'shop'})
            assert table('plain')['projects'] == ['shop'], table('plain')
            assert 'Say what you changed.' in control.call(
                'workflow_effective', {'project': 'shop', 'roles': ['agent']})['text']
            # An update from the page: its changes, then the new commit.
            (plain / 'agent.md').write_text('Say what you changed and why.\n')
            git(repo, 'commit', '-q', '-am', 'plain two')
            third = git(repo, 'rev-parse', 'HEAD').strip()
            shown = wait_for(lambda: 'installed:plain' in nodes() and nodes(), 'plain installed on the page')
            press('installed:plain', item=1)
            job = wait_for(waiting, 'the update to confirm', timeout=120)
            changes = ''.join(node.get('text', '') for key, node in nodes().items()
                              if key.startswith(job + ':change:'))
            assert '+Say what you changed and why.' in changes, changes
            press(job, item=0, choice=0)
            assert json.loads((data / 'plain/install.json').read_text())['commit'] == third
            assert table('plain')['projects'] == ['shop'], 'an update keeps the scope'
            # Not the owner: refused.
            frame = owned_worker.call_without_terminal(
                env, 'ui_call', {'plugin': 'vendetta', 'page': 'workflows', 'node': 'installed:plain'})
            assert 'owner' in json.dumps(frame.get('error')), frame
            # Remove, from the page.
            press('installed:plain', item=2, choice=0)
            assert table('plain') is None and not (data / 'plain').exists()
            print('PASS the Workflows page: the owner\'s text, scope, on and off, review, install, update, remove')

            # Remove: files and table.
            vendetta('workflow', 'remove', 'careful', '--yes')
            assert table('careful') is None and not (data / 'careful').exists()
            assert [e['name'] for e in control.call('workflows')['workflows']] == ['default', 'shop-rules']
            vendetta('workflow', 'remove', 'shop-rules', '--yes')
            assert local.exists(), 'a live folder is the owner\'s: it stays'

            # A table that does not check is refused before the worker takes it.
            config.write_text(config.read_text() + '\n[workflows.bad]\nsource = "a/b"\npath = "/p"\n')
            checked = vendetta('config', 'check', check=False)
            assert checked.returncode != 0 and 'a source or a path' in checked.stdout + checked.stderr, checked
            control.close()
    print('Workflows: review, install, stacking, settings, update, and remove pass')


if __name__ == '__main__':
    main()
