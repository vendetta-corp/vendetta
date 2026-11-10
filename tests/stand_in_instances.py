#!/usr/bin/env python3
"""Stand-in `sudo`, `tailscale`, and `curl` for tests/instances.py and tests/tailscale.py.

Linked as `sudo`, `tailscale`, and `curl` in the test's MUXSCOPE_INSTANCE_BIN. Every
call is logged; each acts on the fake root MUXSCOPE_INSTANCE_ROOT, never on
the machine: system paths (/home, /etc, /tmp, /var, /run) map into the root.
Commands run "as" a user run as the test's own user, with no HOME. A `fail`
file beside the root makes the first call containing its text exit 1; a `hang`
file makes each call containing its text wait five minutes.
"""
import json
import os
from pathlib import Path
import shutil
import signal
import subprocess
import sys

ROOT = Path(os.environ['MUXSCOPE_INSTANCE_ROOT'])
BASE = ROOT.parent
PREFIXES = ('/home/', '/etc/', '/tmp/', '/var/', '/run/')


def mapped(word):
    if word.startswith(PREFIXES):
        return str(ROOT) + word
    if '=' in word and not word.startswith('-'):
        key, value = word.split('=', 1)
        if value.startswith(PREFIXES):
            return f'{key}={ROOT}{value}'
    return word


def inside(path):
    path = Path(path).resolve()
    assert path == ROOT or ROOT in path.parents, f'{path} is outside the fake root'
    return path


def lines(name):
    path = ROOT / 'etc' / name
    return path.read_text().splitlines() if path.exists() else []


def write_lines(name, entries):
    (ROOT / 'etc' / name).write_text(''.join(f'{line}\n' for line in entries))


def uid_of(name):
    for line in lines('passwd'):
        fields = line.split(':')
        if fields[0] == name:
            return int(fields[2])
    raise SystemExit(f'no user {name}')


def port_of(name):
    config = ROOT / 'home' / name / '.config/muxscope/config.toml'
    for line in config.read_text().splitlines():
        if line.startswith('listen = '):
            return int(line.split(':')[-1].rstrip('"'))
    raise SystemExit('no listen port')


def worker_pid(name):
    return BASE / f'worker-{name}.pid'


def stop_worker(name):
    pid = worker_pid(name)
    if pid.exists():
        try:
            os.kill(int(pid.read_text()), signal.SIGTERM)
        except ProcessLookupError:
            pass
        pid.unlink()


def worker_alive(name):
    pid = worker_pid(name)
    if not pid.exists():
        return False
    try:
        os.kill(int(pid.read_text()), 0)
        return True
    except ProcessLookupError:
        return False


def start_worker(name):
    stop_worker(name)
    process = subprocess.Popen(
        [sys.executable, '-m', 'http.server', str(port_of(name)), '--bind', '127.0.0.1'],
        cwd=BASE, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL, start_new_session=True)
    worker_pid(name).write_text(str(process.pid))


def subids(name, flag, value):
    file = 'subuid' if 'subuid' in flag else 'subgid'
    first, last = (int(part) for part in value.split('-'))
    entry = f'{name}:{first}:{last - first + 1}'
    current = lines(file)
    if flag.startswith('--add'):
        current.append(entry)
    else:
        current = [line for line in current if line != entry]
    write_lines(file, current)


def as_user(args):
    assert args[2:5] == ['--', 'env', '-i'], args
    rest = args[5:]
    while rest and '=' in rest[0]:
        rest = rest[1:]
    command = [mapped(word) for word in rest]
    if command[0].endswith('/muxscope-messaging'):
        print('Pairing code: TEST1-CODE2')
        return 0
    program = os.path.basename(command[0])
    assert program in ('rm', 'mkdir', 'tar', 'muxscope'), command
    if program == 'rm':
        inside(command[-1])
    environment = {'PATH': os.environ['PATH'], 'LANG': 'C.UTF-8'}
    return subprocess.run(command, env=environment).returncode


def sudo(args):
    if args == ['-n', 'true'] and (BASE / 'sudo-password').exists():
        return 1
    if args in (['-v'], ['-n', 'true']):
        return 0
    if args[0] == '-u':
        return as_user(args)
    if args[0] == 'tailscale':
        return tailscale(args[1:])
    command, rest = args[0], args[1:]
    if command == 'useradd':
        name = rest[-1]
        uids = [int(line.split(':')[2]) for line in lines('passwd')]
        uid = gid = max([60000, *uids]) + 1
        # It cannot chown: the test's files read as this uid's (System::file_uid).
        (ROOT / '.stand-in-file-owner').write_text(str(uid))
        write_lines('passwd', [*lines('passwd'), f'{name}:x:{uid}:{gid}::/home/{name}:/bin/bash'])
        write_lines('group', [*lines('group'), f'{name}:x:{gid}:'])
        if not (BASE / 'no-subids').exists():
            ends = [int(line.split(':')[1]) + int(line.split(':')[2])
                    for line in lines('subuid') + lines('subgid')]
            start = max([100000, *ends])
            for file in ('subuid', 'subgid'):
                write_lines(file, [*lines(file), f'{name}:{start}:65536'])
        home = ROOT / 'home' / name
        home.mkdir(parents=True)
        home.chmod(0o755)
    elif command == 'usermod':
        name = rest[-1]
        for flag, value in zip(rest[:-1:2], rest[1:-1:2]):
            subids(name, flag, value)
    elif command == 'install':
        # install -d -o OWNER -g GROUP -m MODE PATH; it cannot chown.
        assert rest[0] == '-d', args
        mode = int(rest[rest.index('-m') + 1], 8)
        path = Path(mapped(rest[-1]))
        path.mkdir(parents=True, exist_ok=True)
        inside(path).chmod(mode)
    elif command == 'chmod':
        inside(mapped(rest[1])).chmod(int(rest[0], 8))
    elif command == 'chown':
        inside(mapped(rest[-1]))
    elif command == 'test':
        # The stand-in's bus is a plain file.
        return 0 if Path(mapped(rest[-1])).exists() else 1
    elif command == 'cat':
        path = Path(mapped(rest[0]))
        if not path.exists():
            return 1
        sys.stdout.write(path.read_text())
    elif command == 'du':
        print(f'1.0M\t{rest[-1]}')
    elif command == 'rm':
        path = inside(mapped(rest[-1]))
        if path.is_dir():
            shutil.rmtree(path)
        elif path.exists():
            path.unlink()
    elif command == 'mv':
        os.rename(inside(mapped(rest[-2])), mapped(rest[-1]))
    elif command == 'loginctl':
        verb, name = rest
        linger = ROOT / 'var/lib/systemd/linger' / name
        if verb == 'enable-linger':
            linger.parent.mkdir(parents=True, exist_ok=True)
            linger.touch()
            run = ROOT / 'run/user' / str(uid_of(name))
            run.mkdir(parents=True, exist_ok=True)
            (run / 'bus').touch()
        elif verb == 'disable-linger':
            linger.unlink(missing_ok=True)
        elif verb == 'terminate-user':
            return 1
    elif command == 'systemctl' and rest[0] == '--user':
        name = rest[2].rstrip('@')
        verb = rest[3:]
        units = ['muxscope-schedule.service', 'muxscope-notify.service']
        if verb == ['is-active', *units]:
            alive = worker_alive(name)
            print(*(['active' if alive else 'inactive'] * 2), sep='\n')
            return 0 if alive else 3
        if verb in (['enable', '--now', *units], ['restart', *units]):
            start_worker(name)
    elif command == 'systemctl' and rest[0] == 'stop':
        uid = rest[1].removeprefix('user@').removesuffix('.service')
        for line in lines('passwd'):
            fields = line.split(':')
            if fields[2] == uid:
                stop_worker(fields[0])
        shutil.rmtree(ROOT / 'run/user' / uid, ignore_errors=True)
    elif command == 'userdel':
        name = rest[-1]
        write_lines('passwd', [line for line in lines('passwd') if line.split(':')[0] != name])
        write_lines('group', [line for line in lines('group') if line.split(':')[0] != name])
        if '--remove' in rest:
            shutil.rmtree(ROOT / 'home' / name)
    elif command == 'machinectl':
        print('stand-in machinectl:', ' '.join(rest))
    elif command == 'pkill':
        pass
    else:
        raise SystemExit(f'stand-in sudo: unexpected {args}')
    return 0


def tailscale(args):
    """`serve` by port and by service, `serve status`, and `status`, on
    `serve.json`; the node's tags are `tags` (one per line) beside the root."""
    state = BASE / 'serve.json'
    serve = json.loads(state.read_text()) if state.exists() else {}
    if args == ['serve', 'status', '--json']:
        print(json.dumps(serve))
        return 0
    if args == ['status', '--json']:
        tags = BASE / 'tags'
        print(json.dumps({'Self': {'DNSName': 'arch.test.ts.net.', 'Tags':
                                   tags.read_text().split() if tags.exists() else []}}))
        return 0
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
        import time
        time.sleep(300)
        return 1
    if program == 'curl':
        return curl(args)
    return sudo(args) if program == 'sudo' else tailscale(args)


if __name__ == '__main__':
    sys.exit(main())
