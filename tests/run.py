#!/usr/bin/env python3
"""The checks a change needs, from tests/map.toml.

    python3 tests/run.py --changed [BASE]   what the diff from BASE (default main) needs
    python3 tests/run.py PATH...            what changing these files needs
    python3 tests/run.py ... --run          run them (through the shared slot runner when present)
    python3 tests/run.py --check            the map covers every test and its globs match files

`--changed` counts committed, staged, unstaged, and untracked changes. A test with no
paths in the map is run by hand and never selected. `--run` runs the `before` commands
first, then each test, and goes on past failures; it exits nonzero if any failed.
"""

import argparse
import ast
import os
import re
import shlex
import subprocess
import sys
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
MAP = ROOT / 'tests/map.toml'


def load():
    with MAP.open('rb') as file:
        return tomllib.load(file)


def pattern(glob):
    """A glob as a regex: `*` within a folder, `**` across, `{a,b}` either. A module's
    glob with no wildcard (`x.rs`) also matches its folder of submodules and tests (`x/`)."""
    if glob.endswith('.rs') and not any(c in glob for c in '*?{'):
        return re.compile(f'(?:{source(glob)}|{source(glob[:-3])}/.*)\\Z')
    return re.compile(source(glob) + r'(?:/.*)?\Z')


def source(glob):
    out, i = '', 0
    while i < len(glob):
        c = glob[i]
        if glob.startswith('**/', i):
            out += '(?:.*/)?'
            i += 3
            continue
        if glob.startswith('**', i):
            out += '.*'
            i += 2
            continue
        if c == '*':
            out += '[^/]*'
        elif c == '?':
            out += '[^/]'
        elif c == '{':
            end = glob.index('}', i)
            out += '(?:' + '|'.join(re.escape(part) for part in glob[i + 1:end].split(',')) + ')'
            i = end
        else:
            out += re.escape(c)
        i += 1
    return out


def git(*args):
    return subprocess.run(['git', *args], cwd=ROOT, check=True, capture_output=True, text=True).stdout.split('\n')


def changed(base):
    merge_base = git('merge-base', base, 'HEAD')[0]
    files = set(git('diff', '--name-only', merge_base))
    files |= set(git('ls-files', '--others', '--exclude-standard'))
    return sorted(f for f in files if f)


def importers(helper, tests):
    """The tests that import a helper module, directly or through another helper."""
    name = Path(helper).stem
    found = set()
    for path in sorted((ROOT / 'tests').glob('*.py')):
        text = path.read_text()
        imported = (rf'^\s*(?:import|from)\s+{re.escape(name)}\b',
                    rf'^\s*from\s+fixtures(?:\.{re.escape(name)}\s+import|\s+import\s[^\n]*\b{re.escape(name)}\b)')
        if any(re.search(form, text, re.M) for form in imported) or f'{name}.py' in text or f'{name}.ts' in text:
            found.add(f'tests/{path.name}')
    found.discard(helper)
    return found


def test_files(entry):
    return [word for word in shlex.split(entry['run']) if word.startswith('tests/') and word.endswith(('.py', '.ts'))]


def test_file(entry):
    return next(iter(test_files(entry)), None)


def select(paths, config):
    tests = config['test']
    by_file = {}
    for entry in tests:
        for name in test_files(entry):
            by_file.setdefault(name, []).append(entry)
    helpers = set(config['helpers']['files'])
    chosen = {}

    def add(entry, why):
        chosen.setdefault(entry['run'], (entry, []))[1].append(why)

    pending = [(path, path) for path in paths]
    seen = set()
    while pending:
        path, origin = pending.pop()
        if path in seen:
            continue
        seen.add(path)
        for entry in tests:
            if any(pattern(glob).match(path) for glob in entry['paths']):
                add(entry, origin)
        for entry in by_file.get(path, []):
            add(entry, origin)
        if path in helpers:
            pending.extend((user, origin) for user in importers(path, tests) - seen)
    order = [entry['run'] for entry in tests]
    return sorted(chosen.values(), key=lambda chosen: order.index(chosen[0]['run']))


def first_line(entry):
    name = test_file(entry)
    if not name or not name.endswith('.py'):
        return ''
    doc = ast.get_docstring(ast.parse((ROOT / name).read_text())) or ''
    return doc.split('\n')[0]


def slot():
    candidate = os.environ.get('MUXSCOPE_SLOT') or str(ROOT.parent / 'slot')
    return candidate if os.access(candidate, os.X_OK) else None


def run(command, integration):
    runner = slot()
    argv = ['bash', '-c', command]
    if runner:
        argv = [runner, *(['--integration'] if integration else []), *argv]
    print(f'\n$ {command}', flush=True)
    return subprocess.run(argv, cwd=ROOT).returncode


def check(config):
    problems = []
    named = {name for entry in config['test'] for name in test_files(entry)} | set(config['helpers']['files'])
    for path in sorted((ROOT / 'tests').iterdir()):
        name = f'tests/{path.name}'
        if path.suffix in ('.py', '.ts') and name not in named and name != 'tests/run.py':
            problems.append(f'{name} is not in tests/map.toml')
    files = [f for f in git('ls-files', '--cached', '--others', '--exclude-standard') if f]
    befores = config['before']
    for entry in config['test']:
        for glob in entry['paths']:
            if not any(pattern(glob).match(f) for f in files):
                problems.append(f'{entry["run"]}: {glob} matches no file')
        for name in entry.get('before', []):
            if name not in befores:
                problems.append(f'{entry["run"]}: no [before] {name}')
        for name in test_files(entry):
            if not (ROOT / name).exists():
                problems.append(f'{entry["run"]}: {name} does not exist')
    for helper in config['helpers']['files']:
        if not (ROOT / helper).exists():
            problems.append(f'helper {helper} does not exist')
    for problem in problems:
        print(problem)
    return 1 if problems else 0


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument('--changed', nargs='?', const='main', metavar='BASE')
    parser.add_argument('--run', action='store_true')
    parser.add_argument('--check', action='store_true')
    parser.add_argument('paths', nargs='*')
    args = parser.parse_args()
    config = load()
    if args.check:
        return check(config)
    paths = list(args.paths)
    if args.changed:
        paths += changed(args.changed)
    if not paths:
        parser.error('give --changed [BASE] or paths')
    selected = [(entry, why) for entry, why in select(paths, config) if entry['paths'] or set(test_files(entry)) & set(paths)]
    befores = []
    for entry, _ in selected:
        for name in entry.get('before', []):
            if name not in befores:
                befores.append(name)
    order = list(config['before'])
    befores.sort(key=order.index)
    if not args.run:
        if befores:
            print('First:')
            for name in befores:
                print(f'  {config["before"][name]}')
        print('Checks:' if selected else 'No checks in tests/map.toml match.')
        for entry, why in selected:
            print(f'  {entry["run"]}')
            if (line := first_line(entry)):
                print(f'      {line}')
            if entry.get('needs'):
                print(f'      needs: {entry["needs"]}')
            if entry.get('note'):
                print(f'      note: {entry["note"]}')
            print(f'      for: {", ".join(sorted(set(why))[:3])}{" …" if len(set(why)) > 3 else ""}')
        return 0
    failed = []
    for name in befores:
        if run(config['before'][name], integration=False):
            print(f'\nfailed: {config["before"][name]}')
            return 1
    for entry, _ in selected:
        integration = not entry['run'].startswith('cargo ')
        if run(entry['run'], integration):
            failed.append(entry['run'])
    print(f'\n{len(selected) - len(failed)} of {len(selected)} passed')
    for command in failed:
        print(f'failed: {command}')
    return 1 if failed else 0


if __name__ == '__main__':
    sys.exit(main())
