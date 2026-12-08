#!/usr/bin/env python3
"""The scrub hooks (.githooks, scripts/scrub/check.py) on owned repositories with stand-in
private rules: a commit, a merge, a message, and a push that would publish private text or
a secret are refused, name the rule and never the text, and change nothing; clean ones
pass; CI's `range` check finds the same. Owned temporary repositories only."""
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]
CHECK = ROOT / 'scripts/scrub/check.py'
WORD = 'quokkaville'


def env(rules):
    return {**{k: v for k, v in os.environ.items() if not k.startswith('GIT_')},
            'GIT_CONFIG_GLOBAL': '/dev/null', 'GIT_CONFIG_NOSYSTEM': '1', 'VENDETTA_SCRUB_RULES': str(rules)}


def git(repo, rules, *args, ok=True):
    done = subprocess.run(['git', '-C', str(repo), '-c', 'user.name=T', '-c', 'user.email=t@example.invalid',
                           '-c', 'commit.gpgsign=false', '-c', f'core.hooksPath={ROOT / ".githooks"}', *args],
                          capture_output=True, text=True, env=env(rules), timeout=60)
    assert (done.returncode == 0) == ok, (args, done)
    return done


def refused(done):
    assert 'scrub: refused' in done.stderr or 'gitleaks found' in done.stderr, done
    assert WORD not in done.stderr.lower() and 'ghp_' not in done.stderr, done.stderr


def main():
    if not shutil.which('gitleaks'):
        sys.exit('tests/scrub_hooks.py: gitleaks is not on PATH')
    with tempfile.TemporaryDirectory(prefix='vendetta-scrub-') as tmp:
        tmp = Path(tmp)
        rules = tmp / 'rules'
        rules.mkdir()
        (rules / 'gate.txt').write_text(f'{WORD}\n\\bsecretplace\\b\n')
        (rules / 'replace.txt').write_text('Zebrafield==>Example\nregex:fern\\d+==>fern\n')
        (rules / 'messages.txt').write_text('Private Tale==>A tale\n')
        (rules / 'paths.txt').write_text('private/\n')
        (rules / 'strip.txt').write_text('')
        repo, remote = tmp / 'repo', tmp / 'remote.git'
        subprocess.run(['git', 'init', '-q', '--bare', '-b', 'main', str(remote)], check=True, env=env(rules))
        git(tmp, rules, 'init', '-q', '-b', 'main', str(repo))
        git(repo, rules, 'remote', 'add', 'origin', str(remote))
        (repo / 'a.txt').write_text('hello\n')
        git(repo, rules, 'add', 'a.txt')
        git(repo, rules, 'commit', '-q', '-m', 'Start')
        git(repo, rules, 'push', '-q', 'origin', 'main')
        head = git(repo, rules, 'rev-parse', 'HEAD').stdout

        # Contents (gate, case-insensitive; replace literal and regex), paths, messages, secrets.
        for name, text in (('b.txt', f'see {WORD.upper()}\n'), ('c.txt', 'Zebrafield\n'), ('d.txt', 'fern42\n'),
                           ('private/e.txt', 'fine\n'), (f'{WORD}.txt', 'fine\n'),
                           ('f.py', 'TOKEN = "ghp_' + 'a1B2c3D4e5F6g7H8i9J0k1L2m3N4o5P6q7R8" \n')):
            path = repo / name
            path.parent.mkdir(exist_ok=True)
            path.write_text(text)
            git(repo, rules, 'add', name)
            refused(git(repo, rules, 'commit', '-q', '-m', 'Add', ok=False))
            git(repo, rules, 'rm', '-q', '--cached', name)
            path.unlink()
            assert git(repo, rules, 'rev-parse', 'HEAD').stdout == head
        (repo / 'g.txt').write_text('zebrafield, secretplaces\n')
        git(repo, rules, 'add', 'g.txt')
        refused(git(repo, rules, 'commit', '-q', '-m', 'A Private Tale', ok=False))
        assert (repo / 'g.txt').read_text() == 'zebrafield, secretplaces\n'
        git(repo, rules, 'commit', '-q', '-m', 'Clean')

        # A merge bringing private text in, made with --no-verify on its branch.
        git(repo, rules, 'checkout', '-q', '-b', 'side', 'HEAD~1')
        (repo / 'h.txt').write_text(f'{WORD}\n')
        git(repo, rules, 'add', 'h.txt')
        git(repo, rules, 'commit', '-q', '--no-verify', '-m', 'Side')
        side = git(repo, rules, 'rev-parse', 'HEAD').stdout.strip()
        git(repo, rules, 'checkout', '-q', 'main')
        refused(git(repo, rules, 'merge', '-q', '--no-ff', '-m', 'Merge side', 'side', ok=False))
        git(repo, rules, 'merge', '--abort')

        # A push with that commit is refused; the remote keeps its main.
        refused(git(repo, rules, 'push', '-q', 'origin', 'side', ok=False))
        refused(git(repo, rules, 'push', '-q', 'origin', 'side:main', ok=False))
        assert git(repo, rules, 'ls-remote', 'origin', 'main').stdout.split()[0] == head.strip()
        git(repo, rules, 'push', '-q', 'origin', 'main')

        # CI's check over a range, with the private rules and without them.
        done = subprocess.run([sys.executable, str(CHECK), 'range', side, '--not', 'main'], cwd=repo,
                              capture_output=True, text=True, env=env(rules))
        assert done.returncode == 1, done
        refused(done)
        done = subprocess.run([sys.executable, str(CHECK), 'range', side, '--not', 'main'], cwd=repo,
                              capture_output=True, text=True, env=env(tmp / 'none'))
        assert done.returncode == 0, done
    print('scrub hooks: ok')


if __name__ == '__main__':
    main()
