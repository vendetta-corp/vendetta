#!/usr/bin/env python3
"""Refuses commits and pushes that would publish private text. It never changes anything.

    check.py staged             what is staged (pre-commit, pre-merge-commit)
    check.py message FILE       a commit message (commit-msg)
    check.py push REMOTE        the refs git is pushing, read from stdin (pre-push)
    check.py range REV...       the commits `git rev-list REV...` names (CI)

Public rules live in the repository: `.gitleaks.toml` and `scripts/scrub/public.txt`
(forbidden path prefixes and blob IDs). Private rules stay outside it, in
$VENDETTA_SCRUB_RULES (default ~/.local/share/vendetta-publish), because they name what
they guard:
  gate.txt      extended regexes, case-insensitive, for contents, paths, and messages
  replace.txt   `TEXT==>...` or `regex:RE==>...`: TEXT or RE must not appear
  messages.txt  the same, for commit messages only
  paths.txt     path prefixes, one per line
  strip.txt     blob IDs
A finding names the place and the rule's file and line, never the text it matched.
With private rules present, gitleaks must be on PATH; without them it runs when found.
"""
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[2]
ZERO = '0' * 40


def needle(pattern):
    """The longest text every match of PATTERN contains, lowercased: a fast first check."""
    if '|' in pattern:
        return None
    best, run, i = '', '', 0
    while i < len(pattern):
        c = pattern[i]
        if c == '\\' and i + 1 < len(pattern):
            if pattern[i + 1] in '.-/\\:@#~ ':
                run += pattern[i + 1]
            else:
                best, run = max(best, run, key=len), ''
            i += 2
            continue
        if c in '.^$*+?{}[]()':
            # A quantifier makes the character before it optional.
            run = run[:-1] if c in '*?{' else run
            best, run = max(best, run, key=len), ''
        else:
            run += c
        i += 1
    best = max(best, run, key=len)
    return best.lower() if len(best) >= 3 else None


class Rule:
    def __init__(self, source, line, regex):
        self.source, self.line, self.regex = source, line, regex
        self.needle = needle(regex.pattern)

    def __str__(self):
        return f'{self.source}:{self.line}'


def lines(path):
    try:
        text = path.read_text(encoding='utf-8')
    except FileNotFoundError:
        return []
    return [(n, line) for n, line in enumerate(text.splitlines(), 1)
            if line.strip() and not line.lstrip().startswith('#')]


def replace_rules(path):
    rules = []
    for n, line in lines(path):
        left = line.split('==>', 1)[0]
        if left.startswith('regex:'):
            regex = re.compile(left[len('regex:'):])
        elif left.startswith('glob:'):
            continue
        else:
            regex = re.compile(re.escape(left.removeprefix('literal:')))
        rules.append(Rule(path.name, n, regex))
    return rules


class Rules:
    def __init__(self):
        self.private_dir = Path(os.environ.get('VENDETTA_SCRUB_RULES')
                                or Path.home() / '.local/share/vendetta-publish')
        private = self.private_dir if (self.private_dir / 'gate.txt').is_file() else None
        self.private = private is not None
        self.content, self.messages, self.paths, self.blobs = [], [], [], set()
        for n, line in lines(ROOT / 'scripts/scrub/public.txt'):
            kind, _, value = line.partition(' ')
            if kind == 'path':
                self.paths.append((f'public.txt:{n}', value.strip()))
            elif kind == 'blob':
                self.blobs.add(value.strip())
        if private:
            gate = [Rule('gate.txt', n, re.compile(line, re.IGNORECASE))
                    for n, line in lines(private / 'gate.txt')]
            replace = replace_rules(private / 'replace.txt')
            self.content = gate + replace
            self.messages = gate + replace + replace_rules(private / 'messages.txt')
            self.paths += [(f'paths.txt:{n}', line.strip()) for n, line in lines(private / 'paths.txt')]
            self.blobs |= {line.strip() for _, line in lines(private / 'strip.txt')}

    def text(self, rules, text):
        lower = text.lower()
        return next((rule for rule in rules if (rule.needle is None or rule.needle in lower)
                     and rule.regex.search(text)), None)

    def path(self, path):
        """(where, rule) when PATH is forbidden; a path that matches private text is not named."""
        for source, prefix in self.paths:
            if path == prefix.rstrip('/') or path.startswith(prefix if prefix.endswith('/') else prefix + '/'):
                return f'{path} (its path)', source
        rule = self.text(self.content, path)
        return rule and ('a path', str(rule))


def git(*args, binary=False):
    done = subprocess.run(['git', '-C', str(Path.cwd()), *args], capture_output=True, check=True)
    return done.stdout if binary else done.stdout.decode('utf-8', 'replace')


class Findings:
    def __init__(self, rules):
        self.rules, self.found = rules, []

    def add(self, where, rule):
        self.found.append(f'{where}: matches {rule}')

    def diff(self, args, label=''):
        """Added lines and paths of `git diff`/`git show` output, binary files whole."""
        path, number = None, 0
        out = git(*args, '--no-color', '--no-ext-diff', '-U0', '--src-prefix=a/', '--dst-prefix=b/',
                  binary=True).decode('utf-8', 'replace')
        for line in out.split('\n'):
            if line.startswith('+++ '):
                path = None if line == '+++ /dev/null' else line[6:]
                if path:
                    found = self.rules.path(path)
                    if found:
                        self.add(label + found[0], found[1])
            elif line.startswith('@@ '):
                match = re.match(r'@@ -\S+ \+(\d+)', line)
                number = int(match.group(1)) if match else 0
            elif line.startswith('+') and path is not None:
                rule = self.rules.text(self.rules.content, line[1:])
                if rule:
                    self.add(f'{label}{self.name(path)}:{number}', rule)
                number += 1
            elif line.startswith('Binary files '):
                match = re.match(r'Binary files (?:a/(.*)|/dev/null) and (?:b/(.*)|/dev/null) differ$', line)
                if match and match.group(2):
                    self.binary(match.group(2), label)

    def binary(self, path, label):
        found = self.rules.path(path)
        if found:
            self.add(label + found[0], found[1])

    def name(self, path):
        return 'a path' if self.rules.text(self.rules.content, path) else path

    def blob(self, label, path, data):
        rule = self.rules.text(self.rules.content, data.decode('utf-8', 'surrogateescape'))
        if rule:
            self.add(f'{label}{self.name(path)}', rule)

    def message(self, where, text):
        body = '\n'.join(line for line in text.split('\n') if not line.startswith('#'))
        rule = self.rules.text(self.rules.messages, body)
        if rule:
            self.add(where, rule)

    def report(self, what):
        if not self.found:
            return 0
        print(f'scrub: refused {what}; nothing was changed:', file=sys.stderr)
        for line in self.found[:50]:
            print(f'  {line}', file=sys.stderr)
        if len(self.found) > 50:
            print(f'  ... and {len(self.found) - 50} more', file=sys.stderr)
        where = f' and in {self.rules.private_dir}' if self.rules.private else ''
        print(f'Rules: .gitleaks.toml, scripts/scrub/public.txt{where}. '
              'Use the public wording and try again.', file=sys.stderr)
        return 1


def gitleaks(rules, args):
    tool = shutil.which('gitleaks')
    if not tool:
        if rules.private:
            print('scrub: gitleaks is not on PATH; install it to commit or push here', file=sys.stderr)
            return 1
        return 0
    done = subprocess.run([tool, *args, '-c', str(ROOT / '.gitleaks.toml'), '--no-banner', '--redact',
                           '--log-level', 'error'], cwd=Path.cwd())
    if done.returncode:
        print('scrub: gitleaks found a secret; nothing was changed', file=sys.stderr)
    return done.returncode


def staged(rules):
    findings = Findings(rules)
    findings.diff(['diff', '--cached', '--diff-filter=ACMR', '--find-renames'])
    for line in git('diff', '--cached', '--numstat', '-z', '--diff-filter=ACMR', '--no-renames').split('\0'):
        added, _, rest = line.partition('\t')
        if added == '-':
            path = rest.partition('\t')[2]
            findings.blob('', path, git('show', f':{path}', binary=True))
            blob = git('rev-parse', f':{path}').strip()
            if blob in rules.blobs:
                findings.add(findings.name(path), 'a stripped blob ID')
    return findings.report('the commit') or gitleaks(rules, ['git', '--pre-commit', '--staged', '.'])


def commits(rules, revs):
    """Checks every commit `git rev-list REVS` names; returns 0 when they are clean: their
    messages, the paths they add, and every blob they bring that the excluded side lacks."""
    ids = git('rev-list', *revs).split()
    if not ids:
        return 0
    findings = Findings(rules)
    log = git('log', '--no-walk=unsorted', '--format=%H%x00%B%x00', *ids).split('\0')
    for commit, message in zip(log[0::2], log[1::2]):
        findings.message(f'{commit.strip()[:9]} (message)', message)
    for path in sorted(set(git('log', '--format=', '--name-only', '--diff-filter=ACR', *revs).split('\n'))):
        found = path and rules.path(path)
        if found:
            findings.add(found[0], found[1])
    objects = [line.partition(' ') for line in git('rev-list', '--objects', *revs).split('\n') if line]
    batch = subprocess.run(['git', '-C', str(Path.cwd()), 'cat-file', '--batch'],
                           input=''.join(f'{oid}\n' for oid, _, _ in objects).encode(),
                           capture_output=True, check=True).stdout
    at = 0
    for oid, _, path in objects:
        header_end = batch.index(b'\n', at)
        _, kind, size = batch[at:header_end].decode().split()
        data = batch[header_end + 1:header_end + 1 + int(size)]
        at = header_end + 2 + int(size)
        if kind != 'blob':
            continue
        if oid in rules.blobs:
            findings.add(findings.name(path) if path else oid, 'a stripped blob ID')
        text = data.decode('utf-8', 'surrogateescape')
        rule = rules.text(rules.content, text)
        if rule:
            line = text.count('\n', 0, rule.regex.search(text).start()) + 1
            findings.add(f'{findings.name(path) if path else oid}:{line}', rule)
    if findings.report(f'{len(ids)} commit(s)'):
        return 1
    return gitleaks(rules, ['git', '--log-opts', ' '.join(revs), '.'])


def push(rules, remote):
    status = 0
    for line in sys.stdin.read().splitlines():
        parts = line.split()
        if len(parts) != 4 or parts[1] == ZERO:
            continue
        _, local, _, remote_sha = parts
        known = remote_sha != ZERO and subprocess.run(
            ['git', '-C', str(Path.cwd()), 'cat-file', '-e', f'{remote_sha}^{{commit}}'],
            capture_output=True).returncode == 0
        revs = [local, '--not', remote_sha] if known else [local, '--not', f'--remotes={remote}']
        status |= commits(rules, revs)
    return status


def main():
    rules = Rules()
    action, args = (sys.argv[1], sys.argv[2:]) if len(sys.argv) > 1 else ('', [])
    if action == 'staged':
        return staged(rules)
    if action == 'message' and len(args) == 1:
        findings = Findings(rules)
        findings.message('the commit message', Path(args[0]).read_text(encoding='utf-8', errors='replace'))
        return findings.report('the commit')
    if action == 'push' and len(args) == 1:
        return push(rules, args[0])
    if action == 'range' and args:
        return commits(rules, args)
    print(__doc__, file=sys.stderr)
    return 2


if __name__ == '__main__':
    sys.exit(main())
