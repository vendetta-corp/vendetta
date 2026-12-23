#!/usr/bin/env python3
"""No new fixed sleeps in test code: the lines a change adds to tests (Rust `#[cfg(test)]` modules
and test files, Python under tests/, TS/JS test and e2e files) must not wait a fixed time
(`thread::sleep`, tokio's `sleep`, `time.sleep`, `waitForTimeout`, a `setTimeout` promise). A
sleep inside a loop that checks a condition each step (a `while`, or a loop that breaks or returns)
is polling, which is fine. A justified one carries `sleep-ok: WHY` on its line or the line above.
It does not see a sleep behind a helper of another name. Reads git alone; builds nothing.

Run: python3 tests/sleeps.py [--base REV]   (default: the merge base with main)
"""

import argparse
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
ALLOW = re.compile(r'sleep-ok:\s*\S')
SLEEPS = {
    'rs': re.compile(r'(?:\bthread::|\btime::|(?<![\w.:]))sleep(?:_until)?\s*\((?!\s*\))'),
    'py': re.compile(r'(?:\b(?:time|asyncio|trio|anyio)\.|(?<![\w.]))sleep\s*\('),
    'ts': re.compile(r'\.waitForTimeout\s*\(|\bsetTimeout\s*\(\s*(?:r|res|resolve|done|ok|next)\s*,'
                     r'|new Promise[^\n]*\bsetTimeout\s*\(|\bawait\s+(?:Bun\.|timers\.)?(?:sleep|delay|setTimeout)\s*\('),
}
LANGUAGE = {'.rs': 'rs', '.py': 'py', '.ts': 'ts', '.tsx': 'ts', '.js': 'ts', '.mjs': 'ts', '.cjs': 'ts'}
DEFINITION = re.compile(r'^\s*(?:pub(?:\([^)]*\))?\s+)?(?:async\s+)?(?:fn|def|function)\s')
LOOP = re.compile(r'^\s*(?:\}\s*)?(?:(?:\'\w+:\s*)?loop\b|while\b|for\b|do\s*\{|until\b)'
                  r'|=\s*(?:\'\w+:\s*)?loop\s*\{|\b(?:until|poll\w*|retry\w*|eventually|wait_for\w*|wait_until\w*)\s*\(')
# A loop that leaves when its check holds; an `if` alone may do anything.
CHECKED = re.compile(r'\b(?:break|return)\b')


def git(*args):
    return subprocess.run(['git', *args], cwd=ROOT, check=True, capture_output=True, text=True).stdout


def test_file(path):
    """Whether all of `path` is test code; Rust files may still hold a test module."""
    parts = path.split('/')
    name = parts[-1]
    if parts[0] == 'tests' or 'tests' in parts[:-1] or 'e2e' in parts[:-1]:
        return True
    if name.endswith('.rs'):
        return name == 'tests.rs' or name.endswith('_tests.rs')
    if name.endswith('.py'):
        return name.startswith('test_') or name.endswith('_test.py')
    return '.test.' in name or '.spec.' in name


_TEST_MODULES = []


def test_modules():
    """The Rust files and folders of modules declared under `#[cfg(test)]` (`mod world;`)."""
    if not _TEST_MODULES:
        found = set()
        for parent in git('grep', '-l', '-F', '#[cfg(test)]', '--', '*.rs').split('\n'):
            if not parent:
                continue
            lines = (ROOT / parent).read_text(errors='replace').split('\n')
            folder = Path(parent).parent if Path(parent).name in ('mod.rs', 'lib.rs', 'main.rs') else Path(parent).with_suffix('')
            for i, line in enumerate(lines):
                if not re.match(r'\s*#\[cfg\(test\)\]', line):
                    continue
                # Any further attributes, then the item it is on.
                item = next((text for text in lines[i + 1:] if not re.match(r'\s*#\[', text)), '')
                if (m := re.match(r'\s*(?:pub(?:\([^)]*\))?\s+)?mod\s+(\w+)\s*;', item)):
                    found.add((folder / m.group(1)).as_posix())
        _TEST_MODULES.append(found)
    return _TEST_MODULES[0]


def rust_test_module(path):
    module = path.removesuffix('.rs')
    return any(module == name or module.startswith(name + '/') for name in test_modules())


def test_lines(path, lines):
    """The 1-based numbers of `lines` that are test code."""
    if test_file(path) or (path.endswith('.rs') and rust_test_module(path)):
        return set(range(1, len(lines) + 1))
    if not path.endswith('.rs'):
        return set()
    found = set()
    i = 0
    while i < len(lines):
        if re.match(r'\s*#\[cfg\(test\)\]', lines[i]):
            j = i + 1
            while j < len(lines) and re.match(r'\s*#\[', lines[j]):
                j += 1
            opener = lines[j] if j < len(lines) else ''
            if re.match(r'\s*(?:pub(?:\([^)]*\))?\s+)?mod\s+\w+\s*\{', opener):
                indent = len(opener) - len(opener.lstrip())
                end = j + 1
                while end < len(lines) and not (lines[end].strip() == '}' and len(lines[end]) - len(lines[end].lstrip()) == indent):
                    end += 1
                found |= set(range(i + 1, end + 2))
                i = end
        i += 1
    return found


def indent(line):
    return len(line) - len(line.lstrip())


def c_for(line):
    """Whether `line` opens a C-style `for (init; condition; step)` whose condition checks more
    than a counter (`i < 50 && !ready()`): a `while` with a bound."""
    m = re.match(r'\s*for\s*\([^;]*;([^;]*);', line)
    return bool(m and re.search(r'&&|\|\|', m.group(1)))


def polling(lines, index):
    """Whether the sleep at `lines[index]` is inside a loop that checks a condition each step,
    found by indentation: the nearest enclosing loop before the enclosing function is a `while`
    or `until`, or holds a `break` or `return`."""
    own = lines[index]
    if re.match(r'\s*(?:while|until)\b', own) or (re.match(r'\s*for\b', own) and (CHECKED.search(own) or c_for(own))):
        return True
    depth = indent(own)
    for k in range(index - 1, -1, -1):
        line = lines[k]
        if not line.strip() or indent(line) >= depth:
            continue
        if line.strip() == '{':
            # A block opened on its own line: its header (`while` with a condition over
            # several lines) is the line above at the same indentation.
            depth = indent(line) + 1
            continue
        depth = indent(line)
        if DEFINITION.match(line):
            return False
        if LOOP.search(line):
            if re.match(r'\s*(?:while|until)\b', line) or not LOOP.match(line) or c_for(line):
                return True
            body = []
            for after in lines[k + 1:]:
                if after.strip() and indent(after) <= depth:
                    body.append(after)  # its end: `} while (...)`
                    break
                body.append(after)
            return any(CHECKED.search(text) for text in body)
    return False


def code(text, language):
    """`text` with its comments and the insides of its strings blanked, lines kept: a sleep in a
    stand-in program's source, or in a comment, is not the test's own."""
    out = []
    i, n = 0, len(text)
    quote = None  # the open string's closing delimiter
    comment = '#' if language == 'py' else '//'
    while i < n:
        c = text[i]
        if quote:
            if c == '\\' and not quote.startswith(('"#', '\'\'\'', '"""')) and i + 1 < n:
                out.append(' ' + ('\n' if text[i + 1] == '\n' else ' '))
                i += 2
                continue
            if text.startswith(quote, i):
                out.append(quote)
                i += len(quote)
                quote = None
                continue
            out.append('\n' if c == '\n' else ' ')
            i += 1
            continue
        if text.startswith(comment, i) or (language != 'py' and text.startswith('/*', i)):
            close = '\n' if text.startswith(comment, i) else '*/'
            end = text.find(close, i)
            end = n if end < 0 else end + (0 if close == '\n' else 2)
            out.append(''.join('\n' if ch == '\n' else ' ' for ch in text[i:end]))
            i = end
            continue
        m = None
        if language == 'py':
            m = re.match(r'[rbfuRBFU]{0,2}(\'\'\'|"""|\'|")', text[i:i + 6]) if (i == 0 or not (text[i - 1].isalnum() or text[i - 1] == '_')) else None
        elif language == 'rs':
            m = re.match(r'b?r(#*)"', text[i:i + 12]) if (i == 0 or not (text[i - 1].isalnum() or text[i - 1] == '_')) else None
            if m:
                out.append(m.group(0))
                i += len(m.group(0))
                quote = '"' + m.group(1)
                continue
            if (char := re.match(r"'(?:\\[^']{1,8}|[^\\'\n])'", text[i:i + 12])):
                out.append(' ' * len(char.group(0)))
                i += len(char.group(0))
                continue
            m = re.match(r'"', c)
        else:
            m = re.match(r'[\'"`]', c)
        if m:
            opener = m.group(0)
            out.append(opener)
            i += len(opener)
            quote = m.group(1) if language == 'py' else opener
            continue
        out.append(c)
        i += 1
    return ''.join(out).split('\n')


def findings(path, text, added):
    """(line number, line) for each fixed sleep among the `added` line numbers of `path`."""
    language = LANGUAGE.get(Path(path).suffix)
    if language is None:
        return []
    lines = text.split('\n')
    tests = test_lines(path, lines)
    plain = code(text, language)
    out = []
    for number in sorted(added & tests):
        line = plain[number - 1] if number <= len(plain) else ''
        if not SLEEPS[language].search(line) or DEFINITION.match(line):
            continue
        if ALLOW.search(lines[number - 1]) or (number >= 2 and ALLOW.search(lines[number - 2])):
            continue
        if polling(plain, number - 1):
            continue
        out.append((number, lines[number - 1].strip()))
    return out


def diff_path(name):
    """The path a diff's `+++` header names: `b/x.py`, `b/a b.py<TAB>`, or quoted as C does,
    `"b/caf\\303\\251.py"`; None for /dev/null."""
    if name.startswith('"'):
        raw, i = bytearray(), 1
        escapes = {'n': 10, 't': 9, '"': 34, '\\': 92, 'a': 7, 'b': 8, 'f': 12, 'r': 13, 'v': 11}
        while i < len(name) and name[i] != '"':
            if name[i] == '\\' and i + 1 < len(name):
                if name[i + 1] in '01234567':
                    raw.append(int(name[i + 1:i + 4], 8))
                    i += 4
                    continue
                raw.append(escapes.get(name[i + 1], ord(name[i + 1])))
                i += 2
                continue
            raw += name[i].encode()
            i += 1
        name = raw.decode(errors='replace')
    else:
        name = name.rstrip('\t')  # git ends a name holding a space with a tab
    return name[2:] if name.startswith('b/') else None


def added_lines(base):
    """{path: added line numbers} from `base` to the working tree, untracked files whole."""
    added = {}
    path = None
    for line in git('diff', '-U0', '--no-color', '--no-ext-diff', base, '--').split('\n'):
        if line.startswith('+++ '):
            path = diff_path(line[4:])
        elif line.startswith('@@') and path:
            m = re.match(r'@@ -\S+ \+(\d+)(?:,(\d+))? @@', line)
            start, count = int(m.group(1)), int(m.group(2) if m.group(2) is not None else 1)
            added.setdefault(path, set()).update(range(start, start + count))
    for path in git('ls-files', '--others', '--exclude-standard').split('\n'):
        if path and (ROOT / path).is_file():
            added[path] = set(range(1, (ROOT / path).read_text(errors='replace').count('\n') + 2))
    return added


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument('--base', help='the revision the change is from (default: its merge base with main)')
    args = parser.parse_args()
    # A CI checkout has no local main, only origin's.
    main_ref = 'main' if subprocess.run(['git', 'rev-parse', '-q', '--verify', 'main'], cwd=ROOT,
                                        capture_output=True).returncode == 0 else 'origin/main'
    base = args.base or git('merge-base', main_ref, 'HEAD').strip()
    found = []
    for path, numbers in sorted(added_lines(base).items()):
        if Path(path).suffix in LANGUAGE and (ROOT / path).is_file():
            found += [(path, number, line) for number, line in findings(path, (ROOT / path).read_text(errors='replace'), numbers)]
    for path, number, line in found:
        print(f'{path}:{number}: a fixed sleep in test code: {line}')
    if found:
        print('Wait on the event instead: poll the condition each step with a deadline (tests/fixtures/waiting.py\'s\n'
              'wait, a loop that breaks when it holds, Playwright\'s expect), shorten the timer the test waits out\n'
              '(VENDETTA_TEST_<NAME>_MS), or in the World let TIME_SCALE pace it. A fixed wait the test needs (it\n'
              'checks that nothing happens in a window) carries `sleep-ok: WHY` on its line or the line above.')
        return 1
    print(f'sleeps: no fixed sleep added to test code since {base[:10]}')
    return 0


if __name__ == '__main__':
    sys.exit(main())
