#!/usr/bin/env python3
"""Stand-in `systemctl`, `tailscale`, and `curl` for tests/instances.py and friends.

Linked under those names in the test's VENDETTA_INSTANCE_BIN. Every call is
logged to `log.jsonl` beside the test's folder (BASE, the parent of
VENDETTA_INSTANCE_ROOT, which names only that folder here). `systemctl --user`
runs a person's units from the template units in the test's own
`$XDG_CONFIG_HOME/systemd/user`, as the test's processes, never the owner's
user manager. A `fail` file in BASE makes the first call containing its text
exit 1; a `hang` file makes each call containing its text wait five minutes.
A `nofunnel` file in BASE makes `tailscale funnel` refuse, as without the
`funnel` node attribute.
"""
import json
import os
from pathlib import Path
import signal
import subprocess
import sys
import time

BASE = Path(os.environ.get('VENDETTA_INSTANCE_ROOT', '/nonexistent/root')).parent
UNITS = BASE / 'units'


def unit_file(unit):
    """The template unit file of `NAME@INSTANCE.service`, and the instance."""
    template, instance = unit.removesuffix('.service').split('@', 1)
    folder = Path(os.environ['XDG_CONFIG_HOME']) / 'systemd/user'
    return folder / f'{template}@.service', instance


def directive(text, key, instance):
    for line in text.splitlines():
        if line.startswith(f'{key}='):
            return line.split('=', 1)[1].replace('%i', instance).split()
    return None


def pid_file(unit):
    return UNITS / f'{unit}.pid'


def alive(unit):
    path = pid_file(unit)
    if not path.exists():
        return False
    try:
        pid = int(path.read_text())
        os.kill(pid, 0)
        state = Path(f'/proc/{pid}/stat').read_text().rsplit(')', 1)[1].split()[0]
        return state != 'Z'
    except (ProcessLookupError, FileNotFoundError, ValueError):
        return False


def start(unit):
    if alive(unit):
        return
    path, instance = unit_file(unit)
    argv = directive(path.read_text(), 'ExecStart', instance)
    UNITS.mkdir(exist_ok=True)
    log = (UNITS / f'{unit}.log').open('a')
    process = subprocess.Popen(argv, stdin=subprocess.DEVNULL, stdout=log, stderr=log,
                               start_new_session=True)
    pid_file(unit).write_text(str(process.pid))


def stop(unit):
    path, instance = unit_file(unit)
    if alive(unit):
        stop_argv = directive(path.read_text(), 'ExecStop', instance) if path.exists() else None
        if stop_argv:
            subprocess.run(stop_argv, stdin=subprocess.DEVNULL, capture_output=True, timeout=60)
        pid = int(pid_file(unit).read_text())
        try:
            os.killpg(pid, signal.SIGTERM)
        except ProcessLookupError:
            pass
        deadline = time.monotonic() + 30
        while alive(unit) and time.monotonic() < deadline:
            time.sleep(0.1)
        if alive(unit):
            os.killpg(pid, signal.SIGKILL)
    pid_file(unit).unlink(missing_ok=True)


def enabled(unit):
    return (UNITS / f'{unit}.enabled').exists()


def systemctl(args):
    assert args[0] == '--user', f'systemctl without --user: {args}'
    verb, units = args[1], args[2:]
    if verb == 'daemon-reload':
        return 0
    if verb == 'is-active':
        return 0 if units and all(alive(unit) for unit in units) else 3
    if verb == 'is-enabled':
        return 0 if all(enabled(unit) for unit in units) else 1
    UNITS.mkdir(exist_ok=True)
    if verb == 'enable' and units[0] != '--now':
        for unit in units:
            (UNITS / f'{unit}.enabled').touch()
        return 0
    if verb == 'enable' and units[0] == '--now':
        for unit in units[1:]:
            (UNITS / f'{unit}.enabled').touch()
            start(unit)
        return 0
    if verb == 'disable' and units[0] == '--now':
        for unit in units[1:]:
            (UNITS / f'{unit}.enabled').unlink(missing_ok=True)
            stop(unit)
        return 0
    if verb == 'restart':
        for unit in units:
            stop(unit)
            start(unit)
        return 0
    if verb == 'stop':
        for unit in units:
            stop(unit)
        return 0
    raise SystemExit(f'stand-in systemctl: unexpected {args}')


def stop_all():
    """Every unit the stand-in started, for a test's cleanup."""
    for path in UNITS.glob('*.pid') if UNITS.exists() else []:
        stop(path.name.removesuffix('.pid'))


def tailscale(args):
    """`serve` by port and by service, `serve status`, and `status`, on
    `serve.json`; the node's tags are `tags` (one per line) beside the root."""
    state = BASE / 'serve.json'
    serve = json.loads(state.read_text()) if state.exists() else {}
    if args == ['serve', 'status', '--json']:
        print(json.dumps(serve))
        return 0
    if args == ['status', '--json', '--peers=false']:
        tags = BASE / 'tags'
        print(json.dumps({'Self': {'DNSName': 'arch.test.ts.net.', 'Tags':
                                   tags.read_text().split() if tags.exists() else []}}))
        return 0
    if args[:1] == ['funnel']:
        return funnel(serve, state, args[1:])
    if args[:2] == ['serve', 'clear']:
        serve.get('Services', {}).pop(args[2], None)
        state.write_text(json.dumps(serve))
        return 0
    service = next((arg.split('=', 1)[1] for arg in args if arg.startswith('--service=')), None)
    if service:
        tags = BASE / 'tags'
        if not (tags.exists() and tags.read_text().split()):
            print('service hosts must be tagged nodes', file=sys.stderr)
            return 1
        host = service.removeprefix('svc:') + '.test.ts.net'
        serve.setdefault('Services', {})[service] = {
            'TCP': {'443': {'HTTPS': True}},
            'Web': {f'{host}:443': {'Handlers': {'/': {'Proxy': args[-1]}}}}}
        state.write_text(json.dumps(serve))
        print(f'This machine is configured as a service proxy for {service}, '
              'but approval from an admin is required.')
        return 0
    port = next(arg for arg in args if arg.startswith('--https=')).split('=')[1]
    if args[-1] == 'off':
        serve.get('TCP', {}).pop(port, None)
        serve.get('Web', {}).pop(f'arch.test.ts.net:{port}', None)
    else:
        serve.setdefault('TCP', {})[port] = {'HTTPS': True}
        serve.setdefault('Web', {})[f'arch.test.ts.net:{port}'] = {
            'Handlers': {'/': {'Proxy': args[-1]}}}
    state.write_text(json.dumps(serve))
    return 0


def funnel(serve, state, args):
    """`funnel [--bg] --https=PORT --set-path PATH (PROXY|off)` on the node."""
    port = next(arg for arg in args if arg.startswith('--https=')).split('=')[1]
    path = args[args.index('--set-path') + 1]
    host = f'arch.test.ts.net:{port}'
    if args[-1] == 'off':
        handlers = serve.get('Web', {}).get(host, {}).get('Handlers', {})
        handlers.pop(path, None)
        if not handlers:
            serve.get('Web', {}).pop(host, None)
            serve.get('TCP', {}).pop(port, None)
            serve.get('AllowFunnel', {}).pop(host, None)
        state.write_text(json.dumps(serve))
        return 0
    if (BASE / 'nofunnel').exists():
        print('Funnel not available; "funnel" node attribute not set. '
              'See https://tailscale.com/s/no-funnel.', file=sys.stderr)
        return 1
    serve.setdefault('TCP', {})[port] = {'HTTPS': True}
    serve.setdefault('Web', {}).setdefault(host, {'Handlers': {}})['Handlers'][path] = {'Proxy': args[-1]}
    serve.setdefault('AllowFunnel', {})[host] = True
    state.write_text(json.dumps(serve))
    return 0


def curl(args):
    """A service name answers once its host is listed in `approved`."""
    url = args[-1]
    host = url.split('://', 1)[1].split('/', 1)[0]
    approved = BASE / 'approved'
    if approved.exists() and host in approved.read_text().split():
        print('200', end='')
        return 0
    print('000', end='')
    print(f'curl: (6) Could not resolve host: {host}', file=sys.stderr)
    return 6


def main():
    program = os.path.basename(sys.argv[0])
    args = sys.argv[1:]
    with (BASE / 'log.jsonl').open('a') as log:
        log.write(json.dumps([program, *args]) + '\n')
    fail = BASE / 'fail'
    if fail.exists() and fail.read_text() in ' '.join([program, *args]):
        fail.unlink()
        print(f'stand-in {program}: injected failure', file=sys.stderr)
        return 1
    hang = BASE / 'hang'
    if hang.exists() and hang.read_text() in ' '.join([program, *args]):
        time.sleep(300)  # sleep-ok: a stand-in that hangs as told
        return 1
    if program == 'curl':
        return curl(args)
    if program == 'systemctl':
        return systemctl(args)
    return tailscale(args)


if __name__ == '__main__':
    sys.exit(main())
