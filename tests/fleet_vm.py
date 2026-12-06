#!/usr/bin/env python3
"""A fresh host joins the fleet and runs agents: a throwaway VM, end to end.

The VM is a Debian cloud image this test boots as the user with qemu/KVM
(user-mode network: the VM reaches this host's loopback at 10.0.2.2), its
own host and client keys, and a user `owner` made fresh each run. On this
host run, all owned: a coordinator with the real Claude proxy (a synthetic
login, a no-refresh stand-in `claude`, and a loopback stand-in model as its
upstream), git proxy (a stand-in git host and a synthetic token), and tools
gateway (a stand-in MCP server), and a worker `arch` that joins it. Never the
owner's logins: nothing of theirs reaches the VM.

In the VM, as `owner`, with Claude Code's binary copied in, and a PATH that
has its system tools made macOS's (no `timeout`, `nproc`, `setsid`, `flock`,
`tac`, `sha256sum`; `dd`, `chmod`, `sed -i`, `stat`, `date`, `install`, `cp`,
`mv`, `readlink`, `grep`, `xargs`, `base64`, `mktemp`, `head` refusing their
GNU-only forms, each refusal logged), by PATH and by /usr/bin path alike: clone main, `bash install.sh` as docs/install.md says (any
error fails), the worker's unit enabled as docs/notifications.md says, up again
after a reboot, `coordinator join`, `[claude] login = "coordinator"`. Then:
agents created into a new and an existing tmux session, and from `arch` with
`--place vm`; the VM a place in `arch`'s project listing and in its fleet
Resources; a prompt answered through the coordinator's Claude proxy; git through
the git proxy with no token in the VM; a coordinator MCP tool called through
the tools gateway; `agent restart`; the Mod removed with one `rm` and
reinstalled. Every macOS-shim refusal fails the run.

The VM's packages, Rust toolchain, and cargo target live on a cache disk kept
between runs (~/.cache/vendetta-tests/fleet-vm-cache.qcow2), so only the first
run builds everything. Skipped without /dev/kvm, qemu, or xorriso.

Usage: tests/fleet_vm.py [--keep] [--no-shim]
  --keep     keep everything running at the end until SCRATCH/done exists, and the folder
  --no-shim  run with the VM's own GNU tools
"""
import argparse
import contextlib
import http.server
import json
import os
import re
from pathlib import Path
import shlex
import shutil
import subprocess
import sys
import tempfile
import threading
import time
import traceback

sys.path.insert(0, str(Path(__file__).resolve().parent))
import git_proxy as forge  # noqa: E402
import owned_worker  # noqa: E402
from fixtures import anthropic_model as model, build, git_env, waiting  # noqa: E402
from sandboxes_vm import base_image, free_port  # noqa: E402
import claude_proxy as proxy  # noqa: E402
import coordinator as fleet  # noqa: E402

ROOT = Path(__file__).resolve().parents[1]
BINARY = build.BIN / 'vendetta'
PLUGINS = ['vendetta-claude-proxy', 'vendetta-git-proxy', 'vendetta-tools', 'vendetta-terminal-tmux']
STAND_IN_MCP = ROOT / 'tests/stand_in_mcp.py'
CLAUDE_TOKEN = 'sk-ant-oat01-SYNTHETIC-fleetvm-' + 'f' * 40
GIT_TOKEN = forge.TOKENS[0]
MARK = 'COORD-TOOL-MARK'
BOOT_S = int(os.environ.get('VENDETTA_TEST_VM_BOOT_MS', '900000')) / 1000
BUILD_S = int(os.environ.get('VENDETTA_TEST_VM_BUILD_MS', '5400000')) / 1000
CPUS = os.environ.get('VENDETTA_TEST_VM_CPUS', '8')
MEMORY = os.environ.get('VENDETTA_TEST_VM_MEMORY', '10240')
CACHE = Path.home() / '.cache/vendetta-tests/fleet-vm-cache.qcow2'
PACKAGES = ['git', 'tmux', 'build-essential', 'pkg-config', 'clang', 'libasound2-dev', 'libpipewire-0.3-dev',
            'curl', 'ca-certificates', 'python3', 'dbus-user-session']

# The VM's own tools made macOS's, run as root once it is provisioned, so a caller naming
# /usr/bin/timeout meets them as well as one going by PATH (Debian's /bin is /usr/bin): a
# tool a stock Mac lacks is gone, diverted aside; one whose GNU-only forms macOS refuses
# refuses them. Each refusal is logged with its caller to /var/log/macshim.log first, so a
# caller that ignores the failure still fails the run.
SHIM = r'''set -eu
log=/var/log/macshim.log
: > $log; chmod 666 $log
# A tool gone: diverted aside. One wrapped: its GNU binary copied aside, and the wrapper
# written over the original, which keeps its mode, so no tool is ever missing midway.
aside() { dpkg-divert --quiet --local --rename --divert "/usr/bin/$1.gnu" --add "/usr/bin/$1" 2>/dev/null; }
wrap() { cp -p "/usr/bin/$1" "/usr/bin/$1.gnu"; }
# Not on a stock Mac. (ip, ss, and getent stay: the VM's own boot uses them.)
for n in timeout nproc setsid flock tac md5sum sha1sum sha256sum sha512sum; do aside $n; done
note='printf "%s %s %s <- %s\n" "$(id -un)" "$0" "$*" "$(tr "\\0" " " < /proc/$PPID/cmdline)" >> /var/log/macshim.log'
refuse() {  # NAME CASE-PATTERNS...: NAME refusing any argument matching a pattern
  name=$1; shift
  wrap $name
  {
    echo '#!/bin/sh'
    echo 'for a in "$@"; do case $a in'
    for p in "$@"; do printf '%s\n' "  $p) $note; echo \"$name: illegal option -- \$a (macOS shim)\" >&2; exit 1;;"; done
    echo 'esac; done'
    echo "exec /usr/bin/$name.gnu \"\$@\""
  } > /usr/bin/$name
}
# The owner's Mac refused `chmod 644 --`; its mktemp and install take `--`.
refuse chmod -- '--' '--?*'
refuse dd 'conv=*nocreat*' 'oflag=*' 'iflag=*'
refuse stat '-c' '-c*' '--?*'
refuse date '-d' '-d*' '--?*' '-I*'
refuse install '-D' '-t' '-T' '--?*'
refuse cp '-T' '-t' '--?*'
refuse mv '-T' '-t' '--?*'
refuse readlink '-e' '-m' '--?*'
refuse grep '-P' '-*P*' '--perl-regexp'
refuse xargs '-r' '--no-run-if-empty'
refuse base64 '-w' '-w*' '--wrap*'
refuse mktemp '--?*' '-p'
refuse find '-printf' '-regextype'
refuse du '-b'
refuse touch '-d' '--date*'
refuse tail '--pid*'
# BSD sed -i takes the next argument as the backup suffix; head takes no negative count.
wrap sed
cat > /usr/bin/sed <<SED
#!/bin/sh
case "\${1:-}" in
  -i) suffix=\$2; shift 2
      case \$suffix in ''|.*) ;; *) $note; echo "sed: -i takes a backup suffix on macOS (macOS shim)" >&2; exit 1;; esac
      exec /usr/bin/sed.gnu "-i\$suffix" "\$@";;
  --in-place*) $note; exit 1;;
esac
exec /usr/bin/sed.gnu "\$@"
SED
wrap head
cat > /usr/bin/head <<HEAD
#!/bin/sh
prev=
for a in "\$@"; do
  case "\$prev:\$a" in -n:-*|-c:-*|*:-n-*|*:-c-*) $note; echo "head: illegal line count (macOS shim)" >&2; exit 1;; esac
  prev=\$a
done
exec /usr/bin/head.gnu "\$@"
HEAD
'''


DIAGNOSE = r'''PATH=$HOME/.local/bin:$PATH
echo '## worker'; journalctl --user -u vendetta-notify -n 80 --no-pager -o cat
echo '## agents'; vendetta agent list
echo '## shim'; cat /var/log/macshim.log 2>/dev/null
for socket in $(ls -d /tmp/tmux-$(id -u)/* "$XDG_RUNTIME_DIR"/vendetta/*tmux* 2>/dev/null); do
  [ -S "$socket" ] || continue
  for pane in $(tmux -S "$socket" list-panes -a -F '#{session_name}:#{window_index}.#{pane_index}' 2>/dev/null); do
    echo "## pane $socket $pane"; tmux -S "$socket" capture-pane -p -t "$pane" | grep -v '^\s*$' | tail -25
  done
done
'''


def run(command, check=True, timeout=120, **options):
    done = subprocess.run(command, capture_output=True, text=True, timeout=timeout,
                          stdin=options.pop('stdin', subprocess.DEVNULL), **options)
    if check and done.returncode != 0:
        raise AssertionError(f'{command} exited {done.returncode}:\n{done.stdout[-3000:]}\n{done.stderr[-3000:]}')
    return done


class Vm:
    """The fresh host: `admin` for setup only, `owner` the person installing Vendetta."""

    def __init__(self, root):
        self.root = root
        self.port = free_port()
        for key in ('host_key', 'client_key'):
            run(['ssh-keygen', '-q', '-t', 'ed25519', '-N', '', '-f', str(root / key)])
        run(['qemu-img', 'create', '-q', '-f', 'qcow2', '-F', 'qcow2', '-b', str(base_image()),
             str(root / 'disk.qcow2'), '16G'])
        if not CACHE.exists():
            CACHE.parent.mkdir(parents=True, exist_ok=True)
            run(['qemu-img', 'create', '-q', '-f', 'qcow2', str(CACHE), '40G'])
        client = (root / 'client_key.pub').read_text().strip()
        host_key = (root / 'host_key').read_text()
        user_data = '\n'.join([
            '#cloud-config',
            'users:',
            *[line for name, sudo in (('admin', True), ('owner', False)) for line in (
                f'  - name: {name}',
                '    shell: /bin/bash',
                *(['    sudo: ALL=(ALL) NOPASSWD:ALL'] if sudo else []),
                '    lock_passwd: true',
                '    ssh_authorized_keys:',
                f'      - {client}')],
            'ssh_pwauth: false',
            'ssh_deletekeys: true',
            'ssh_keys:',
            '  ed25519_private: |',
            *[f'    {line}' for line in host_key.splitlines()],
            f'  ed25519_public: {(root / "host_key.pub").read_text().strip()}',
            'fs_setup:',
            '  - {label: vcache, filesystem: ext4, device: /dev/vdb, overwrite: false}',
            'mounts:',
            '  - [/dev/vdb, /cache, ext4, "defaults,nofail", "0", "2"]',
            'package_update: true',
            f'packages: [{", ".join(PACKAGES)}]',
            'runcmd:',
            # The owner's toolchain and target outlive the VM; the owner never sees /cache.
            '  - mkdir -p /cache/owner && chown owner:owner /cache/owner',
            '  - loginctl enable-linger owner',
            '  - touch /run/vm-ready',
            '',
        ])
        seed = root / 'seed'
        seed.mkdir()
        (seed / 'user-data').write_text(user_data)
        (seed / 'meta-data').write_text('instance-id: vendetta-fleet-vm\nlocal-hostname: vm\n')
        run(['xorriso', '-as', 'mkisofs', '-quiet', '-o', str(root / 'seed.iso'), '-V', 'cidata', '-J', '-r',
             str(seed / 'user-data'), str(seed / 'meta-data')])
        (root / 'known_hosts').write_text(f'[127.0.0.1]:{self.port} {(root / "host_key.pub").read_text()}')
        self.config = root / 'ssh_config'
        self.config.write_text(''.join(f'''Host {user}
  HostName 127.0.0.1
  Port {self.port}
  User {user}
  IdentityFile {root / "client_key"}
  IdentitiesOnly yes
  UserKnownHostsFile {root / "known_hosts"}
  GlobalKnownHostsFile /dev/null
  ServerAliveInterval 10
''' for user in ('admin', 'owner')))
        self.start()
        waiting.wait(lambda: self.ssh('test -e /run/vm-ready', user='admin', check=False).returncode == 0,
                     'the VM did not boot and provision; see serial.log', timeout=BOOT_S, every=3)

    def start(self):
        run(['qemu-system-x86_64', '-name', 'vendetta-fleet-vm', '-machine', 'q35,accel=kvm', '-cpu', 'host',
             '-smp', CPUS, '-m', MEMORY,
             '-drive', f'file={self.root / "disk.qcow2"},if=virtio,discard=unmap',
             '-drive', f'file={CACHE},if=virtio,discard=unmap',
             '-drive', f'file={self.root / "seed.iso"},if=virtio,media=cdrom,readonly=on',
             '-netdev', f'user,id=n0,hostfwd=tcp:127.0.0.1:{self.port}-:22', '-device', 'virtio-net-pci,netdev=n0',
             '-display', 'none', '-serial', f'file:{self.root / "serial.log"}',
             '-pidfile', str(self.root / 'qemu.pid'), '-daemonize'])

    def ssh(self, command, user='owner', check=True, timeout=120, input=None, tty=False):
        """COMMAND in a login shell of USER's, as a person's SSH session runs it; with `tty`, at a
        terminal, as the owner types what only the owner may do (stdout and stderr then merge)."""
        done = subprocess.run(['ssh', '-F', str(self.config), '-o', 'BatchMode=yes', '-o', 'ConnectTimeout=5',
                               *(['-tt'] if tty else []), user, 'bash -lc ' + shlex.quote(command)],
                              capture_output=True, text=True, timeout=timeout, input=input,
                              stdin=None if input is not None else subprocess.DEVNULL)
        if tty:
            done.stdout = done.stdout.replace('\r\n', '\n')
        if check and done.returncode != 0:
            raise AssertionError(f'In the VM, {command!r} exited {done.returncode}:\n'
                                 f'{done.stdout[-4000:]}\n{done.stderr[-4000:]}')
        return done

    def copy(self, source, destination, user='owner'):
        run(['scp', '-q', '-F', str(self.config), str(source), f'{user}:{destination}'], timeout=300)

    def up(self):
        try:
            return self.ssh('true', user='admin', check=False, timeout=20).returncode == 0
        except subprocess.TimeoutExpired:
            return False

    def reboot(self):
        self.ssh('sudo systemctl reboot', user='admin', check=False)
        waiting.wait(lambda: not self.up(), 'the VM did not go down', timeout=120, every=1)
        waiting.wait(self.up, 'the VM did not come back', timeout=BOOT_S, every=2)

    def kill(self):
        # The cache disk outlives the VM: flushed and unmounted first, so the next run reads it whole.
        with contextlib.suppress(Exception):
            self.ssh('sync; sudo umount -l /cache; sudo systemctl poweroff', user='admin', check=False, timeout=30)
            waiting.wait(lambda: not Path(f'/proc/{int((self.root / "qemu.pid").read_text())}').exists(),
                         'the VM did not power off', timeout=60)
        try:
            pid = int((self.root / 'qemu.pid').read_text())
        except (OSError, ValueError):
            return
        with contextlib.suppress(ProcessLookupError):
            os.kill(pid, 15)
        waiting.wait(lambda: not Path(f'/proc/{pid}').exists(), 'qemu did not exit', timeout=60)


class Model:
    """The stand-in model behind the coordinator's Claude proxy: `VM-PING-N` is answered
    `VM-PONG-N`; `USE-TOOL` calls the coordinator's MCP tool and answers what it returned."""

    def __init__(self, log):
        self.log = log
        self.requests = []
        self.lock = threading.Lock()
        self.server = model.serve(self.answer)

    @staticmethod
    def text_of(content):
        if isinstance(content, str):
            return content
        parts = []
        for block in content or []:
            if block.get('type') == 'text':
                parts.append(block['text'])
            elif block.get('type') == 'tool_result':
                parts.append('TOOL-RESULT:' + Model.text_of(block.get('content')))
        return '\n'.join(parts)

    def answer(self, text, request):
        tools = [tool.get('name', '') for tool in request.get('tools') or []]
        # The newest of what the test asks wins: the request carries the whole conversation.
        asked = {match.start(): match.group(0) for match in
                 re.finditer(r'VM-PING-[A-Za-z0-9-]+|USE-TOOL|STAND-RESULT-cping-[A-Z-]+|"tool_use_id": ?"toolu_search"',
                             text)}
        newest = asked[max(asked)] if asked else ''
        with self.lock:
            self.requests.append({'last': newest, 'tools': tools, 'text': text})
            with open(self.log, 'a') as out:
                at = text.find('cping')
                out.write(json.dumps({'newest': newest, 'tools': tools[:80], 'mcp': sorted(set(re.findall(
                    r'mcp__[A-Za-z0-9_-]+', text)))[:20], 'cping': text[max(0, at - 400):at + 80] if at >= 0 else None})
                          + '\n')
        if not tools:
            # Claude's own side requests, such as a session's title, which quote the prompt.
            return 'Fleet test'
        if newest.startswith('STAND-RESULT-'):
            return 'TOOL-SAW ' + newest
        if newest == 'USE-TOOL' or newest.startswith('"tool_use_id'):
            name = next((tool for tool in tools if tool.endswith('__cping')), None)
            if name:
                return model.tool('toolu_cping', name, {})
            # Claude defers MCP tools: a model finds them through ToolSearch, which loads them.
            if newest == 'USE-TOOL' and 'ToolSearch' in tools:
                return model.tool('toolu_search', 'ToolSearch', {'query': 'cping'})
            return 'NO-CPING-TOOL among ' + ' '.join(tools)
        if newest.startswith('VM-PING-'):
            return 'VM-PONG-' + newest.removeprefix('VM-PING-')
        return 'Fleet test'

    def seen(self, needle):
        with self.lock:
            return any(needle in request['last'] for request in self.requests)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--keep', action='store_true')
    parser.add_argument('--no-shim', action='store_true')
    options = parser.parse_args()
    sys.stdout.reconfigure(line_buffering=True)
    if not os.access('/dev/kvm', os.R_OK | os.W_OK) or not shutil.which('qemu-system-x86_64') \
            or not shutil.which('xorriso'):
        print('SKIP needs /dev/kvm, qemu-system-x86_64, and xorriso')
        return
    for name in ('vendetta', *PLUGINS):
        assert (build.BIN / name).is_file(), f'Build the test binaries first: {build.BUILD}'
    claude = shutil.which('claude')
    assert claude, 'Claude Code must be installed here: its binary is copied into the VM'
    # Short: a worker's state folder names native bridges' sockets.
    scratch = Path(tempfile.mkdtemp(prefix='vfm', dir='/tmp'))
    runtime = Path(tempfile.mkdtemp(prefix='vfv-', dir='/tmp'))
    vm = None
    stack = contextlib.ExitStack()
    failed = True
    try:
        stand_in = Model(scratch / 'model.log')
        stack.callback(stand_in.server.shutdown)
        forge.forge['root'] = scratch / 'forge'
        forge.expected['token'] = GIT_TOKEN
        git_host = http.server.ThreadingHTTPServer(('127.0.0.1', 0), forge.Forge)
        threading.Thread(target=git_host.serve_forever, daemon=True).start()
        stack.callback(git_host.shutdown)
        quiet = git_env.clean({'GIT_CONFIG_NOSYSTEM': '1', 'GIT_CONFIG_GLOBAL': '/dev/null',
                               'PATH': os.environ['PATH'], 'LANG': 'C.UTF-8'})
        bare = forge.forge['root'] / 'owner/app.git'
        run(['git', 'init', '-q', '--bare', '-b', 'main', str(bare)], env=quiet)
        seed = scratch / 'seed'
        run(['git', 'init', '-q', '-b', 'main', str(seed)], env=quiet)
        run(['git', '-C', str(seed), '-c', 'user.name=o', '-c', 'user.email=o@x', 'commit', '-q', '--allow-empty',
             '-m', 'first'], env=quiet)
        run(['git', '-C', str(seed), 'push', '-q', str(bare), 'main'], env=quiet)

        base = {key: value for key, value in os.environ.items()
                if key not in ('TMUX', 'TMUX_PANE', 'VENDETTA_CONTROL_SOCKET', 'VENDETTA_CONFIG', 'VENDETTA_AGENT')
                and not key.startswith(('CLAUDE', 'ANTHROPIC', 'GIT_'))}

        def environment(name):
            home = scratch / name
            (home / 'config/vendetta').mkdir(parents=True)
            (home / 'state').mkdir(mode=0o700)
            own_runtime = runtime / name
            own_runtime.mkdir(mode=0o700)
            return {**base, 'XDG_STATE_HOME': str(home / 'state'), 'XDG_CONFIG_HOME': str(home / 'config'),
                    'XDG_RUNTIME_DIR': str(own_runtime), 'HOME': str(home / 'home'),
                    'DISABLE_AUTOUPDATER': '1', 'VENDETTA_TEST_COORDINATOR_POLL_MS': '500'}

        # The coordinator: its Claude login synthetic, its `claude` refreshing nothing.
        coordinator_env = environment('c')
        home = Path(coordinator_env['HOME'])
        (home / '.claude').mkdir(parents=True)
        login = home / '.claude/.credentials.json'
        proxy.credentials(login, CLAUDE_TOKEN, int(time.time() * 1000) + 8 * 3600 * 1000)
        no_refresh = scratch / 'no-refresh-claude'
        no_refresh.write_text('#!/bin/sh\nexit 1\n')
        no_refresh.chmod(0o755)
        token_command = scratch / 'git-token'
        token_command.write_text(f'#!/bin/sh\necho {GIT_TOKEN}\n')
        token_command.chmod(0o700)
        tools_file = scratch / 'coordinator-tools.json'
        tools_file.write_text(json.dumps(['cping']))
        (home / '.claude.json').write_text(json.dumps({'mcpServers': {'cstand': {
            'command': sys.executable, 'args': [str(STAND_IN_MCP), 'stdio', str(tools_file)],
            'env': {'STAND_MARK': MARK}}}}))
        port = free_port()
        (scratch / 'c/config/vendetta/coordinator.toml').write_text(f'''[coordinator]
listen = "127.0.0.1:{port}"

[plugins.claude-proxy]
credentials = "{login}"
claude = "{no_refresh}"
upstream = "{stand_in.server.base_url}"

[plugins.git-proxy.hosts."{forge.HOST}"]
username = "owner"
token = {{ command = ["{token_command}"] }}
upstream = "http://127.0.0.1:{git_host.server_address[1]}"

[plugins.tools]
credentials = "{home / 'no-credentials.json'}"
''')
        coordinator_log = scratch / 'coordinator.log'
        with open(coordinator_log, 'ab') as log:
            coordinator = subprocess.Popen([str(BINARY), 'coordinator', 'run'], env=coordinator_env,
                                           stdout=log, stderr=log)

        def stop_coordinator():
            coordinator.terminate()
            coordinator.wait(timeout=30)
        stack.callback(stop_coordinator)
        waiting.wait(lambda: 'Coordinator running' in coordinator_log.read_text(errors='replace'),
                     lambda: 'the coordinator did not start:\n' + coordinator_log.read_text(errors='replace'))

        def invite():
            return run([str(BINARY), 'coordinator', 'invite'], env=coordinator_env).stdout.strip()

        # The other worker, `arch`, on this host.
        arch_env = environment('a')
        arch_tmux = runtime / 'a/tmux.sock'
        arch_config = scratch / 'a/config/vendetta/config.toml'
        arch_config.write_text(owned_worker.tmux_table(arch_tmux) + '\n[plugins.resources]\n')
        arch = stack.enter_context(owned_worker.worker(BINARY, arch_tmux, arch_config, arch_env, scratch / 'arch.log'))
        del arch
        url = f'http://127.0.0.1:{port}'

        def arch_cli(*arguments, check=True, timeout=120):
            return run([str(BINARY), '--config', str(arch_config), *arguments], env=arch_env, check=check,
                       timeout=timeout)
        arch_cli('coordinator', 'join', url, invite(), '--name', 'arch')
        arch_control = owned_worker.Control(arch_env, 'fleet-vm-test')
        print('PASS an owned coordinator with the Claude, git, and tools proxies; worker arch joined')

        # The fresh host.
        vm_root = scratch / 'vm'
        vm_root.mkdir(mode=0o700)
        started = time.monotonic()
        vm = Vm(vm_root)
        print(f'PASS the VM booted and provisioned in {time.monotonic() - started:.0f} s')
        vm.ssh('mkdir -p /cache/owner/cargo /cache/owner/rustup /cache/owner/target ~/.local/bin '
               '&& ln -sfn /cache/owner/cargo ~/.cargo && ln -sfn /cache/owner/rustup ~/.rustup')
        vm.ssh('test -x ~/.cargo/bin/cargo || (curl -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal)',
               timeout=900)
        vm.ssh('sync')
        # Claude Code's binary alone: never a login.
        vm.copy(Path(claude).resolve(), '.local/bin/claude')
        vm.ssh('chmod 755 ~/.local/bin/claude && ~/.local/bin/claude --version')
        # main, as a clone: this checkout's HEAD when clean, else main.
        bundle = scratch / 'main.bundle'
        revision = 'HEAD' if not run(['git', '-C', str(ROOT), 'status', '--porcelain']).stdout.strip() else 'main'
        run(['git', '-C', str(ROOT), 'bundle', 'create', str(bundle), revision], timeout=300)
        vm.copy(bundle, '/tmp/vendetta.bundle')
        ref = 'HEAD' if revision == 'HEAD' else 'refs/heads/main'
        vm.ssh(f'git init -q ~/vendetta && git -C ~/vendetta fetch -q /tmp/vendetta.bundle {ref} '
               '&& git -C ~/vendetta checkout -q -B main FETCH_HEAD')
        if not options.no_shim:
            vm.ssh('sudo sh -s', user='admin', input=SHIM)
        path = 'PATH=$HOME/.local/bin:$HOME/.cargo/bin:/usr/local/bin:/usr/bin:/bin'
        (vm_root / 'path').write_text(path)
        started = time.monotonic()
        # The cargo target outlives the VM through CARGO_TARGET_DIR, as an owner's may be set:
        # install.sh installs from where cargo built.
        installed = vm.ssh(f'cd ~/vendetta && {path} CARGO_TARGET_DIR=/cache/owner/target bash install.sh --all',
                           timeout=BUILD_S, check=False)
        (scratch / 'install.log').write_text(installed.stdout + installed.stderr)
        assert installed.returncode == 0, f'install.sh failed:\n{installed.stdout[-3000:]}\n{installed.stderr[-5000:]}'
        noted = [line for line in (installed.stdout + installed.stderr).splitlines()
                 if any(word in line.lower() for word in ('error', 'failed', 'warning:', 'skipped'))]
        print(f'PASS install.sh in {time.monotonic() - started:.0f} s; its notes:\n  ' + '\n  '.join(noted))

        def shim_log():
            # The owner's alone: the VM's own boot scripts (growpart, e2scrub) are Debian's.
            return vm.ssh('grep "^owner " /var/log/macshim.log 2>/dev/null || true').stdout.strip()

        def vt(arguments, check=True, timeout=120, tty=False):
            return vm.ssh(f'{path} vendetta {arguments}', check=check, timeout=timeout, tty=tty)

        # The worker at login, as docs/notifications.md says.
        vm.ssh(f'{path} vendetta notify stop >/dev/null 2>&1; systemctl --user enable --now vendetta-notify.service')
        waiting.wait(lambda: 'Notification worker running' in vt('notify status', check=False).stdout,
                     lambda: 'the worker did not start:\n' + vm.ssh(
                         'journalctl --user -u vendetta-notify -n 60 --no-pager', check=False).stdout, timeout=60)
        vm.reboot()
        waiting.wait(lambda: 'Notification worker running' in vt('notify status', check=False).stdout,
                     lambda: 'the worker did not come back after a reboot:\n' + vm.ssh(
                         'journalctl --user -u vendetta-notify -n 60 --no-pager', check=False).stdout, timeout=120)
        print('PASS the worker runs as its unit and again after a reboot')

        # Joined, its agents' Claude login the coordinator's.
        vt(f'coordinator join http://10.0.2.2:{port} {invite()} --name vm')
        vm.ssh('printf \'\\n[claude]\\nlogin = "coordinator"\\n\\n[plugins.resources]\\n\\n[plugins.tools]\\n\' >> ~/.config/vendetta/config.toml')

        def linked():
            done = vt('coordinator status --json', check=False)
            return done.returncode == 0 and json.loads(done.stdout).get('state') == 'linked'
        waiting.wait(linked, lambda: 'the VM never linked:\n' + vt('coordinator status', check=False).stdout,
                     timeout=60)
        waiting.wait(lambda: {worker['name']: worker['state'] for worker in fleet.Coordinator(coordinator_env, 'fleet-vm-test').call('list_workers')
                              ['workers']}.get('vm') == 'linked', 'the coordinator does not list vm linked', timeout=60)
        print('PASS vm joined the coordinator and links; arch lists it')

        # Agents on vm, into a new tmux session and into the one it made.
        vm.ssh('mkdir -p ~/projects/demo && cd ~/projects/demo && git init -q -b main '
               '&& git -c user.name=o -c user.email=o@x commit -q --allow-empty -m first')
        created = {}
        for label in ('new-session', 'existing-session'):
            done = vt(f'agent create --provider claude --cwd ~/projects/demo --prompt "VM-PING-{label}"',
                      check=False, timeout=180)
            assert done.returncode == 0, f'agent create ({label}) failed:\n{done.stdout}\n{done.stderr}\n' \
                + shim_log()
            created[label] = json.loads(done.stdout)
            waiting.wait(lambda: stand_in.seen(f'VM-PING-{label}'),
                         lambda: f'the {label} agent\'s prompt never reached the model', timeout=120)
            print(f'PASS an agent created on vm into the {label.replace("-", " ")} answers through the '
                  'coordinator\'s Claude proxy')
        def key_of(agent):
            return agent.get('process_key') or agent.get('conversation_key') or agent['agent']['process_key']

        def answered(key, word, cli=vt):
            def said():
                done = cli(f'agent transcript {shlex.quote(key)}', check=False)
                return done.returncode == 0 and word in done.stdout
            waiting.wait(said, lambda: f'{key} never showed {word}:\n'
                         + cli(f'agent transcript {shlex.quote(key)}', check=False).stdout[-2000:], timeout=120)
        for label, agent in created.items():
            answered(key_of(agent), f'VM-PONG-{label}')
        sessions = vm.ssh(f'{path} tmux list-sessions -F "#{{session_name}}"', check=False).stdout.split()
        print(f'PASS both replies reach vm\'s transcripts; tmux sessions there: {sessions}')

        # From arch, placed on vm.
        def arch_vt(arguments, check=True, timeout=120):
            return arch_cli(*shlex.split(arguments), check=check, timeout=timeout)
        done = arch_vt('agent create --provider claude --place vm --cwd /home/owner/projects/demo '
                       '--prompt VM-PING-from-arch', check=False, timeout=180)
        assert done.returncode == 0, f'agent create --place vm from arch failed:\n{done.stdout}\n{done.stderr}'
        placed = json.loads(done.stdout)
        waiting.wait(lambda: stand_in.seen('VM-PING-from-arch'), 'arch\'s agent on vm never reached the model',
                     timeout=120)
        answered(key_of(placed), 'VM-PONG-from-arch', cli=arch_vt)
        print('PASS an agent created from arch with --place vm runs there and its reply reaches arch')

        def vm_place():
            for project in arch_control.call('list_projects')['projects']:
                for place in project.get('places', []):
                    if place.get('place') == 'vm' and place.get('checkout'):
                        return project['name']
            return None
        name = waiting.wait(vm_place, lambda: 'arch\'s projects name no vm place:\n'
                            + json.dumps(arch_control.call('list_projects'), indent=1)[-3000:], timeout=60)

        def vm_resources():
            for worker in arch_control.call('fleet_resources').get('workers', []):
                if worker.get('name') == 'vm' and worker.get('result') and not worker['result'].get('off'):
                    return worker
            return None
        waiting.wait(vm_resources, lambda: 'arch\'s fleet Resources lack vm:\n'
                     + json.dumps(arch_control.call('fleet_resources'))[-2000:], timeout=60)
        print(f'PASS arch\'s start sheet data lists vm as a place of {name}, and its Resources list vm')

        # Git through the coordinator's git proxy, as the agent's own environment has it.
        key = key_of(created['new-session'])
        listed = json.loads(vt('agent list').stdout)
        agents = listed['agents'] if isinstance(listed, dict) else listed
        pid = next(agent['pid'] for agent in agents if key in (agent.get('process_key'), agent.get('conversation_key')))
        script = f'''set -e
eval "$(tr '\\0' '\\n' < /proc/{pid}/environ | grep -E '^(GIT_CONFIG_[A-Z_0-9]+|HOME|PATH)=' | sed 's/^/export /; s/=/="/; s/$/"/')"
rm -rf /tmp/app && git clone -q https://{forge.HOST}/owner/app.git /tmp/app
git -C /tmp/app -c user.name=o -c user.email=o@x commit -q --allow-empty -m from-vm
git -C /tmp/app push -q origin main
'''
        pushed = vm.ssh(script, check=False, timeout=120)
        assert pushed.returncode == 0, f'git through the git proxy failed:\n{pushed.stdout}\n{pushed.stderr}'
        log = run(['git', '-C', str(bare), 'log', '--format=%s', 'main'], env=quiet).stdout.split()
        assert log[0] == 'from-vm', log
        leaked = vm.ssh(f'grep -rIl -e {GIT_TOKEN} -e {CLAUDE_TOKEN} /home /tmp /run/user /etc 2>/dev/null || true',
                        user='admin', check=False).stdout.strip()
        assert not leaked, f'a synthetic token reached the VM: {leaked}'
        print('PASS git clones and pushes through the coordinator\'s git proxy; no token in the VM')

        # The coordinator's MCP tool, through vm's tools gateway, for its own agents.
        waiting.wait(lambda: vt('tools status', check=False).returncode == 0,
                     lambda: 'vm\'s tools plugin never ran:\n' + vt('tools status', check=False).stdout, timeout=60)
        # The owner allows the gateway's tools once, in Claude's own settings: plugin `shared`,
        # server `vendetta`. Claude's default auto mode asks the API's own safety check, which
        # the stand-in model has none of: its allow rules apply in the `default` mode.
        vm.ssh('''python3 - <<'EOF'
import json, pathlib
path = pathlib.Path.home() / '.claude/settings.json'
settings = json.loads(path.read_text()) if path.exists() else {}
settings.setdefault('permissions', {}).setdefault('allow', []).append('mcp__plugin_shared_vendetta')
settings['permissions']['defaultMode'] = 'default'
path.write_text(json.dumps(settings))
# Claude asks once whether auto mode should be the default instead: answered no.
state = pathlib.Path.home() / '.claude.json'
config = json.loads(state.read_text())
config['hasSeenAutoDefaultNudge'] = True
state.write_text(json.dumps(config))
EOF''')
        shared = vt('share host --mcp cstand@coordinator', check=False, tty=True)
        assert shared.returncode == 0, f'share host --mcp cstand@coordinator failed:\n{shared.stdout}\n{shared.stderr}'
        # `share` returns once the plugin serves it: the gateway is already in the worker's
        # agents' plugin, which Claude reads when it starts, so the agent created next has it.
        handed = vm.ssh('grep -q \'"vendetta"\' ~/.local/state/vendetta/tools/host/shared/plugin/.mcp.json',
                        check=False)
        assert handed.returncode == 0, 'share host --mcp returned before vm\'s agents got the gateway'
        done = vt('agent create --provider claude --cwd ~/projects/demo --prompt VM-PING-tools', check=False,
                  timeout=180)
        assert done.returncode == 0, f'agent create (tools) failed:\n{done.stdout}\n{done.stderr}'
        tools_agent = key_of(json.loads(done.stdout))
        answered(tools_agent, 'VM-PONG-tools')
        vt(f'agent send {shlex.quote(tools_agent)} USE-TOOL')
        answered(tools_agent, f'TOOL-SAW STAND-RESULT-cping-{MARK}')
        print('PASS vm\'s agent finds and calls the coordinator\'s MCP tool through the tools gateway')

        # Restart (#55): a new process, the same conversation, still answering.
        old = pid
        restarted = vt(f'agent restart {shlex.quote(key)}', check=False, timeout=120, tty=True)
        assert restarted.returncode == 0, f'agent restart failed:\n{restarted.stdout}\n{restarted.stderr}'

        def new_pid():
            listed = json.loads(vt('agent list').stdout)
            for agent in listed['agents'] if isinstance(listed, dict) else listed:
                if agent.get('conversation_key') == created['new-session'].get('conversation_key') \
                        and agent.get('pid') not in (None, 0, old):
                    return agent
            return None
        again = waiting.wait(new_pid, 'the restarted agent never came back', timeout=120)
        waited = vt(f'agent wait {shlex.quote(key_of(again))} --state idle --timeout 30', check=False, timeout=60)
        assert waited.returncode == 0, f'the restarted agent never read idle:\n{waited.stdout}\n{waited.stderr}'
        vt(f'agent send {shlex.quote(key_of(again))} VM-PING-restarted')
        answered(key_of(again), 'VM-PONG-restarted')
        print('PASS agent restart: a new process resumes the conversation and answers')

        # The Mod removed with one rm, then reinstalled.
        vm.ssh('rm -rf ~/.claude/skills/vendetta')
        vm.ssh(f'{path} vendetta-harness-claude install')
        vm.ssh('test -f ~/.claude/skills/vendetta/SKILL.md')
        done = vt('agent create --provider claude --cwd ~/projects/demo --prompt VM-PING-reinstalled', check=False,
                  timeout=180)
        assert done.returncode == 0, f'agent create after reinstall failed:\n{done.stdout}\n{done.stderr}'
        answered(key_of(json.loads(done.stdout)), 'VM-PONG-reinstalled')
        print('PASS the Mod removed with rm -rf ~/.claude/skills/vendetta, reinstalled, and a new agent answers')

        # Uninstall: Vendetta's pieces go, the owner's own hooks and config stay; --purge takes the rest.
        vm.ssh('''python3 - <<'EOF'
import json, pathlib
path = pathlib.Path.home() / '.codex/hooks.json'
value = json.loads(path.read_text())
value['hooks'].setdefault('Stop', []).append({'hooks': [{'type': 'command', 'command': 'echo owners-own'}]})
path.write_text(json.dumps(value))
EOF''')
        removed = vm.ssh('cd ~/vendetta && bash install.sh --uninstall --yes', check=False, timeout=180)
        assert removed.returncode == 0, f'install.sh --uninstall failed:\n{removed.stdout}\n{removed.stderr}'
        left = vm.ssh('ls ~/.local/bin | grep ^vendetta; ls ~/.config/systemd/user | grep ^vendetta; '
                      'ls -d ~/.claude/skills/vendetta ~/.agents/skills/vendetta* ~/.omp/agent/extensions/vendetta.ts '
                      '~/.config/opencode/plugins/vendetta.ts ~/.local/share/applications/vendetta-open.desktop '
                      '~/.config/vendetta/install.toml 2>/dev/null; true').stdout.split()
        assert not left, f'install.sh --uninstall left {left}\n{removed.stdout}'
        hooks = vm.ssh('cat ~/.codex/hooks.json').stdout
        assert 'owners-own' in hooks and "' hook" not in hooks, hooks
        active = vm.ssh('systemctl --user is-active vendetta-notify.service', check=False).stdout.strip()
        assert active != 'active', active
        vm.ssh('test -f ~/.config/vendetta/config.toml && test -d ~/.local/state/vendetta')
        purged = vm.ssh('cd ~/vendetta && bash install.sh --uninstall --purge --yes', check=False, timeout=120)
        assert purged.returncode == 0, f'install.sh --uninstall --purge failed:\n{purged.stdout}\n{purged.stderr}'
        vm.ssh('! test -e ~/.config/vendetta && ! test -e ~/.local/state/vendetta && ! test -e ~/.local/share/vendetta')
        print('PASS install.sh --uninstall takes out Vendetta and keeps the owner\'s hooks and config; --purge the rest')

        refusals = shim_log()
        assert not refusals, f'GNU-only calls the macOS shim refused:\n{refusals}'
        print('PASS nothing called a GNU-only tool form macOS lacks')
        failed = False
    finally:
        if failed:
            for log in sorted(scratch.glob('*.log')):
                print(f'--- {log.name}\n' + log.read_text(errors='replace')[-3000:], file=sys.stderr)
            if vm and vm.up():
                # What the VM's owner would look at: its worker's log, agents, and every tmux pane.
                seen = vm.ssh(DIAGNOSE, check=False, timeout=60)
                print('--- the VM\n' + seen.stdout[-12000:] + seen.stderr[-2000:], file=sys.stderr)
        if failed:
            traceback.print_exc()
        if options.keep and vm:
            # Everything stays up, the coordinator and arch too, until `touch SCRATCH/done`.
            print(f'kept {scratch}; ssh -F {vm.config} owner; touch {scratch}/done to end')
            with contextlib.suppress(AssertionError):
                waiting.wait(lambda: (scratch / 'done').exists(), '', timeout=4 * 3600, every=2)
            vm.kill()
            stack.close()
        else:
            if vm:
                vm.kill()
            stack.close()
            shutil.rmtree(runtime, ignore_errors=True)
            if not failed:
                shutil.rmtree(scratch, ignore_errors=True)


if __name__ == '__main__':
    main()
