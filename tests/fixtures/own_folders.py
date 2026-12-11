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

Processes are sampled from /proc; without it (macOS) from `ps` (procs.py).
"""

import os
import shutil
import signal
import subprocess
import sys
import tempfile
import uuid
from pathlib import Path

import procs

FOLDERS = ('XDG_STATE_HOME', 'XDG_CONFIG_HOME', 'XDG_DATA_HOME')
MARK = 'VENDETTA_OWN_FOLDERS'
# Where the core names files after a worker's state folder: `HASH.sock`, `HASH-tmux.sock`...
WATCHED = ('control', 'harnesses', 'terminals')
# The longest XDG_STATE_HOME whose native bridges' sockets fit a Unix socket path: 107 bytes,
# less `/vendetta/interactive/` and the longest socket name (native.rs `LONGEST_SOCKET_NAME`).
MAX_STATE = 107 - len('/vendetta/interactive/') - 50
SAMPLE_SECONDS = float(os.environ.get('VENDETTA_TEST_OWN_FOLDERS_MS', '300')) / 1000


def default_runtime(env):
    """The runtime folder of a process with no XDG_RUNTIME_DIR, as the core picks it
    (crates/protocol/src/state.rs): on macOS the state root."""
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
    root, env = (None, dict(os.environ)) if keep else own(real)
    token = uuid.uuid4().hex
    child = subprocess.Popen(command, env={**env, MARK: token})
    for name in ('SIGINT', 'SIGTERM', 'SIGHUP'):
        signal.signal(getattr(signal, name), lambda number, _: child.send_signal(number))
    states, used = set(), set()
    while True:
        sample(token, real, states, used)
        try:
            code = child.wait(timeout=SAMPLE_SECONDS)
            break
        except subprocess.TimeoutExpired:
            pass
    sample(token, real, states, used)
    if root is not None:
        shutil.rmtree(root, ignore_errors=True)
    own_paths = {str(root)} if root is not None else set()
    own_paths |= {state for state in states | used if state != real_state}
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


if __name__ == '__main__':
    sys.exit(main(sys.argv[1:]))
