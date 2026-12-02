#!/usr/bin/env python3
"""A stand-in for pass-cli, secret-tool, and busctl, for the proton-pass
plugin's tests: never the real programs, never a real account.

`fake.py ROOT TOOL ARGS...`, TOOL `pass-cli`, `secret-tool`, or `busctl`.
ROOT holds the fixtures and what the fake saw:
- `fixtures.json`: `{token, name, shares, items}`; items change on create.
- `keyring.json`: `{attributes, token}`, what `secret-tool lookup` finds.
- `locked`: `false` (default), `true`, or `fail` for the login keyring.
- `session_root`: the plugin's session folder's parent, `ROOT/state/proton-pass`
  by default; a pass-cli run in a session elsewhere is a violation.
- `fail.json`: `{command, stderr}`: the next pass-cli `command` (such as
  `item view`) fails with `stderr`; removed once used.
- `calls.jsonl`: each run: tool, argv, which pass-cli variables were set,
  the reason, and stdin's SHA-256; never a value or the token.
- `violations`: a line for each rule a caller broke (a logout, a token or
  value on argv, a missing keyring backend, a session outside ROOT).
Errors are printed with SENTINEL, which no caller may pass on.
"""
import hashlib
import json
import os
from pathlib import Path
import sys

SENTINEL = 'FAKE-STDERR-SENTINEL'


def load(path, default):
    return json.loads(path.read_text()) if path.exists() else default


def violate(root, text):
    with open(root / 'violations', 'a') as out:
        out.write(text + '\n')


def fail(text, code=1):
    print(f'Error: {text}\n\nCaused by:\n    {SENTINEL}', file=sys.stderr)
    sys.exit(code)


def options(args):
    """`--name=value` and `--name value` pairs, and the words before them."""
    words, named, index = [], {}, 0
    while index < len(args):
        word = args[index]
        if word.startswith('--'):
            if '=' in word:
                name, value = word[2:].split('=', 1)
            else:
                name, value = word[2:], args[index + 1] if index + 1 < len(args) else ''
                index += 1
            named.setdefault(name, []).append(value)
        else:
            words.append(word)
        index += 1
    return words, named


def record(root, tool, args, stdin):
    entry = {'tool': tool, 'argv': args,
             'env': sorted(key for key in os.environ if key.startswith('PROTON_PASS_')),
             'reason': os.environ.get('PROTON_PASS_AGENT_REASON'),
             'key_provider': os.environ.get('PROTON_PASS_KEY_PROVIDER'),
             'linux_keyring': os.environ.get('PROTON_PASS_LINUX_KEYRING'),
             'session': os.environ.get('PROTON_PASS_SESSION_DIR')}
    if stdin is not None:
        entry['stdin_sha256'] = hashlib.sha256(stdin).hexdigest()
    with open(root / 'calls.jsonl', 'a') as out:
        out.write(json.dumps(entry) + '\n')


def secret_tool(root, args):
    record(root, 'secret-tool', args, None)
    keyring = load(root / 'keyring.json', None)
    if not keyring or args[:1] != ['lookup']:
        sys.exit(1)
    pairs = dict(zip(args[1::2], args[2::2]))
    if pairs != keyring['attributes']:
        sys.exit(1)
    sys.stdout.write(keyring['token'])


def busctl(root, args):
    record(root, 'busctl', args, None)
    if not os.environ.get('DBUS_SESSION_BUS_ADDRESS'):
        violate(root, 'busctl without a session bus')
    state = (root / 'locked').read_text().strip() if (root / 'locked').exists() else 'false'
    if state == 'fail':
        print(f'Failed to get property: {SENTINEL}', file=sys.stderr)
        sys.exit(1)
    print(f'b {state}')


def share_of(fixtures, share_id):
    return next((share for share in fixtures['shares'] if share['id'] == share_id), None)


def writable(role):
    if isinstance(role, str):
        return role in ('Owner', 'Manager', 'Editor')
    return bool(role.get('Custom', {}).get('permission', 0) & 4)


def need_reason(root, command):
    reason = os.environ.get('PROTON_PASS_AGENT_REASON', '')
    if not reason.strip():
        fail('Agent sessions must set the PROTON_PASS_AGENT_REASON environment variable')
    if len(reason) > 300 or any(ord(character) < 32 for character in reason):
        violate(root, f'{command}: a reason pass-cli refuses')
        fail('PROTON_PASS_AGENT_REASON is too long')


def pass_cli(root, args):
    stdin = sys.stdin.buffer.read() if '--from-template=-' in args else None
    record(root, 'pass-cli', args, stdin)
    words, named = options(args)
    command = ' '.join(words[:2]) if words[:1] in (['item'], ['share'], ['vault']) else ' '.join(words[:1])
    if words[:3] == ['item', 'create', 'login']:
        command = 'item create login'
    fixtures_path = root / 'fixtures.json'
    fixtures = load(fixtures_path, {})
    for value in fixtures.get('values', []) + [fixtures.get('token', '')]:
        if value and any(value in word for word in args):
            violate(root, f'{command}: a secret on argv')
    if os.environ.get('PROTON_PASS_KEY_PROVIDER') != 'keyring' \
            or os.environ.get('PROTON_PASS_LINUX_KEYRING') != 'dbus':
        violate(root, f'{command}: not the keyring backend over D-Bus')
    session = os.environ.get('PROTON_PASS_SESSION_DIR', '')
    sessions = Path((root / 'session_root').read_text().strip()) if (root / 'session_root').exists() \
        else root / 'state' / 'proton-pass'
    if not session.startswith(str(sessions / 'session-')):
        violate(root, f'{command}: a session outside the plugin\'s own')
    if command == 'logout':
        violate(root, 'logout')
        fail('logout is never run')
    if command != 'login' and 'PROTON_PASS_PERSONAL_ACCESS_TOKEN' in os.environ:
        violate(root, f'{command}: the token in its environment')
    failing = load(root / 'fail.json', None)
    if failing and failing['command'] == command:
        (root / 'fail.json').unlink()
        print(failing['stderr'] + f' {SENTINEL}', file=sys.stderr)
        sys.exit(1)
    state_path = Path(session) / 'fake-session.json'
    state = load(state_path, {})
    if command == 'login':
        if 'pat' in named or 'personal-access-token' in named:
            violate(root, 'login: a token on argv')
        token = os.environ.get('PROTON_PASS_PERSONAL_ACCESS_TOKEN')
        if token != fixtures['token']:
            fail('Error logging in: invalid access token')
        state_path.write_text(json.dumps({'logged_in': True}))
        print(f'Successfully logged in as personal access token: {fixtures["name"]}')
        return
    if state.get('expired'):
        fail('Your session has been invalidated and you have been logged out automatically.')
    if not state.get('logged_in'):
        fail('This operation requires an authenticated client')
    if command == 'info':
        print(json.dumps({'release_track': 'stable', 'id': 'N/A',
                          'personal_access_token_name': f'[Agent] {fixtures["name"]}',
                          'session_has_lock': False}, indent=2))
        return
    if command == 'share list':
        if named.get('only-vaults') != ['true'] or named.get('output') != ['json']:
            violate(root, 'share list: unexpected options')
        print(json.dumps({'shares': [{'id': share['id'], 'name': share['name'],
                                      'share_type': 'Vault', 'share_role': share['role']}
                                     for share in fixtures['shares']]}, indent=2))
        return
    if command == 'item list':
        share_id = named.get('share-id', [''])[0]
        if share_of(fixtures, share_id) is None:
            fail(f'Error listing items: Share with id {share_id} not found')
        if named.get('filter-state') != ['active']:
            violate(root, 'item list: trashed items asked for')
        items = [item for item in fixtures['items'] if item['share'] == share_id
                 and item.get('state', 'Active') == 'Active']
        print(json.dumps({'items': [{
            'id': item['id'], 'share_id': share_id, 'vault_id': 'v-' + share_id,
            'state': item.get('state', 'Active'), 'flags': [], 'create_time': '2026-01-01T00:00:00',
            'modify_time': '2026-01-01T00:00:00', 'last_use_time': None,
            'title': item['title'], 'item_type': item['type']} for item in items],
            'folders': []}, indent=2))
        return
    if command == 'item view':
        need_reason(root, command)
        share_id, item_id = named.get('share-id', [''])[0], named.get('item-id', [''])[0]
        item = next((item for item in fixtures['items'] if item['share'] == share_id
                     and item['id'] == item_id), None)
        if item is None:
            fail('Error retrieving item: Item not found')
        if 'field' not in named:
            if named.get('output') != ['json']:
                violate(root, 'item view: neither a field nor json')
            login = {name: value for name, value in item['fields'].items()}
            login['urls'] = item.get('urls', [])
            print(json.dumps({'item': {'id': item['id'], 'share_id': share_id,
                                       'content': {'title': item['title'], 'note': '',
                                                   'content': {'Login': login},
                                                   'extra_fields': []}}}, indent=2))
            return
        field = named.get('field', [''])[0].lower()
        found = next((value for name, value in item['fields'].items() if name.lower() == field), None)
        if found is None:
            fail(f'Field does not exist: {field}')
        sys.stdout.write(found + '\n')
        return
    if command == 'item totp':
        need_reason(root, command)
        if named.get('output') != ['json']:
            violate(root, 'item totp: not json')
        item = next((item for item in fixtures['items']
                     if item['share'] == named.get('share-id', [''])[0]
                     and item['id'] == named.get('item-id', [''])[0]), None)
        if item is None:
            fail('Error retrieving item: Item not found')
        codes = item.get('totp', {})
        print(json.dumps({'totp_codes': [{'field': name, 'code': code}
                                         for name, code in codes.items()]}, indent=2))
        return
    if command == 'item create login':
        need_reason(root, command)
        share = share_of(fixtures, named.get('share-id', [''])[0])
        if share is None:
            fail('Share with id not found')
        if not writable(share['role']):
            fail('Error creating login item: API error status: 403 Forbidden')
        template = json.loads(stdin)
        fields = {field['title']: field['value'] for field in template.get('extra_fields', [])}
        if template.get('password'):
            fields['password'] = template['password']
        ident = f'i-new-{sum(item["id"].startswith("i-new-") for item in fixtures["items"]) + 1}'
        fixtures['items'].append({'id': ident, 'share': share['id'], 'title': template['title'],
                                  'type': 'login', 'fields': fields,
                                  'username': template.get('username'),
                                  'urls': template.get('urls', [])})
        fixtures['values'] = fixtures.get('values', []) + list(fields.values())
        fixtures_path.write_text(json.dumps(fixtures))
        print(ident)
        return
    if command == 'item update':
        need_reason(root, command)
        item = next((item for item in fixtures['items']
                     if item['share'] == named.get('share-id', [''])[0]
                     and item['id'] == named.get('item-id', [''])[0]), None)
        if item is None:
            fail('Item not found')
        for change in named.get('field', []):
            name, value = change.split('=', 1)
            if name != 'note':
                violate(root, 'item update: a field other than the note')
            item['note'] = value
        fixtures_path.write_text(json.dumps(fixtures))
        print('Updated field: note')
        return
    violate(root, f'unexpected command: {command}')
    fail('unknown command')


def main(argv):
    root, tool, args = Path(argv[0]), argv[1], argv[2:]
    {'pass-cli': pass_cli, 'secret-tool': secret_tool, 'busctl': busctl}[tool](root, args)


if __name__ == '__main__':
    main(sys.argv[1:])
