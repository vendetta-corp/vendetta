"""Runs an integration check with folders of its own: tests/slot --integration wraps each check.

    python3 tests/fixtures/own_folders.py [--real] CMD...

The check gets its own XDG_STATE_HOME, XDG_CONFIG_HOME, XDG_DATA_HOME and XDG_RUNTIME_DIR
under a fresh temporary folder, so no worker, socket, or lock it starts lands among the
user's. Its runtime folder links every entry of the real one but Vendetta's own (`vendetta`,
`vendetta-slots`), so the desktop (Wayland, Hyprland, PipeWire, the session bus) is reached
as before. `--real` keeps the real folders: rootless Podman's run root is the real runtime
folder, its config and images under the real XDG_CONFIG_HOME and XDG_DATA_HOME, and it
refuses another.

Either way, the check fails when it leaves a socket or lock in the real runtime folder's
vendetta/{control,harnesses,terminals}: one named, as the core names them, after the state folder
of a process the check started. While it runs, the processes carrying its mark
(`VENDETTA_OWN_FOLDERS`) are sampled for the state folder they use; files of other checks
and workers beside it are none of its. It also fails when the state folder of a `vendetta`
process of its is too long for the native bridges' sockets under it (`crates/harness/src/native.rs`
`check_directory`): keep a check's temporary root short, `/tmp/vt-NAME-…`. A person's worker
(`…/vendetta/people/NAME/state`, crates/people/src/people/person.rs) is exempt: its agents run only in
containers, so it runs no native bridge.

It fails, too, when it adds to the user's global git config (`GIT_CONFIG_GLOBAL`, else
`~/.gitconfig` and `$XDG_CONFIG_HOME/git/config`) a line naming its own folders, a state
folder of its processes, or a providers' `gitconfig` other than the real worker's: git config
is per `HOME`, which checks share with the user.

Before the check starts, each harness plugin binary in the build folder is asked where it keeps
its tools (`vendetta-harness-NAME tools-home`): one that does not answer a folder under the check's
`VENDETTA_TEST_HARNESS_HOME` (a build from before the hook) is refused, so no worker started on it
registers in the user's files (tests/own_folders_stale.py).

Processes are sampled from /proc; without it (macOS) from `ps` (procs.py), which
shows no environment of macOS's own programs.
"""

import os
import shutil
import subprocess
import sys
import tempfile
import uuid
from pathlib import Path

import procs
import real_harness
import relay

FOLDERS = ('XDG_STATE_HOME', 'XDG_CONFIG_HOME', 'XDG_DATA_HOME')
MARK = 'VENDETTA_OWN_FOLDERS'
# Where the core names files after a worker's state folder: `HASH.sock`, `HASH-tmux.sock`...
WATCHED = ('control', 'harnesses', 'terminals')
# The longest XDG_STATE_HOME whose native bridges' sockets fit a Unix socket path, less
# `/vendetta/interactive/` and the longest socket name (native.rs `MAX_SOCKET_PATH` and
# `LONGEST_SOCKET_NAME`).
MAX_STATE = (103 - 44 if sys.platform == 'darwin' else 107 - 50) - len('/vendetta/interactive/')
SAMPLE_SECONDS = float(os.environ.get('VENDETTA_TEST_OWN_FOLDERS_MS', '300')) / 1000


def default_runtime(env):
    """The runtime folder of a process with no XDG_RUNTIME_DIR, as the core picks it
    (crates/protocol-rt/src/state.rs): on macOS the state root."""
    if sys.platform == 'darwin':
        return env.get('XDG_STATE_HOME') or os.path.join(env.get('HOME', ''), '.local/state')
    return f'/run/user/{os.getuid()}'


def real_runtime():
    return Path(os.environ.get('XDG_RUNTIME_DIR') or default_runtime(os.environ))


def state_hash(state_home):
    """The name the core gives files of the worker whose XDG_STATE_HOME is `state_home`."""
    value = 0xcbf29ce484222325
    for byte in os.fsencode(os.path.join(state_home, 'vendetta')):
        value = ((value ^ byte) * 0x100000001b3) & 0xFFFFFFFFFFFFFFFF
    return f'{value:016x}'


def listing(runtime):
    """Every file under `runtime`/vendetta's watched folders, relative to `runtime`/vendetta."""
    found = set()
    for folder in WATCHED:
        try:
            found.update(f'{folder}/{name}' for name in os.listdir(runtime / 'vendetta' / folder))
        except OSError:
            pass
    return found


def sample(token, real, states, used):
    """Adds the state folder of each marked process that uses the real runtime folder to
    `states`, and of each marked `vendetta` (the core, whose workers run native bridges) to
    `used`."""
    if not procs.PROCFS:
        word = f'{MARK}={token}'
        for _, words in procs.listed(environ=True):
            if word in words[1:]:
                note(procs.environment(words), procs.comm(words) == 'vendetta', real, states, used)
        return
    marker = f'{MARK}={token}'.encode()
    for pid in os.listdir('/proc'):
        if not pid.isdigit():
            continue
        try:
            entries = Path('/proc', pid, 'environ').read_bytes().split(b'\0')
        except OSError:
            continue
        if marker not in entries:
            continue
        env = dict(entry.decode(errors='replace').split('=', 1) for entry in entries if b'=' in entry)
        try:
            core = os.path.basename(os.readlink(f'/proc/{pid}/exe')) == 'vendetta'
        except OSError:
            core = False
        note(env, core, real, states, used)


def note(env, core, real, states, used):
    runtime = env.get('XDG_RUNTIME_DIR') or default_runtime(env)
    state = env.get('XDG_STATE_HOME') or os.path.join(env.get('HOME', ''), '.local/state')
    if core:
        used.add(state)
    if os.path.realpath(runtime) == os.path.realpath(real):
        states.add(state)


def stale_binaries(env, bin_dir):
    """The harness plugin binaries in `bin_dir` that do not keep their tools under the check's
    own `VENDETTA_TEST_HARNESS_HOME`: one built before the hook, or answering another home. Each
    is asked (`vendetta-harness-NAME tools-home`) with the worker's environment, so a stale one
    is found before a worker starts it and registers in the user's files."""
    home = os.path.realpath(env['VENDETTA_TEST_HARNESS_HOME'])
    stale = []
    for binary in sorted(Path(bin_dir).glob('vendetta-harness-*')):
        if not (binary.is_file() and os.access(binary, os.X_OK)) or binary.suffix:
            continue
        try:
            asked = subprocess.run([str(binary), 'tools-home'], env=env, capture_output=True, text=True,
                                   timeout=20, stdin=subprocess.DEVNULL)
            answer = os.path.realpath(asked.stdout.strip()) if asked.returncode == 0 and asked.stdout.strip() else ''
        except (OSError, subprocess.SubprocessError):
            answer = ''
        if answer != home and not answer.startswith(home + os.sep):
            stale.append(binary.name)
    return stale


def binary_folders():
    """Every folder a worker of a check starts harness plugins from: the itest build and the
    sandbox image's (`tests/fixtures/sandbox_build.py`), when built."""
    target = Path(__file__).resolve().parents[2] / 'target'
    folders = [Path(os.environ.get('VENDETTA_TEST_BIN') or target / 'itest')]
    # The image's binaries are Linux's: another host does not run them.
    if sys.platform.startswith('linux'):
        folders.append(Path(os.environ.get('VENDETTA_SANDBOX_BIN') or target / 'sandbox/bin'))
    return [folder for folder in folders if folder.is_dir()]


def refuse_stale_binaries(env, bin_dir):
    stale = stale_binaries(env, bin_dir)
    if stale:
        what = ("the sandbox image's binaries (tests/fixtures/sandbox_build.py)"
                if Path(bin_dir).parent.name == 'sandbox' else 'the itest binaries (tests/fixtures/build.py)')
        raise SystemExit(f'{", ".join(stale)} in {bin_dir} does not keep its tools under '
                         f'VENDETTA_TEST_HARNESS_HOME: rebuild {what}, '
                         'so no worker registers in the user\'s files.')


GUARD = """#!/bin/sh
# No test reaches the real systemd-creds: an unprivileged `encrypt --with-key=tpm2` pops a polkit
# password dialog on the owner's desktop. This answers "no TPM", so local-secrets keeps its key in a file.
printf '%s\\n' "$*" >> "$(dirname "$0")/calls"
exit 1
"""


def guard(env):
    """Puts a `systemd-creds` of this check's own first on `env`'s PATH: it refuses everything, records
    each call in `calls` beside it, and the real one is out of reach of every worker the check starts.
    Returns the folder."""
    folder = Path(tempfile.mkdtemp(prefix='vt-g-', dir='/tmp' if os.path.isdir('/tmp') else None))
    script = folder / 'systemd-creds'
    script.write_text(GUARD)
    script.chmod(0o755)
    env['PATH'] = f'{folder}{os.pathsep}{env.get("PATH", "")}'
    return folder


def own(real):
    """A fresh root with the check's folders, and the environment naming them. The runtime
    folder's path stays short: sockets under it (Hyprland's) must fit in 108 bytes."""
    root = Path(tempfile.mkdtemp(prefix='vt-', dir='/tmp' if os.path.isdir('/tmp') else None))
    env = dict(os.environ)
    for name in FOLDERS:
        folder = root / name.split('_')[1].lower()
        folder.mkdir(mode=0o700)
        env[name] = str(folder)
    runtime = root / 'r'
    runtime.mkdir(mode=0o700)
    if real.is_dir():
        for entry in os.listdir(real):
            if not entry.startswith('vendetta'):
                (runtime / entry).symlink_to(real / entry)
    env['XDG_RUNTIME_DIR'] = str(runtime)
    # Where the harnesses' plugins register skills and servers: a home of its own, never the user's.
    harness_home = root / 'h'
    harness_home.mkdir(mode=0o700)
    env['VENDETTA_TEST_HARNESS_HOME'] = str(harness_home)
    # A message log that sets no room aside on the disk.
    env['VENDETTA_TEST_LOG_ROOM'] = '0'
    # The slot locks stay shared with every other checkout, where tests/slot keeps them.
    env.setdefault('VENDETTA_SLOT_LOCKS', os.path.join(os.environ.get('XDG_RUNTIME_DIR') or '/tmp', 'vendetta-slots'))
    return root, env


def global_git_configs():
    """The files git's `--global` reads and writes, for the real `HOME`."""
    named = os.environ.get('GIT_CONFIG_GLOBAL')
    if named:
        return [Path(named)]
    home = Path(os.environ.get('HOME', '~')).expanduser()
    config = Path(os.environ.get('XDG_CONFIG_HOME') or home / '.config')
    return [home / '.gitconfig', config / 'git/config']


def read_lines(paths):
    lines = {}
    for path in paths:
        try:
            lines[path] = path.read_text(errors='replace').splitlines()
        except OSError:
            lines[path] = []
    return lines


def git_leaks(before, after, own_paths, real_include):
    """Lines `after` adds to a global git config that name one of `own_paths` or a
    providers' gitconfig other than `real_include`."""
    leaks = []
    for path, lines in after.items():
        old = set(before.get(path, []))
        for line in lines:
            if line in old:
                continue
            text = line.strip()
            if any(own and own in text for own in own_paths) or (
                    text.endswith('/providers/gitconfig') and not text.endswith(f'= {real_include}')):
                leaks.append(f'{path}: {text}')
    return leaks


def person_state(state):
    """Whether `state` is a person's worker's, as `vendetta people` lays it out."""
    parts = Path(state).parts
    return len(parts) >= 4 and parts[-4:-2] == ('vendetta', 'people') and parts[-1] == 'state'


def main(argv):
    keep = argv[:1] == ['--real']
    command = argv[1:] if keep else argv
    if not command:
        raise SystemExit(__doc__)
    real = real_runtime()
    before = listing(real)
    configs = global_git_configs()
    git_before = read_lines(configs)
    real_state = os.environ.get('XDG_STATE_HOME') or os.path.join(os.environ.get('HOME', ''), '.local/state')
    real_include = os.path.join(real_state, 'vendetta/providers/gitconfig')
    harness_before = real_harness.snapshot()
    root, env = (None, dict(os.environ)) if keep else own(real)
    guarded = guard(env)
    # `--real` keeps the real runtime, config and data folders (rootless Podman's), not the
    # harnesses' configs: those get a home of the check's own either way.
    home = None
    if keep:
        home = tempfile.mkdtemp(prefix='vt-h-', dir='/tmp' if os.path.isdir('/tmp') else None)
        env['VENDETTA_TEST_HARNESS_HOME'] = home
    def clean():
        for folder in (root, home, guarded):
            if folder is not None:
                shutil.rmtree(folder, ignore_errors=True)

    if command[0] != 'cargo':
        try:
            for folder in binary_folders():
                refuse_stale_binaries(env, folder)
        except SystemExit:
            clean()
            raise
    try:
        token = uuid.uuid4().hex
        child = subprocess.Popen(command, env={**env, MARK: token}, start_new_session=True)
        relay.listen(child)
        states, used = set(), set()
        while True:
            sample(token, real, states, used)
            try:
                code = child.wait(timeout=SAMPLE_SECONDS)
                break
            except subprocess.TimeoutExpired:
                pass
        sample(token, real, states, used)
        clean()
        own_paths = {str(root)} if root is not None else set()
        own_paths |= {state for state in states | used if state != real_state}
        touched = real_harness.changed(harness_before)
        if touched:
            print(f'FAIL {" ".join(command)[:200]} changed {", ".join(touched)}, which no test may touch '
                  '(tests/fixtures/real_harness.py)', file=sys.stderr)
            return code or 1
        leaks = git_leaks(git_before, read_lines(configs), own_paths, real_include)
        if leaks:
            shown = '\n  '.join(leaks[:20])
            print(f'FAIL {" ".join(command)[:200]} changed the user\'s global git config:\n  {shown}', file=sys.stderr)
            return code or 1
        hashes = {state_hash(state) for state in states}
        left = sorted(path for path in listing(real) - before
                      if path.split('/', 1)[1][:16] in hashes and (real / 'vendetta' / path).exists())
        if left:
            shown = '\n  '.join(str(real / 'vendetta' / path) for path in left[:20])
            more = f'\n  ... and {len(left) - 20} more' if len(left) > 20 else ''
            print(f'FAIL {" ".join(command)[:200]} left {len(left)} files in the real runtime folder:\n  {shown}{more}',
                  file=sys.stderr)
            return code or 1
        long = sorted(state for state in used
                      if len(os.fsencode(state)) > MAX_STATE and not person_state(state))
        if long:
            shown = '\n  '.join(f'{state} ({len(os.fsencode(state))} bytes)' for state in long[:20])
            print(f'FAIL {" ".join(command)[:200]} ran workers whose state folder is longer than the {MAX_STATE} '
                  f'bytes native bridges\' sockets allow:\n  {shown}', file=sys.stderr)
            return code or 1
        return code
    except BaseException:
        # An exception or an interrupt ends the check without the report above: name the change anyway.
        touched = real_harness.changed(harness_before)
        if touched:
            print(f'FAIL {" ".join(command)[:200]} was cut short and changed {", ".join(touched)}, '
                  'which no test may touch (tests/fixtures/real_harness.py)', file=sys.stderr)
        raise
    finally:
        clean()


if __name__ == '__main__':
    code = main(sys.argv[1:])
    if -code in relay.SIGNALS:
        relay.end(-code)
    sys.exit(code if code >= 0 else 128 - code)
