"""Whether the tests are getting slower: each `run.py --run` is kept in a runs file
(VENDETTA_RUNS, default $XDG_STATE_HOME/vendetta-tests/runs.jsonl; it outlives reboots), and a
Deploy round (`--tier deploy`) is compared with the median of the rounds before it:

- the deploy tier: its time over the checks both ran, and each check;
- the gate's Rust tests (those the `gate` profile runs, timed in the round's whole run): their
  sum, and each test;
- the members' gates since the last round: each kind of check (a narrowed one by its command
  alone) against the gates of the rounds before.

A time 20% or more over the median, and past a floor that keeps noise out, is reported as a
`slower:` line naming what grew. `python3 tests/run.py --trend` prints the last round's report.
"""

import fcntl
import json
import os
import re
import statistics
import tempfile
from pathlib import Path

GROWTH = 1.2
ROUNDS = 5  # the rounds a median is taken over
FEWEST = 3  # rounds needed before reporting
FLOOR = {'total': 30.0, 'check': 5.0, 'gate': 2.0, 'test': 0.5}  # seconds a time must grow by
KEEP = 400  # runs kept in the file
TERM = re.compile(r'\(binary_id\(=(\S+?)\) & test\(=(\S+?)\)\)')
# Gate commands narrowed to a change: compared by their command alone.
NARROWED = ('tests/rust-tests --gate', 'cargo clippy', 'rustfmt --check', 'python3 tests/sleeps.py',
            'cd web && bun run test:related')


def runs_file():
    if os.environ.get('VENDETTA_RUNS'):
        return Path(os.environ['VENDETTA_RUNS'])
    state = Path(os.environ.get('XDG_STATE_HOME') or Path.home() / '.local/state')
    return state / 'vendetta-tests' / 'runs.jsonl'


def load(path=None):
    runs = []
    try:
        for line in (path or runs_file()).read_text().splitlines():
            try:
                runs.append(json.loads(line))
            except ValueError:
                continue
    except OSError:
        pass
    return runs


def record(run, path=None):
    """Appends one run; keeps the last KEEP. Under a lock beside the file, since every checkout's
    run.py writes it."""
    path = path or runs_file()
    path.parent.mkdir(parents=True, exist_ok=True)
    with open(path.with_name(path.name + '.lock'), 'a') as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        with path.open('a') as file:
            file.write(json.dumps(run, separators=(',', ':')) + '\n')
        runs = load(path)
        if len(runs) > KEEP + 50:
            handle, name = tempfile.mkstemp(prefix=path.name + '.', suffix='.tmp', dir=path.parent)
            try:
                with os.fdopen(handle, 'w') as file:
                    file.write(''.join(json.dumps(r, separators=(',', ':')) + '\n' for r in runs[-KEEP:]))
                os.replace(name, path)
            except BaseException:
                Path(name).unlink(missing_ok=True)
                raise


def slow_list(config):
    """The (binary, test) pairs .config/nextest.toml's gate profile leaves to Deploy."""
    try:
        return set(TERM.findall(Path(config).read_text()))
    except OSError:
        return set()


def junit_times(path):
    """{"binary test": seconds} of the passing tests in a nextest JUnit report."""
    import xml.etree.ElementTree as ElementTree
    found = {}
    for case in ElementTree.parse(path).getroot().iter('testcase'):
        if any(case.find(tag) is not None for tag in ('failure', 'error', 'skipped')):
            continue
        found[f'{case.get("classname")} {case.get("name")}'] = float(case.get('time') or 0)
    return found


def kind(command):
    return next((prefix for prefix in NARROWED if command.startswith(prefix)), command)


def median(values):
    return statistics.median(values) if values else None


def grew(now, before, floor):
    return before is not None and now >= before * GROWTH and now - before >= floor


def percent(now, before):
    return f'+{(now / before - 1) * 100:.0f}%' if before else 'new'


def report(current, runs):
    """The `slower:` lines for a Deploy round `current`, against the rounds in `runs` before it
    (and the gates between them), or a line saying there is not enough history."""
    rounds = [run for run in runs if run.get('tier') == 'deploy' and run.get('whole')]
    earlier = rounds[-ROUNDS:]
    if len(earlier) < FEWEST:
        return [f'trend: {len(earlier)} earlier Deploy rounds recorded; it reports from {FEWEST}']
    lines = []
    since = earlier[-1]['when']
    load_now, load_before = current.get('load', 0.0), median([run.get('load', 0.0) for run in earlier])
    context = f'load {load_now:.0f} vs {load_before:.0f}'

    # The deploy tier: the checks this round and each earlier one both ran.
    checks = current.get('checks', {})
    totals = []
    for run in earlier:
        common = checks.keys() & run.get('checks', {}).keys()
        if common:
            totals.append((sum(checks[c] for c in common), sum(run['checks'][c] for c in common)))
    now_total, before_total = median([t[0] for t in totals]), median([t[1] for t in totals])
    grown = []
    for command, seconds in checks.items():
        before = median([run['checks'][command] for run in earlier if command in run.get('checks', {})])
        if grew(seconds, before, FLOOR['check']):
            grown.append((seconds - before, f'{command} {seconds:.0f} s vs {before:.0f} s ({percent(seconds, before)})'))
    grown.sort(reverse=True)
    if now_total and before_total and grew(now_total, before_total, FLOOR['total']):
        lines.append(f'slower: the deploy tier, {now_total / 60:.1f} min vs a median {before_total / 60:.1f} min of '
                     f'{len(totals)} rounds ({percent(now_total, before_total)}, {context})')
    lines += [f'slower: deploy check {text}' for _, text in grown[:10]]

    # The gate's Rust tests, as the round's whole run timed them.
    tests = current.get('gate_tests', {})
    with_tests = [run for run in earlier if run.get('gate_tests')]
    if tests and len(with_tests) >= FEWEST:
        common = [name for name in tests if all(name in run['gate_tests'] for run in with_tests)]
        now_sum = sum(tests[name] for name in common)
        before_sum = median([sum(run['gate_tests'][name] for name in common) for run in with_tests])
        if grew(now_sum, before_sum, FLOOR['total']):
            lines.append(f'slower: the gate\'s {len(common)} Rust tests, {now_sum:.0f} s of test time vs a median '
                         f'{before_sum:.0f} s ({percent(now_sum, before_sum)}, {context})')
        slower = []
        for name, seconds in tests.items():
            before = median([run['gate_tests'][name] for run in with_tests if name in run['gate_tests']])
            if grew(seconds, before, FLOOR['test']):
                slower.append((seconds - before, f'{name} {seconds:.1f} s vs {before:.1f} s ({percent(seconds, before)})'))
        slower.sort(reverse=True)
        lines += [f'slower: gate test {text}' for _, text in slower[:10]]
        if len(slower) > 10:
            lines.append(f'slower: and {len(slower) - 10} more gate tests')

    # Members' gates since the last round, against those between the earlier rounds.
    gates = [run for run in runs if run.get('tier') == 'gate']
    recent = [run for run in gates if since < run['when'] <= current['when']]
    older = [run for run in gates if earlier[0]['when'] < run['when'] <= since]
    if recent and older:
        by_kind = lambda some: {k: [run['checks'][c] for run in some for c in run.get('checks', {}) if kind(c) == k]
                                for k in {kind(c) for run in some for c in run.get('checks', {})}}
        now_kinds, before_kinds = by_kind(recent), by_kind(older)
        slower = []
        for name, values in now_kinds.items():
            now, before = median(values), median(before_kinds.get(name, []))
            if grew(now, before, FLOOR['gate']):
                slower.append((now - before, f'{name} {now:.1f} s vs {before:.1f} s, median of {len(values)} gates '
                                             f'vs {len(before_kinds[name])} ({percent(now, before)})'))
        slower.sort(reverse=True)
        lines += [f'slower: gate check {text}' for _, text in slower[:10]]
    return lines or [f'trend: no check 20% slower than the median of the last {len(earlier)} Deploy rounds ({context})']
