#!/usr/bin/env python3
"""A new person installs Vendetta on a fresh host, which then joins the fleet, runs agents and
a remote sandbox, and uninstalls: a throwaway VM, end to end.

The VM is a Debian cloud image this test boots as the user with qemu/KVM
(user-mode network: the VM reaches this host's loopback at 10.0.2.2), its
own host and client keys, a user `owner` made fresh each run, and `admin`, its
sudoer, set up as docs/sandboxes.md says a remote is (rootless Podman, linger,
podman-restart.service). On this host run, all owned: a coordinator with the real
Claude proxy (a synthetic login, a no-refresh stand-in `claude`, and a loopback
stand-in model as its upstream), git proxy (a stand-in git host and a synthetic
token), and tools gateway (a stand-in MCP server), a worker `arch` that joins it,
and a worker of its own with a Claude proxy on a synthetic login whose sandbox
remote is `admin`. Never the owner's logins: nothing of theirs reaches the VM.

In the VM, as `owner`, with Claude Code's binary copied in, and a PATH that
has its system tools made macOS's (no `timeout`, `nproc`, `setsid`, `flock`,
`tac`, `sha256sum`; `dd`, `chmod`, `sed -i`, `stat`, `date`, `install`, `cp`,
`mv`, `readlink`, `grep`, `xargs`, `base64`, `mktemp`, `head` refusing their
GNU-only forms, each refusal logged), by PATH and by /usr/bin path alike: at a terminal,
`curl vendetta.sh/install.sh | bash` as docs/install.md says (integrations/get.sh), its release
this commit's own: the archives scripts/release/pack.sh makes, of the test build, served here.
Enter at the plugin picker, yes to the worker's service. Then: exactly the defaults
installed (tmux detected, Kitty not), the record, the worker running; `vendetta plugin
install` adding a group (and what it needs), `remove` and `uninstall` taking only the
group named; a rerun keeping the choice; `install.sh --all` (any error fails); the
worker's unit as docs/notifications.md says, up again after a reboot. A sandbox project
added on the VM with `--host`, its agent answering through the link, back by itself
after a reboot, named unreachable while the VM is off and working once it is back, and
emptied by remove --purge. Then `coordinator join`, `[claude] login = "coordinator"`:
agents created into a new and an existing tmux session, and from `arch` with
`--place vm`; the VM a place in `arch`'s project listing and in its fleet
Resources; a prompt answered through the coordinator's Claude proxy; git through
the git proxy with no token in the VM; a coordinator MCP tool called through
the tools gateway; `agent restart`; the Mod removed with one `rm` and
reinstalled; `install.sh --uninstall` leaving only the config and chats and the
owner's own hooks, and `--purge` those too. Every macOS-shim refusal fails the run.

The VM's packages are installed once into a provisioned copy of the cloud image
(~/.cache/vendetta-tests/fleet-vm-ready-KEY.qcow2, KEY naming the image and the package list;
its users, keys, and machine id are made fresh each run).
Skipped without /dev/kvm, qemu, or xorriso.

With --source, all of it on a clone of main, `bash install.sh` building Vendetta from nothing: over an
hour on four cores, so only the whole nightly runs it. Its toolchain, with what the web app of `--all`
is built with (Bun, wasm-bindgen, the wasm32 target), lives on a cache disk kept between runs
(~/.cache/vendetta-tests/fleet-vm-cache.qcow2).

With --release TAG, the install part alone, from GitHub release TAG.

Usage: tests/fleet_vm.py [--keep] [--no-shim] [--runtime docker|podman]
                          [--source | --archives DIR | --release TAG]
  --keep     keep everything running at the end until SCRATCH/done exists, and the folder;
             without it, a failed run keeps only the .log files in SCRATCH
  --no-shim  run with the VM's own GNU tools
  --archives a build.yml artifact's folder (gh run download RUN -n vendetta-COMMIT) in place of the test
             build, which a host with a glibc newer than the VM's needs
  --runtime  this host's runtime for the sandbox image (podman by default; docker builds leave the tests slice)
"""
import argparse
import contextlib
import functools
import hashlib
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
import urllib.request

sys.path.insert(0, str(Path(__file__).resolve().parent))
import git_proxy as forge  # noqa: E402
import owned_worker  # noqa: E402
from fixtures import anthropic_model as model, build, git_env, waiting  # noqa: E402
from fixtures.waiting import free_port  # noqa: E402
import claude_proxy as proxy  # noqa: E402
import sandboxes as boxes  # noqa: E402
import coordinator as fleet  # noqa: E402

ROOT = Path(__file__).resolve().parents[1]
BINARY = build.BIN / 'vendetta'
PLUGINS = ['vendetta-claude-proxy', 'vendetta-shared-logins', 'vendetta-git-proxy', 'vendetta-tools', 'vendetta-library', 'vendetta-terminal-tmux']
STAND_IN_MCP = ROOT / 'tests/stand_in_mcp.py'
CLAUDE_TOKEN = 'sk-ant-oat01-SYNTHETIC-fleetvm-' + 'f' * 40
GIT_TOKEN = forge.TOKENS[0]
MARK = 'http'
BOOT_S = int(os.environ.get('VENDETTA_TEST_VM_BOOT_MS', '900000')) / 1000
BUILD_S = int(os.environ.get('VENDETTA_TEST_VM_BUILD_MS', '5400000')) / 1000
# As many as it may use here (nproc counts the tests slice's quota): a guest with more stalls for minutes.
CPUS = os.environ.get('VENDETTA_TEST_VM_CPUS') or str(
    max(2, min(8, int(subprocess.run(['nproc'], capture_output=True, text=True).stdout)))
    if shutil.which('nproc') else 2)
MEMORY = os.environ.get('VENDETTA_TEST_VM_MEMORY', '6144')
BUILD_MEMORY = os.environ.get('VENDETTA_TEST_VM_MEMORY', '10240')
VM_GLIBC = (2, 41)
CACHE = Path.home() / '.cache/vendetta-tests/fleet-vm-cache.qcow2'
# What docs/sandboxes.md says a remote needs, for `admin`'s sandbox, among them.
PACKAGES = ['git', 'tmux', 'libasound2t64', 'libpipewire-0.3-0t64', 'curl', 'ca-certificates', 'python3', 'dbus-user-session',
            'podman', 'uidmap', 'passt', 'fuse-overlayfs', 'catatonit', 'ffmpeg']
# What a build from source needs too.
BUILD_PACKAGES = ['build-essential', 'pkg-config', 'clang', 'libasound2-dev', 'libpipewire-0.3-dev', 'unzip']
IMAGE_URL = 'https://cloud.debian.org/images/cloud/trixie/latest'
IMAGE_NAME = 'debian-13-genericcloud-amd64.qcow2'
PATH = 'PATH=$HOME/.local/bin:$HOME/.cargo/bin:/usr/local/bin:/usr/bin:/bin'
# ssh -t passes on this terminal's TERM: the VM's is a plain one, so Kitty is never found.
TERMINAL = 'export TERM=xterm-256color'
def core_binaries():
    """The core group's binaries (integrations/plugins.txt), which every install holds."""
    group, core = None, []
    for line in (ROOT / 'integrations/plugins.txt').read_text().splitlines():
        words = line.split()
        if words[:1] == ['group']:
            group = words[1]
        elif group == 'core' and words[:1] == ['bin']:
            core.append(words[1])
    return core


CORE = core_binaries()
DEFAULTS = ['vendetta-app', 'vendetta-pictures', 'vendetta-telegram', 'vendetta-tui', 'vendetta-dashboard', 'vendetta-speech',
            'vendetta-dictation', 'vendetta-shortcuts', 'vendetta-terminal-tmux']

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
echo '## tools'; vendetta tools status 2>&1 | tail -40; cat ~/.local/state/vendetta/tools/host/vendetta-tools/shared/.mcp.json; ls -la ~/.local/state/vendetta/tools/host/mcp/
echo '## worker tools'; journalctl --user -u vendetta-notify --no-pager -o cat | grep -i 'tools\|gateway\|mcp' | tail -40
for log in $(ls -d ~/.cache/claude-cli-nodejs/*/mcp-logs-* 2>/dev/null); do echo "## $log"; tail -c 3000 "$log"/* ; done
for socket in $(ls -d /tmp/tmux-$(id -u)/* "$XDG_RUNTIME_DIR"/vendetta/*tmux* 2>/dev/null); do
  [ -S "$socket" ] || continue
  for pane in $(tmux -S "$socket" list-panes -a -F '#{session_name}:#{window_index}.#{pane_index}' 2>/dev/null); do
    echo "## pane $socket $pane"; tmux -S "$socket" capture-pane -p -t "$pane" | grep -v '^\s*$' | tail -25
  done
done
'''


def base_image():
    """The cached cloud image, fetched and checked once; VENDETTA_TEST_VM_IMAGE names another."""
    named = os.environ.get('VENDETTA_TEST_VM_IMAGE')
    if named:
        return Path(named)
    cache = Path.home() / '.cache/vendetta-tests'
    image = cache / IMAGE_NAME
    if image.is_file():
        return image
    cache.mkdir(parents=True, exist_ok=True)
    sums = urllib.request.urlopen(f'{IMAGE_URL}/SHA512SUMS', timeout=60).read().decode()
    expected = next(line.split()[0] for line in sums.splitlines() if line.endswith(IMAGE_NAME))
    partial = image.with_suffix('.part')
    with urllib.request.urlopen(f'{IMAGE_URL}/{IMAGE_NAME}', timeout=60) as source, open(partial, 'wb') as out:
        shutil.copyfileobj(source, out)
    digest = run(['sha512sum', str(partial)]).stdout.split()[0]
    assert digest == expected, f'{IMAGE_NAME} does not match its checksum'
    partial.rename(image)
    return image


def provisioned_image(packages):
    """The cloud image with `packages` installed, made once by a boot that installs them and powers
    off: each run's cloud-init then only updates the package lists. Its cloud-init instance is
    another's and its machine id empty, so a run's VM makes its users, keys, and machine id anew."""
    base = base_image()
    key = hashlib.sha256(json.dumps([str(base), base.stat().st_size, int(base.stat().st_mtime), packages])
                         .encode()).hexdigest()[:12]
    # Each list's own name: a new image takes the place of the last of its list.
    kind = 'fleet-vm-provisioned' if packages != PACKAGES else 'fleet-vm-ready'
    image = Path.home() / f'.cache/vendetta-tests/{kind}-{key}.qcow2'
    if image.is_file():
        return image
    with tempfile.TemporaryDirectory(prefix='vfp-', dir=image.parent) as folder:
        root = Path(folder)
        disk = root / 'disk.qcow2'
        run(['qemu-img', 'create', '-q', '-f', 'qcow2', '-F', 'qcow2', '-b', str(base), str(disk), '32G'])
        seed = root / 'seed'
        seed.mkdir()
        (seed / 'user-data').write_text('\n'.join([
            '#cloud-config',
            'users: []',
            'package_update: true',
            f'packages: [{", ".join(packages)}]',
            'runcmd:',
            '  - apt-get clean',
            '  - truncate -s 0 /etc/machine-id',
            '  - rm -f /var/lib/dbus/machine-id',
            'power_state: {mode: poweroff, condition: true}',
            '',
        ]))
        (seed / 'meta-data').write_text('instance-id: vendetta-fleet-vm-provision\nlocal-hostname: vm\n')
        run(['xorriso', '-as', 'mkisofs', '-quiet', '-o', str(root / 'seed.iso'), '-V', 'cidata', '-J', '-r',
             str(seed / 'user-data'), str(seed / 'meta-data')])
        run(['qemu-system-x86_64', '-name', 'vendetta-fleet-vm-provision', '-machine', 'q35,accel=kvm', '-cpu', 'host',
             '-smp', CPUS, '-m', MEMORY, '-drive', f'file={disk},if=virtio,discard=unmap',
             '-drive', f'file={root / "seed.iso"},if=virtio,media=cdrom,readonly=on',
             '-netdev', 'user,id=n0', '-device', 'virtio-net-pci,netdev=n0',
             '-display', 'none', '-serial', f'file:{root / "serial.log"}', '-no-reboot'], timeout=BOOT_S)
        serial = (root / 'serial.log').read_text(errors='replace')
        assert 'finished at' in serial and 'attempting to install packages' not in serial, \
            f'provisioning the VM image did not finish:\n{serial[-4000:]}'
        for old in image.parent.glob(f'{kind}-*.qcow2'):
            old.unlink()
        disk.rename(image)
    return image


def run(command, check=True, timeout=120, **options):
    done = subprocess.run(command, capture_output=True, text=True, timeout=timeout,
                          stdin=options.pop('stdin', subprocess.DEVNULL), **options)
    if check and done.returncode != 0:
        raise AssertionError(f'{command} exited {done.returncode}:\n{done.stdout[-3000:]}\n{done.stderr[-3000:]}')
    return done


class Vm:
    """The fresh host: `admin` for setup only, `owner` the person installing Vendetta."""

    def __init__(self, root, builds=False):
        self.root = root
        self.builds = builds
        packages = PACKAGES + (BUILD_PACKAGES if builds else [])
        self.port = free_port()
        for key in ('host_key', 'client_key'):
            run(['ssh-keygen', '-q', '-t', 'ed25519', '-N', '', '-f', str(root / key)])
        run(['qemu-img', 'create', '-q', '-f', 'qcow2', '-F', 'qcow2', '-b', str(provisioned_image(packages)),
             str(root / 'disk.qcow2'), '32G'])
        if builds and not CACHE.exists():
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
            *(['fs_setup:',
               '  - {label: vcache, filesystem: ext4, device: /dev/vdb, overwrite: false}',
               'mounts:',
               '  - [/dev/vdb, /cache, ext4, "defaults,nofail", "0", "2"]'] if builds else []),
            'package_update: true',
            f'packages: [{", ".join(packages)}]',
            'runcmd:',
            # The owner's toolchain and target outlive the VM; the owner never sees /cache.
            *(['  - mkdir -p /cache/owner && chown owner:owner /cache/owner'] if builds else []),
            '  - loginctl enable-linger owner',
            # `admin` the sandbox remote, as docs/sandboxes.md sets one up.
            '  - loginctl enable-linger admin',
            '  - [systemctl, --global, enable, podman-restart.service]',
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
             '-smp', CPUS, '-m', BUILD_MEMORY if self.builds else MEMORY,
             '-drive', f'file={self.root / "disk.qcow2"},if=virtio,discard=unmap',
             *(['-drive', f'file={CACHE},if=virtio,discard=unmap'] if self.builds else []),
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

    def power_cut(self):
        """The VM gone at once, as a remote that loses power; its cache disk flushed first."""
        self.ssh('sync', user='admin', check=False, timeout=30)
        pid = int((self.root / 'qemu.pid').read_text())
        os.kill(pid, 15)
        waiting.wait(lambda: not Path(f'/proc/{pid}').exists(), 'qemu did not exit', timeout=60)

    def kill(self):
        # The cache disk outlives the VM: flushed and unmounted first, so the next run reads it whole.
        with contextlib.suppress(Exception):
            self.ssh('sync; sudo umount -l /cache 2>/dev/null; sudo systemctl poweroff', user='admin', check=False, timeout=30)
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
        self.waits = 0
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
                 re.finditer(r'VM-PING-[A-Za-z0-9-]+|USE-TOOL|STAND-RESULT-web_tool-[A-Za-z-]+', text)}
        newest = asked[max(asked)] if asked else ''
        with self.lock:
            self.requests.append({'last': newest, 'tools': tools, 'text': text})
            with open(self.log, 'a') as out:
                at = text.find('web_tool')
                out.write(json.dumps({'newest': newest, 'tools': tools[:80], 'mcp': sorted(set(re.findall(
                    r'mcp__[A-Za-z0-9_-]+', text)))[:20], 'web_tool': text[max(0, at - 400):at + 80] if at >= 0 else None,
                    'result': text[text.rfind('TOOL-RESULT:'):][:600] if 'TOOL-RESULT:' in text else None})
                          + '\n')
        if not tools:
            # Claude's own side requests, such as a session's title, which quote the prompt.
            return 'Fleet test'
        if newest.startswith('STAND-RESULT-'):
            return 'TOOL-SAW ' + newest
        if newest == 'USE-TOOL':
            name = next((tool for tool in tools if tool.endswith('__web_tool')), None)
            if name:
                return model.tool('toolu_web_tool', name, {})
            # The gateway still connecting: Claude offers its wait for MCP servers, as a model
            # would call it before giving up on a tool that is on its way.
            if 'WaitForMcpServers' in tools and self.waits < 3:
                self.waits += 1
                return model.tool(f'toolu_wait{self.waits}', 'WaitForMcpServers', {})
            return 'NO-WEB-TOOL among ' + ' '.join(tools)
        if newest.startswith('VM-PING-'):
            return 'VM-PONG-' + newest.removeprefix('VM-PING-')
        return 'Fleet test'

    def seen(self, needle):
        with self.lock:
            return any(needle in request['last'] for request in self.requests)


def pack(out):
    """This commit's archives in OUT, as build.yml makes them: scripts/release/pack.sh, of the test build
    (stripped, as a release is)."""
    tree, programs = out / 'tree', out / 'programs'
    programs.mkdir(parents=True)
    for name in ('integrations', 'marketplace', 'scripts/release'):
        shutil.copytree(ROOT / name, tree / name, symlinks=True)
    for name in ('install.sh', 'config.example.toml', 'LICENSE'):
        shutil.copy2(ROOT / name, tree / name)
    for line in (ROOT / 'integrations/plugins.txt').read_text().splitlines():
        words = line.split()
        if words[:1] != ['bin'] or '-' in words[2:]:
            continue
        if (build.BIN / words[1]).is_file():
            run(['strip', '-o', str(programs / words[1]), str(build.BIN / words[1])])
        elif any(word.startswith('when=') for word in words):
            # Needs GTK 4.20, which the VM lacks: packed, never installed there.
            (programs / words[1]).write_text('not built\n')
    archives = out / 'archives'
    script = str(tree / 'scripts/release/pack.sh')
    run(['bash', script, 'binaries', str(archives), 'x86_64-unknown-linux-gnu', str(programs)], timeout=600)
    run(['bash', script, 'kit', str(archives)])
    (archives / 'SHA256SUMS').write_text(''.join(
        f'{hashlib.sha256(path.read_bytes()).hexdigest()}  {path.name}\n' for path in sorted(archives.glob('*.tar.gz'))))
    return archives


class Files(http.server.SimpleHTTPRequestHandler):
    def log_message(self, *arguments):
        pass


def install(vm, scratch, release, exports):
    """As a new person at a terminal: install.sh, its plugins added and removed, and a rerun.
    Returns the installer and the install.sh it leaves behind."""
    installer = f'VENDETTA_VERSION={release} bash ~/get.sh' if release else 'bash install.sh'
    script = 'bash ~/.local/share/vendetta/kit/install.sh' if release else 'bash install.sh'
    how = f'release {release}' if release else 'from nothing'

    def sh(command, check=True, timeout=120, tty=False, input=None):
        return vm.ssh(f'{PATH}; {exports}; cd ~/vendetta && {command}', check=check, timeout=timeout, tty=tty,
                      input=input)

    def binaries():
        return set(sh('ls ~/.local/bin').stdout.split())

    # At a terminal: Enter keeps the picked plugins, then yes to the worker's service.
    started = time.monotonic()
    installed = sh(installer, tty=True, input='\ny\n', timeout=BUILD_S, check=False)
    took = time.monotonic() - started
    (scratch / 'install.log').write_text(installed.stdout)
    assert installed.returncode == 0, f'install.sh failed:\n{installed.stdout[-6000:]}'
    out = installed.stdout
    assert 'Installed Vendetta with: app, telegram, tui, overview, speech, dictation, tmux' in out, out[-3000:]
    have = binaries()
    missing = [name for name in CORE + DEFAULTS if name not in have]
    assert not missing, f'not installed: {missing}'
    extra = sorted(name for name in have if name.startswith('vendetta') and name not in CORE + DEFAULTS
                   and name != 'vt')
    assert not extra, f'installed though not picked: {extra}'
    record = sh('cat ~/.config/vendetta/install.toml').stdout
    assert 'plugins = "app,telegram,tui,overview,speech,dictation,tmux"' in record, record
    print(f'PASS {installer} at a terminal installed the defaults in {took:.0f} s, {how}: '
          f'tmux found, Kitty not, {len(CORE + DEFAULTS)} binaries')

    waiting.wait(lambda: sh('systemctl --user is-active vendetta-notify.service', check=False)
                 .stdout.strip() == 'active',
                 lambda: 'the worker\'s service is not running:\n' + sh(
                     'journalctl --user -u vendetta-notify -n 60 --no-pager -o cat', check=False).stdout,
                 timeout=60)
    waiting.wait(lambda: sh('vendetta agent list', check=False).returncode == 0,
                 'the worker never answered', timeout=60)
    print('PASS the worker runs as its service and answers')

    # Adding a group downloads it, or builds it from the checkout; one that needs another adds that too.
    added = sh('vendetta plugin install discord --yes', timeout=BUILD_S, check=False)
    assert added.returncode == 0, f'plugin install discord:\n{added.stdout}\n{added.stderr}'
    assert 'vendetta-discord' in binaries()
    assert 'discord' in sh('cat ~/.config/vendetta/install.toml').stdout
    print(f'PASS vendetta plugin install discord installs it ({how})')

    # Removing takes only the group named; one another installed group needs is refused.
    refused = sh('vendetta plugin remove speech --yes', check=False)
    assert refused.returncode != 0 and 'dictation needs speech' in refused.stderr, refused.stderr
    sh('vendetta plugin remove dictation --yes')
    have = binaries()
    assert 'vendetta-dictation' not in have and 'vendetta-shortcuts' not in have, have
    assert 'vendetta-speech' in have, have
    sh('vendetta plugin uninstall speech --yes')
    assert 'vendetta-speech' not in binaries()
    back = sh('vendetta plugin install dictation --yes', timeout=BUILD_S, check=False)
    assert back.returncode == 0, f'plugin install dictation:\n{back.stdout}\n{back.stderr}'
    have = binaries()
    assert {'vendetta-dictation', 'vendetta-shortcuts', 'vendetta-speech'} <= have, have
    sh('vendetta plugin uninstall discord --yes')
    assert 'vendetta-discord' not in binaries()
    print('PASS remove and uninstall take only the group named; reinstalling dictation brings speech back')

    # A rerun keeps the last choice.
    rerun = sh(f'{installer} --yes', timeout=BUILD_S, check=False)
    assert rerun.returncode == 0, f'rerun:\n{rerun.stdout[-3000:]}\n{rerun.stderr[-3000:]}'
    assert 'Installed Vendetta with: app, telegram, tui, overview, speech, dictation, tmux' in rerun.stdout, \
        rerun.stdout[-2000:]
    assert set(CORE + DEFAULTS) <= binaries()
    print('PASS a rerun of install.sh keeps the last choice')
    return installer, script


OWNERS_HOOK = '''python3 - <<'EOF'
import json, pathlib
path = pathlib.Path.home() / '.codex/hooks.json'
value = json.loads(path.read_text())
value['hooks'].setdefault('Stop', []).append({'hooks': [{'type': 'command', 'command': 'echo owners-own'}]})
path.write_text(json.dumps(value))
EOF'''


def uninstall(vm, installer, script, release, exports):
    """install.sh --uninstall: Vendetta's pieces go, the owner's own hooks, config, and chats
    stay; --purge takes the rest."""
    def sh(command, check=True, timeout=120):
        return vm.ssh(f'{PATH}; {exports}; cd ~/vendetta && {command}', check=check, timeout=timeout)
    sh(OWNERS_HOOK)
    removed = sh(f'{script} --uninstall --yes', check=False, timeout=180)
    assert removed.returncode == 0, f'install.sh --uninstall failed:\n{removed.stdout}\n{removed.stderr}'
    left = [name for name in sh('ls ~/.local/bin').stdout.split() if name.startswith('vendetta') or name == 'vt']
    assert not left, f'install.sh --uninstall left {left}\n{removed.stdout}'
    left = sh('ls -d ~/.config/systemd/user/vendetta* ~/.claude/skills/vendetta ~/.agents/skills/vendetta* '
              '~/.omp/agent/extensions/vendetta.ts ~/.config/opencode/plugins/vendetta.ts '
              '~/.local/share/applications/vendetta-open.desktop ~/.local/share/vendetta/marketplace/vendetta '
              '~/.local/share/vendetta/kit ~/.config/vendetta/install.toml 2>/dev/null; true').stdout.split()
    assert not left, f'install.sh --uninstall left {left}\n{removed.stdout}'
    hooks = sh('cat ~/.codex/hooks.json').stdout
    assert 'owners-own' in hooks and "' hook" not in hooks, hooks
    active = sh('systemctl --user is-active vendetta-notify.service', check=False).stdout.strip()
    assert active != 'active', active
    sh('test -f ~/.config/vendetta/config.toml && test -d ~/.local/state/vendetta')
    if release:
        # The kit went with the first uninstall: the purge runs from a fresh copy.
        purged = sh(f'{installer} --uninstall --purge --yes', check=False, timeout=300)
    else:
        purged = sh('bash install.sh --uninstall --purge --yes', check=False, timeout=120)
    assert purged.returncode == 0, f'install.sh --uninstall --purge failed:\n{purged.stdout}\n{purged.stderr}'
    sh('! test -e ~/.config/vendetta && ! test -e ~/.local/state/vendetta && ! test -e ~/.local/share/vendetta')
    print('PASS install.sh --uninstall takes out Vendetta and keeps the owner\'s hooks, config, and chats; '
          '--purge the rest')


def remote_sandbox(vm, folder, runtime_dir, env, runtime, reboot):
    """A sandbox project on the VM, `admin` its remote, made over SSH by a host worker of its own:
    its agent answers through the link, it comes back by itself after `reboot()`, reads
    unreachable while the VM is off and works once it is back, and remove --purge empties the VM."""
    prefix = f'vendetta-test-{os.getpid()}-'
    name = 'boxed'
    container = prefix + name
    folder.mkdir()
    runtime_dir.mkdir(mode=0o700)
    env = {**env, 'XDG_STATE_HOME': str(folder / 'state'), 'XDG_CONFIG_HOME': str(folder / 'config'),
           'XDG_RUNTIME_DIR': str(runtime_dir)}
    tmux_socket = runtime_dir / 'tmux.sock'
    relay_socket = runtime_dir / 'relay.sock'
    (folder / 'relay.py').write_text(boxes.RELAY)
    config = folder / 'config.toml'
    repo = folder / name
    cli = [str(boxes.BINARY), '--config', str(config), 'sandbox']
    model, proxy_table = boxes.proxy_fixture(folder)
    tag = None
    try:
        config.write_text(owned_worker.tmux_table(tmux_socket) + proxy_table + f'''
[sandboxes]
runtime = "{runtime}"
image = "{prefix}sandbox"
registry = ""
prefix = "{prefix}"
memory = "1g"

[hosts.lab]
ssh = "admin"
ssh_config = "{vm.config}"
runtime = "podman"

[plugins.relay]
command = ["{sys.executable}", "{folder / 'relay.py'}"]
listen = "{relay_socket}"
''')
        quiet = git_env.clean({'GIT_CONFIG_NOSYSTEM': '1', 'GIT_CONFIG_GLOBAL': '/dev/null',
                               'PATH': os.environ['PATH'], 'LANG': 'C.UTF-8'})
        run(['git', 'init', '-q', '-b', 'main', str(repo)], env=quiet)
        run(['git', '-C', str(repo), '-c', 'user.name=o', '-c', 'user.email=o@x', 'commit', '-q',
             '--allow-empty', '-m', 'init'], env=quiet)
        run([*cli, 'image', 'build', '--local'], env=env, timeout=900)
        tag = json.loads((folder / 'state/vendetta/sandboxes/image.json').read_text())['tag']
        run(['tmux', '-S', str(tmux_socket), '-f', '/dev/null', 'new-session', '-d', '-s', 'home', 'sleep 3600'],
            env=env)
        with owned_worker.worker(boxes.BINARY, tmux_socket, config, env, folder.parent / 'sandbox-worker.log'):
            control = boxes.Owner(relay_socket)
            # The VM's first container of the image maps the image's files first: no timeout.
            started = time.monotonic()
            run([*cli, 'project', 'add', '--existing', str(repo), '--host', 'lab'], env=env, timeout=1200)
            print(f'PASS project add --host makes the sandbox on the VM in one run '
                  f'({time.monotonic() - started:.0f} s, its first container included)')

            def listed():
                return next((m for m in control.call('list_sandboxes')['sandboxes'] if m['name'] == name), {})
            waiting.wait(lambda: listed().get('state') == 'running',
                         lambda: f'the VM\'s sandbox did not link: {listed()}', timeout=90)
            used = set()

            def ask(text):
                """Asks the newest agent: one started before the VM went keeps its last state a while."""
                agent = waiting.wait(lambda: next((a for a in boxes.sandbox_agents(control)
                                                   if a['state'] == 'idle' and a['process_key'] not in used), None),
                                     'the VM\'s sandbox agent did not idle', timeout=180)
                used.add(agent['process_key'])
                cursor = control.call('read_agent_messages', {'id': agent['id']})['cursor']
                control.call('send_message', {'id': agent['id'], 'text': text})
                waiting.wait(lambda: any('SYNTHETIC REPLY' in m.get('text', '') for m in control.call(
                    'read_agent_messages', {'id': agent['id'], 'cursor': cursor})['messages']),
                    'the VM\'s sandbox agent did not reply', timeout=120)

            control.call('create_agent', {'project': name, 'provider': 'claude', 'cwd': str(repo)}, timeout=240)
            ask('hello vm')
            assert 'auth-prefix Bearer sk-ant-' in (folder / 'model.log').read_text()
            print('PASS an agent in the VM\'s sandbox answers through the Claude proxy, carried by the link')

            reboot()
            waiting.wait(lambda: listed().get('state') == 'running',
                         lambda: f'the sandbox was not back after a reboot: {listed()}', timeout=120)
            print('PASS the VM reboots and its sandbox comes back by itself')

            vm.power_cut()
            waiting.wait(lambda: listed().get('state') not in (None, 'running'),
                         lambda: f'the sandbox did not read unreachable: {listed()}', timeout=120)
            status = run([*cli, 'status', name], env=env, check=False).stdout
            assert 'The host admin cannot be reached over SSH' in status and 'image unknown' in status, status
            vm.start()
            waiting.wait(vm.up, 'the VM did not boot again', timeout=BOOT_S, every=2)
            waiting.wait(lambda: listed().get('state') == 'running',
                         lambda: f'the sandbox did not link once the VM was back: {listed()}', timeout=120)
            control.call('create_agent', {'project': name, 'provider': 'claude', 'cwd': str(repo)}, timeout=240)
            ask('back again')
            print('PASS the VM gone is named unreachable, and its sandbox works once it is back')

            run([*cli, 'remove', name, '--purge', '--force'], env=env, timeout=300)
            assert vm.ssh(f'podman container inspect {container}', user='admin', check=False).returncode != 0
            volumes = vm.ssh('podman volume ls --format "{{.Name}}"', user='admin').stdout.split()
            assert not [volume for volume in volumes if volume.startswith(prefix)], volumes
            print('PASS remove --purge empties the VM')
    finally:
        model.kill()
        run(['tmux', '-S', str(tmux_socket), 'kill-server'], check=False)
        if tag:
            run([runtime, 'image', 'rm', '--force', tag], check=False)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--keep', action='store_true')
    parser.add_argument('--no-shim', action='store_true')
    parser.add_argument('--runtime', choices=['docker', 'podman'], default='podman')
    how = parser.add_mutually_exclusive_group()
    how.add_argument('--source', action='store_true', help='build main from nothing in the VM')
    how.add_argument('--archives', type=Path, help="install a build.yml artifact's folder")
    how.add_argument('--release', help='install GitHub release TAG, and stop there')
    options = parser.parse_args()
    sys.stdout.reconfigure(line_buffering=True)
    if not os.access('/dev/kvm', os.R_OK | os.W_OK) or not shutil.which('qemu-system-x86_64') \
            or not shutil.which('xorriso'):
        print('SKIP needs /dev/kvm, qemu-system-x86_64, and xorriso')
        return
    for name in ('vendetta', *PLUGINS):
        assert (build.BIN / name).is_file(), f'Build the test binaries first: {build.BUILD}'
    claude = shutil.which('claude')
    if not options.release:
        assert claude, 'Claude Code must be installed here: its binary is copied into the VM'
        assert boxes.BINARY.is_file() and boxes.BINARY.with_name('vendetta-provision-ssh').is_file(), \
            f'Build the test binaries first, then python3 tests/fixtures/sandbox_build.py: {boxes.BINARY}'
        assert shutil.which(options.runtime), f'{options.runtime} builds the sandbox image here'
    libc = tuple(map(int, re.findall(r'\d+', os.confstr('CS_GNU_LIBC_VERSION') or '')))
    assert options.source or options.archives or options.release or libc <= VM_GLIBC, \
        f'What this host builds needs glibc {libc}, newer than the VM\'s {VM_GLIBC}: give --archives or --source'
    # The commit tested, read at the start: what changes while the VM boots is not in it.
    # This checkout's HEAD when clean, else main.
    clean = not run(['git', '-C', str(ROOT), 'status', '--porcelain']).stdout.strip()
    commit = run(['git', '-C', str(ROOT), 'rev-parse', 'HEAD' if clean else 'main']).stdout.strip()
    print(f'testing {commit[:12]}')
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
        port = free_port()
        (scratch / 'c/config/vendetta/coordinator.toml').write_text(f'''[coordinator]
listen = "127.0.0.1:{port}"
''')
        # The computer that lends the fleet its login and serves its git.
        lends = f'''
[plugins.shared-logins]
credentials = "{login}"
claude = "{no_refresh}"
upstream = "{stand_in.server.base_url}"

[plugins.git-proxy.hosts."{forge.HOST}"]
username = "owner"
token = {{ command = ["{token_command}"] }}
upstream = "http://127.0.0.1:{git_host.server_address[1]}"
'''
        coordinator_log = scratch / 'coordinator.log'
        with open(coordinator_log, 'ab') as log:
            coordinator = subprocess.Popen([str(BINARY), 'coordinator', 'run'], env=owned_worker.guarded(coordinator_env),
                                           stdout=log, stderr=log)

        def stop_coordinator():
            coordinator.terminate()
            coordinator.wait(timeout=30)
        stack.callback(stop_coordinator)
        waiting.wait(lambda: 'Coordinator running' in coordinator_log.read_text(errors='replace'),
                     lambda: 'the coordinator did not start:\n' + coordinator_log.read_text(errors='replace'))

        holder_env = {**environment('h'), 'HOME': coordinator_env['HOME']}
        lender, _ = stack.enter_context(owned_worker.holder(
            BINARY, scratch / 'h', coordinator_env, f'http://127.0.0.1:{port}', lends, holder_env))

        def lent():
            proxies = lender.call('coordinator_status').get('proxies') or {}
            return proxies.get('claude') and proxies.get('git')
        # Nothing is granted until a TTL after the coordinator starts.
        waiting.wait(lent, lambda: 'the holder was not granted the fleet\'s logins and git'
                     + owned_worker.logs(coordinator_log, scratch / 'h/worker.log'), 150)

        # An MCP server on the coordinator's host, in its library: the gateway is its own.
        stand_port_file = scratch / 'cstand-port'
        stand = subprocess.Popen([sys.executable, str(STAND_IN_MCP), 'http', str(stand_port_file), '-'],
                                 env=coordinator_env)
        stack.callback(stand.terminate)
        waiting.wait(stand_port_file.exists, lambda: 'the stand-in MCP server did not start')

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
        # The coordinator's library takes it through a joined worker, the owner's CLI there, once linked.
        waiting.wait(lambda: arch_control.call('coordinator_status')['state'] == 'linked',
                     'worker arch linked to the coordinator', 60)
        arch_cli('mcp', 'add', 'cstand', f'http://127.0.0.1:{stand_port_file.read_text()}/mcp')
        print('PASS an owned coordinator with the Claude, git, and tools proxies; worker arch joined')

        # What it installs: this commit's archives, served as a release's are.
        release, exports = options.release, TERMINAL
        if not options.source and not release:
            started = time.monotonic()
            archives = options.archives or pack(scratch / 'pack')
            files = http.server.ThreadingHTTPServer(
                ('127.0.0.1', 0), functools.partial(Files, directory=str(archives.resolve())))
            threading.Thread(target=files.serve_forever, daemon=True).start()
            stack.callback(files.shutdown)
            release = 'v0.0.0-fleet-vm'
            exports += f' VENDETTA_RELEASE_URL=http://10.0.2.2:{files.server_address[1]}'
            print(f'PASS the archives are ready in {time.monotonic() - started:.0f} s')

        # The fresh host.
        vm_root = scratch / 'vm'
        vm_root.mkdir(mode=0o700)
        started = time.monotonic()
        vm = Vm(vm_root, builds=options.source)
        print(f'PASS the VM booted and provisioned in {time.monotonic() - started:.0f} s')
        vm.ssh('mkdir -p ~/.local/bin')
        if release:
            vm.copy(ROOT / 'integrations/get.sh', 'get.sh')
            vm.ssh('mkdir -p ~/vendetta')
        else:
            # The toolchain alone outlives the VM; the build starts from nothing.
            vm.ssh('mkdir -p /cache/owner/cargo /cache/owner/rustup && rm -rf /cache/owner/cargo/registry '
                   '/cache/owner/target && ln -sfn /cache/owner/cargo ~/.cargo && ln -sfn /cache/owner/rustup ~/.rustup')
            vm.ssh('test -x ~/.cargo/bin/cargo || (curl -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal)',
                   timeout=900)
            # What install.sh asks for to build vendetta-web, which --all holds. Bun's installer needs unzip.
            kit = (ROOT / 'crates/kit/Cargo.toml').read_text()
            wants = re.search(r'^wasm-bindgen = \{ version = "=([^"]+)"', kit, re.M)[1]
            vm.ssh(f'{PATH}; set -e; rustup target add wasm32-unknown-unknown; '
                   f'cargo install wasm-bindgen-cli --version {wants} --locked; '
                   'test -x ~/.cargo/bin/bun || curl -fsSL https://bun.sh/install | BUN_INSTALL=~/.cargo bash',
                   timeout=900)
            vm.ssh('sync')
            # main, as a clone. A bundle takes refs: one of this run's own names the commit while it is made.
            bundle = scratch / 'main.bundle'
            ref = f'refs/fleet-vm/{os.getpid()}'
            run(['git', '-C', str(ROOT), 'update-ref', ref, commit])
            try:
                run(['git', '-C', str(ROOT), 'bundle', 'create', str(bundle), ref], timeout=300)
            finally:
                run(['git', '-C', str(ROOT), 'update-ref', '-d', ref])
            vm.copy(bundle, '/tmp/vendetta.bundle')
            vm.ssh(f'git init -q ~/vendetta && git -C ~/vendetta fetch -q /tmp/vendetta.bundle {ref} '
                   '&& git -C ~/vendetta checkout -q -B main FETCH_HEAD')
        if not options.no_shim:
            vm.ssh('sudo sh -s', user='admin', input=SHIM)
        path = PATH
        (vm_root / 'path').write_text(path)
        installer, script = install(vm, scratch, release, exports)
        if options.release:
            uninstall(vm, installer, script, release, exports)
            failed = False
            return

        # Claude Code's binary alone: never a login.
        vm.copy(Path(claude).resolve(), '.local/bin/claude')
        vm.ssh('chmod 755 ~/.local/bin/claude && ~/.local/bin/claude --version')
        # Everything, for the fleet: any error fails.
        started = time.monotonic()
        installed = vm.ssh(f'{path}; {exports}; cd ~/vendetta && {installer} --all', timeout=BUILD_S, check=False)
        (scratch / 'install-all.log').write_text(installed.stdout + installed.stderr)
        assert installed.returncode == 0, f'install.sh --all failed:\n{installed.stdout[-3000:]}\n{installed.stderr[-5000:]}'
        noted = [line for line in (installed.stdout + installed.stderr).splitlines()
                 if any(word in line.lower() for word in ('error', 'failed', 'warning:', 'skipped'))]
        print(f'PASS install.sh --all in {time.monotonic() - started:.0f} s; its notes:\n  ' + '\n  '.join(noted))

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

        def rebooted():
            vm.reboot()
            waiting.wait(lambda: 'Notification worker running' in vt('notify status', check=False).stdout,
                         lambda: 'the worker did not come back after a reboot:\n' + vm.ssh(
                             'journalctl --user -u vendetta-notify -n 60 --no-pager', check=False).stdout, timeout=120)
        rebooted()
        print('PASS the worker runs as its unit and again after a reboot')

        # A sandbox on the VM, `admin` its remote; `admin`'s user manager has dbus since the reboot.
        remote_sandbox(vm, scratch / 'sandbox', runtime / 's', base, options.runtime, rebooted)
        waiting.wait(lambda: 'Notification worker running' in vt('notify status', check=False).stdout,
                     'the worker did not come back with the VM', timeout=120)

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
        through_proxy = f'''set -e
eval "$(tr '\\0' '\\n' < /proc/{pid}/environ | grep -E '^(GIT_CONFIG_[A-Z_0-9]+|HOME|PATH)=' | sed 's/^/export /; s/=/="/; s/$/"/')"
rm -rf /tmp/app && git clone -q https://{forge.HOST}/owner/app.git /tmp/app
git -C /tmp/app -c user.name=o -c user.email=o@x commit -q --allow-empty -m from-vm
git -C /tmp/app push -q origin main
'''
        pushed = vm.ssh(through_proxy, check=False, timeout=120)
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
# MCP tools in every request, as the stand-in model needs them: no tool search to defer them.
settings.setdefault('env', {})['ENABLE_TOOL_SEARCH'] = 'false'
path.write_text(json.dumps(settings))
# Claude asks once whether auto mode should be the default instead: answered no.
state = pathlib.Path.home() / '.claude.json'
config = json.loads(state.read_text())
config['hasSeenAutoDefaultNudge'] = True
state.write_text(json.dumps(config))
EOF''')
        # The owner's own agents get all of the library, so the gateway reaches the VM's host
        # folder with no share; Claude reads it when it starts, so the agent created next has it.
        waiting.wait(lambda: vm.ssh('grep -q \'"vendetta"\' ~/.local/state/vendetta/tools/host/vendetta-tools/shared/.mcp.json',
                                    check=False).returncode == 0,
                     lambda: 'the gateway never reached vm\'s host folder', timeout=120)
        done = vt('agent create --provider claude --cwd ~/projects/demo --prompt VM-PING-tools', check=False,
                  timeout=180)
        assert done.returncode == 0, f'agent create (tools) failed:\n{done.stdout}\n{done.stderr}'
        tools_agent = key_of(json.loads(done.stdout))
        answered(tools_agent, 'VM-PONG-tools')
        vt(f'agent send {shlex.quote(tools_agent)} USE-TOOL')
        answered(tools_agent, f'TOOL-SAW STAND-RESULT-web_tool-{MARK}')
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
        vm.ssh('test -f ~/.claude/skills/vendetta/.claude-plugin/plugin.json')
        done = vt('agent create --provider claude --cwd ~/projects/demo --prompt VM-PING-reinstalled', check=False,
                  timeout=180)
        assert done.returncode == 0, f'agent create after reinstall failed:\n{done.stdout}\n{done.stderr}'
        answered(key_of(json.loads(done.stdout)), 'VM-PONG-reinstalled')
        print('PASS the Mod removed with rm -rf ~/.claude/skills/vendetta, reinstalled, and a new agent answers')

        uninstall(vm, installer, script, release, exports)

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
            else:
                # A failed run keeps its logs alone (the VM's serial.log too): its disk and the
                # homes are ~10 GB a run.
                for folder, folders, files in os.walk(scratch, topdown=False):
                    for name in files:
                        path = Path(folder, name)
                        if path.suffix != '.log' or path.is_symlink():
                            with contextlib.suppress(OSError):
                                path.unlink()
                    for name in folders:
                        path = Path(folder, name)
                        with contextlib.suppress(OSError):
                            path.unlink() if path.is_symlink() else path.rmdir()
                print(f'kept the logs in {scratch}', file=sys.stderr)


if __name__ == '__main__':
    main()
