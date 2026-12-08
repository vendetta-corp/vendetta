#!/usr/bin/env python3
"""This repository's development hooks (scripts/dev-hooks/check.py) on synthetic input:
which commands are refused outside tests/slot and which pass; the turn-end notice
naming only the uncommitted files this session's transcript edited, quiet otherwise;
the pre-commit hook refusing a badly formatted staged Rust file. Owned temporary
repositories only."""
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]
CHECK = ROOT / 'scripts/dev-hooks/check.py'
PRE_COMMIT = ROOT / '.githooks/pre-commit'
ENV = {key: value for key, value in os.environ.items() if key != 'VENDETTA_IN_SLICE'}
ENV['VENDETTA_SCRUB_RULES'] = '/nonexistent/vendetta-scrub-rules'


def run(action, stdin, *args, env=ENV):
    done = subprocess.run([sys.executable, str(CHECK), action, *args], input=stdin, env=env,
                          capture_output=True, text=True, timeout=30)
    assert done.returncode == 0 and not done.stderr, done
    return done.stdout


def refused(command):
    out = run('pre-tool', json.dumps({'tool_name': 'Bash', 'tool_input': {'command': command}}))
    return json.loads(out)['hookSpecificOutput']['permissionDecisionReason'] if out else None


def git(repo, *args):
    return subprocess.run(['git', '-C', str(repo), '-c', 'user.name=T', '-c', 'user.email=t@example.invalid',
                           '-c', 'commit.gpgsign=false', *args], check=True, capture_output=True, text=True,
                          env={**ENV, 'GIT_CONFIG_GLOBAL': '/dev/null'}).stdout


def main():
    for command in ('cargo build', 'cargo nextest run -p vendetta relay', 'cd x && cargo clippy -p a',
                    'RUSTFLAGS=x timeout 60 cargo +nightly test', 'python3 tests/teams.py',
                    'cd web && bun run e2e e2e/diff.spec.ts', 'bun test tests/omp.test.ts', 'bunx playwright test',
                    'bash -c "cargo check -p vendetta"', 'ls; python3 -u tests/diff.py | tail',
                    'ios/scripts/isim-diff.sh --build', 'nice -n 10 cargo build'):
        reason = refused(command)
        assert reason and 'tests/slot' in reason, (command, reason)
    for command in ('tests/slot cargo build', '../tests/slot cargo nextest run -p a x',
                    'tests/slot --integration python3 tests/teams.py', 'cargo fmt --all --check',
                    'python3 tests/run.py --changed main --run', 'grep -rn "cargo build" docs',
                    "cat <<'EOF' > notes.md\ncargo build\npython3 tests/x.py\nEOF", 'git -C . log --oneline',
                    'echo cargo test', 'cd web && tests/slot bun run test', 'cargo metadata --format-version 1'):
        assert refused(command) is None, command
    assert run('pre-tool', json.dumps({'tool_name': 'Bash', 'tool_input': {'command': 'cargo build'}}),
               env={**ENV, 'VENDETTA_IN_SLICE': '1'}) == ''
    assert json.loads(run('command', 'cargo test -p a'))['refuse']
    assert run('pre-tool', 'not json') == '', 'its own error is silent'
    print('PASS builds and tests are refused outside tests/slot, everything else passes')

    with tempfile.TemporaryDirectory(prefix='vendetta-dev-hooks-') as temporary:
        root = Path(temporary).resolve()
        repo = root / 'repo'
        repo.mkdir()
        git(repo, 'init', '-q', '-b', 'main')
        for name in ('mine.rs', 'theirs.rs', 'clean.rs'):
            (repo / name).write_text('fn main() {}\n')
        git(repo, 'add', '.')
        git(repo, 'commit', '-q', '-m', 'start')
        transcript = root / 'session.jsonl'

        def stop(edited, active=False):
            transcript.write_text('\n'.join(json.dumps({'type': 'assistant', 'message': {'content': [
                {'type': 'tool_use', 'name': name, 'input': {'file_path': str(repo / path)}}]}})
                for name, path in edited) + '\n')
            out = run('stop', json.dumps({'cwd': str(repo), 'transcript_path': str(transcript),
                                          'stop_hook_active': active}))
            return json.loads(out)['reason'] if out else None

        assert stop([('Edit', 'mine.rs')]) is None, 'a clean tree is quiet'
        (repo / 'theirs.rs').write_text('fn main() { /* theirs */ }\n')
        (repo / 'scratch.txt').write_text('untracked\n')
        assert stop([('Edit', 'mine.rs'), ('Read', 'theirs.rs')]) is None, 'only others\' edits: quiet'
        (repo / 'mine.rs').write_text('fn main() { /* mine */ }\n')
        reason = stop([('Edit', 'mine.rs'), ('Write', 'clean.rs')])
        assert reason.startswith('Vendetta: uncommitted changes you made: mine.rs. Commit them'), reason
        assert 'theirs.rs' not in reason and 'scratch' not in reason, reason
        assert stop([('Edit', 'mine.rs')], active=True) is None, 'sent back once'
        (repo / '.git/MERGE_HEAD').write_text('0' * 40 + '\n')
        assert stop([('Edit', 'mine.rs')]) is None, 'a merge in progress is quiet'
        (repo / '.git/MERGE_HEAD').unlink()
        # A Codex session's apply_patch, relative to its folder.
        transcript.write_text(json.dumps({'type': 'response_item', 'payload': {
            'type': 'custom_tool_call', 'name': 'apply_patch', 'cwd': str(repo),
            'input': '*** Begin Patch\n*** Update File: mine.rs\n@@\n-x\n+y\n*** End Patch'}}) + '\n')
        out = run('stop', json.dumps({'cwd': str(repo), 'transcript_path': str(transcript)}))
        assert 'mine.rs' in json.loads(out)['reason'], out
        # omp names its edits itself.
        notice = json.loads(run('dirty', '', str(repo), str(repo / 'mine.rs'), str(repo / 'clean.rs')))['notice']
        assert notice and 'mine.rs' in notice and 'clean.rs' not in notice, notice
        assert json.loads(run('dirty', '', str(repo), str(repo / 'clean.rs')))['notice'] is None
        print('PASS the turn-end notice names only this session\'s uncommitted files, once, and is quiet otherwise')

        # The pre-commit hook checks staged Rust only.
        if shutil.which('rustfmt'):
            # This checkout's hooks, as the owner's main checkout runs them; stand-in scrub rules.
            git(repo, 'config', 'core.hooksPath', str(PRE_COMMIT.parent))
            (repo / 'clean.rs').write_text('fn main(){let x=1;}\n')
            git(repo, 'add', 'clean.rs')
            refused_commit = subprocess.run(['git', '-C', str(repo), '-c', 'user.name=T', '-c',
                                             'user.email=t@example.invalid', 'commit', '-q', '-m', 'bad'],
                                            capture_output=True, text=True, env=ENV)
            assert refused_commit.returncode != 0 and 'clean.rs' in refused_commit.stderr, refused_commit
            (repo / 'clean.rs').write_text('fn main() {\n    let x = 1;\n}\n')
            git(repo, 'add', 'clean.rs')
            git(repo, 'commit', '-q', '-m', 'good')
            print('PASS the pre-commit hook refuses an unformatted staged Rust file and passes a formatted one')
    print('dev hooks passed')


if __name__ == '__main__':
    try:
        main()
    except AssertionError as error:
        print(f'FAIL {error}', file=sys.stderr)
        sys.exit(1)
