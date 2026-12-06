#!/usr/bin/env python3
"""A new person installs Vendetta on a fresh Debian VM, as docs/install.md says, then adds,
removes, and uninstalls: a throwaway VM, end to end.

The VM (fleet_vm's: qemu/KVM, a fresh user `owner`, tmux installed, no Kitty or GTK layer
shell) keeps only the Rust toolchain between runs, on a cache disk of its own
(~/.cache/vendetta-tests/install-vm-cache.qcow2); Vendetta builds from nothing each run.
As `owner`, at a terminal: `bash install.sh`, Enter at the plugin picker, yes to the
worker's service. Then: exactly the defaults installed (tmux detected, Kitty not), the
record, the worker running; `vendetta plugin install` building a group (and what it needs),
`remove` and `uninstall` taking only the group named; a rerun keeping the choice;
`install.sh --uninstall` leaving nothing of Vendetta's but the config and chats, and
`--purge` those too. Skipped without /dev/kvm, qemu, or xorriso.

With --release TAG, the same from GitHub release TAG, as vendetta.sh/install.sh does
(integrations/get.sh, at a terminal), with no Rust in the VM: plugins are downloaded.

Usage: tests/install_vm.py [--keep] [--release TAG]
"""
import argparse
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
import fleet_vm  # noqa: E402
from fixtures import waiting  # noqa: E402

ROOT = Path(__file__).resolve().parents[1]
PATH = 'PATH=$HOME/.local/bin:$HOME/.cargo/bin:/usr/local/bin:/usr/bin:/bin'
# ssh -t passes on this terminal's TERM: the VM's is a plain one, so Kitty is never found.
TERMINAL = 'export TERM=xterm-256color'
CORE = ['vendetta', 'vendetta-harness-codex', 'vendetta-harness-claude', 'vendetta-harness-gemini',
        'vendetta-harness-opencode', 'vendetta-harness-omp', 'vendetta-desktop-alerts', 'vendetta-scopes',
        'vendetta-diff', 'vendetta-apps', 'vendetta-resources', 'vendetta-master-autostart']
DEFAULTS = ['vendetta-app', 'vendetta-telegram', 'vendetta-tui', 'vendetta-dashboard', 'vendetta-speech',
            'vendetta-dictation', 'vendetta-shortcuts', 'vendetta-terminal-tmux']


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--keep', action='store_true')
    parser.add_argument('--release', help='install GitHub release TAG in place of building main')
    options = parser.parse_args()
    sys.stdout.reconfigure(line_buffering=True)
    if not os.access('/dev/kvm', os.R_OK | os.W_OK) or not shutil.which('qemu-system-x86_64') \
            or not shutil.which('xorriso'):
        print('SKIP needs /dev/kvm, qemu-system-x86_64, and xorriso')
        return
    # Its own cache disk: the fleet test's keeps a built target, and may be in use.
    fleet_vm.CACHE = Path.home() / '.cache/vendetta-tests/install-vm-cache.qcow2'
    scratch = Path(tempfile.mkdtemp(prefix='viv', dir='/tmp'))
    # The commit tested, read at the start: what changes while the VM boots is not in it.
    commit = fleet_vm.run(['git', '-C', str(ROOT), 'rev-parse', 'HEAD']).stdout.strip()
    print(f'testing {commit[:12]}')
    vm = None
    failed = True
    try:
        started = time.monotonic()
        vm = fleet_vm.Vm(scratch)
        print(f'PASS the VM booted and provisioned in {time.monotonic() - started:.0f} s')
        if options.release:
            vm.copy(ROOT / 'integrations/get.sh', 'get.sh')
            vm.ssh('mkdir -p ~/vendetta')
        else:
            # The toolchain alone outlives the VM; the build starts from nothing.
            vm.ssh('mkdir -p /cache/owner/cargo /cache/owner/rustup && rm -rf /cache/owner/cargo/registry '
                   '&& ln -sfn /cache/owner/cargo ~/.cargo && ln -sfn /cache/owner/rustup ~/.rustup')
            vm.ssh('test -x ~/.cargo/bin/cargo || (curl -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal)',
                   timeout=900)
            bundle = scratch / 'main.bundle'
            # A bundle takes refs: one of this run's own names the commit while it is made.
            ref = f'refs/install-vm/{os.getpid()}'
            fleet_vm.run(['git', '-C', str(ROOT), 'update-ref', ref, commit])
            try:
                fleet_vm.run(['git', '-C', str(ROOT), 'bundle', 'create', str(bundle), ref], timeout=300)
            finally:
                fleet_vm.run(['git', '-C', str(ROOT), 'update-ref', '-d', ref])
            vm.copy(bundle, '/tmp/vendetta.bundle')
            vm.ssh(f'git init -q ~/vendetta && git -C ~/vendetta fetch -q /tmp/vendetta.bundle {ref} '
                   '&& git -C ~/vendetta checkout -q -B main FETCH_HEAD')
        # What installs, reruns, and removes: the release's kit, or the checkout.
        installer = f'VENDETTA_VERSION={options.release} bash ~/get.sh' if options.release else 'bash install.sh'
        script = 'bash ~/.local/share/vendetta/kit/install.sh' if options.release else 'bash install.sh'
        how = f'release {options.release}' if options.release else 'from nothing'

        def sh(command, check=True, timeout=120, tty=False, input=None):
            return vm.ssh(f'{PATH}; {TERMINAL}; cd ~/vendetta && {command}', check=check, timeout=timeout, tty=tty, input=input)

        def binaries():
            return set(sh('ls ~/.local/bin').stdout.split())

        # At a terminal: Enter keeps the picked plugins, then yes to the worker's service.
        started = time.monotonic()
        installed = sh(installer, tty=True, input='\ny\n', timeout=fleet_vm.BUILD_S, check=False)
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

        # Adding a group builds it from the checkout; one that needs another adds that too.
        added = sh('vendetta plugin install discord --yes', timeout=fleet_vm.BUILD_S, check=False)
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
        back = sh('vendetta plugin install dictation --yes', timeout=fleet_vm.BUILD_S, check=False)
        assert back.returncode == 0, f'plugin install dictation:\n{back.stdout}\n{back.stderr}'
        have = binaries()
        assert {'vendetta-dictation', 'vendetta-shortcuts', 'vendetta-speech'} <= have, have
        sh('vendetta plugin uninstall discord --yes')
        assert 'vendetta-discord' not in binaries()
        print('PASS remove and uninstall take only the group named; reinstalling dictation brings speech back')

        # A rerun keeps the last choice.
        rerun = sh(f'{installer} --yes', timeout=fleet_vm.BUILD_S, check=False)
        assert rerun.returncode == 0, f'rerun:\n{rerun.stdout[-3000:]}\n{rerun.stderr[-3000:]}'
        assert 'Installed Vendetta with: app, telegram, tui, overview, speech, dictation, tmux' in rerun.stdout, \
            rerun.stdout[-2000:]
        assert set(CORE + DEFAULTS) <= binaries()
        print('PASS a rerun of install.sh keeps the last choice')

        removed = sh(f'{script} --uninstall --yes', check=False, timeout=180)
        assert removed.returncode == 0, f'--uninstall:\n{removed.stdout}\n{removed.stderr}'
        left = [name for name in binaries() if name.startswith('vendetta') or name == 'vt']
        assert not left, left
        left = sh('ls -d ~/.config/systemd/user/vendetta-* ~/.claude/skills/vendetta ~/.agents/skills/vendetta* '
                  '~/.local/share/vendetta/web ~/.local/share/vendetta/kit ~/.config/vendetta/install.toml '
                  '2>/dev/null; true').stdout.split()
        assert not left, left
        active = sh('systemctl --user is-active vendetta-notify.service', check=False).stdout.strip()
        assert active != 'active', active
        sh('test -f ~/.config/vendetta/config.toml')
        if options.release:
            # The kit went with the first uninstall: the purge runs from a fresh copy.
            sh(f'{installer} --uninstall --purge --yes', timeout=300)
        else:
            sh('bash install.sh --uninstall --purge --yes', timeout=120)
        sh('! test -e ~/.config/vendetta && ! test -e ~/.local/state/vendetta && ! test -e ~/.local/share/vendetta')
        print('PASS install.sh --uninstall leaves only the config and chats; --purge those too')
        failed = False
    finally:
        if failed and (scratch / 'install.log').exists():
            print('--- install.log\n' + (scratch / 'install.log').read_text(errors='replace')[-6000:], file=sys.stderr)
        if options.keep and vm:
            print(f'kept {scratch}; ssh -F {vm.config} owner; touch {scratch}/done to end')
            waiting.wait(lambda: (scratch / 'done').exists(), '', timeout=4 * 3600, every=2)
        if vm:
            vm.kill()
        if not failed:
            shutil.rmtree(scratch, ignore_errors=True)


if __name__ == '__main__':
    main()
