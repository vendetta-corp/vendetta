#!/usr/bin/env python3
"""The owner's skill library through an owned worker with no coordinator, on
owned folders and local repositories.

Checks: the built-in skills are always listed and cannot be removed; review
prints a source whole and installs nothing; install pins the commit reviewed
and is refused when the source moved, without --yes or a terminal, and to a
caller that is not the owner; a source with user info is listed without it and
still installed and updated by what the listing shows; a flagged file installs only confirmed by its
path and SHA-256; the skill reaches the host target's folder in Claude's
plugin layout as a read-only copy, and an update swaps it and removes the
old copy; a live folder is read as it changes; a skill linked from a git checkout is imported without the checkout losing a file; the CLI's import without a confirmation removes nothing and says why a blocked or stdio server is not taken; remove takes it away.

Usage, after cargo build --profile itest --locked: tests/skills_library.py
"""
import json
import re
import os
from pathlib import Path
import stat
import subprocess
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
from fixtures import build, real_harness, waiting  # noqa: E402
import owned_worker  # noqa: E402

BINARY = build.BIN / 'vendetta'
BUILT_IN = ['vendetta', 'vendetta-alerts', 'vendetta-pages', 'vendetta-teams']


def wait_for(predicate, description, timeout=30):
    return waiting.wait(predicate, description, timeout, every=.1)


def git(folder, *args):
    return subprocess.run(['git', '-C', str(folder), *args], check=True, capture_output=True, text=True,
                          env={**os.environ, 'GIT_AUTHOR_NAME': 't', 'GIT_AUTHOR_EMAIL': 't@t',
                               'GIT_COMMITTER_NAME': 't', 'GIT_COMMITTER_EMAIL': 't@t'}).stdout


def skill(folder, name, text):
    (folder / name).mkdir(parents=True, exist_ok=True)
    (folder / name / 'SKILL.md').write_text(f'---\nname: {name}\ndescription: {name} skill\n---\n{text}\n')


def main():
    assert BINARY.exists(), 'Build first: cargo build --profile itest --locked'
    with tempfile.TemporaryDirectory(prefix='vt-sk-', dir='/tmp') as temporary:
        root = Path(temporary)
        env = {key: value for key, value in os.environ.items() if (not key.startswith(('TMUX', 'VENDETTA')) or key in ('VENDETTA_TEST_HARNESS_HOME', 'VENDETTA_OWN_FOLDERS'))}
        for variable in ('XDG_STATE_HOME', 'XDG_CONFIG_HOME', 'XDG_CACHE_HOME', 'XDG_DATA_HOME', 'XDG_RUNTIME_DIR'):
            directory = root / variable.split('_')[1].lower()
            directory.mkdir(mode=0o700)
            env[variable] = str(directory)
        env['VENDETTA_TEST_SHARE_REREAD_MS'] = '200'
        # A stub omp: its config is a folder of ours, which the omp harness plugin reads and edits.
        # Every harness's tools folders are under this home (VENDETTA_TEST_HARNESS_HOME), never the user's.
        harness_home = root / 'harness-home'
        env['VENDETTA_TEST_HARNESS_HOME'] = str(harness_home)
        omp = harness_home / '.omp/agent'
        omp.mkdir(parents=True)
        real_before = real_harness.snapshot()
        skill(omp / 'skills', 'harnessed', 'in a harness')
        skill(omp / 'skills', 'already', 'in a harness and the library')
        (omp / 'mcp.json').write_text(json.dumps({'mcpServers': {
            'shop': {'type': 'http', 'url': 'https://shop.example/mcp'},
            'plain': {'type': 'http', 'url': 'http://plain.example/mcp'},
            'locked': {'type': 'http', 'url': 'https://locked.example/mcp', 'headers': {'X-Api-Key': 'abc'}},
            'tool': {'type': 'stdio', 'command': 'node', 'args': ['x.js']}}}, indent=2))
        env['VENDETTA_TEST_TOOLS_REPORT_MS'] = '200'
        config = Path(env['XDG_CONFIG_HOME']) / 'vendetta/config.toml'
        config.parent.mkdir()
        # A table runs a harness plugin whatever PATH holds: a runner with no omp, claude or codex has them.
        config.write_text('[plugins.tools]\n[plugins.harness-omp]\n[plugins.harness-claude]\n[plugins.harness-codex]\n')
        shared = Path(env['XDG_STATE_HOME']) / 'vendetta/tools/host/vendetta-tools/shared'

        repo = root / 'repo'
        skill(repo / 'skills', 'pass', 'v1')
        skill(repo / 'skills', 'other', 'other')
        git(repo, 'init', '-q', '-b', 'main')
        git(repo, 'add', '.')
        git(repo, 'commit', '-q', '-m', 'first')
        first = git(repo, 'rev-parse', 'HEAD').strip()
        source = f'{repo}//skills'

        gitconfig = root / 'gitconfig'
        gitconfig.write_text(f'[url "file://{repo}"]\n'
                             '\tinsteadOf = https://me:invented-pw@git.example.test/o/skills.git\n')
        env['GIT_CONFIG_GLOBAL'] = str(gitconfig)

        def vendetta(*args, check=True):
            ran = subprocess.run([str(BINARY), '--config', str(config), *args], env=env, capture_output=True,
                                 text=True, stdin=subprocess.DEVNULL, timeout=180)
            assert not check or ran.returncode == 0, (args, ran.stdout, ran.stderr)
            return ran

        def listed():
            return {row['name']: row for row in json.loads(vendetta('skill', 'list', '--json').stdout)['skills']}

        socket = root / 'tmux.sock'
        log = root / 'worker.log'
        with owned_worker.worker(BINARY, socket, config, env, log):
            control = owned_worker.Control(env)

            # The library answers once its plugin runs; the built-ins are there, and Vendetta's.
            wait_for(lambda: vendetta('skill', 'list', check=False).returncode == 0, 'the library answers')
            wait_for(lambda: sorted(listed()) == BUILT_IN, 'the built-in skills are listed')
            assert all(row['builtin'] for row in listed().values())
            refused = vendetta('skill', 'remove', 'vendetta', '--yes', check=False)
            assert refused.returncode != 0 and 'built in' in refused.stderr, refused.stderr
            wait_for(lambda: all((shared / 'skills' / name / 'SKILL.md').is_file() for name in BUILT_IN),
                     'the built-in skills reach the host folder')
            assert (shared / '.claude-plugin/plugin.json').is_file()

            # Review prints the source whole and installs nothing.
            review = json.loads(vendetta('skill', 'review', source, '--json').stdout)
            assert review['commit'] == first, review
            assert [skill['name'] for skill in review['skills']] == ['other', 'pass'], review
            assert 'v1' in vendetta('skill', 'review', source).stdout
            assert 'pass' not in listed()

            # Install: a yes is needed, the owner alone decides, and the commit is the one seen.
            refused = vendetta('skill', 'install', source, '--skill', 'pass', check=False)
            assert refused.returncode != 0 and '--yes' in refused.stderr, refused.stderr
            frame = owned_worker.call_without_terminal(
                env, 'skill_install', {'source': source, 'commit': first, 'names': ['pass']})
            assert 'owner' in json.dumps(frame.get('error')), frame
            stale = control.call('skill_install', {'source': source, 'commit': '0' * 40, 'names': ['pass']},
                                 error=True, timeout=180)
            assert 'changed' in json.dumps(stale), stale
            assert 'pass' not in listed()
            vendetta('skill', 'install', source, '--skill', 'pass', '--yes')
            row = listed()['pass']
            assert row['commit'] == first and row['source'] == source, row
            copy = shared / 'skills/pass'
            wait_for(lambda: (copy / 'SKILL.md').is_file() and 'v1' in (copy / 'SKILL.md').read_text(),
                     'the skill reaches the host folder')
            assert stat.S_IMODE((copy / 'SKILL.md').stat().st_mode) == 0o444
            assert (copy.resolve().parent).name == 'store', copy.resolve()
            again = vendetta('skill', 'install', source, '--skill', 'pass', '--yes', check=False)
            assert again.returncode != 0 and 'already' in again.stderr, again.stderr

            # Update: the diff is shown, the old copy goes.
            old_copy = copy.resolve()
            skill(repo / 'skills', 'pass', 'v2')
            git(repo, 'commit', '-qam', 'second')
            second = git(repo, 'rev-parse', 'HEAD').strip()
            shown = vendetta('skill', 'update', 'pass', '--check').stdout
            assert 'changed' in shown and second in shown, shown
            vendetta('skill', 'update', 'pass', '--yes')
            assert listed()['pass']['commit'] == second
            wait_for(lambda: 'v2' in (copy / 'SKILL.md').read_text() and not old_copy.exists(),
                     'the update swaps the copy and removes the old one')

            # A source with user info is listed and reviewed without it, and fetched with it: by
            # its review's own words and by what the listing shows. Git finds this one with it alone.
            shown = 'https://git.example.test/o/skills.git//more'
            with_login = shown.replace('https://', 'https://me:invented-pw@')
            for name in ('one', 'two'):
                skill(repo / 'more', name, f'{name} of a private repository')
            git(repo, 'add', '.')
            git(repo, 'commit', '-qm', 'more')
            vendetta('skill', 'install', with_login, '--skill', 'one', '--yes')
            assert listed()['one']['source'] == shown, listed()['one']
            assert json.loads(vendetta('skill', 'review', shown, '--json').stdout)['source'] == shown
            vendetta('skill', 'install', shown, '--skill', 'two', '--yes')
            skill(repo / 'more', 'two', 'changed')
            git(repo, 'commit', '-qam', 'two changed')
            vendetta('skill', 'update', 'two', '--yes')
            print('PASS  a source with user info is listed without it, and reviewed, installed and updated by it')

            # A flagged file installs only confirmed by its path and digest.
            skill(repo / 'skills', 'keyed', 'has a key')
            (repo / 'skills/keyed/.env').write_text('A=1\n')
            git(repo, 'add', '.')
            git(repo, 'commit', '-qm', 'keyed')
            # The prompt names it as --confirm takes it: relative to the source, which holds several.
            flagged = vendetta('skill', 'install', source, '--skill', 'keyed', '--yes', check=False)
            digest = [file['sha256'] for skill_ in json.loads(vendetta('skill', 'review', source, '--json').stdout)['skills']
                      if skill_['name'] == 'keyed' for file in skill_['files'] if file['path'] == '.env'][0]
            assert flagged.returncode != 0 and f'--confirm keyed/.env:{digest}' in flagged.stderr, flagged.stderr
            inner = vendetta('skill', 'install', source, '--skill', 'keyed', '--yes', '--confirm', f'.env:{digest}',
                             check=False)
            assert inner.returncode != 0 and 'keyed' not in listed(), inner.stderr
            vendetta('skill', 'install', source, '--skill', 'keyed', '--yes', '--confirm', f'keyed/.env:{digest}')
            assert 'keyed' in listed()

            # A live folder is read as it changes.
            mine = root / 'mine'
            skill(root, 'mine', 'live one')
            (mine / 'notes').mkdir()
            (mine / 'notes/.env').write_text('B=1\n')
            # A folder that is one skill: the path is the skill's own.
            flagged = vendetta('skill', 'install', str(mine), '--live', '--yes', check=False)
            pasted = re.search(r'--confirm (notes/\.env:[0-9a-f]{64})', flagged.stderr)
            assert flagged.returncode != 0 and pasted, flagged.stderr
            vendetta('skill', 'install', str(mine), '--live', '--yes', '--confirm', pasted.group(1))
            live = shared / 'skills/mine/SKILL.md'
            wait_for(lambda: live.is_file() and 'live one' in live.read_text(), 'the live skill is delivered')
            skill(root, 'mine', 'live two')
            wait_for(lambda: 'live two' in live.read_text(), 'a change to the live folder is delivered')

            # Import copies a folder of a harness into the library once and checks it; a
            # folder outside the harnesses' skills folders (a repository checkout a link
            # points at) is never removed, and a request to is refused whole.
            taken = root / 'taken'
            skill(taken, 'imported', 'taken from a harness')
            refused = control.call(
                'skill_import', {'skills': [{'name': 'imported', 'folder': str(taken / 'imported'),
                                             'remove_real': True}]}, error=True, timeout=180)
            assert 'outside' in json.dumps(refused), refused
            assert 'imported' not in listed()
            # The folders a worker may remove from are the test home's, never the real home's:
            # a fake real home's harness skills folders (and an entry listed beside them) stay.
            fake_real = root / 'fake-real-home'
            for folder in ('.agents/skills', '.claude/skills', '.codex/skills', '.config/opencode/skills'):
                skill(fake_real / folder, 'decoy', 'the owner\'s')
            before_real = sorted(str(path) for path in fake_real.rglob('*'))
            for folder in ('.agents/skills', '.claude/skills', '.codex/skills', '.config/opencode/skills'):
                decoy = fake_real / folder / 'decoy'
                refused = control.call(
                    'skill_import', {'skills': [{'name': 'decoy', 'folder': str(decoy), 'remove_real': True}]},
                    error=True, timeout=180)
                assert 'outside' in json.dumps(refused), refused
            assert sorted(str(path) for path in fake_real.rglob('*')) == before_real, 'a real-home entry changed'
            assert 'decoy' not in listed()
            done = control.call('skill_import', {'skills': [{'name': 'imported', 'folder': str(taken / 'imported')}]},
                                timeout=180)
            assert [row['name'] for row in done['installed']] == ['imported'] and done['removed'] == [], done
            assert (taken / 'imported/SKILL.md').is_file()
            wait_for(lambda: (shared / 'skills/imported/SKILL.md').is_file()
                     and 'taken from a harness' in (shared / 'skills/imported/SKILL.md').read_text(),
                     'the imported skill is delivered')
            twice = control.call('skill_import', {'skills': [{'name': 'imported', 'folder': str(taken / 'imported')}]},
                                 error=True, timeout=180)
            assert 'already' in json.dumps(twice), twice

            # Through the worker: what the harness holds is removed from it only after the library
            # has it, and only what was imported.
            def omp_skills():
                return sorted(path.name for path in (omp / 'skills').iterdir())

            def omp_servers():
                # Not `vendetta`: the gateway entry omp's registration of the host folder adds.
                return sorted(name for name in json.loads((omp / 'mcp.json').read_text())['mcpServers']
                              if name != 'vendetta')

            listing = control.call('tools_harness_import', {'op': 'list', 'harness': 'omp'}, timeout=60)
            held = listing['results']['omp']
            assert sorted(item['name'] for item in held['skills']) == ['already', 'harnessed'], held
            assert {item['name']: item['state'] for item in held['servers']} == {
                'shop': 'importable', 'plain': 'importable', 'locked': 'blocked', 'tool': 'not_importable'}, held
            # The CLI's import without a confirmation removes nothing, and lists what it cannot take
            # (blocked and stdio servers) with the reason.
            before = ((omp / 'mcp.json').read_text(), omp_skills(), sorted(listed()))
            skills_run = vendetta('skill', 'import', check=False)
            assert skills_run.returncode != 0, skills_run.stdout
            servers_run = vendetta('mcp', 'import', check=False)
            assert servers_run.returncode != 0, servers_run.stdout
            assert before == ((omp / 'mcp.json').read_text(), omp_skills(), sorted(listed())), \
                'an unconfirmed import changed something'
            for name in ('locked', 'tool'):
                line = next((line for line in servers_run.stderr.splitlines()
                             if line.startswith(f'Not taken, {name}: ')), None)
                assert line and len(line) > len(f'Not taken, {name}: ') + 3, (name, servers_run.stderr)
            assert 'shop' in servers_run.stdout and 'plain' in servers_run.stdout, servers_run.stdout
            assert 'harnessed' in skills_run.stdout, (skills_run.stdout, skills_run.stderr)
            # (A live install of a folder a harness scans is refused: import::refuse_harness_folder's test.)
            skill(root / 'mine', 'already', 'already in the library')
            vendetta('skill', 'install', str(root / 'mine/already'), '--live', '--yes')
            # A skill the library refuses leaves the harness as it was.
            refused = control.call('skill_import', {'skills': [
                {'name': 'harnessed', 'folder': str(omp / 'skills/harnessed')},
                {'name': 'already', 'folder': str(omp / 'skills/already')}]}, error=True, timeout=180)
            assert 'already' in json.dumps(refused), refused
            assert omp_skills() == ['already', 'harnessed'] and 'harnessed' not in listed()
            done = control.call('skill_import', {'skills': [
                {'name': 'harnessed', 'folder': str(omp / 'skills/harnessed'),
                 'remove': [str(omp / 'skills/harnessed')]}]}, timeout=180)
            assert [row['name'] for row in done['installed']] == ['harnessed'], done
            assert 'harnessed' in listed() and omp_skills() == ['already'], (done, omp_skills())
            assert done['harnesses']['omp']['removed']['skills'] == ['harnessed'], done
            # A harness holding none of a name says nothing of it, and none lists a name twice.
            for reply in done['harnesses'].values():
                assert all(row['why'] != 'not found' for row in reply.get('skipped', [])), done
                assert len({row['name'] for row in reply.get('skipped', [])}) == len(reply.get('skipped', [])), done
            # A name the library holds copies nothing, refuses --from, and removes only the listed copy
            # (this one differs from the library's), by its path.
            before = {name: row['hash'] for name, row in listed().items()}
            refused = vendetta('skill', 'import', 'already', '--from', 'omp', '--yes', check=False)
            assert refused.returncode != 0 and 'already in the library' in refused.stderr, refused.stderr
            assert omp_skills() == ['already']
            held_run = vendetta('skill', 'import', 'already', '--yes')
            assert 'differs from the library' in held_run.stdout and 'will be removed' in held_run.stdout, held_run.stdout
            assert omp_skills() == [] and {name: row['hash'] for name, row in listed().items()} == before
            skill(omp / 'skills', 'already', 'in a harness')
            # A server the library takes goes from the harness; one it refuses, a blocked one and a
            # stdio one stay.
            done = control.call('mcp_import', {'names': ['shop', 'plain', 'locked', 'tool']}, timeout=180)
            assert [row['name'] for row in done['installed']] == ['shop'], done
            library = json.loads(vendetta('mcp', 'list', '--json').stdout)
            assert [server['name'] for server in library['servers']] == ['shop'], library
            assert omp_servers() == ['locked', 'plain', 'tool'], omp_servers()
            assert sorted(item['name'] for item in done['skipped']) == ['locked', 'plain', 'tool'], done

            # A skill whose real folder is in a git checkout (omp's entry is a link into a dotfiles
            # repository, as with ~/.agents): imported through the worker, only the harness's link
            # goes; the checkout keeps every file, and the CLI says where it is.
            dotfiles = root / 'dotfiles'
            skill(dotfiles / 'skills', 'dotted', 'kept in dotfiles')
            git(dotfiles, 'init', '-q', '-b', 'main')
            git(dotfiles, 'add', '.')
            git(dotfiles, 'commit', '-q', '-m', 'dotfiles')
            (omp / 'skills/dotted').symlink_to(dotfiles / 'skills/dotted')
            kept = sorted(str(path.relative_to(dotfiles)) for path in dotfiles.rglob('*')
                          if '.git' not in path.relative_to(dotfiles).parts)
            run = vendetta('skill', 'import', 'dotted', '--yes')
            assert 'dotted' in listed(), (run.stdout[-900:], run.stderr[-600:], sorted(listed()))
            assert f'omp: dotted: kept: in a git checkout ({dotfiles.resolve()})' in run.stdout, run.stdout
            assert 'entries removed' not in run.stdout and 'Removed ' not in run.stdout, run.stdout
            assert (omp / 'skills/dotted').is_symlink(), 'the entry that points into a git tree went'
            assert (dotfiles / 'skills/dotted/SKILL.md').read_text().count('kept in dotfiles') == 1
            assert kept == sorted(str(path.relative_to(dotfiles)) for path in dotfiles.rglob('*')
                                  if '.git' not in path.relative_to(dotfiles).parts), 'the checkout lost a file'
            assert git(dotfiles, 'status', '--porcelain').strip() == '', 'the checkout changed'
            # One held by no harness (as `~/.agents/skills` is read by none) is reported kept too.
            skill(dotfiles / 'skills', 'solo', 'only in dotfiles')
            git(dotfiles, 'add', '.')
            git(dotfiles, 'commit', '-q', '-m', 'solo')
            twice = control.call('skill_import', {'skills': [
                {'name': 'solo', 'folder': str(dotfiles / 'skills/solo')},
                {'name': 'solo', 'folder': str(dotfiles / 'skills/solo')}]}, error=True, timeout=180)
            assert 'twice' in json.dumps(twice) and 'solo' not in listed(), twice
            done = control.call('skill_import', {'skills': [
                {'name': 'solo', 'folder': str(dotfiles / 'skills/solo'),
                 'remove': [str(dotfiles / 'skills/solo')]}]}, timeout=180)
            assert done['harnesses']['agents']['skipped'] == [
                {'name': 'solo', 'why': f'kept: in a git checkout ({dotfiles.resolve()})'}], done
            assert (dotfiles / 'skills/solo/SKILL.md').is_file()

            # Remove takes it from the library and the folder.
            vendetta('skill', 'remove', 'pass', '--yes')
            wait_for(lambda: not copy.exists() and 'pass' not in listed(), 'the removed skill is gone')
            assert not list((shared / 'store').glob('*/SKILL.md')) or all(
                'v2' not in path.read_text() for path in (shared / 'store').glob('*/SKILL.md')
                if 'pass skill' in path.read_text())
        # The worker registered the host's folder in the harnesses' own home, and the user's stayed as it was.
        registered = (harness_home / '.claude/settings.json').read_text()
        assert 'CLAUDE_CODE_PLUGIN_DIRS' in registered and str(root) in registered, registered
        assert (harness_home / '.codex/config.toml').is_file()
        assert real_harness.changed(real_before) == [], real_harness.changed(real_before)
    print('PASS skills library')


if __name__ == '__main__':
    main()
