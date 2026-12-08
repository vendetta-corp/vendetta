#!/usr/bin/env python3
"""Exercise offline notification recovery using only owned temporary checkpoints."""
import argparse
import copy
import fcntl
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile
from fixtures import build  # noqa: E402

ROOT = Path(__file__).resolve().parents[1]
CHECKPOINT = 'messaging-telegram-123-42.json'


def private_write(path, value):
    with open(path, 'w', opener=lambda name, flags: os.open(name, flags, 0o600)) as file:
        file.write(value)


def destination(thread):
    return {'channel': '-100123', 'thread': str(thread)}


def topic(name, pending, thread):
    return {
        'provider': 'omp', 'conversation_key': f'owned-conversation-{name}',
        'process_key': f'owned-process-{name}', 'session_known': True,
        'destination': destination(thread) if thread is not None else None,
        'name': name, 'closed': False, 'deleted': False, 'superseded': False,
        'closing': False, 'state': None, 'cursor': f'cursor-{name}',
        'supported': None, 'pending': pending,
    }


def fixture():
    resume = topic('resume', {'kind': 'resume', 'sequence': 11,
                             'previous_process': 'owned-process-resume'}, 1)
    resume['retired_input'] = {'process_key': 'older-process', 'sequence': 3}
    create = topic('create', {'kind': 'create'}, None)
    others = [
        {'kind': 'input', 'sequence': 12},
        {'kind': 'reply', 'message_id': 'original-message', 'chunk': 1},
        {'kind': 'interrupt', 'sequence': 13},
        {'kind': 'terminate', 'sequence': 14},
        {'kind': 'delete_topic', 'sequence': 15},
        {'kind': 'close'}, {'kind': 'reopen'}, {'kind': 'notice'}, {'kind': 'blocked'},
        {'kind': 'conversation_reset', 'sequence': 16, 'project': '/owned/project',
         'session': 'owned-session', 'window': '@1', 'pane': '%1', 'candidate': None},
    ]
    topics = [resume, create]
    for index, pending in enumerate(others, 10):
        item = topic(pending['kind'], pending, index)
        if pending['kind'] == 'conversation_reset':
            item['process_key'] = 'vendetta:process:v1/5:owned/3:omp/2:99/1:1'
        topics.append(item)
    return {
        'version': 1, 'platform': 'telegram', 'account': '123', 'owner': '42',
        'offset': 100, 'update': {'sequence': 90, 'destination': destination(90)},
        'notices': [{'destination': destination(91), 'chunk': 2}],
        'history': [{'destination': destination(1), 'message_id': 77}],
        'topics': topics,
    }


def preserved(old, new):
    """Original values survive; nested objects may gain serde default fields."""
    if isinstance(old, dict):
        return isinstance(new, dict) and all(key in new and preserved(value, new[key])
                                             for key, value in old.items())
    return old == new


def assert_preserved(before, after, retired):
    """Compare original metadata, not newly emitted serde default fields."""
    for key, value in before.items():
        # Each write of the state file is its next generation.
        if key == 'generation':
            assert after[key] > value, (key, after[key], value)
        elif key != 'topics':
            assert after[key] == value, (key, after[key], value)
    assert len(after['topics']) == len(before['topics'])
    for old, new in zip(before['topics'], after['topics']):
        for key, value in old.items():
            if old['name'] == retired and key in ('pending', 'superseded', 'retired_operations'):
                continue
            # An uncertain deletion retires as deleted and closed, and keeps
            # no transcript cursor or delivered final.
            if old['name'] == retired == 'delete_topic' and key in ('deleted', 'closed'):
                continue
            if old['name'] == retired == 'delete_topic' and key in ('cursor', 'final_reference'):
                assert new.get(key) is None, (key, new.get(key))
                continue
            assert preserved(value, new[key]), (old['name'], key, new[key], value)
        if old['name'] != retired:
            assert new.get('retired_operations', []) == old.get('retired_operations', [])


def handle_topic(state, name):
    return next(item for item in state['topics'] if item['name'] == name)


def assert_retired(before, after, name):
    assert_preserved(before, after, name)
    old = next(item for item in before['topics'] if item['name'] == name)
    new = next(item for item in after['topics'] if item['name'] == name)
    assert new['pending'] is None
    assert new['superseded'] is (name == 'create')
    assert new['deleted'] is (name == 'delete_topic')
    assert new['closed'] is (name == 'delete_topic' or old['closed'])
    receipts = new['retired_operations']
    previous = old.get('retired_operations', [])
    assert len(receipts) == len(previous) + 1
    assert receipts[:-1] == previous
    receipt = receipts[-1]
    assert receipt['pending'] == old['pending']
    assert receipt['disposition'] == 'without_replay'
    assert receipt['consumed_offset'] == before['offset']
    assert isinstance(receipt['retired_at_ms'], int) and receipt['retired_at_ms'] > 0
    for key in ('provider', 'conversation_key', 'process_key', 'destination'):
        assert receipt[key] == old[key], (key, receipt[key], old[key])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--binary', type=Path, default=build.BIN / 'vendetta-telegram')
    args = parser.parse_args()
    binary = args.binary.resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix='vt-nr-') as temporary:
        root = Path(temporary)
        env = os.environ.copy()
        # Keep HOME and CODEX_HOME unchanged; all writable state belongs to this test.
        for variable in ('XDG_STATE_HOME', 'XDG_CONFIG_HOME', 'XDG_CACHE_HOME',
                         'XDG_DATA_HOME', 'XDG_RUNTIME_DIR'):
            directory = root / variable.lower()
            directory.mkdir(mode=0o700)
            env[variable] = str(directory)
        empty_path = root / 'empty-path'
        empty_path.mkdir(mode=0o700)
        env['PATH'] = str(empty_path)  # No curl, tmux, provider, or credential helper.
        config = root / 'intentionally-invalid.toml'
        private_write(config, 'This is not valid TOML: recovery must never load configuration.\n')
        state_dir = Path(env['XDG_STATE_HOME']) / 'vendetta' / 'notifications'
        state_dir.parent.mkdir(mode=0o700)
        state_dir.mkdir(mode=0o700)
        checkpoint = state_dir / CHECKPOINT
        original = fixture()
        private_write(checkpoint, json.dumps(original))

        def command(*arguments, success=True):
            result = subprocess.run(
                [str(binary), '--config', str(config), 'recovery', *arguments],
                env=env, cwd=root, stdin=subprocess.DEVNULL, capture_output=True,
                text=True, timeout=20)
            assert (result.returncode == 0) == success, (
                arguments, result.returncode, result.stdout, result.stderr)
            return result

        def inspect():
            raw = checkpoint.read_bytes()
            result = command('list')
            assert checkpoint.read_bytes() == raw, 'Listing changed checkpoint bytes'
            rows = json.loads(result.stdout)
            assert len(rows) == 1 and rows[0]['checkpoint'] == CHECKPOINT, rows
            row = rows[0]
            assert row['revision'] == hashlib.sha256(raw).hexdigest(), row
            handles = [item['operation'] for item in row['operations']]
            assert len(handles) == len(set(handles)), handles
            assert all(re.fullmatch('[0-9a-f]{64}', handle) for handle in handles)
            return row

        def handle(row, name):
            matches = [item for item in row['operations'] if item['name'] == name]
            assert len(matches) == 1, (name, row)
            return matches[0]

        def retire_arguments(row, name):
            return ('retire', '--checkpoint', row['checkpoint'], '--revision', row['revision'],
                    '--operation', handle(row, name)['operation'])

        def refused(arguments, diagnostic=None):
            raw = checkpoint.read_bytes()
            result = command(*arguments, success=False)
            assert checkpoint.read_bytes() == raw, 'Refusal changed checkpoint bytes'
            assert not result.stdout.strip(), result.stdout
            if diagnostic is not None:
                assert diagnostic in result.stderr.lower(), result.stderr

        row = inspect()
        for item in original['topics']:
            operation = handle(row, item['name'])
            assert operation['kind'] == item['pending']['kind'], operation
            assert operation['retire_supported'] is (item['name'] != 'reply')
        # CLI consent is mandatory even when all exact handles are supplied.
        refused(retire_arguments(row, 'resume'), '--without-replay')
        worker = state_dir / 'worker.lock'
        private_write(worker, '')
        with worker.open('r+') as lock:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
            refused((*retire_arguments(row, 'resume'), '--without-replay'), 'worker')
            assert inspect() == row, 'Listing must remain available with an active worker'

        # An otherwise valid external checkpoint update invalidates every old revision.
        changed = copy.deepcopy(original)
        changed['offset'] = 101
        private_write(checkpoint, json.dumps(changed))
        refused((*retire_arguments(row, 'resume'), '--without-replay'))
        row = inspect()
        # Replies expire through their own delivery timeout.
        refused((*retire_arguments(row, 'reply'), '--without-replay'))
        for name in ('input', 'interrupt', 'terminate', 'close', 'reopen', 'notice',
                     'blocked', 'conversation_reset'):
            assert handle(row, name)['retire_supported'] is True, name
        # The owner update claim still fences its own destination.
        claimed = copy.deepcopy(json.loads(checkpoint.read_text()))
        claimed['update']['destination'] = handle_topic(claimed, 'input')['destination']
        private_write(checkpoint, json.dumps(claimed))
        assert handle(inspect(), 'input')['retire_supported'] is False
        private_write(checkpoint, json.dumps(changed))
        row = inspect()

        for name in ('resume', 'create', 'delete_topic'):
            row = inspect()
            old_arguments = retire_arguments(row, name)
            before = json.loads(checkpoint.read_text())
            returned = json.loads(command(*old_arguments, '--without-replay').stdout)
            after = json.loads(checkpoint.read_text())
            assert_retired(before, after, name)
            fresh = inspect()  # Validates persisted retired receipts through the real loader.
            assert returned == fresh, (returned, fresh)
            assert returned['revision'] != row['revision']
            assert all(item['operation'] != handle(row, name)['operation']
                       for item in fresh['operations'])
            refused((*old_arguments, '--without-replay'))
            # Even a current revision cannot make an already retired handle usable again.
            refused(('retire', '--checkpoint', CHECKPOINT, '--revision', fresh['revision'],
                     '--operation', handle(row, name)['operation'], '--without-replay'))
            assert checkpoint.stat().st_mode & 0o077 == 0

        # A later independent Resume may be retired without erasing the first receipt.
        prior = inspect()
        later = json.loads(checkpoint.read_text())
        first_receipt = copy.deepcopy(later['topics'][0]['retired_operations'][0])
        later['offset'] = 111
        later['topics'][0]['pending'] = {
            'kind': 'resume', 'sequence': 110,
            'previous_process': later['topics'][0]['process_key'],
        }
        private_write(checkpoint, json.dumps(later))
        current = inspect()
        operation = handle(current, 'resume')
        assert operation['retire_supported'] is True
        refused(('retire', '--checkpoint', CHECKPOINT, '--revision', prior['revision'],
                 '--operation', operation['operation'], '--without-replay'))
        later_arguments = retire_arguments(current, 'resume')
        returned = json.loads(command(*later_arguments, '--without-replay').stdout)
        after = json.loads(checkpoint.read_text())
        assert_retired(later, after, 'resume')
        receipts = after['topics'][0]['retired_operations']
        assert len(receipts) == 2
        assert receipts[0] == first_receipt
        assert receipts[0]['pending']['sequence'] == 11
        assert receipts[1]['pending']['sequence'] == 110
        assert receipts[1]['consumed_offset'] == 111
        assert inspect() == returned
        refused((*later_arguments, '--without-replay'))

        final = json.loads(checkpoint.read_text())
        assert final['offset'] == 111
        assert final['history'] == original['history']
        assert final['update'] == original['update']
        assert final['notices'] == original['notices']
        assert final['topics'][0]['retired_input'] == original['topics'][0]['retired_input']
        assert len(final['topics']) == len(original['topics'])
        assert all(preserved(old['pending'], new['pending'])
                   for old, new in zip(original['topics'][2:], final['topics'][2:])
                   if old['name'] != 'delete_topic')
        assert not (root / 'absent.sock').exists()
    print('PASS: offline list, consent, worker lock, stale revision, supported and refused fences, '
          'exact Resume/Create/topic-deletion retirement, append-only later Resume, preserved metadata, '
          'and repeat refusal')


if __name__ == '__main__':
    main()
