#!/usr/bin/env python3
"""The diff plugin's costs, measured on an owned worker with the real plugin.

Repos: a clone of this repo (its branch 200 merges past its base, with every commit
they brought, and uncommitted edits), and a synthetic one: 5,000 files, a 2,000-commit branch,
a ~50,000-line diff, a 60,000-line lockfile, and binaries.

For each it measures: opening the change (plugin_call open: the mirror's first
fetch and the first revision), the Changes list, a change's first screen (cold,
built on request, and warm), time to first hunk, each view (Branch, Commits,
one commit, Uncommitted) where the plugin has it, a new commit's update (fetch
and revision) and the patch it sends, bytes per page and patch, and while
idle the plugin's CPU time and context switches. It ends with the plugin's RSS.
With MANY changes open on a small repo, each another chat's: the Changes list, one
chat's deletion until its change is closed, all the others', and closing them together.

Usage, after cargo build --release --locked:
    python3 tests/diff_bench.py [--out FILE.json] [--only self|synthetic|many] [--idle SECONDS]
Prints a table; --out keeps the numbers to compare a later run with.
"""
import argparse
import json
import os
from pathlib import Path
import random
import subprocess
import sys
import tempfile
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
import owned_worker  # noqa: E402
from app_transport import wait_for  # noqa: E402
from fixtures import git_env  # noqa: E402
from server_bench import key  # noqa: E402

ROOT = Path(__file__).resolve().parents[1]
BINARY = ROOT / 'target/release/vendetta'
GIT_ENV = {**os.environ, 'GIT_CONFIG_GLOBAL': '/dev/null', 'GIT_CONFIG_NOSYSTEM': '1'}


def git(repo, *args, **kw):
    return subprocess.run(['git', '-C', str(repo), '-c', 'user.name=Bench', '-c', 'user.email=b@example.invalid',
                           '-c', 'commit.gpgsign=false', *args], check=True, capture_output=True,
                          env=git_env.clean(GIT_ENV), **kw).stdout.decode().strip()


def synthetic(path):
    """5,000 files on main; a 2,000-commit branch whose tip changes ~50,000 lines,
    a 60,000-line lockfile, and binaries; built with fast-import."""
    path.mkdir()
    git(path, 'init', '-q', '-b', 'main')
    rand = random.Random(7)
    out = []
    mark = [0]

    def blob(data):
        mark[0] += 1
        out.append(b'blob\nmark :%d\ndata %d\n' % (mark[0], len(data)) + data + b'\n')
        return mark[0]

    def commit(branch, message, files, parent=None, when=[1_700_000_000]):
        when[0] += 60
        mark[0] += 1
        msg = message.encode()
        head = b'commit refs/heads/%s\nmark :%d\nauthor Bench <b@example.invalid> %d +0000\n' \
               b'committer Bench <b@example.invalid> %d +0000\ndata %d\n%s\n' % (
                   branch.encode(), mark[0], when[0], when[0], len(msg), msg)
        if parent:
            head += b'from :%d\n' % parent
        lines = [head]
        for name, ref in files:
            lines.append(b'M 100644 :%d %s\n' % (ref, name.encode()))
        out.append(b''.join(lines) + b'\n')
        return mark[0]

    def text(n, salt):
        return ''.join(f'line {i} of {salt} {rand.randrange(1 << 30):x}\n' for i in range(n)).encode()

    names = [f'src/mod{i // 100:02}/file{i:04}.rs' for i in range(5000)]
    files = [(name, blob(text(40, name))) for name in names]
    lock = blob(text(60_000, 'lock'))
    base = commit('main', 'Start', files + [('Cargo.lock', lock)])
    tip = base
    for n in range(2000):
        name = names[n % 1000]
        tip = commit('feature', f'Change {n}', [(name, blob(text(40, f'{name} {n}')))], tip)
    # The last commits: a new lockfile, binaries, and 1,000 files rewritten.
    tip = commit('feature', 'New lockfile', [('Cargo.lock', blob(text(60_000, 'lock2')))], tip)
    tip = commit('feature', 'Binaries', [(f'assets/image{i}.png', blob(rand.randbytes(512 * 1024))) for i in range(4)], tip)
    subprocess.run(['git', '-C', str(path), 'fast-import', '--quiet'], input=b''.join(out), check=True, env=git_env.clean(GIT_ENV))
    git(path, 'checkout', '-q', 'feature')
    return 'main'


DEPTH = 200


def self_clone(path):
    """This repo, its branch `bench` DEPTH merges past its base, with edits not committed."""
    # Packed, as a clone from a server is: a checkout in daily use keeps many loose objects.
    git(Path('/'), 'clone', '-q', '--no-local', str(ROOT), str(path))
    git(path, 'branch', '-q', 'bench-base', f'HEAD~{DEPTH}')
    git(path, 'checkout', '-q', '-b', 'bench')
    for name in ('README.md', 'src/main.rs', 'web/src/ui/Composer.tsx'):
        if (path / name).exists():
            (path / name).write_text((path / name).read_text() + '\n// an edit not committed\n')
    git(path, 'add', 'README.md')
    (path / 'notes-untracked.txt').write_text('not tracked yet\n' * 50)
    return 'bench-base'


class Plugin:
    """The supervised plugin's process, for its CPU, switches, and memory."""

    def __init__(self, env):
        self.pid = int(wait_for(lambda: next((p.name for p in Path('/proc').iterdir() if p.name.isdigit()
                                              and self.owned(p, env)), None), 'the diff plugin', timeout=60))

    @staticmethod
    def owned(proc, env):
        try:
            if not (proc / 'cmdline').read_bytes().split(b'\0')[0].endswith(b'vendetta-diff'):
                return False
            return env['XDG_STATE_HOME'].encode() in (proc / 'environ').read_bytes()
        except OSError:
            return False

    def cpu(self):
        fields = Path(f'/proc/{self.pid}/stat').read_text().rsplit(')', 1)[1].split()
        return (int(fields[11]) + int(fields[12])) / os.sysconf('SC_CLK_TCK')

    def switches(self):
        total = 0
        for task in Path(f'/proc/{self.pid}/task').iterdir():
            for line in (task / 'status').read_text().splitlines():
                if line.startswith(('voluntary_ctxt_switches', 'nonvoluntary_ctxt_switches')):
                    total += int(line.split()[1])
        return total

    def memory(self):
        status = dict(line.split(':', 1) for line in Path(f'/proc/{self.pid}/status').read_text().splitlines())
        return {key: int(status[key].split()[0]) // 1024 for key in ('VmRSS', 'VmHWM')}


def timed(call):
    start = time.perf_counter()
    value = call()
    return value, (time.perf_counter() - start) * 1000


def attempt(numbers, key, call):
    """Times `call` into `numbers[key]`; a failure is recorded as its error."""
    try:
        value, numbers[f'{key}_ms'] = timed(call)
        numbers[f'{key}_bytes'] = size(value)
        return value
    except AssertionError as error:
        numbers[f'{key}_ms'] = None
        numbers[f'{key}_error'] = str(error)[-160:]
        return None


def size(value):
    return len(json.dumps(value, separators=(',', ':')))


def git_floor_ms(repo, base):
    """What git alone takes to list the range's changed files, best of three: a first screen
    can be no faster, and on this repo's last 200 merges it grows with the history."""
    best = None
    for _ in range(3):
        start = time.monotonic()
        git(repo, 'diff', '--numstat', base, 'HEAD')
        took = (time.monotonic() - start) * 1000
        best = took if best is None else min(best, took)
    return best


def measure(control, plugin, repo, base, name, idle):
    numbers = {'git_floor_ms': git_floor_ms(repo, base)}
    opened, numbers['open_ms'] = timed(lambda: control.call('plugin_call', {'plugin': 'diff', 'action': 'open', 'args': {
        'title': f'Bench {name}', 'agent': f'bench-{name}', 'cwd': str(repo), 'base': base}}, timeout=300))
    change = opened['id']
    listing, numbers['changes_ms'] = timed(lambda: control.call('ui_page', {'plugin': 'diff', 'page': 'changes'}))
    numbers['changes_bytes'] = size(listing)
    page_id = f'change-{change}'
    page = attempt(numbers, 'change_cold', lambda: control.call('ui_page', {'plugin': 'diff', 'page': page_id}, timeout=60))
    if page:
        numbers['change_nodes'] = len(page['nodes'])
        numbers['first_hunk_ms'] = numbers['change_cold_ms'] if any(
            n.get('kind') == 'diff_hunk' for n in page['nodes'].values()) else None
        attempt(numbers, 'change_warm', lambda: control.call('ui_page', {'plugin': 'diff', 'page': page_id}))
    if page:
        # Opening a file whose hunks are not on the page: only its nodes travel.
        lazy = next((key for key, node in page['nodes'].items() if node.get('lazy')), None)
        if lazy:
            def load():
                control.call('ui_call', {'plugin': 'diff', 'page': page_id, 'node': lazy, 'item': 0}, timeout=60)
                return wait_for(lambda: (lambda got: got.get('patches') and got)(
                    control.call('ui_page', {'plugin': 'diff', 'page': page_id, 'since': page['rev']})), 'the load', timeout=60)
            loaded = attempt(numbers, 'load_file', load)
            if loaded:
                numbers['load_file_nodes'] = sum(len(p['set']) for p in loaded['patches'])
                page = control.call('ui_page', {'plugin': 'diff', 'page': page_id})
        # The biggest file, such as a lockfile: it comes up to what a page holds.
        big = max(((key, node) for key, node in page['nodes'].items() if node.get('lazy')),
                  key=lambda item: item[1].get('add', 0) + item[1].get('del', 0), default=None)
        if big:
            def load_big():
                control.call('ui_call', {'plugin': 'diff', 'page': page_id, 'node': big[0], 'item': 0}, timeout=60)
                return wait_for(lambda: (lambda got: got.get('patches') and got)(
                    control.call('ui_page', {'plugin': 'diff', 'page': page_id, 'since': page['rev']})), 'the big load', timeout=60)
            loaded = attempt(numbers, 'load_big', load_big)
            if loaded:
                numbers['load_big_nodes'] = sum(len(p['set']) for p in loaded['patches'])
                numbers['load_big_lines'] = big[1].get('add', 0) + big[1].get('del', 0)
                page = control.call('ui_page', {'plugin': 'diff', 'page': page_id})
    commits = attempt(numbers, 'commits', lambda: control.call('ui_page', {'plugin': 'diff', 'page': f'commits-{change}'}, timeout=60))
    if commits:
        first = next((n['on']['page'] for n in commits['nodes'].values()
                      if isinstance(n.get('on'), dict) and str(n['on'].get('page', '')).startswith('commit-')), None)
        if first:
            attempt(numbers, 'commit', lambda: control.call('ui_page', {'plugin': 'diff', 'page': first}, timeout=60))
    attempt(numbers, 'uncommitted', lambda: control.call('ui_page', {'plugin': 'diff', 'page': f'work-{change}'}, timeout=60))
    # A new commit on the branch: fetch, the next revision, and the patch it sends.
    (repo / 'bench-new.txt').write_text(f'new {time.time()}\n')
    git(repo, 'add', 'bench-new.txt')
    git(repo, 'commit', '-q', '-m', 'Bench commit')
    attempt(numbers, 'update', lambda: control.call('plugin_call', {'plugin': 'diff', 'action': 'update',
                                                                   'args': {'id': change}}, timeout=300))
    if page:
        try:
            patched = wait_for(lambda: (lambda got: got.get('patches') and got)(
                control.call('ui_page', {'plugin': 'diff', 'page': page_id, 'since': page['rev']})), 'the patch', timeout=60)
            numbers['patch_bytes'] = size(patched)
            numbers['patch_nodes'] = sum(len(p['set']) for p in patched['patches'])
        except AssertionError as error:
            numbers['patch_error'] = str(error)[-160:]
    # Idle: nothing moves.
    time.sleep(3)  # sleep-ok: the bench settles before its idle window
    cpu, switches = plugin.cpu(), plugin.switches()
    time.sleep(idle)  # sleep-ok: the idle window measured
    numbers['idle_cpu_ms_per_min'] = (plugin.cpu() - cpu) * 1000 * 60 / idle
    numbers['idle_switches_per_min'] = (plugin.switches() - switches) * 60 / idle
    numbers.update({f'{k.lower()}_mb': v for k, v in plugin.memory().items()})
    return numbers


MANY = 200


def chat(n):
    return f'00000000-0000-4000-8000-{n:012}'


def chat_key(n):
    return key('conversation', 'claude', chat(n))


def delete_chats(env, numbers):
    """Records each chat as deleted, as the worker's journal has it once it was carried out."""
    folder = Path(env['XDG_STATE_HOME']) / 'vendetta/notifications/lifecycle'
    folder.mkdir(mode=0o700, parents=True, exist_ok=True)
    folder.parent.chmod(0o700)
    boot = Path('/proc/sys/kernel/random/boot_id').read_text().strip()
    for n in numbers:
        entry = {'boot': boot, 'server': '', 'pane': '', 'tmux_session': '', 'provider': 'claude', 'pid': 4_000_000 + n,
                 'process_start': '1', 'session_id': chat(n), 'state': 'idle', 'updated_ms': 1, 'title': f'Chat {n}',
                 'project': 'bench', 'tab': ''}
        request = {'id': f'{4_000_000 + n}-1-0', 'entry': entry, 'conversation_key': chat_key(n),
                   'process_key': key('process', boot, 'claude', str(4_000_000 + n), '1'), 'topics': [], 'state': 'deleted'}
        written = folder / f'.{request["id"]}'
        written.write_text(json.dumps(request))
        written.chmod(0o600)
        written.rename(folder / f'{request["id"]}.json')


def small(path):
    """One commit on main, and MANY branches of one commit each."""
    path.mkdir()
    git(path, 'init', '-q', '-b', 'main')
    git(path, 'commit', '-q', '--allow-empty', '-m', 'Start')
    out = []
    for n in range(MANY):
        text = f'chat {n}\n'.encode()
        out.append(b'commit refs/heads/many-%d\ncommitter Bench <b@example.invalid> %d +0000\ndata 4\nMany\nfrom refs/heads/main\n'
                   b'M 100644 inline many-%d.txt\ndata %d\n%s\n' % (n, 1_800_000_000 + n, n, len(text), text))
    subprocess.run(['git', '-C', str(path), 'fast-import', '--quiet'], input=b''.join(out), check=True, env=git_env.clean(GIT_ENV))
    return 'main'


def measure_many(control, env, repo, base):
    ids = [control.call('plugin_call', {'plugin': 'diff', 'action': 'open', 'args': {
        'title': f'Many {n}', 'agent': chat_key(n), 'cwd': str(repo), 'base': base,
        'branch': f'many-{n}'}}, timeout=300)['id'] for n in range(MANY)]
    numbers = {}

    def nodes():
        return control.call('ui_page', {'plugin': 'diff', 'page': 'changes'})['nodes']

    wait_for(lambda: f'c:{ids[-1]}' in nodes(), 'every change listed', timeout=60)
    page, numbers['changes_ms'] = timed(nodes)
    numbers['changes_bytes'] = size(page)
    git(repo, 'branch', '-q', '-D', 'many-0')

    def closed():
        return wait_for(lambda: nodes()[f'c:{ids[0]}']['facets']['state'] == ['closed'], "the deleted chat's change closed", timeout=60)

    _, numbers['delete_chat_ms'] = timed(lambda: (delete_chats(env, [0]), closed()))

    def button():
        return next(((name, node) for name, node in nodes().items() if name.startswith('close:')
                     and node['label'] == f'Close {MANY - 1} changes…'), None)

    (listed, node), numbers['delete_many_ms'] = timed(
        lambda: (delete_chats(env, range(1, MANY)), wait_for(button, 'the button that closes the rest', timeout=60))[1])
    _, numbers['close_many_ms'] = timed(lambda: control.call(
        'ui_call', {'plugin': 'diff', 'page': 'changes', 'node': listed, 'choice': len(node['ask']['choices']) - 1}, timeout=60))
    wait_for(lambda: all(nodes()[f'c:{id}']['facets']['state'] == ['closed'] for id in ids), 'all of them closed', timeout=60)
    assert len(git(repo, 'branch', '--list', 'many-*').splitlines()) == MANY - 1, 'closing deleted a branch'
    return numbers


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--out')
    parser.add_argument('--only', choices=['self', 'synthetic', 'many'])
    parser.add_argument('--idle', type=float, default=30)
    parser.add_argument('--check', action='store_true', help='fail when a target is missed')
    parser.add_argument('--depth', type=int, default=200, help="how many merges this repo's branch is past its base")
    args = parser.parse_args()
    global DEPTH
    DEPTH = args.depth
    assert BINARY.exists() and (BINARY.parent / 'vendetta-diff').exists(), 'Build first: cargo build --release --locked'
    results = {}
    (Path.home() / '.cache').mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(prefix='vt-db-', dir=Path.home() / '.cache') as temporary:
        root = Path(temporary)
        env = {key: value for key, value in os.environ.items() if (not key.startswith(('TMUX', 'VENDETTA')) or key == 'VENDETTA_TEST_HARNESS_HOME')}
        for variable in ('XDG_STATE_HOME', 'XDG_CONFIG_HOME', 'XDG_CACHE_HOME', 'XDG_DATA_HOME'):
            directory = root / variable.lower()
            directory.mkdir(mode=0o700)
            env[variable] = str(directory)
        # Sockets need a short path; nothing large goes there.
        runtime = tempfile.mkdtemp(prefix='mdb-', dir='/tmp')
        os.chmod(runtime, 0o700)
        env['XDG_RUNTIME_DIR'] = runtime
        tmux = Path(runtime) / 'tmux.sock'
        (Path(env['XDG_CONFIG_HOME']) / 'vendetta').mkdir()
        (Path(env['XDG_CONFIG_HOME']) / 'vendetta/config.toml').write_text(
            f'[plugins.terminal-tmux]\nsocket = "{tmux}"\n[plugins.diff]\n')
        repos = []
        if args.only in (None, 'self'):
            repos.append(('self', root / 'self', self_clone))
        if args.only in (None, 'synthetic'):
            repos.append(('synthetic', root / 'synthetic', synthetic))
        if args.only in (None, 'many'):
            repos.append(('many', root / 'many', small))
        made = {}
        for name, path, make in repos:
            start = time.perf_counter()
            made[name] = make(path)
            print(f'{name}: made in {time.perf_counter() - start:.1f}s', file=sys.stderr)
        command = [str(BINARY), '--socket', str(tmux), 'notify']
        log = (root / 'worker.log').open('w')
        worker = subprocess.Popen(command + ['run'], env=env, stdin=subprocess.DEVNULL, stdout=log, stderr=subprocess.STDOUT)
        try:
            wait_for(lambda: 'diff=running' in subprocess.run(command + ['status'], env=env, capture_output=True,
                                                               text=True, timeout=20).stdout, 'the plugin', timeout=60)
            control = owned_worker.Control(env, 'diff-bench')
            plugin = Plugin(env)
            for name, path, _ in repos:
                results[name] = (measure_many(control, env, path, made[name]) if name == 'many'
                                 else measure(control, plugin, path, made[name], name, args.idle))
            control.close()
        except BaseException:
            log.flush()
            print((root / 'worker.log').read_text()[-3000:], file=sys.stderr)
            raise
        finally:
            log.flush()
            for line in (root / 'worker.log').read_text().splitlines():
                if 'vendetta-diff:' in line:
                    print(line[:300], file=sys.stderr)
            subprocess.run(command + ['stop'], env=env, capture_output=True, timeout=30)
            try:
                worker.wait(timeout=30)
            except subprocess.TimeoutExpired:
                worker.kill()
            log.close()
    keys = sorted({k for numbers in results.values() for k in numbers})
    print(f'{"":28}' + ''.join(f'{name:>14}' for name in results))
    for key in [k for k in keys if not k.endswith('_error')]:
        cells = []
        for numbers in results.values():
            value = numbers.get(key)
            cells.append(f'{"-" if value is None else (f"{value:.1f}" if isinstance(value, float) else value):>14}')
        print(f'{key:28}' + ''.join(cells))
    for name, numbers in results.items():
        for key, value in numbers.items():
            if key.endswith('_error'):
                print(f'{name} {key}: {value}')
    if args.out:
        Path(args.out).write_text(json.dumps(results, indent=2))
    if args.check:
        missed = []
        many = results.pop('many', {})
        for key, most in [('changes_ms', 150), ('delete_chat_ms', 3_000), ('delete_many_ms', 5_000), ('close_many_ms', 500)]:
            if many and many[key] > most:
                missed.append(f'many {key}: {many[key]} (target {most})')
        for name, numbers in results.items():
            # A cold first screen: 300 ms past what git alone takes for the range.
            cold = 300 + numbers.get('git_floor_ms', 0)
            targets = [('changes_ms', 150), ('change_cold_ms', cold), ('commits_ms', 500), ('commit_ms', 300),
                       ('load_file_ms', 300), ('idle_cpu_ms_per_min', 100)]
            if name == 'self':
                targets.append(('uncommitted_ms', 500))
            for key, most in targets:
                value = numbers.get(key)
                if value is None or value > most:
                    missed.append(f'{name} {key}: {value} (target {most})')
            # A new revision and a loaded file send what changed, not the page.
            if numbers.get('patch_nodes', 1 << 30) * 4 > numbers.get('change_nodes', 0):
                missed.append(f"{name}: a new revision patched {numbers.get('patch_nodes')} of {numbers.get('change_nodes')} nodes")
            if numbers.get('load_file_nodes', 1 << 30) > 50:
                missed.append(f"{name}: loading one file patched {numbers.get('load_file_nodes')} nodes")
        for line in missed:
            print(f'MISSED {line}')
        if missed:
            sys.exit(1)
        print('diff bench within its targets')


if __name__ == '__main__':
    main()
