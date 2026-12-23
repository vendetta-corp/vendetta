#!/usr/bin/env python3
"""tests/fixtures/crate_cache.py RUSTC ARGS...: compiles one of our crates (incremental) for
tests/fixtures/rustc-wrapper, with the checkout at the fixed path, and shares its type checks
between checkouts.

rustc runs with the checkout mounted at VENDETTA_FIXED_ROOT (~/.cache/vendetta/checkout), in a
bwrap mount namespace of its own: every checkout's compiles then read the same paths, so rustc's
incremental caches in a copy of one checkout's target stay valid in another's (tests/worktree).
Only the arguments and working folder move there; the environment keeps the real paths, so what a
crate builds in (CARGO_MANIFEST_DIR, CARGO_BIN_EXE_*) names the real checkout. The dep-info rustc
writes is turned back to the real paths for cargo. VENDETTA_FIXED_ROOT=0, or no bwrap, compiles in
place.

A compile is a function of its arguments (the same in every checkout, at the fixed path), the
compiler, the crates it links (the `--extern`s, and for an executable or proc-macro every library
in its `-L` folders, the crates it links in all, by content: a third-party crate's bytes and
crate hash differ between checkouts when its build script's output folder is built in, and a
copy made against another's would not load here, E0460), the files its dep-info names and the
environment variables it read. Its outputs (`.rmeta`, `.rlib`, an executable, the `.d`) and what
it printed are kept in VENDETTA_CRATE_CACHE_DIR (~/.cache/vendetta/crate-cache) under that key, and
a checkout that asks for the same compile gets reflink copies and the same messages, rustc never
run. rustc's incremental folder is left as it was: a stale one only makes its next compile redo
more. Which files and variables a crate reads is known after it compiled, so a first key
(arguments, compiler, linked crates) names the input lists its compiles had, and each list gives a
full key. Paths of the checkout in what is kept stand for any checkout's; a variable's value
naming the checkout does too in a type check (`--emit=dep-info,metadata`: cargo check, clippy),
whose output never runs, and in nothing else. A compile whose first key another checkout is
compiling waits for it (VENDETTA_CRATE_CACHE_WAIT seconds, 600) and copies its result. Contents
are hashed once per file state (inode, size, times), kept in digests.sqlite.
VENDETTA_CRATE_CACHE=0 turns it off; VENDETTA_CRATE_CACHE_SIZE caps it (100G), and it keeps
VENDETTA_CRATE_CACHE_FREE (50G) free on its disk, the entries least recently used going first. Each compile adds a line to its log.jsonl, with its keys;
a/FIRST_KEY lists what went into a first key, to tell why a crate keys differently in two checkouts."""
import fcntl
import hashlib
import json
import os
import re
import shutil
import sqlite3
import subprocess
import sys
import tempfile
import time
from pathlib import Path

VERSION = b'crate-cache 5\0'
ROOT = '\0ROOT\0'
FIXED = '\0FIXED\0'
FICLONE = 0x40049409
MANIFESTS = 8
# What a link reads from its -L folders (their dep-info names the checkout, and is no input).
LIBRARIES = ('.rlib', '.rmeta', '.so', '.a')


def mapped(arg, real, fixed):
    if arg == real:
        return fixed
    return arg.replace(real + '/', fixed + '/')


def unmapped(path, real, fixed):
    return real + path[len(fixed):] if path == fixed or path.startswith(fixed + '/') else path


def emits(args):
    for i, arg in enumerate(args):
        if arg == '--emit' and i + 1 < len(args):
            return set(args[i + 1].split(','))
        if arg.startswith('--emit='):
            return set(arg[7:].split(','))
    return set()


def out_dir(args):
    for i, arg in enumerate(args):
        if arg == '--out-dir' and i + 1 < len(args):
            return args[i + 1]
        if arg.startswith('--out-dir='):
            return arg[10:]
    return None


class Digests:
    """Files' contents' sha256, kept by path and state (inode, size, modification and change times)."""

    def __init__(self, store):
        self.db = sqlite3.connect(store / 'digests.sqlite', timeout=30, isolation_level=None)
        self.db.execute('PRAGMA journal_mode=WAL')
        self.db.execute('PRAGMA synchronous=OFF')
        self.db.execute('CREATE TABLE IF NOT EXISTS d (path TEXT PRIMARY KEY, state TEXT, digest TEXT)')
        self.new = []

    def __call__(self, path):
        st = os.stat(path)
        state = f'{st.st_ino}:{st.st_size}:{st.st_mtime_ns}:{st.st_ctime_ns}'
        row = self.db.execute('SELECT digest FROM d WHERE path = ? AND state = ?', (path, state)).fetchone()
        if row:
            return row[0]
        with open(path, 'rb') as f:
            value = hashlib.file_digest(f, 'sha256').hexdigest()
        self.new.append((path, state, value))
        return value

    def save(self):
        if self.new:
            try:
                self.db.executemany('INSERT OR REPLACE INTO d VALUES (?, ?, ?)', self.new)
            except sqlite3.Error:
                pass
            self.new = []


def compiler(store, tool, flag='-vV'):
    """A compiler's or linker's identity: its version, kept by its path, size and modification time.
    A rustup proxy's is the compiler it runs here: its toolchain changes with an update, a `+nightly`
    or an override, the proxy file staying as it was."""
    path = shutil.which(tool) or tool
    if os.path.basename(os.path.realpath(path)) == 'rustup':
        sysroot = subprocess.run([path, '--print', 'sysroot'], capture_output=True, text=True, timeout=30,
                                 check=True).stdout.strip()
        path = os.path.join(sysroot, 'bin', os.path.basename(path))
    st = os.stat(path)
    stamp = f'{path}\0{st.st_size}\0{st.st_mtime_ns}\0'
    kept = store / 'c' / hashlib.sha256(stamp.encode()).hexdigest()
    try:
        return kept.read_text()
    except OSError:
        pass
    version = stamp + subprocess.run([path, flag], capture_output=True, text=True, timeout=30, check=True).stdout
    tmp = f'{kept}.{os.getpid()}.tmp'
    Path(tmp).write_text(version)
    os.replace(tmp, kept)
    return version


def links(args):
    """Whether the compile links an executable or a library rustc loads, every crate it uses in it."""
    kinds = {args[i + 1] for i, a in enumerate(args[:-1]) if a == '--crate-type'}
    kinds |= {a[13:] for a in args if a.startswith('--crate-type=')}
    return 'link' in emits(args) and ('--test' in args or bool(kinds & {'bin', 'proc-macro', 'dylib', 'cdylib',
                                                                       'staticlib'}))


def first_key(store, digest, tool, args, real, fixed):
    """Arguments (argument files read), the compiler and linked crates' contents."""
    h = hashlib.sha256(VERSION)
    h.update(compiler(store, tool).encode())
    if links(args):
        h.update(compiler(store, option(args, 'linker') or 'cc', '--version').encode())
    words = []
    for arg in args:
        if arg.startswith('@') and os.path.isfile(arg[1:]):
            words += Path(arg[1:]).read_text().split('\n')
        else:
            words.append(arg)
    extern = False
    hashed = []
    for word in words:
        if extern or word.startswith('--extern='):
            spec = word[9:] if word.startswith('--extern=') else word
            name, _, path = spec.partition('=')
            if path:
                word = f'--extern {name}={digest(unmapped(path, real, fixed))}'
        extern = word == '--extern'
        hashed.append(word)
        h.update(word.encode() + b'\0')
    if links(args):
        for i, word in enumerate(words[:-1]):
            if word == '-L':
                folder = unmapped(words[i + 1].partition('=')[2] or words[i + 1], real, fixed)
                if folder.startswith(real + '/') and os.path.isdir(folder):
                    for name in sorted(os.listdir(folder)):
                        path = os.path.join(folder, name)
                        if name.endswith(LIBRARIES) and os.path.isfile(path):
                            hashed.append(f'{name}={digest(path)}')
                            h.update(f'{hashed[-1]}\0'.encode())
    for name in ('RUSTC_BOOTSTRAP', 'RUSTC_WORKSPACE_WRAPPER'):
        hashed.append(f'{name}={os.environ.get(name)}')
        h.update(f'{name}={os.environ.get(name)}\0'.encode())
    first = h.hexdigest()
    # What went into it, to tell why the same crate keys differently in two checkouts.
    kept = store / 'a' / first
    if not kept.exists():
        tmp = f'{kept}.{os.getpid()}.tmp'
        Path(tmp).write_text('\n'.join(hashed))
        os.replace(tmp, kept)
    return first


def dep_info(text):
    """The files a dep-info names (the rules' targets and prerequisites) and its env-dep lines."""
    targets, files, env = [], [], {}
    for line in text.splitlines():
        if line.startswith('# env-dep:'):
            name, eq, value = line[10:].partition('=')
            env[name] = value.replace('\\n', '\n').replace('\\\\', '\\') if eq else None
            continue
        if not line or line.startswith('#'):
            continue
        parts = re.split(r'(?<!\\): ?', line, maxsplit=1)
        if len(parts) != 2:
            continue
        targets.append(parts[0].replace('\\ ', ' '))
        files += [f.replace('\\ ', ' ') for f in re.split(r'(?<!\\) ', parts[1]) if f]
    return targets, files, env


def full_key(digest, first, inputs, real, check):
    """The first key with the contents of the input list's files and its variables' values now
    (the checkout's path in them any checkout's, in a check); None when a file is gone."""
    h = hashlib.sha256(first.encode())
    for name in inputs['files']:
        path = name if os.path.isabs(name) else os.path.join(real, name)
        try:
            h.update(f'{name}\0{digest(path)}\0'.encode())
        except OSError:
            return None
    for name in inputs['env']:
        value = os.environ.get(name)
        if value is not None and check:
            value = value.replace(real, ROOT)
        h.update(f'{name}\0{value}\0'.encode())
    return h.hexdigest()


def clone(src, dest):
    """dest as a reflink copy of src (a plain one where the filesystem has none), put in place whole."""
    tmp = f'{dest}.{os.getpid()}.tmp'
    with open(src, 'rb') as s, open(tmp, 'wb') as d:
        try:
            fcntl.ioctl(d.fileno(), FICLONE, s.fileno())
        except OSError:
            shutil.copyfileobj(s, d)
    os.chmod(tmp, os.stat(src).st_mode & 0o7777)
    os.replace(tmp, dest)


def log(store, **entry):
    try:
        with open(store / 'log.jsonl', 'a') as f:
            f.write(json.dumps({'t': round(time.time(), 3), **entry}) + '\n')
    except OSError:
        pass


def crate(args):
    return f"{option(args, 'crate-name')}{' (test)' if '--test' in args else ''}"


def restore(store, digest, first, real, fixed, outdir, check):
    """Puts a kept compile's outputs in outdir and prints its messages; its meta, or None."""
    try:
        lists = json.loads((store / 'm' / first).read_text())
    except (OSError, ValueError):
        return None
    for inputs in lists:
        key = full_key(digest, first, inputs, real, check)
        entry = store / 'e' / key if key else None
        if not entry or not (entry / 'meta.json').exists():
            continue
        meta = json.loads((entry / 'meta.json').read_text())
        try:
            for i, name in enumerate(meta['outputs']):
                dest = os.path.join(outdir, name)
                if name.endswith('.d'):
                    text = (entry / str(i)).read_text().replace(ROOT, real)
                    tmp = f'{dest}.{os.getpid()}.tmp'
                    Path(tmp).write_text(text)
                    os.replace(tmp, dest)
                else:
                    clone(entry / str(i), dest)
        except OSError:
            continue
        os.utime(entry / 'meta.json')
        sys.stderr.buffer.write(meta['stderr'].replace(FIXED, fixed).replace(ROOT, real).encode(
            errors='surrogateescape'))
        sys.stderr.buffer.flush()
        return meta
    return None


def option(args, name):
    """The value of rustc's `-C name=VALUE` or `--name VALUE`."""
    for i, arg in enumerate(args[:-1]):
        nxt = args[i + 1]
        if arg == '-C' and nxt.startswith(name + '='):
            return nxt[len(name) + 1:]
        if arg == '-C' + name or arg == f'--{name}':
            return nxt.removeprefix(name + '=') if arg.startswith('-C') else nxt
        if arg.startswith(f'-C{name}='):
            return arg[len(name) + 3:]
    return None


def edited(files, since):
    """Whether one of the files changed since then, or is gone."""
    try:
        return any(os.stat(f).st_ctime > since for f in files)
    except OSError:
        return True


def keep(store, digest, first, args, real, outdir, stderr, began, seconds, check):
    """Keeps a compile's outputs under its key and the input list under its first key. One whose
    sources changed while it ran is not kept: it may have read them as they were before."""
    name = f"{option(args, 'crate-name')}{option(args, 'extra-filename') or ''}.d"
    targets, files, env = dep_info(Path(outdir, name).read_text())
    outputs = sorted({os.path.basename(t) for t in targets if os.path.dirname(t) == outdir})
    if not outputs or any(not os.path.isfile(os.path.join(outdir, n)) for n in outputs):
        return None
    rel = sorted({os.path.relpath(f, real) if f.startswith(real + '/') else f for f in files
                  if not (os.path.dirname(f) == outdir and os.path.basename(f) in outputs)})
    inputs = {'files': rel, 'env': sorted(env)}
    key = full_key(digest, first, inputs, real, check)
    # Looked at once they are hashed: an edit between the two would be in the key alone.
    if not key or edited([os.path.join(real, f) for f in rel], began):
        return None
    entry = store / 'e' / key
    if not entry.exists():
        tmp = Path(tempfile.mkdtemp(dir=store / 'tmp'))
        for i, name in enumerate(outputs):
            src = os.path.join(outdir, name)
            if name.endswith('.d'):
                (tmp / str(i)).write_text(Path(src).read_text().replace(real, ROOT))
            else:
                clone(src, tmp / str(i))
        meta = {'outputs': outputs, 'stderr': stderr, 'seconds': round(seconds, 3)}
        (tmp / 'meta.json').write_text(json.dumps(meta))
        try:
            os.rename(tmp, entry)
        except OSError:
            shutil.rmtree(tmp, ignore_errors=True)
    manifest = store / 'm' / first
    with open(store / 'm' / f'{first}.lock', 'w') as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        try:
            lists = json.loads(manifest.read_text())
        except (OSError, ValueError):
            lists = []
        lists = [inputs] + [x for x in lists if x != inputs][:MANIFESTS - 1]
        tmp = f'{manifest}.{os.getpid()}.tmp'
        Path(tmp).write_text(json.dumps(lists))
        os.replace(tmp, manifest)
    return key


def prune(store):
    """Drops the least recently used entries past VENDETTA_CRATE_CACHE_SIZE, and while the disk has
    less than VENDETTA_CRATE_CACHE_FREE free, at most every ten minutes."""
    mark = store / 'pruned'
    try:
        if time.time() - mark.stat().st_mtime < 600:
            return
    except OSError:
        pass
    with open(store / 'prune.lock', 'w') as lock:
        try:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except OSError:
            return
        mark.touch()
        cap = size(os.environ.get('VENDETTA_CRATE_CACHE_SIZE', '100G'))
        keep = size(os.environ.get('VENDETTA_CRATE_CACHE_FREE', '50G'))
        entries = []
        for entry in (store / 'e').iterdir():
            try:
                used = entry.joinpath('meta.json').stat().st_mtime
                total = sum(f.stat().st_blocks * 512 for f in entry.iterdir())
            except OSError:
                continue
            entries.append((used, total, entry))
        total = sum(e[1] for e in entries)
        for _, bytes_, entry in sorted(entries):
            # An entry's blocks are often shared with a checkout's target (reflinks): dropping it
            # frees less than it counts, so the disk is measured again each time.
            if total <= cap and shutil.disk_usage(store).free >= keep:
                break
            shutil.rmtree(entry, ignore_errors=True)
            total -= bytes_
        for tmp in (store / 'tmp').iterdir():
            if time.time() - tmp.stat().st_mtime > 3600:
                shutil.rmtree(tmp, ignore_errors=True)
        for old in [*(store / 'locks').iterdir(), *(store / 'a').iterdir()]:
            if time.time() - old.stat().st_mtime > 86400:
                old.unlink(missing_ok=True)


def wait(path):
    """The compile's lock, taken once no other checkout's compile holds it (VENDETTA_CRATE_CACHE_WAIT
    seconds at most: None past that), and the seconds it waited (None when nothing held it)."""
    lock = open(path, 'w')
    start = time.monotonic()
    limit = float(os.environ.get('VENDETTA_CRATE_CACHE_WAIT', '600'))
    held = None
    while True:
        try:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
            return lock, held and time.monotonic() - start
        except BlockingIOError:
            held = True
            if time.monotonic() - start > limit:
                lock.close()
                return None, time.monotonic() - start
            time.sleep(0.1)


def size(text):
    units = {'K': 1 << 10, 'M': 1 << 20, 'G': 1 << 30, 'T': 1 << 40}
    text = text.strip().upper()
    return int(float(text[:-1]) * units[text[-1]]) if text[-1:] in units else int(text)


def turn_back(outdir, real, fixed):
    """Cargo reads the dep-info into its fingerprints: there the files are at their real paths."""
    pattern = re.compile(re.escape(fixed) + r'(?=[/:]|$)', re.M)
    for name in os.listdir(outdir):
        if name.endswith('.d'):
            path = os.path.join(outdir, name)
            try:
                text = Path(path).read_text()
            except (OSError, UnicodeDecodeError):
                continue
            if fixed in text:
                Path(path).write_text(pattern.sub(real, text))


def main(argv):
    fixed = os.environ.get('VENDETTA_FIXED_ROOT') or os.path.join(
        os.environ.get('XDG_CACHE_HOME') or os.path.expanduser('~/.cache'), 'vendetta/checkout')
    real = os.getcwd()
    if (fixed == '0' or not os.access(os.path.join(real, 'tests/fixtures/rustc-wrapper'), os.X_OK)
            or not os.path.isfile(os.path.join(real, 'Cargo.lock')) or not shutil.which('bwrap')):
        os.execvp(argv[0], argv)
    os.makedirs(fixed, exist_ok=True)
    args, moved = [], []
    for arg in argv[1:]:
        arg = mapped(arg, real, fixed)
        # Arguments in a file (cargo's fallback for a long command line).
        if arg.startswith('@') and os.path.isfile(arg[1:]):
            fd, name = tempfile.mkstemp()
            with os.fdopen(fd, 'w') as f:
                f.write(Path(arg[1:]).read_text().replace(real + '/', fixed + '/'))
            moved.append(name)
            arg = '@' + name
        args.append(arg)
    outdir = out_dir(args)
    outdir = unmapped(outdir, real, fixed) if outdir else None
    command = ['bwrap', '--dev-bind', '/', '/', '--bind', real, fixed, '--chdir', fixed, '--die-with-parent',
               '--', argv[0], *args]
    store = lock = None
    check = emits(args) == {'dep-info', 'metadata'}
    waited = None
    if os.environ.get('VENDETTA_CRATE_CACHE', '1') != '0' and outdir and 'dep-info' in emits(args):
        store = Path(os.environ.get('VENDETTA_CRATE_CACHE_DIR') or os.path.join(
            os.environ.get('XDG_CACHE_HOME') or os.path.expanduser('~/.cache'), 'vendetta/crate-cache'))
        try:
            for sub in ('a', 'c', 'e', 'm', 'tmp', 'locks'):
                (store / sub).mkdir(parents=True, exist_ok=True)
            start = time.monotonic()
            digest = Digests(store)
            first = first_key(store, digest, argv[0], args, real, fixed)
            meta = restore(store, digest, first, real, fixed, outdir, check)
            if not meta:
                lock, waited = wait(store / 'locks' / first)
                if waited is not None:
                    meta = restore(store, digest, first, real, fixed, outdir, check)
            digest.save()
        except (OSError, ValueError, subprocess.SubprocessError, sqlite3.Error) as error:
            log(store, crate=crate(args), error=f'{type(error).__name__}: {error}', cwd=real)
            store = None
        else:
            if meta:
                for name in moved:
                    os.unlink(name)
                log(store, crate=crate(args), hit=True, seconds=round(time.monotonic() - start, 3),
                    waited=round(waited or 0, 3), saved=meta['seconds'], check=check, first=first, cwd=real)
                return 0
    start, began = time.monotonic(), time.time()
    if store is None:
        code = subprocess.run(command, close_fds=False).returncode
        captured = ''
    else:
        # close_fds=False: rustc takes its share of jobs from cargo's jobserver, whose descriptors it inherits.
        child = subprocess.Popen(command, stderr=subprocess.PIPE, close_fds=False)
        chunks = []
        for line in child.stderr:
            sys.stderr.buffer.write(line)
            sys.stderr.buffer.flush()
            chunks.append(line)
        code = child.wait()
        captured = b''.join(chunks).decode(errors='surrogateescape')
    seconds = time.monotonic() - start
    for name in moved:
        os.unlink(name)
    if outdir and os.path.isdir(outdir):
        turn_back(outdir, real, fixed)
    if store is not None and code == 0:
        try:
            text = captured.replace(fixed, FIXED).replace(real, ROOT)
            key = keep(store, digest, first, args, real, outdir, text, began, seconds, check)
            digest.save()
            log(store, crate=crate(args), hit=False, seconds=round(seconds, 3), waited=round(waited or 0, 3),
                kept=bool(key), check=check, first=first, key=key, cwd=real)
        except (OSError, ValueError, UnicodeError, sqlite3.Error) as error:
            log(store, crate=crate(args), error=f'{type(error).__name__}: {error}', cwd=real)
    if lock:
        lock.close()
    if store is not None and code == 0:
        try:
            prune(store)
        except OSError:
            pass
    return code


if __name__ == '__main__':
    sys.exit(main(sys.argv[1:]))
