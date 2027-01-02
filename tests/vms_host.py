#!/usr/bin/env python3
"""A host made as a VM, end to end through the core (docs/hosts.md; Forgejo #61, #62,
#113, #116), on an owned coordinator and an owned parent worker with its own `[vms] dir`
(20 GiB).

`vendetta host create box --kind KIND` gets the host image here, asks the coordinator for
a code made for box, and boots the VM, whose worker joins with it, the code handed in on
stdin (#113), and links: `host list` reads it running and linked, the coordinator marks it
the parent's. An agent started on box's place answers through the coordinator's Claude
proxy over box's link, with no login inside. `host destroy` is refused while it runs,
naming it. On a full VM, a container sandbox runs there too (#145): the parent's sandbox
image copied in with `podman save` and `load`, as a local build matches no registry's, the
sandbox made with the host's own `vendetta sandbox project add`, and its agent answers;
destroy is refused while it runs. Closed and removed, the host goes: its worker removed
from the coordinator, its VM and disks gone, the folder empty after `vendetta vm prune`.

The coordinator listens on loopback, as every coordinator does: host create gives the guest
its URL at the address passt takes to this host's loopback, and nothing else leads there.

Skipped, with the reason, without a writable /dev/kvm, the KIND's VMM, passt, rootless
Podman, the Dockerfile's host stage, or the sandbox image's binaries. With no registry, the
host image is built here, from the Dockerfile's `host` target, as `host create`'s image step.

Usage: tests/vms_host.py [--kind vm|microvm]
"""
import argparse
import contextlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
import coordinator as base  # noqa: E402
import owned_worker  # noqa: E402
from fixtures import build, podman_pause, vm_bases, waiting  # noqa: E402
from sandboxes import RELAY, Owner, proxy_fixture, run, wait  # noqa: E402
from vms_sandbox import (Vms, end_pause, end_session, install, left_in, libvirt_session, preflight, runtime_folder,  # noqa: E402
                         systemctl_stand_in)

HOST = 'box'


def inside_host(vms, script, user='root', stdin=None, timeout=60, check=False):
    """`script`'s output as `user` inside the host, through its provisioner's exec_command;
    `stdin`, a file it reads; `check`, its exit asserted."""
    asked = subprocess.run([str(vms.program), 'host', '-'], input=json.dumps({
        'method': 'exec_command', 'deadline_ms': 30000, 'settings': vms.settings,
        'params': {'name': HOST, 'user': user, 'terminal': None, 'command': ['sh', '-c', script]}}),
        capture_output=True, text=True, timeout=60)
    try:
        argv = json.loads(asked.stdout)['ok']['argv']
    except (ValueError, KeyError, TypeError):
        assert not check, f'no exec_command: {asked.stdout[-500:]} {asked.stderr[-500:]}'
        return f'no exec_command: {asked.stdout[-500:]} {asked.stderr[-500:]}'
    ran = subprocess.run(argv, stdin=stdin, capture_output=True, timeout=timeout)
    output = (ran.stdout + ran.stderr).decode(errors='replace')
    assert not check or ran.returncode == 0, f'{script} exited {ran.returncode}: {output[-2000:]}'
    return output


AS_AGENT = 'export XDG_RUNTIME_DIR=/run/user/$(id -u); '


def sandbox_on_host(vms, cli, env, control, prefix):
    """A container sandbox inside a full VM host (#145): the parent's sandbox image copied
    in, as no registry publishes one a local build matches, and a project's sandbox made
    there through the host's own CLI. The agent started in it, idle."""
    run([*cli, 'sandbox', 'image', 'build'], env=env, timeout=900)
    parent = json.loads((Path(env['XDG_STATE_HOME']) / 'vendetta/sandboxes/image.json').read_text())
    assert parent['tag'].startswith(f'{prefix}sandbox:'), parent
    # The host's install is this one: its image is named `vendetta-sandbox`, with this tag.
    tag = 'vendetta-sandbox:' + parent['tag'].split(':', 1)[1]
    with subprocess.Popen(['podman', 'save', parent['tag']], stdout=subprocess.PIPE) as saved:
        # Loaded from a file on the home disk: from stdin, podman spools the archive to /var/tmp
        # beside its own copy of the layers, two image sizes on the root disk.
        inside_host(vms, 'cat > ~/sandbox.tar && podman load -i ~/sandbox.tar && rm ~/sandbox.tar',
                    user='agent', stdin=saved.stdout, timeout=900, check=True)
    assert saved.returncode == 0, 'podman save'
    image_id = inside_host(vms, f'podman tag {parent["tag"]} {tag} && podman image inspect --format "{{{{.Id}}}}" {tag}',
                           user='agent', check=True).strip()
    record = json.dumps({'tag': tag, 'id': image_id})
    inside_host(vms, f"mkdir -p ~/.local/state/vendetta/sandboxes && printf '%s' '{record}' "
                     '> ~/.local/state/vendetta/sandboxes/image.json', user='agent', check=True)
    made = inside_host(vms, AS_AGENT + (
        'git init -q -b main ~/shop && git -C ~/shop -c user.name=o -c user.email=o@x commit -q --allow-empty -m init '
        '&& vendetta sandbox project add --existing ~/shop'), user='agent', timeout=900, check=True)
    assert '== shop: image' in made and 'runs in a container' in made, made
    place = f'{HOST}/shop'
    project = wait(lambda: next((p for p in control.call('list_projects')['projects']
                                 if any(entry['place'] == place for entry in p['places'])), None),
                   'the sandbox\'s project to be listed on its place', timeout=120)
    control.call('create_agent', {'provider': 'claude', 'project_id': project['id'], 'place': place},
                 timeout=240)
    # The host's own agent is closed: box's only agent is the sandbox's.
    def on_box():
        return [a for a in control.call('list_agents')['agents'] if (a.get('worker') or {}).get('name') == HOST]
    agent = wait(lambda: next((a for a in on_box() if a['state'] == 'idle'), None),
                 lambda: f'the agent in box\'s sandbox to idle: {[(a["state"], a.get("checkout"), a.get("sandbox"), a.get("cwd")) for a in on_box()]}',
                 timeout=300)
    cursor = control.call('read_agent_messages', {'id': agent['id']})['cursor']
    control.call('send_message', {'id': agent['id'], 'text': 'hello sandbox'})
    wait(lambda: any('SYNTHETIC REPLY' in m.get('text', '') for m in control.call(
        'read_agent_messages', {'id': agent['id'], 'cursor': cursor})['messages']),
        'the agent in box\'s sandbox to answer', timeout=180)
    print('PASS a container sandbox inside the vm host, its image copied in: its agent answers '
          'through the coordinator\'s Claude proxy')
    return agent


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--kind', choices=['vm', 'microvm'], default='microvm')
    kind = parser.parse_args().kind
    preflight(kind)
    if ' AS host' not in (build.ROOT / 'integrations/sandbox/Dockerfile').read_text():
        print('SKIP: integrations/sandbox/Dockerfile has no host stage')
        return
    prefix = f'vt-vmh-{os.getpid()}-'
    short = Path(tempfile.mkdtemp(prefix='vth-', dir='/tmp'))
    scratch = Path(tempfile.mkdtemp(prefix='vt-vmh-', dir=os.environ.get('VENDETTA_TEST_TMP')))
    binary = install(scratch)
    folder = scratch / 'vms'
    vms = Vms(kind, folder, binary, vm_bases.budget(20, vm_bases.seed(folder, 'host')))
    built_ids = set()
    failed = None
    with contextlib.ExitStack() as stack:
        # Held for a micro VM too: host options asks libvirt whether a full VM could be made.
        stack.callback(end_session, libvirt_session('vm'))
        try:
            environ = {k: v for k, v in os.environ.items()
                       if k not in ('TMUX', 'TMUX_PANE', 'VENDETTA_CONTROL_SOCKET', 'VENDETTA_CONFIG')}

            def environment(name):
                runtime = short / name
                runtime_folder(runtime)
                env = {**environ, **systemctl_stand_in(scratch), 'XDG_STATE_HOME': str(short / f'{name}-s'),
                       'XDG_CONFIG_HOME': str(scratch / name / 'config'), 'XDG_RUNTIME_DIR': str(runtime)}
                (scratch / name / 'config/vendetta').mkdir(parents=True)
                return env

            # The coordinator, a synthetic login and a loopback model.
            model, proxy_table = proxy_fixture(scratch)
            stack.callback(model.terminate)
            coordinator_env = environment('coordinator')
            port = waiting.free_port()
            url = f'http://127.0.0.1:{port}'
            (scratch / 'coordinator/config/vendetta/coordinator.toml').write_text(
                f'[coordinator]\nlisten = "127.0.0.1:{port}"\n')
            log = open(scratch / 'coordinator.log', 'ab')
            coordinator = subprocess.Popen([str(binary), 'coordinator', 'run'], env=owned_worker.guarded(coordinator_env),
                                           stdout=log, stderr=log)
            stack.callback(lambda: (coordinator.terminate(), coordinator.wait(timeout=30)))
            coordinated = base.Coordinator(coordinator_env, 'vms-host')
            assert coordinated.call('list_workers') == {'workers': []}

            # The computer that lends the fleet the synthetic login.
            lender_env = {**environment('holder'), 'HOME': str(short / 'holder-home')}
            (short / 'holder-home').mkdir()
            lends = proxy_table.replace('[plugins.claude-proxy]', '[plugins.shared-logins]')
            lender, _ = stack.enter_context(owned_worker.holder(
                binary, short / 'holder-root', coordinator_env, url, lends, lender_env))
            # Nothing is granted until a TTL after the coordinator starts.
            waiting.wait(lambda: lender.call('coordinator_status').get('proxies', {}).get('claude'),
                         lambda: 'the holder was not granted the shared logins'
                         + owned_worker.logs(scratch / 'coordinator.log', short / 'holder-root/worker.log'), 150)

            # The parent worker.
            env = environment('parent')
            tmux_socket = short / 'parent' / 'tmux.sock'
            relay_socket = short / 'parent' / 'relay.sock'
            (scratch / 'relay.py').write_text(RELAY)
            config = scratch / 'parent.toml'
            config.write_text(owned_worker.tmux_table(tmux_socket) + f'''
[sandboxes]
runtime = "podman"
image = "{prefix}sandbox"
registry = ""
prefix = "{prefix}"

[vms]
dir = "{vms.dir}"
budget = "{vms.settings['budget']}"
min_free = "8G"
images = "podman"

[plugins.relay]
command = ["{sys.executable}", "{scratch / 'relay.py'}"]
listen = "{relay_socket}"
''')
            cli = [str(binary), '--config', str(config)]
            run(['tmux', '-S', str(tmux_socket), '-f', '/dev/null', 'new-session', '-d', '-s', 'home',
                 'sleep 3600'], env=env)
            stack.callback(lambda: run(['tmux', '-S', str(tmux_socket), 'kill-server'], env=env, check=False))
            stack.enter_context(owned_worker.worker(binary, tmux_socket, config, env, scratch / 'parent.log'))
            control = Owner(relay_socket)
            # At their own terminal: what no plugin decides for them.
            person = owned_worker.Control(env)
            refused = person.call('host_create', {'name': HOST, 'kind': kind}, error=True)
            assert refused.startswith('host_needs_coordinator'), refused
            invited = run([str(binary), 'coordinator', 'invite'], env=coordinator_env).stdout.strip()
            run([*cli, 'coordinator', 'join', url, '-', '--name', 'parent'], env=env, input=invited + '\n')
            wait(lambda: control.call('coordinator_status')['state'] == 'linked', 'the parent to link', timeout=30)
            options = control.call('host_options')
            available = {entry['kind']: entry for entry in options['kinds']}
            if not available[kind]['available']:
                print(f'SKIP: {kind}: {available[kind].get("reason")}')
                return
            assert options['can_enroll'], options
            print('PASS a host is refused until the parent is joined; joined with its code on stdin, it may make one')

            made = run([*cli, 'host', 'create', HOST, '--kind', kind, '--cpus', '2', '--memory', '2g',
                        '--disk', '16G'], env=env, timeout=900)
            for step in ('image', 'disks', 'boot', 'enroll', 'linked'):
                assert f'== {HOST}: {step}' in made.stdout, made.stdout
            listed = control.call('host_list')['hosts']
            assert [(h['name'], h['kind'], h['state'], h['linked']) for h in listed] == \
                [(HOST, kind, 'running', True)], listed
            box = next(worker for worker in coordinated.call('list_workers')['workers'] if worker['name'] == HOST)
            # With no registry, the host image was built here: the Dockerfile's `host` target,
            # through the kind's provisioner, recorded beside the hosts.
            image = json.loads((short / 'parent-s/vendetta/hosts/image.json').read_text())
            assert f'{prefix}sandbox-host' in image['tag'] and 'revision' not in image, image
            built = run(['podman', 'image', 'inspect', '--format', '{{.Id}}', image['tag']]).stdout.strip()
            assert built.startswith(image['id'].removeprefix('sha256:')[:12]), (image, built)
            record = json.loads((short / 'parent-s/vendetta/hosts/made.json').read_text())[HOST]
            assert record['worker_id'] == box['id'], (record, box)
            for path in (short / 'parent-s').rglob('*'):
                if path.is_file():
                    assert invited not in path.read_text(errors='replace'), path
            print(f'PASS host create makes {HOST} as a {kind}: it boots, enrolls with the code made for it, '
                  'and links as the parent\'s')

            # The coordinator's address inside is no network's, so it stays when this host moves.
            # A connection only: it answers no plain HTTP request.
            reached = inside_host(vms, (
                f'opens() {{ timeout 5 bash -c "exec 3<>/dev/tcp/$1/{port}" 2>/dev/null && echo "$2"; }}; '
                'opens 169.254.86.1 mapped; '
                'opens "$(ip -4 route show default | cut -d" " -f3 | head -1)" gateway')).split()
            assert reached == ['mapped'], reached
            print('PASS the coordinator on this host\'s loopback is reached at its own address, not at the gateway')

            # An agent on box: Claude through the coordinator's proxy, over box's link.
            # At once: box's worker waits for its terminal while it starts (#137).
            started = control.call('create_agent', {'provider': 'claude', 'place': HOST, 'cwd': '/home/agent'},
                                   timeout=240)
            agent = wait(lambda: next((a for a in control.call('list_agents')['agents']
                                       if (a.get('worker') or {}).get('name') == HOST and a['state'] == 'idle'),
                                      None), 'the agent on box to idle', timeout=240)
            cursor = control.call('read_agent_messages', {'id': agent['id']})['cursor']
            control.call('send_message', {'id': agent['id'], 'text': 'hello host'})
            wait(lambda: any('SYNTHETIC REPLY' in m.get('text', '') for m in control.call(
                'read_agent_messages', {'id': agent['id'], 'cursor': cursor})['messages']),
                'the agent on box to answer', timeout=180)
            asked = subprocess.run([str(vms.program), 'host', '-'], input=json.dumps({
                'method': 'exec_command', 'deadline_ms': 30000, 'settings': vms.settings,
                'params': {'name': HOST, 'user': 'agent', 'terminal': None,
                           'command': ['sh', '-c', 'test ! -e "$HOME/.claude/.credentials.json"']}}),
                capture_output=True, text=True, timeout=60)
            argv = json.loads(asked.stdout)['ok']['argv']
            assert subprocess.run(argv, capture_output=True, timeout=60).returncode == 0, \
                'a Claude login inside the host'
            print('PASS an agent on box answers through the coordinator\'s Claude proxy, with no login inside')
            assert started

            busy = person.call('host_destroy', {'name': HOST}, error=True)
            assert busy.startswith('host_busy') and HOST in busy, busy
            control.call('close_agent', {'id': agent['id']}, timeout=60)
            wait(lambda: not any((a.get('worker') or {}).get('name') == HOST
                                 for a in control.call('list_agents')['agents']), 'the agent on box to close')
            print('PASS destroy is refused while an agent runs on the host, naming it')

            if kind == 'vm':
                agent = sandbox_on_host(vms, cli, env, control, prefix)
                busy = person.call('host_destroy', {'name': HOST}, error=True)
                assert busy.startswith('host_busy') and HOST in busy, busy
                control.call('close_agent', {'id': agent['id']}, timeout=60)
                wait(lambda: not any((a.get('worker') or {}).get('name') == HOST
                                     for a in control.call('list_agents')['agents']), 'the sandbox\'s agent to close')
                inside_host(vms, AS_AGENT + 'vendetta sandbox remove shop --purge --force', user='agent',
                            timeout=300, check=True)
                print('PASS destroy is refused while the sandbox\'s agent runs; the sandbox is removed')

            run([*cli, 'host', 'destroy', HOST, '--yes'], env=env, timeout=600)
            assert control.call('host_list')['hosts'] == []
            workers = coordinated.call('list_workers')['workers']
            assert all(worker['name'] != HOST for worker in workers), workers
            print('PASS destroy removes the host\'s worker from the coordinator, its VM, and its record')
        except BaseException as error:  # noqa: BLE001: reported after teardown
            failed = error
            if vms.dir.exists():
                print('inside the host:\n' + inside_host(vms, (
                    'systemctl list-units --no-legend "vendetta*"; ip -4 route; '
                    'journalctl --no-pager -n 30 -u vendetta-enroll -u vendetta-seed; '
                    'journalctl --no-pager -n 80 _SYSTEMD_USER_UNIT=vendetta-worker.service | grep -v "is not installed"; '
                    'ps -eo pid,user,args | grep -E "vendetta|tmux|claude" | grep -v grep')))
                print('inside the host, as agent:\n' + inside_host(vms, (
                    'export XDG_RUNTIME_DIR=/run/user/$(id -u); journalctl --user --no-pager -n 60 | grep -v "is not installed"; '
                    'for p in $(tmux list-panes -a -F "#{pane_id}"); do tmux display -p -t "$p" "== #{pane_id} dead=#{pane_dead} '
                    'status=#{pane_dead_status} #{pane_current_command} #{pane_start_command}"; tmux capture-pane -p -t "$p" | tail -25; done; '
                    'cat ~/.local/state/vendetta/native-failures.log; ls -la ~/.claude ~/.local/state/vendetta | head -40'), user='agent'))
                if kind == 'vm':
                    print('the host\'s sandboxes:\n' + inside_host(vms, AS_AGENT + (
                        'cat /etc/subuid /etc/subgid; podman --version; '
                        'podman ps -a --format "{{.Names}} {{.Status}}"; '
                        'for c in $(podman ps -aq); do podman inspect -f "{{.Name}} userns={{.HostConfig.UsernsMode}} '
                        '{{json .HostConfig.IDMappings}} {{json .Mounts}}" $c; done; '
                        'for v in $(podman volume ls -q); do echo "== $v"; '
                        'podman unshare ls -lan "$(podman volume inspect -f "{{.Mountpoint}}" $v)"; done'), user='agent'))
            for name in ('coordinator', 'parent'):
                log = scratch / f'{name}.log'
                if log.exists():
                    lines = [line for line in log.read_text(errors='replace').splitlines() if 'tap refused' not in line]
                    print(f'{name}.log, its end:\n' + '\n'.join(lines[-40:]))
        finally:
            if vms.dir.exists():
                subprocess.run([str(vms.program), 'host', '-'], input=json.dumps({
                    'method': 'destroy', 'params': {'name': HOST}, 'deadline_ms': 120000,
                    'settings': vms.settings}), capture_output=True, text=True, timeout=180)
            built_ids.update(vm_bases.image_ids(prefix))
            images = run(['podman', 'images', '--format', '{{.Repository}}:{{.Tag}}'], check=False).stdout.split()
            for image in images:
                if prefix in image:
                    run(['podman', 'image', 'rm', '--force', image], check=False)
    vm_bases.keep(vms.dir, 'host', built_ids)
    if (scratch / 'parent.toml').exists():
        run([str(binary), '--config', str(scratch / 'parent.toml'), 'vm', 'prune'],
            env={**os.environ, 'XDG_STATE_HOME': str(short / 'parent-s')}, check=False, timeout=300)
    kept = [str(path) for path in vms.dir.rglob('*')
            if path.is_file() and path.name != 'vms.lock'] if vms.dir.exists() else []
    # Each worker's runtime folder, where the images it built started a pause process.
    podman_pause.stop_in(*[folder for folder in short.iterdir() if folder.is_dir()])
    shutil.rmtree(scratch, ignore_errors=True)
    shutil.rmtree(short, ignore_errors=True)
    if failed:
        raise failed
    assert not kept, f'the VM folder kept: {kept}'
    end_pause(short, scratch)
    # A pane's shell may still be ending its hangup from kill-server.
    wait(lambda: not left_in(short, scratch), lambda: f'left running: {left_in(short, scratch)}', timeout=15)
    print('PASS the VM folder ends empty')


if __name__ == '__main__':
    main()
