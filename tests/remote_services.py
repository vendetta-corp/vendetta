#!/usr/bin/env python3
"""Service calls from a host into its machine (`service_call` `at`), on owned
containers only.

An owned host worker links an owned machine (`vendetta-test-*` container,
volumes, and image). Inside, a scripted plugin added to the machine's config
serves `remote-echo`: `echo` and `hold` for the host, `admin` for the admin
alone, `local` for no other worker, and `sideways`, which itself calls a
machine from inside. The host's owner calls it through the relay plugin.
Checks: `echo` answers as the machine's worker on behalf of `host`; `local` and
`admin` are refused; `machines: "all"` answers `{results}`; an unknown machine
and a person are refused; the machine calls no other worker; a call whose link
ends while it runs is `service_uncertain`, the plugin hears it cancelled and it
is never resent, and a new call after the relink answers.
Everything it creates is removed by exact name; nothing is pruned.

Usage: tests/remote_services.py [--runtime docker|podman] [--keep]
"""
import argparse
import json
import os
from pathlib import Path
import shutil
import sys
import tempfile
import threading

sys.path.insert(0, str(Path(__file__).resolve().parent))
import owned_worker  # noqa: E402
from machines import BINARY, RELAY, Owner, proxy_fixture, run, wait  # noqa: E402

LOG = '/tmp/remote-echo.log'
SCRIPT = '/tmp/remote-echo.py'
PLUGIN = r'''
import json, os, socket, sys, threading, time
log = open(sys.argv[1], 'a', buffering=1)
threading.Thread(target=lambda: (sys.stdin.read(), os._exit(0)), daemon=True).start()
control = socket.socket(socket.AF_UNIX); control.connect(os.environ["VENDETTA_CONTROL_SOCKET"])
stream = control.makefile()
lock = threading.Lock()
pending, events, counter = {}, [], [0]
def call(method, params):
    with lock:
        counter[0] += 1
        ident = counter[0]
        waiter = threading.Event()
        pending[ident] = [waiter, None]
        control.sendall((json.dumps({"type": "request", "id": ident, "method": method, "params": params}) + "\n").encode())
    waiter.wait(60)
    return pending.pop(ident)[1]
def reader():
    for line in stream:
        frame = json.loads(line)
        if frame.get("type") == "response" and frame["id"] in pending:
            pending[frame["id"]][1] = frame
            pending[frame["id"]][0].set()
        elif frame.get("type") == "event":
            events.append(frame["event"])
threading.Thread(target=reader, daemon=True).start()
def say(*words):
    log.write(" ".join(str(word) for word in words) + "\n")
call("hello", {"plugin": "remote-echo", "protocol": 1})
call("report_health", {"state": "running"})
declared = call("set_services", {"services": [{"name": "remote-echo", "methods": [
    {"name": "echo", "remote": ["host"]},
    {"name": "hold", "remote": ["host"], "deadline_ms": 120000},
    {"name": "admin", "remote": ["admin"]},
    {"name": "local", "callers": ["plugin"]},
    {"name": "sideways", "remote": ["host"]},
]}]})
call("subscribe", {"topics": ["service_calls"]})
say("ready", json.dumps(declared.get("error")))
def answer(event):
    taken = call("service_take", {"call": event["call"]})["result"]
    method = taken["method"]
    say("taken", method, event["call"])
    if method == "hold":
        return
    if method == "sideways":
        result = call("service_call", {"service": "remote-echo", "method": "echo",
                                       "at": {"machine": "other"}})
    else:
        result = {"args": taken["args"], "caller": taken["caller"]}
    call("service_reply", {"call": event["call"], "result": result})
while True:
    while events:
        event = events.pop(0)
        if event.get("kind") == "service_call":
            threading.Thread(target=answer, args=(event,), daemon=True).start()
        elif event.get("kind") == "service_cancelled":
            say("cancelled", event["call"])
    time.sleep(0.02)
'''


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--runtime', default='podman' if shutil.which('podman') else 'docker')
    parser.add_argument('--keep', action='store_true', help='keep the scratch folder')
    options = parser.parse_args()
    runtime = options.runtime
    assert BINARY.is_file(), f'Build the test binaries first, then python3 tests/fixtures/machine_build.py: {BINARY}'
    assert shutil.which(runtime), f'{runtime} is not installed'
    prefix = f'vendetta-test-{os.getpid()}-'
    name = 'remote'
    container = prefix + name
    scratch = Path(tempfile.mkdtemp(prefix='vendetta-remote-services-', dir=os.environ.get('VENDETTA_TEST_TMP')))
    env = {key: value for key, value in os.environ.items() if not key.startswith(('TMUX', 'VENDETTA'))}
    runtime_dir = Path(tempfile.mkdtemp(prefix='mxr-'))
    env['VENDETTA_TEST_LINK_SILENCE_MS'] = '6000'
    env.update(XDG_STATE_HOME=str(scratch / 'state'), XDG_CONFIG_HOME=str(scratch / 'config'),
               XDG_RUNTIME_DIR=str(runtime_dir), VENDETTA_TEST_FAST_RESTARTS='1')
    tmux_socket = runtime_dir / 'tmux.sock'
    repo = scratch / name
    relay_socket = runtime_dir / 'relay.sock'
    (scratch / 'relay.py').write_text(RELAY)
    model, proxy_table = proxy_fixture(scratch)
    config = scratch / 'config.toml'
    config.write_text(owned_worker.tmux_table(tmux_socket) + proxy_table + f'''
[machines]
runtime = "{runtime}"
image = "{prefix}machine"
registry = ""
prefix = "{prefix}"
memory = "1g"

[plugins.relay]
command = ["{sys.executable}", "{scratch / 'relay.py'}"]
listen = "{relay_socket}"
''')
    owned_worker.container_projects(env, {name: repo})
    cli = [str(BINARY), '--config', str(config), 'machine']
    tag = None
    base = 'docker.io/library/debian:trixie-slim'
    had_base = run([runtime, 'image', 'inspect', base], check=False).returncode == 0
    inside = [runtime, 'exec', container]
    try:
        run(['git', 'init', '-q', '-b', 'main', str(repo)])
        run(['git', '-C', str(repo), '-c', 'user.name=o', '-c', 'user.email=o@x', 'commit', '-q',
             '--allow-empty', '-m', 'init'])
        run([*cli, 'image', 'build'], env=env, timeout=900)
        tag = json.loads((scratch / 'state/vendetta/machines/image.json').read_text())['tag']
        run([*cli, 'create', name], env=env)
        wait(lambda: run([*inside, 'tmux', '-L', 'vendetta', 'has-session', '-t', name],
                         check=False).returncode == 0, 'the machine\'s tmux session')
        run(['tmux', '-S', str(tmux_socket), '-f', '/dev/null', 'new-session', '-d', '-s', name,
             '-x', '160', '-y', '45', '-c', str(scratch)], env=env)
        log = scratch / 'worker.log'
        with owned_worker.worker(BINARY, tmux_socket, config, env, log):
            owner = Owner(relay_socket)
            wait(lambda: [m for m in owner.call('list_machines')['machines'] if m['state'] == 'running'],
                 'the machine to link', timeout=120)
            # The scripted plugin, in the machine's own config, which its worker applies;
            # after the container's restart, whose entrypoint writes that config afresh.
            run([runtime, 'exec', '-i', container, 'sh', '-c', f'cat > {SCRIPT}'], input=PLUGIN)
            run([runtime, 'exec', '-i', container, 'sh', '-c', 'cat >> "$HOME/.config/vendetta/config.toml"'],
                input=f'\n[plugins.remote-echo]\ncommand = ["/usr/bin/python3", "{SCRIPT}", "{LOG}"]\n')

            def said():
                return run([*inside, 'cat', LOG], check=False).stdout

            ready = wait(lambda: next((line for line in said().splitlines() if line.startswith('ready')), None),
                         lambda: f'the machine\'s plugin to start: {said()}\n'
                         + run([*inside, 'sh', '-c', 'cat "$HOME/.config/vendetta/config.toml"'], check=False).stdout
                         + run([runtime, 'logs', '--tail', '60', container], check=False).stdout[-4000:]
                         + run([runtime, 'logs', '--tail', '60', container], check=False).stderr[-4000:],
                         timeout=60)
            assert ready == 'ready null', ready

            def call(method, at=None, args=None, deadline_ms=None, through=owner):
                """The call's result, or `{error}`."""
                params = {'service': 'remote-echo', 'method': method, 'args': args or {},
                          'at': at if at is not None else {'machine': name}}
                if deadline_ms:
                    params['deadline_ms'] = deadline_ms
                frame = through.receive(through.send('service_call', params), 180)
                return {'error': frame['error']} if frame.get('error') is not None else frame['result']

            def error(reply):
                assert 'error' in reply, reply
                return reply['error']

            echoed = wait(lambda: (lambda reply: 'error' not in reply and reply)(call('echo', args={'n': 1})),
                          'the machine\'s service to answer the host', timeout=60)
            assert echoed == {'args': {'n': 1}, 'caller': {'kind': 'worker', 'on_behalf': 'host'}}, echoed
            print('PASS the host calls its machine\'s service, which sees the machine\'s worker on behalf of host')

            for method in ('local', 'admin'):
                refused = error(call(method))
                assert refused.startswith('service_refused') and 'from the host' in refused, refused
            print('PASS a method that does not take the host\'s calls is refused')

            every = call('echo', at={'machines': 'all'}, args={'n': 2})
            assert every == {'results': [{'machine': name, 'result': {
                'args': {'n': 2}, 'caller': {'kind': 'worker', 'on_behalf': 'host'}}}]}, every
            print('PASS machines: "all" answers each machine\'s result')

            assert error(call('echo', at={'machine': 'nowhere'})).startswith('machine_unknown'), 'unknown machine'
            person = error(call('echo', at={'person': 'someone'}))
            assert person.startswith(('person_unknown', 'service_refused')), person
            assert error(call('echo', at={'machines': 'some'})).startswith('at is'), 'a bad target'
            sideways = call('sideways')
            assert 'a machine calls no other' in json.dumps(sideways), sideways
            print('PASS unknown machines and people are refused, and a machine calls no other worker')

            # A call whose link ends while it runs: uncertain, and never resent.
            held, second = {}, Owner(relay_socket)
            caller = threading.Thread(target=lambda: held.update(
                reply=call('hold', deadline_ms=90000, through=second)))
            caller.start()
            wait(lambda: ' hold ' in said(), lambda: f'the held call to reach the plugin: {said()}', timeout=60)
            run([*inside, 'pkill', '-f', 'vendetta machine-report'])
            caller.join(timeout=60)
            assert not caller.is_alive(), 'the held call did not end with its link'
            uncertain = error(held['reply'])
            assert uncertain.startswith('service_uncertain') and 'not resent' in uncertain, uncertain
            wait(lambda: 'cancelled' in said(), lambda: f'the plugin to hear the call cancelled: {said()}')
            again = wait(lambda: (lambda reply: 'error' not in reply and reply)(call('echo', args={'n': 3})),
                         'a call after the relink', timeout=120)
            assert again['args'] == {'n': 3}, again
            holds = [line for line in said().splitlines() if line.startswith('taken hold')]
            assert len(holds) == 1, f'the held call was resent: {said()}'
            print('PASS a call whose link ends is uncertain, cancelled there, never resent; the next one answers')
    finally:
        model.terminate()
        model.wait()
        run([runtime, 'rm', '--force', container], check=False)
        for volume in (f'{container}-claude', f'{container}-state', f'{container}-tools'):
            run([runtime, 'volume', 'rm', volume], check=False)
        if tag:
            run([runtime, 'image', 'rm', tag], check=False)
        if not had_base:
            run([runtime, 'image', 'rm', base], check=False)
        run(['tmux', '-S', str(tmux_socket), 'kill-server'], check=False)
        shutil.rmtree(runtime_dir, ignore_errors=True)
        if not options.keep:
            shutil.rmtree(scratch, ignore_errors=True)
        left = run([runtime, 'ps', '-a', '--format', '{{.Names}}'], check=False).stdout.split()
        assert container not in left, f'{container} was left behind'
    print('remote_services: ok')


if __name__ == '__main__':
    main()
