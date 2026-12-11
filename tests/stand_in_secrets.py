#!/usr/bin/env python3
"""A stand-in password manager for the secrets tests, never a real one.

As a plugin, `stand_in_secrets.py DIR [--scheme S] [--plugin NAME] [--open]` serves
`secrets-S` (`secrets-test` by default) per the provider contract
(docs/protocol.md, "Secrets"): `status`, `search`, `describe`, `reveal`, and
`save` over the fixture vaults and items below, every method the worker's
alone (`--open` lets any caller in, for tests of the stand-in itself). Its
values are made up for tests and printed nowhere.

DIR is the test's, outside the worker's state:
- `state`: `ready` (no file), `locked`, `signed_out`, or `error`, read at each call.
- `hold`: while it exists at start, services are not declared yet.
- `items.json`: `{vaults, items}` in the shape of `VAULTS` and `ITEMS`, to replace them.
- `delay_ms`: how long each call waits before answering.
- `calls.jsonl`: one line per call: method, caller, and arguments, with a
  save's values as their SHA-256 and a reveal's answer left out.

As a module, tests use `table()` for the config, `value()` and `values()` for
what an item holds, `calls()`, `set_state()`, and `leaks()`, which finds a
value, its JSON or base64, or any fixture's `vt-fixture-` marker in files.
"""
import base64
import hashlib
import json
import os
from pathlib import Path
import sys

SCHEME = 'test'
PLUGIN = 'fake-secrets'
MAX_VALUE = 16 * 1024
DEFAULT_FIELD = 'password'

VAULTS = [
    {'id': 'v-agents', 'name': 'Agents', 'writable': True},
    {'id': 'v-personal', 'name': 'Personal', 'writable': True},
    {'id': 'v-shared', 'name': 'Shared', 'writable': False},
    {'id': 'v-twin-1', 'name': 'Twin', 'writable': True},
    {'id': 'v-twin-2', 'name': 'Twin', 'writable': True},
]

# Every value holds it, so a part of one is found too.
MARKER = 'vt-fixture-'
# A key-shaped value, its armour put together here so no scanner takes this
# file for a key; the body is base64 of fixture text.
ARMOUR = 'OPENSSH ' + 'PRIVATE' + ' KEY'
KEY = (f'-----BEGIN {ARMOUR}-----\n'
       'dnQtZml4dHVyZS1kZXBsb3kta2V5LW5vdC1hLXJlYWwta2V5LVpxNEJ3OHhUbTJy\n'
       'Rmw5Y1ZoNmtOM3NZMWdKN3BEMHVXNWVYOGlMNG9INmFNMnpSOWI=\n'
       f'-----END {ARMOUR}-----\n')

# Each value is unique and found nowhere else, so a test can look for it.
ITEMS = [
    {'id': 'i-github', 'vault': 'v-agents', 'title': 'GitHub PAT', 'kind': 'login',
     'username': 'fixture-bot', 'urls': ['https://github.com'],
     'fields': {'password': 'vt-fixture-github-Q7rX2mPz9LwK4nB8'}},
    {'id': 'i-npm', 'vault': 'v-agents', 'title': 'npm', 'kind': 'custom',
     'urls': ['https://registry.npmjs.org'],
     'fields': {'token': 'vt-fixture-npm-T3vY8cHs1QaZ6dFe'}},
    {'id': 'i-kube', 'vault': 'v-agents', 'title': 'k8s', 'kind': 'custom',
     'fields': {'config': 'apiVersion: v1\nkind: Config\ntoken: vt-fixture-kube-Wm5Rj2Gt7Lp0Xs4N\n'}},
    {'id': 'i-cloudflare', 'vault': 'v-agents', 'title': 'Cloudflare deploy', 'kind': 'login',
     'username': 'deploy@example.invalid', 'urls': ['https://dash.cloudflare.com'],
     'fields': {'password': 'vt-fixture-cloudflare-Hn6Kd3Bv8Ys1Mq0E'}},
    # Its std and URL-safe base64 differ (`+`/`/` against `-`/`_`).
    {'id': 'i-slash', 'vault': 'v-agents', 'title': 'CI/CD', 'kind': 'login',
     'fields': {'password': 'vt-fixture-slash~~~???-Hk3'}},
    {'id': 'i-deploy-key', 'vault': 'v-agents', 'title': 'Deploy key', 'kind': 'ssh_key',
     'fields': {'private_key': KEY}},
    {'id': 'i-dup-1', 'vault': 'v-agents', 'title': 'Duplicate', 'kind': 'login',
     'fields': {'password': 'vt-fixture-duplicate-one-Pf2Lx9Cw'}},
    {'id': 'i-dup-2', 'vault': 'v-agents', 'title': 'Duplicate', 'kind': 'login',
     'fields': {'password': 'vt-fixture-duplicate-two-Ge7Nz4Rb'}},
    {'id': 'i-big', 'vault': 'v-agents', 'title': 'Too big', 'kind': 'note',
     'fields': {'password': 'vt-fixture-big-' + 'x' * MAX_VALUE}},
    {'id': 'i-bank', 'vault': 'v-personal', 'title': 'Bank', 'kind': 'login',
     'username': 'owner@example.invalid', 'urls': ['https://bank.example.invalid'],
     'fields': {'password': 'vt-fixture-bank-Zc8Vm1Qk5Tr3Ya7W'}},
    {'id': 'i-telegram', 'vault': 'v-personal', 'title': 'Telegram bot', 'kind': 'login',
     'fields': {'password': '123456789:vt-fixture-telegram-Ab4Cd7Ef0Gh'}},
    {'id': 'i-ntfy', 'vault': 'v-personal', 'title': 'ntfy', 'kind': 'login',
     'urls': ['https://ntfy.example.invalid'],
     'fields': {'password': 'tk_vt-fixture-ntfy-Mx4Pw7Qs2Rv9Tk5Z'}},
    {'id': 'i-wiki', 'vault': 'v-shared', 'title': 'Team wiki', 'kind': 'login',
     'username': 'team@example.invalid', 'urls': ['https://wiki.example.invalid'],
     'fields': {'password': 'vt-fixture-wiki-Jd6Hs2Lf9Kq4Bn1X'}},
    {'id': 'i-twin', 'vault': 'v-twin-1', 'title': 'Token', 'kind': 'login',
     'fields': {'password': 'vt-fixture-twin-Rt5Wq8Ey3Uo6Ip2A'}},
]


# ---- For tests ----

def table(directory, plugin=PLUGIN, scheme=SCHEME, open=False):
    """The config lines that have the worker run this stand-in on `directory`."""
    command = [sys.executable, str(Path(__file__).resolve()), str(directory), '--scheme', scheme,
               '--plugin', plugin]
    if open:
        command.append('--open')
    return f'\n[plugins.{plugin}]\ncommand = {json.dumps(command)}\n'


def fixtures(directory=None):
    """The vaults and items `directory`'s stand-in serves."""
    path = directory and Path(directory) / 'items.json'
    if path and path.exists():
        loaded = json.loads(path.read_text())
        return loaded['vaults'], loaded['items']
    return VAULTS, ITEMS


def value(reference, directory=None):
    """The value a reference names, as `test://Agents/GitHub PAT[/FIELD]`,
    by names or ids; the stand-in's own resolution."""
    vaults, items = fixtures(directory)
    found, field = describe(vaults, items, reference.split('://', 1)[0], reference)
    return found['fields'][field]


def values(directory=None):
    """Every value the fixtures hold, by `ITEM_ID/FIELD` (`i-github/password`),
    which a test may print where it must never print the value."""
    return {f'{item["id"]}/{field}': text for item in fixtures(directory)[1]
            for field, text in item['fields'].items()}


def calls(directory, method=None):
    path = Path(directory) / 'calls.jsonl'
    if not path.exists():
        return []
    lines = [json.loads(line) for line in path.read_text().splitlines()]
    return [line for line in lines if method is None or line['method'] == method]


def set_state(directory, state):
    path = Path(directory) / 'state'
    if state == 'ready':
        path.unlink(missing_ok=True)
    else:
        path.write_text(state)


def forms(text):
    """A value as it might leak: itself, as a JSON string holds it, and its
    standard and URL-safe base64 at each of the three alignments it could
    have inside longer data (the whole 3-byte groups after skipping 0, 1, or
    2 bytes, which encode the same wherever they sit)."""
    data = text.encode()
    found = {data, json.dumps(text)[1:-1].encode(), json.dumps(text, ensure_ascii=False)[1:-1].encode()}
    for skip in range(3):
        part = data[skip:]
        part = part[:len(part) - len(part) % 3]
        if len(part) >= 6:
            found.update((base64.b64encode(part), base64.urlsafe_b64encode(part)))
    return sorted(found)


def leaks(paths, secrets=None):
    """`(path, label)` for each file under `paths` that holds one of `secrets`
    (`{label: value}`, every fixture's by default), as itself, JSON, or
    base64, or the fixtures' marker (label `marker`), which a part of any
    value holds. Directories are walked; missing paths are skipped."""
    secrets = values() if secrets is None else secrets
    patterns = [(label, form) for label, secret in {**secrets, 'marker': MARKER}.items()
                for form in forms(secret)]
    found = []
    for root in map(Path, paths):
        files = [root] if root.is_file() else sorted(path for path in root.rglob('*') if path.is_file()) \
            if root.is_dir() else []
        for path in files:
            try:
                data = path.read_bytes()
            except OSError:
                continue
            found.extend((str(path), label) for label, form in dict(
                (label, form) for label, form in patterns if form in data).items())
    return found


# ---- The plugin ----

class Refused(Exception):
    pass


def decode(part):
    out, index, raw = bytearray(), 0, part.encode()
    while index < len(raw):
        if raw[index:index + 1] == b'%':
            out.append(int(raw[index + 1:index + 3], 16))
            index += 3
        else:
            out.append(raw[index])
            index += 1
    return out.decode()


def metadata(vaults, item):
    vault = next(vault for vault in vaults if vault['id'] == item['vault'])
    shown = {'id': item['id'], 'vault': {'id': vault['id'], 'name': vault['name']},
             'title': item['title'], 'kind': item['kind'], 'fields': sorted(item['fields'])}
    if item.get('username'):
        shown['username'] = item['username']
    if item.get('urls'):
        shown['urls'] = item['urls']
    return shown


def one(matches, by_id):
    if by_id:
        return by_id[0]
    if not matches:
        raise Refused('secrets_not_found')
    if len(matches) > 1:
        raise Refused('secrets_ambiguous')
    return matches[0]


def describe(vaults, items, scheme, reference):
    prefix = f'{scheme}://'
    if not reference.startswith(prefix):
        raise Refused('secrets_not_found')
    parts = reference[len(prefix):].split('/')
    if len(parts) not in (2, 3):
        raise Refused('secrets_not_found')
    vault_name, item_name = decode(parts[0]), decode(parts[1])
    field = decode(parts[2]) if len(parts) == 3 else DEFAULT_FIELD
    vault = one([vault for vault in vaults if vault['name'] == vault_name],
                [vault for vault in vaults if vault['id'] == vault_name])
    inside = [item for item in items if item['vault'] == vault['id']]
    item = one([item for item in inside if item['title'] == item_name],
               [item for item in inside if item['id'] == item_name])
    if field not in item['fields']:
        raise Refused('secrets_no_field')
    return item, field


def serve(directory, scheme, plugin, open_callers):
    import socket
    import threading
    import time

    directory = Path(directory)
    vaults, items = fixtures(directory)
    items = [dict(item) for item in items]
    lock = threading.Lock()
    pending, events, counter = {}, [], [0]
    arrived = threading.Event()
    threading.Thread(target=lambda: (sys.stdin.read(), os._exit(0)), daemon=True).start()
    control = socket.socket(socket.AF_UNIX)
    control.connect(os.environ['VENDETTA_CONTROL_SOCKET'])
    stream = control.makefile()

    def call(method, params):
        with lock:
            counter[0] += 1
            ident = counter[0]
            waiter = threading.Event()
            pending[ident] = [waiter, None]
            control.sendall((json.dumps({'type': 'request', 'id': ident, 'method': method,
                                         'params': params}) + '\n').encode())
        waiter.wait(60)
        frame = pending.pop(ident)[1] or {'error': 'no answer'}
        return frame

    def reader():
        for line in stream:
            frame = json.loads(line)
            if frame.get('type') == 'response':
                entry = pending.get(frame['id'])
                if entry:
                    entry[1] = frame
                    entry[0].set()
            elif frame.get('type') == 'event':
                events.append(frame['event'])
                arrived.set()
        os._exit(0)

    threading.Thread(target=reader, daemon=True).start()

    def record(method, caller, args):
        with lock, open(directory / 'calls.jsonl', 'a') as log:
            log.write(json.dumps({'method': method, 'caller': caller, 'args': args}) + '\n')

    def state():
        path = directory / 'state'
        return path.read_text().strip() if path.exists() else 'ready'

    def ready():
        current = state()
        if current != 'ready':
            raise Refused({'locked': 'secrets_locked', 'signed_out': 'secrets_signed_out'}
                          .get(current, 'secrets_failed'))

    def answer(method, args):
        if method == 'status':
            current = state()
            status = {'name': 'Fixture Vault', 'state': current if current in
                      ('ready', 'locked', 'signed_out') else 'error',
                      'account': 'fixture@example.invalid', 'vaults': []}
            if current == 'ready':
                status['vaults'] = vaults
            return status
        ready()
        if method == 'search':
            query = args['query'].lower()
            wanted = args.get('vaults')
            found = [item for item in items
                     if (wanted is None or item['vault'] in wanted)
                     and any(query in text.lower() for text in
                             [item['title'], item.get('username') or '', *item.get('urls', [])])]
            return {'items': [metadata(vaults, item) for item in found[:args['limit']]]}
        if method == 'describe':
            item, field = describe(vaults, items, scheme, args['reference'])
            return {'item': metadata(vaults, item), 'field': field}
        if method == 'reveal':
            item = next((item for item in items
                         if item['vault'] == args['vault'] and item['id'] == args['item']), None)
            if item is None:
                raise Refused('secrets_not_found')
            if args['field'] not in item['fields']:
                raise Refused('secrets_no_field')
            text = item['fields'][args['field']]
            if len(text.encode()) > MAX_VALUE:
                raise Refused('secrets_too_large')
            return {'value': text}
        if method == 'urls':
            item = next((item for item in items
                         if item['vault'] == args['vault'] and item['id'] == args['item']), None)
            if item is None:
                raise Refused('secrets_not_found')
            return {'urls': item.get('urls', [])}
        if method == 'save':
            vault = next((vault for vault in vaults if vault['id'] == args['vault']), None)
            if vault is None:
                raise Refused('secrets_not_found')
            if not vault['writable']:
                raise Refused('secrets_read_only')
            if not args['fields']:
                raise Refused('secrets_failed: an item needs a value')
            if any(len(text.encode()) > MAX_VALUE for text in args['fields'].values()):
                raise Refused('secrets_too_large')
            with lock:
                ident = f'i-saved-{sum(item["id"].startswith("i-saved-") for item in items) + 1}'
                item = {'id': ident, 'vault': vault['id'], 'title': args['title'],
                        'kind': 'login', 'fields': dict(args['fields'])}
                if args.get('username'):
                    item['username'] = args['username']
                if args.get('urls'):
                    item['urls'] = args['urls']
                items.append(item)
            return {'item': metadata(vaults, item)}
        raise Refused('secrets_failed: unknown method')

    def shown(method, args):
        if method != 'save':
            return args
        return {**args, 'fields': {name: {'sha256': hashlib.sha256(text.encode()).hexdigest(),
                                          'bytes': len(text.encode())}
                                   for name, text in args['fields'].items()}}

    def handle(event):
        taken = call('service_take', {'call': event['call']}).get('result')
        if not taken:
            return
        # Every call gets an answer, whatever goes wrong here.
        try:
            method, args = taken['method'], taken.get('args') or {}
            record(method, taken.get('caller'), shown(method, args))
            delay = directory / 'delay_ms'
            if delay.exists():
                time.sleep(int(delay.read_text()) / 1000)  # sleep-ok: the stand-in provider's delay as told
            reply = {'result': answer(method, args)}
        except Refused as refused:
            reply = {'error': str(refused.args[0])}
        except Exception:  # noqa: BLE001 - a fixture's fault is still an answer
            reply = {'error': 'secrets_failed: the stand-in could not answer'}
        call('service_reply', {'call': event['call'], **reply})

    call('hello', {'plugin': plugin, 'protocol': 1})
    call('report_health', {'state': 'running'})
    # Subscribed before the services exist, so no call made once they do is missed.
    call('subscribe', {'topics': ['service_calls']})
    while (directory / 'hold').exists():
        time.sleep(0.05)
    callers = ['any'] if open_callers else []
    names = ('status', 'search', 'describe', 'reveal', 'urls', 'save')
    service = {'name': f'secrets-{scheme}', 'methods': [
        {'name': name, 'callers': callers, **({'max_args': 256 * 1024} if name == 'save' else {})}
        for name in names]}
    declared = call('set_services', {'services': [service]})
    if declared.get('error'):
        print(f'stand-in secrets: {declared["error"]}', file=sys.stderr)
        os._exit(1)
    (directory / 'ready').write_text(f'secrets-{scheme}\n')
    while True:
        arrived.wait(1)
        arrived.clear()
        while events:
            event = events.pop(0)
            if event.get('kind') == 'service_call':
                threading.Thread(target=handle, args=(event,), daemon=True).start()


def main(argv):
    directory, scheme, plugin, open_callers = None, SCHEME, PLUGIN, False
    rest = list(argv)
    while rest:
        word = rest.pop(0)
        if word == '--scheme':
            scheme = rest.pop(0)
        elif word == '--plugin':
            plugin = rest.pop(0)
        elif word == '--open':
            open_callers = True
        else:
            directory = word
    if directory is None:
        sys.exit('Usage: stand_in_secrets.py DIR [--scheme S] [--plugin NAME] [--open]')
    Path(directory).mkdir(parents=True, exist_ok=True)
    (Path(directory) / 'ready').unlink(missing_ok=True)
    serve(directory, scheme, plugin, open_callers)


if __name__ == '__main__':
    main(sys.argv[1:])
