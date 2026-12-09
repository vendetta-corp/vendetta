#!/usr/bin/env python3
"""The nightly performance check: the server bench and the kit's benchmarks against baselines.

    python3 tests/perf/nightly.py [--bin target/itest] [--runs 3] [--seconds 60] [--no-kit]
                                  [--out results.json] [--file-issues] [--update-baseline]
    python3 tests/perf/nightly.py --compare results.json [--file-issues] [--update-baseline]
    python3 tests/perf/nightly.py --self-test

It runs tests/server_bench.py --counts `--runs` times (one owned worker each, 1,100
conversations, 1,500 idle processes, 12 Claude records, 5 agents running) and, with Swift,
VendettaKit's benchmarks, and takes each metric's median over the runs:

- count.*: the worker's opens of /proc/PID/stat, stats (of history files apart), directory
  reads and all counted calls, per idle minute and per call of each hot read. Counts barely
  move between machines, so their tolerance is tight.
- time.*, kit.*: call and kit timings in ms. cpu.*: % of a core, idle and with agents
  running, for the worker tree, the worker and its control-events thread. mem.*: the
  worker's PSS heap in MB.

A metric regresses when its median is above its baseline by more than both the relative
tolerance and the absolute floor (tests/perf/baseline.json, or the defaults below by
prefix). Metrics missing from the baseline are reported, never failed. Any regression
exits 1; with --file-issues (GH_TOKEN, GITHUB_REPOSITORY set) each one is filed as a
GitHub issue per family (a call's or a phase's metrics, such as count.list_history), titled
"Perf regression: FAMILY", or commented on the open one of that title, with each metric's
baseline, value and runs, and the commits since the last passing run.

To move a baseline on purpose (a feature that costs more, or a faster runner), run the
workflow, download its `perf-results` artifact, then commit what
    python3 tests/perf/nightly.py --compare perf-results.json --update-baseline
writes, saying in the commit why the cost changed. A faster result moves no baseline on
its own: update it after a fix so the gain is held.
"""
import argparse
import json
import os
from pathlib import Path
import re
import statistics
import subprocess
import sys
import tempfile

REPO = Path(__file__).resolve().parents[2]
BASELINE = Path(__file__).with_name('baseline.json')
LABEL = 'perf-regression'

# (relative tolerance, absolute floor) by prefix, longest first; a baseline entry may set its own.
DEFAULTS = [
    ('count.', 0.25, 20),
    ('time.', 0.75, 3.0),
    ('kit.', 1.0, 0.05),
    ('cpu.', 0.6, 0.6),
    ('mem.', 0.3, 4.0),
    # Bytes to one app: how many frames a window holds varies with timing.
    ('wire.', 0.5, 4096),
]


def tolerance(name, entry=None):
    entry = entry or {}
    for prefix, relative, floor in DEFAULTS:
        if name.startswith(prefix):
            return entry.get('tolerance', relative), entry.get('floor', floor)
    return entry.get('tolerance', 0.5), entry.get('floor', 0.0)


def slug(text):
    return re.sub(r'[^a-z0-9]+', '_', text.lower()).strip('_')


def parse_bench(text):
    """The metrics one server_bench.py run printed."""
    metrics = {}
    for line in text.splitlines():
        match = re.match(r'(\w[\w ()]*?)\s+median\s+([\d.]+) ms', line)
        if match:
            name = 'time.' + slug(match.group(1))
            metrics.setdefault(name, float(match.group(2)))
            continue
        match = re.match(r'app (history|projects)\s+median\s+([\d.]+) ms', line)
        if match:
            metrics['time.app_' + match.group(1)] = float(match.group(2))
            continue
        match = re.match(r'CPU (idle|\d+ running)[^:]*: ([\d.]+)% of a core(.*)', line)
        if match:
            phase = 'idle' if match.group(1) == 'idle' else 'running'
            metrics[f'cpu.{phase}.tree'] = float(match.group(2))
            worker = re.search(r'\bvendetta=([\d.]+)%', match.group(3))
            if worker:
                metrics[f'cpu.{phase}.worker'] = float(worker.group(1))
            app = re.search(r'\bvendetta-app=([\d.]+)%', match.group(3))
            if app:
                metrics[f'cpu.{phase}.app'] = float(app.group(1))
            continue
        match = re.match(r'app wire total: stream (\d+) B .*?; per-frame deflate and whole reads (\d+) B', line)
        if match:
            metrics['wire.running.stream'] = float(match.group(1))
            metrics['wire.running.per_frame'] = float(match.group(2))
            continue
        match = re.match(r'app pair\+snapshot .*on the wire (\d+) B', line)
        if match:
            metrics['wire.snapshot'] = float(match.group(1))
            continue
        match = re.match(r'thread CPU (idle|\d+ running)[^:]*:(.*)', line)
        if match:
            phase = 'idle' if match.group(1) == 'idle' else 'running'
            events = re.search(r'\bvendetta/control-events=([\d.]+)%', match.group(2))
            metrics[f'cpu.{phase}.control_events'] = float(events.group(1)) if events else 0.0
            continue
        match = re.match(r'PSS anon MB (idle|\d+ running)[^:]*:(.*)', line)
        if match:
            phase = 'idle' if match.group(1) == 'idle' else 'running'
            worker = re.search(r'\bvendetta=([\d.]+)', match.group(2))
            if worker:
                metrics[f'mem.{phase}.worker_heap'] = float(worker.group(1))
            continue
        match = re.match(r'counts (idle per minute|per call (\w+)): (.*)', line)
        if match:
            scope = 'idle_per_minute' if match.group(2) is None else match.group(2)
            for kind, value in re.findall(r'(\w+)=([\d.]+)', match.group(3)):
                metrics[f'count.{scope}.{kind}'] = float(value)
    return metrics


def parse_kit(text):
    """VendettaKit's `benchmark LABEL: X ms` lines."""
    return {'kit.' + slug(label): float(value)
            for label, value in re.findall(r'^benchmark\s+(.+?): ([\d.]+) ms$', text, re.M)}


def run_bench(binary, seconds):
    command = [sys.executable, str(REPO / 'tests/server_bench.py'), str(binary), '--history', '1100',
               '--processes', '1500', '--claude-records', '12', '--seconds', str(seconds), '--counts']
    done = subprocess.run(command, cwd=REPO, capture_output=True, text=True, timeout=3600)
    sys.stdout.write(done.stdout)
    if done.returncode:
        sys.stderr.write(done.stderr[-4000:])
        raise SystemExit(f'server_bench.py failed ({done.returncode})')
    return parse_bench(done.stdout)


def run_kit():
    """The kit's benchmarks, serially (a parallel run keeps their prints), or {} without Swift."""
    if subprocess.run(['sh', '-c', 'command -v swift'], capture_output=True).returncode:
        print('kit: no Swift on PATH, skipped')
        return {}
    lib = subprocess.run([str(REPO / 'ios/scripts/kit.sh'), 'linux'], cwd=REPO, capture_output=True,
                         text=True, check=True).stdout.strip().splitlines()[-1]
    done = subprocess.run(['swift', 'test', '--build-system', 'native', '--package-path',
                           str(REPO / 'ios/Packages/VendettaKit'), '-Xlinker', f'-L{lib}', '--filter', 'Benchmark'],
                          cwd=REPO, capture_output=True, text=True, timeout=3600,
                          env={**os.environ, 'VENDETTA_BENCHMARK': '1'})
    sys.stdout.write('\n'.join(line for line in done.stdout.splitlines() if line.startswith('benchmark')) + '\n')
    if done.returncode:
        sys.stderr.write(done.stdout[-4000:] + done.stderr[-4000:])
        raise SystemExit(f'the kit benchmarks failed ({done.returncode})')
    return parse_kit(done.stdout)


def run_stream():
    """The app link's deflate stream against a deflate per frame, over three busy
    minutes: the server's and a phone's CPU (crates/kit/src/stream.rs)."""
    done = subprocess.run(['cargo', 'test', '--locked', '-p', 'vendetta-kit', '--release', '--lib',
                           'stream::tests::cost', '--', '--ignored', '--nocapture'],
                          cwd=REPO, capture_output=True, text=True, timeout=3600)
    sys.stdout.write('\n'.join(line for line in done.stdout.splitlines()
                               if line.startswith(('benchmark', 'stream:'))) + '\n')
    if done.returncode:
        sys.stderr.write(done.stdout[-4000:] + done.stderr[-4000:])
        raise SystemExit(f'the stream benchmark failed ({done.returncode})')
    metrics = parse_kit(done.stdout)
    sizes = re.search(r'per-frame deflate (\d+) B, stream (\d+) B', done.stdout)
    if sizes:
        metrics['wire.kit.per_frame'] = float(sizes.group(1))
        metrics['wire.kit.stream'] = float(sizes.group(2))
    return metrics


def medians(runs):
    names = sorted({name for run in runs for name in run})
    return {name: {'median': statistics.median([run[name] for run in runs if name in run]),
                   'runs': [run.get(name) for run in runs]} for name in names}


def compare(results, baseline):
    """[(name, baseline, value, runs, relative, floor)] of the metrics that regressed, and
    the names missing from the baseline."""
    regressions, new = [], []
    for name, result in results.items():
        entry = baseline.get('metrics', {}).get(name)
        if entry is None:
            new.append(name)
            continue
        relative, floor = tolerance(name, entry)
        base, value = entry['value'], result['median']
        if value > base * (1 + relative) and value - base > floor:
            regressions.append((name, base, value, result['runs'], relative, floor))
    return regressions, new


def summary(results, baseline, regressions, new):
    lines = ['| metric | baseline | value | runs | limit |', '|---|---|---|---|---|']
    bad = {r[0] for r in regressions}
    for name, result in sorted(results.items()):
        entry = baseline.get('metrics', {}).get(name)
        if entry is None:
            limit, base = 'new', '-'
        else:
            relative, floor = tolerance(name, entry)
            base = f'{entry["value"]:g}'
            limit = f'{max(entry["value"] * (1 + relative), entry["value"] + floor):.4g}'
        runs = ' '.join('-' if v is None else f'{v:g}' for v in result['runs'])
        mark = ' **regressed**' if name in bad else ''
        lines.append(f'| {name}{mark} | {base} | {result["median"]:g} | {runs} | {limit} |')
    return '\n'.join(lines)


def gh(*args, check=True):
    done = subprocess.run(['gh', *args], capture_output=True, text=True)
    if check and done.returncode:
        raise SystemExit(f'gh {args[0]} {args[1] if len(args) > 1 else ""}: {done.stderr.strip()}')
    return done.stdout


def commit_range(repo, sha):
    """The commits since the last passing run of this workflow: on this branch,
    else on main, else on any branch."""
    workflow = os.environ.get('PERF_WORKFLOW', 'perf.yml')
    branch = os.environ.get('GITHUB_REF_NAME', 'main')
    for scope in (['--branch', branch], ['--branch', 'main'], []):
        last = gh('run', 'list', '-R', repo, '--workflow', workflow, *scope, '--status', 'success',
                  '--limit', '1', '--json', 'headSha', '-q', '.[0].headSha // ""', check=False).strip()
        if last and last != sha:
            return f'https://github.com/{repo}/compare/{last}...{sha}', f'{last[:9]}..{sha[:9]}'
    return f'https://github.com/{repo}/commits/{sha}', f'up to {sha[:9]} (no earlier passing run)'


def family(name):
    """What one cause moves together: a call's or a phase's metrics (count.list_history,
    cpu.idle), each kit benchmark."""
    return '.'.join(name.split('.')[:2])


def issue_body(group, repo, sha, run_url):
    url, span = commit_range(repo, sha)
    rows = '\n'.join(f'| `{name}` | {base:g} | {value:g} | {" ".join("-" if v is None else f"{v:g}" for v in runs)} '
                     f'| +{relative:.0%} and +{floor:g} |' for name, base, value, runs, relative, floor in group)
    return (f'The nightly performance check found `{family(group[0][0])}` over its baseline.\n\n'
            f'| metric | baseline | value (median) | runs | limit |\n|---|---|---|---|---|\n{rows}\n\n'
            f'Commits: [{span}]({url}) on `{os.environ.get("GITHUB_REF_NAME", "?")}`. Run: {run_url}\n\n'
            'What each metric measures, and how to move a baseline on purpose: `tests/perf/nightly.py`.')


def file_issues(regressions):
    """One issue per family, or a comment on the open one of the same title."""
    repo, sha = os.environ['GITHUB_REPOSITORY'], os.environ.get('GITHUB_SHA', '')
    run_url = f'{os.environ.get("GITHUB_SERVER_URL", "https://github.com")}/{repo}/actions/runs/{os.environ.get("GITHUB_RUN_ID", "")}'
    gh('label', 'create', LABEL, '-R', repo, '--color', 'B60205', '--description',
       'Found by the nightly performance check', '--force', check=False)
    open_issues = json.loads(gh('issue', 'list', '-R', repo, '--label', LABEL, '--state', 'open',
                                '--limit', '200', '--json', 'number,title'))
    by_title = {issue['title']: issue['number'] for issue in open_issues}
    groups = {}
    for regression in regressions:
        groups.setdefault(family(regression[0]), []).append(regression)
    for name, group in sorted(groups.items()):
        title = f'Perf regression: {name}'
        body = issue_body(group, repo, sha, run_url)
        if title in by_title:
            print(gh('issue', 'comment', str(by_title[title]), '-R', repo, '--body', body).strip())
        else:
            print(gh('issue', 'create', '-R', repo, '--title', title, '--label', LABEL, '--body', body).strip())


def update_baseline(results, baseline):
    metrics = baseline.setdefault('metrics', {})
    for name, result in results.items():
        metrics.setdefault(name, {})['value'] = round(result['median'], 4)
    BASELINE.write_text(json.dumps(baseline, indent=2, sort_keys=True) + '\n')
    print(f'wrote {len(metrics)} baselines to {BASELINE.relative_to(REPO)}')


def self_test():
    bench = '''list_agents                  median    26.3 ms  min    25.0  max    29.1  bytes 32419
list_history                 median    37.0 ms  min    35.8  max    40.5  bytes 239449
list_history                 median    35.3 ms  min    34.8  max    36.8  bytes 239449
list_history (one chat)      median    43.4 ms  min    41.5  max   161.1  bytes 1160
app history   median   16.3 ms  min   13.8  61736 bytes  agents_result
CPU idle, one app connected: 3.6% of a core  vendetta=2.59%  vendetta-termin=0.55%
PSS anon MB idle, one app connected: vendetta=22.1  vendetta-app=12.3
thread CPU idle, one app connected: vendetta/control-events=2.11%  vendetta/project-files=0.20%
CPU 5 running: 12.6% of a core  vendetta=8.51%  vendetta-app=0.40%
app wire total: stream 21450 B in 310 frames; per-frame deflate and whole reads 98012 B in 312 frames
thread CPU 5 running: vendetta/control-connect=3.97%
counts idle per minute: all=1200  proc_stat=900  proc_other=10  stat=120  history_stat=0  getdents=6
counts per call overview: all=40  proc_stat=0  proc_other=0  stat=30  history_stat=24  getdents=1
'''
    got = parse_bench(bench)
    want = {'time.list_agents': 26.3, 'time.list_history': 37.0, 'time.list_history_one_chat': 43.4,
            'time.app_history': 16.3, 'cpu.idle.tree': 3.6, 'cpu.idle.worker': 2.59, 'mem.idle.worker_heap': 22.1,
            'cpu.idle.control_events': 2.11, 'cpu.running.tree': 12.6, 'cpu.running.worker': 8.51,
            'cpu.running.control_events': 0.0, 'count.idle_per_minute.proc_stat': 900.0,
            'count.overview.history_stat': 24.0, 'cpu.running.app': 0.4,
            'wire.running.stream': 21450.0, 'wire.running.per_frame': 98012.0}
    for name, value in want.items():
        assert got.get(name) == value, (name, got.get(name), value)
    assert parse_kit('benchmark Listing.tree() x3: 0.002 ms\nbenchmark snapshot: 412 KiB\n') == \
        {'kit.listing_tree_x3': 0.002}
    results = medians([{'count.a': 100, 'time.b': 10}, {'count.a': 140, 'time.b': 11}, {'count.a': 130}])
    assert results['count.a'] == {'median': 130, 'runs': [100, 140, 130]}, results
    baseline = {'metrics': {'count.a': {'value': 100}, 'time.b': {'value': 4}}}
    regressions, new = compare(results, baseline)
    # count.a: 130 > 125 and +30 > 20; time.b: 10.5 > 7 and +6.5 > 3.
    assert [r[0] for r in regressions] == ['count.a', 'time.b'], regressions
    regressions, _ = compare(results, {'metrics': {'count.a': {'value': 120}, 'time.b': {'value': 9}}})
    assert regressions == [], regressions  # within tolerance or under the floor
    _, new = compare({'kit.x': {'median': 1, 'runs': [1]}}, {'metrics': {}})
    assert new == ['kit.x']
    assert family('count.list_history.stat') == 'count.list_history' and family('kit.tree_x3') == 'kit.tree_x3'
    print('nightly.py self-test passed')


def main():
    parser = argparse.ArgumentParser(description=__doc__.split('\n\n')[0])
    parser.add_argument('--bin', type=Path, default=REPO / 'target/itest')
    parser.add_argument('--runs', type=int, default=3)
    parser.add_argument('--seconds', type=int, default=60, help="each bench window's length")
    parser.add_argument('--no-kit', action='store_true', help="skip VendettaKit's benchmarks")
    parser.add_argument('--out', type=Path, help='write the medians and runs here')
    parser.add_argument('--compare', type=Path, help='compare results written by --out instead of running')
    parser.add_argument('--file-issues', action='store_true')
    parser.add_argument('--update-baseline', action='store_true')
    parser.add_argument('--self-test', action='store_true')
    args = parser.parse_args()
    if args.self_test:
        return self_test()
    if args.compare:
        results = json.loads(args.compare.read_text())
    else:
        runs = [run_bench(args.bin, args.seconds) for _ in range(args.runs)]
        if not args.no_kit:
            kit = [run_kit() for _ in range(args.runs)]
            for run, extra in zip(runs, kit):
                run.update(extra)
        for run in runs:
            run.update(run_stream())
        results = medians(runs)
    if args.out:
        args.out.write_text(json.dumps(results, indent=2, sort_keys=True) + '\n')
    baseline = json.loads(BASELINE.read_text()) if BASELINE.exists() else {'metrics': {}}
    if args.update_baseline:
        return update_baseline(results, baseline)
    regressions, new = compare(results, baseline)
    table = summary(results, baseline, regressions, new)
    print(table)
    if os.environ.get('GITHUB_STEP_SUMMARY'):
        with open(os.environ['GITHUB_STEP_SUMMARY'], 'a') as out:
            out.write(f'## Performance\n\n{len(regressions)} regressed, {len(new)} without a baseline\n\n{table}\n')
    if new:
        print(f'without a baseline (not checked): {", ".join(new)}')
    if regressions:
        print(f'{len(regressions)} regressed: ' + ', '.join(r[0] for r in regressions))
        if args.file_issues:
            file_issues(regressions)
        raise SystemExit(1)
    print('no regressions')


if __name__ == '__main__':
    main()
