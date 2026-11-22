#!/usr/bin/env python3
"""Which VendettaTests a change needs, from what each test ran in isim.

isim-tests.py builds the app with profile counters (isim-incremental.py, ISIM_COVERAGE=1) and
each test's log ends with the counters it set (isim-coverage.c). `record` turns those into the
app functions each passing test ran, as line ranges of the source each was built from; `select`
picks the tests that ran a line the change touches.

  isim-impact.py record APP_DIR RESULTS_DIR      after a run: keep what each passing test ran
  isim-impact.py select BASE [HEAD] [-- PATH...] the tests the change from BASE to HEAD (default:
                                                 the working tree) needs, as JSON
  isim-impact.py report COMMIT...                what each commit's own change selects

The records live in the repository's shared git folder (vendetta-isim-impact, or
ISIM_IMPACT_DIR), shared by every worktree and keyed by source content, so a record made on
other code still says which of its lines a test ran: the change is measured against the source
the record was made from as well as against BASE. A test runs when the change touches a
function it ran, or a line of a file it ran outside every function there (declarations, stored
properties); when its own test function changed; and when it has no record. Everything else the
isim tests depend on (the kit, VendettaKit, the project, test helpers, these scripts) runs every
test.
"""
import bisect
import difflib
import hashlib
import json
import os
import re
import subprocess
import sys
import time

HERE = os.path.dirname(os.path.abspath(__file__))
IOS = os.path.dirname(HERE)
ROOT = os.path.dirname(IOS)
BUNDLE = "VendettaTests"
MODULE = "Vendetta"
SOURCES = "ios/App/Sources/"
TESTS = "ios/App/Tests/"
# Records of another scheme count as none.
SCHEME = 3


def git(*args, check=True):
    done = subprocess.run(["git", *args], cwd=ROOT, capture_output=True, text=True, errors="replace")
    if check and done.returncode:
        raise RuntimeError(f"git {' '.join(args)}: {done.stderr.strip()}")
    return done.stdout if done.returncode == 0 else None


def store():
    path = os.environ.get("ISIM_IMPACT_DIR") or os.path.join(
        os.path.abspath(os.path.join(ROOT, git("rev-parse", "--git-common-dir").strip())), "vendetta-isim-impact")
    for sub in ("sources", "functions", "tests"):
        os.makedirs(os.path.join(path, sub), exist_ok=True)
    return path


def digest(text):
    return hashlib.sha256(text.encode()).hexdigest()[:32]


def write(path, value):
    tmp = f"{path}.{os.getpid()}.new"
    with open(tmp, "w") as f:
        json.dump(value, f, separators=(",", ":"))
    os.replace(tmp, path)


def keep_source(db, text):
    sha = digest(text)
    path = os.path.join(db, "sources", sha)
    if not os.path.exists(path):
        with open(path + ".new", "w") as f:
            f.write(text)
        os.replace(path + ".new", path)
    return sha


# -- record --

def line_rows(obj, source):
    """(address, line) of the object's line table rows in its own source file."""
    out = subprocess.run(["llvm-dwarfdump", "--debug-line", obj], capture_output=True, text=True, errors="replace").stdout
    dirs, files, main, rows = {}, {}, set(), []
    name = None
    for line in out.splitlines():
        m = re.match(r'include_directories\[\s*(\d+)\] = "(.*)"', line)
        if m:
            dirs[int(m.group(1))] = m.group(2)
            continue
        m = re.match(r"file_names\[\s*(\d+)\]:", line)
        if m:
            name = [int(m.group(1)), None]
            continue
        m = re.match(r'\s+name: "(.*)"', line)
        if m and name:
            name[1] = m.group(1)
            continue
        m = re.match(r"\s+dir_index: (\d+)", line)
        if m and name:
            files[name[0]] = os.path.join(dirs.get(int(m.group(1)), ""), name[1])
            if os.path.normpath(files[name[0]]) == os.path.normpath(source):
                main.add(name[0])
            name = None
            continue
        m = re.match(r"0x([0-9a-f]+)\s+(\d+)\s+\d+\s+(\d+)\s", line)
        if m and int(m.group(3)) in main and int(m.group(2)) > 0:
            rows.append((int(m.group(1), 16), int(m.group(2))))
    return rows


def object_functions(obj, source):
    """{profile name: [(first line, last line)...] or None} for the functions an object counts,
    and the line runs of all its code. A function's runs take in the code nested in it, whose
    symbols start with its own: its closures (counted as its regions) and an async function's
    partial functions, which hold its code past each suspension."""
    out = subprocess.run(["llvm-nm", "--defined-only", "-n", obj], capture_output=True, text=True, errors="replace").stdout
    text, counted = [], []
    for line in out.splitlines():
        parts = line.split(" ", 2)
        if len(parts) != 3:
            continue
        addr, kind, name = int(parts[0], 16), parts[1], parts[2]
        if kind in "tT":
            text.append((addr, name))
        elif name.startswith("___profc_"):
            counted.append(name[len("___profc_"):])
    rows = sorted(line_rows(obj, source))
    addrs = [a for a, _ in rows]
    code = sorted({l for _, l in rows})
    own = {}
    for i, (lo, name) in enumerate(text):
        hi = text[i + 1][0] if i + 1 < len(text) else 1 << 62
        lines = {l for _, l in rows[bisect.bisect_left(addrs, lo):bisect.bisect_left(addrs, hi)]}
        if lines:
            own.setdefault(name, set()).update(lines)

    def runs(lines):
        """A function's lines as runs, split wherever other code lies between two of them: an
        initializer's rows at each stored property it sets stay apart from the methods between."""
        out = []
        for line in sorted(lines):
            if out and bisect.bisect_right(code, out[-1][1]) == bisect.bisect_left(code, line):
                out[-1][1] = line
            else:
                out.append([line, line])
        return [tuple(r) for r in out]

    names = sorted(own)
    found = {}
    for pgo in counted:
        # A private function's profile name is its file and its symbol.
        symbol = "_" + pgo.rsplit(":", 1)[-1]
        lines = set()
        for n in names[bisect.bisect_left(names, symbol):bisect.bisect_left(names, symbol + "\uffff")]:
            lines |= own[n]
        found[pgo] = runs(lines) if lines else None
    every = set()
    for lines in own.values():
        every.update(runs(lines))
    return found, sorted(every)


def to_repo_lines(shimmed, repo):
    """Each line of the shimmed copy as the repository's line: its own where they agree, else the
    nearest one before."""
    a, b = shimmed.splitlines(), repo.splitlines()
    out = [0] * (len(a) + 2)
    for tag, i1, i2, j1, j2 in difflib.SequenceMatcher(None, a, b, autojunk=False).get_opcodes():
        for k in range(i1, i2):
            out[k + 1] = j1 + 1 + (k - i1) if tag == "equal" else max(1, j1)
    return out


def build_map(app_dir):
    """{profile counter index: (repo path, sha, (lo, hi) or None)} for this build, and
    {repo path: sha}; keeps each source and its functions' ranges in the store."""
    db = store()
    parts = os.path.join(app_dir, "build", "obj", MODULE, f"{MODULE}.o.parts")
    with open(os.path.join(parts, "output-file-map.json")) as f:
        ofm = json.load(f)
    by_name, files = {}, {}
    for source, entry in ofm.items():
        if not source:
            continue
        rel = os.path.relpath(source, app_dir)
        repo_path = os.path.join(IOS, rel)
        try:
            repo = open(repo_path, encoding="utf-8").read()
        except OSError:
            continue
        sha = keep_source(db, repo)
        path = "ios/" + rel
        files[path] = sha
        shimmed = open(source, encoding="utf-8").read()
        lines = to_repo_lines(shimmed, repo)
        place = lambda span: (lines[span[0]], lines[span[1]]) if span[1] < len(lines) else None
        functions, code = object_functions(entry["object"], source)
        for pgo, spans in functions.items():
            placed = [place(span) for span in spans or ()]
            by_name[pgo] = (path, sha, None if not spans or None in placed else placed)
        cached = os.path.join(db, "functions", f"{sha}.{SCHEME}")
        if not os.path.exists(cached):
            write(cached, sorted({place(span) for span in code} - {None}))
    exe = os.path.join(app_dir, "build", f"{MODULE}.app", MODULE)
    heads = subprocess.run(["llvm-objdump", "-h", exe], capture_output=True, text=True).stdout
    vma = next(int(l.split()[3], 16) for l in heads.splitlines() if "__llvm_prf_cnts" in l)
    index = {}
    for line in subprocess.run(["llvm-nm", "--defined-only", exe], capture_output=True, text=True, errors="replace").stdout.splitlines():
        parts = line.split(" ", 2)
        if len(parts) == 3 and parts[2].startswith("___profc_"):
            name = parts[2][len("___profc_"):]
            if name in by_name:
                index[(int(parts[0], 16) - vma) // 8] = by_name[name]
    return index, files


def record(app_dir, results):
    started = time.monotonic()
    db = store()
    index, files = build_map(app_dir)
    kept = 0
    for name in sorted(os.listdir(results)):
        if not name.endswith(".log"):
            continue
        test = name[:-4].replace(".", "/", 1)
        text = open(os.path.join(results, name), errors="replace").read()
        method = test.split("/")[-1]
        line = re.findall(r"^VENDETTA-COVERAGE:([ 0-9a-f]*) end$", text, re.M)
        if not line or not re.search(rf"Test Case .*{method}\]' passed", text):
            continue
        ran = {}
        for hexed in line[-1].split():
            hit = index.get(int(hexed, 16))
            if hit:
                path, sha, span = hit
                entry = ran.setdefault(path, {"sha": sha, "ranges": set()})
                # Code isim places nowhere in the file (a macro's) still says the test ran the file.
                entry["ranges"].update(span or ())
        for entry in ran.values():
            entry["ranges"] = sorted(entry["ranges"])
        write(os.path.join(db, "tests", test.replace("/", ".")), {"scheme": SCHEME, "test": test, "ran": ran, "when": int(time.time())})
        kept += 1
    print(f"isim-impact: kept what {kept} tests ran ({time.monotonic() - started:.1f}s)")


# -- select --

def tests_in(texts):
    """{Class/test: (path, first line, last line)} of the test functions in test sources."""
    classes = set()
    for text in texts.values():
        classes.update(re.findall(r"^\s*(?:@\w+\s+)*(?:final\s+)?class\s+(\w+)\s*:\s*XCTestCase\b", text, re.M))
    found = {}
    for path, text in texts.items():
        cls = None
        lines = text.splitlines()
        for i, line in enumerate(lines):
            m = re.match(r"\s*(?:@\w+\s+)*(?:(?:final\s+)?class|extension)\s+(\w+)\b", line)
            if m and m.group(1) in classes:
                cls = m.group(1)
                continue
            m = re.match(r"\s*(?:@\w+\s+)*func\s+(test\w*)\s*\(\s*\)", line)
            if m and cls:
                found[f"{cls}/{m.group(1)}"] = (path, i + 1, body_end(lines, i) + 1)
    return found


def body_end(lines, start):
    """The line (0-based) closing the braces opened from `start`, ignoring strings and comments."""
    depth, opened = 0, False
    for i in range(start, len(lines)):
        line = re.sub(r'"(?:\\.|[^"\\])*"', '""', lines[i].split("//")[0])
        for c in line:
            if c == "{":
                depth, opened = depth + 1, True
            elif c == "}":
                depth -= 1
                if opened and depth == 0:
                    return i
    return len(lines) - 1


NEUTRAL = re.compile(r"^\s*(?://.*|import\s+\w+|\}|(?:@\w+\s+)*(?:final\s+)?(?:class|extension)\s+\w+.*\{)?\s*$")


QUIET = re.compile(r"^\s*(?://.*)?$")


def touched(old, new):
    """The lines of `old` that differ from `new` (1-based); around an insertion, the lines on
    either side. A difference only in blank and comment lines touches none."""
    out = set()
    for tag, i1, i2, j1, j2 in difflib.SequenceMatcher(None, old, new, autojunk=False).get_opcodes():
        if tag == "equal" or all(QUIET.match(l) for l in old[i1:i2] + new[j1:j2]):
            continue
        out.update(range(i1 + 1, i2 + 1) if i2 > i1 else {i1, i1 + 1})
    return out


def same_lines(old, new):
    """{line of new: line of old} where the two agree (1-based)."""
    out = {}
    for tag, i1, i2, j1, _ in difflib.SequenceMatcher(None, old, new, autojunk=False).get_opcodes():
        if tag == "equal":
            for k in range(i2 - i1):
                out[j1 + k + 1] = i1 + k + 1
    return out


def isim_paths():
    import tomllib
    with open(os.path.join(ROOT, "tests", "map.toml"), "rb") as f:
        entry = next(e for e in tomllib.load(f)["test"] if e["run"] == "ios/scripts/linux-check.sh --isim")
    sys.path.insert(0, os.path.join(ROOT, "tests"))
    import run as runpy
    return entry, runpy


def text_at(rev, path):
    """A file's text at a revision, the working tree's when rev is None; None when absent."""
    if rev is None:
        try:
            return open(os.path.join(ROOT, path), encoding="utf-8").read()
        except OSError:
            return None
    return git("show", f"{rev}:{path}", check=False)


def select(base, head=None, paths=None):
    """What the change from `base` to `head` (None: the working tree) needs: every test, some,
    or none, and why."""
    if paths is None:
        names = git("diff", "--name-only", base, *([head] if head else [])).split("\n")
        if head is None:
            names += git("ls-files", "--others", "--exclude-standard").split("\n")
        paths = sorted({p for p in names if p})
    entry, runpy = isim_paths()
    relevant = [p for p in paths if runpy.matches(entry, p)]
    db = store()
    texts = {p: text_at(head, p) for p in git("ls-tree", "-r", "--name-only", head or "HEAD", TESTS).split("\n")
             if p.endswith(".swift")}
    if head is None:
        for p in os.listdir(os.path.join(ROOT, TESTS)):
            if p.endswith(".swift"):
                texts[TESTS + p] = text_at(None, TESTS + p)
    texts = {p: t for p, t in texts.items() if t is not None}
    every = tests_in(texts)
    result = {"full": None, "tests": [], "why": {}}
    chosen = result["why"]

    def full(why):
        result["full"] = why
        result["tests"] = sorted(every)
        return result

    for path in relevant:
        if path.startswith(SOURCES) and path.endswith(".swift"):
            continue
        if path.startswith(TESTS) and path.endswith(".swift") and "/" not in path[len(TESTS):]:
            old, new = text_at(base, path), text_at(head, path)
            if new is None:
                continue
            new_lines = new.splitlines()
            changed = {j for j in touched(new_lines, (old or "").splitlines()) if j <= len(new_lines)}
            own = {t: (lo, hi) for t, (p, lo, hi) in every.items() if p == path}
            for line in sorted(changed):
                inside = [t for t, (lo, hi) in own.items() if lo <= line <= hi]
                if inside:
                    for t in inside:
                        chosen.setdefault(t, []).append(path)
                elif not NEUTRAL.match(new_lines[line - 1]):
                    return full(f"{path}:{line} is outside a test function")
            continue
        return full(path)

    records = {}
    for name in os.listdir(os.path.join(db, "tests")):
        try:
            with open(os.path.join(db, "tests", name)) as f:
                r = json.load(f)
            if r.get("scheme") == SCHEME:
                records[r["test"]] = r
        except (OSError, ValueError, KeyError):
            pass
    for t in every:
        if t not in records:
            chosen.setdefault(t, []).append("no record of what it runs")
    sources = [p for p in relevant if p.startswith(SOURCES) and p.endswith(".swift")]
    cache = {}
    for path in sources:
        new = text_at(head, path) or ""
        old = text_at(base, path) or ""
        new_lines = new.splitlines()
        changed_new = {j for j in touched(new_lines, old.splitlines()) if j <= max(1, len(new_lines))}
        for t, r in records.items():
            if t not in every or path not in r["ran"]:
                continue
            ran = r["ran"][path]
            sha = ran["sha"]
            if sha not in cache:
                try:
                    recorded = open(os.path.join(db, "sources", sha), encoding="utf-8").read().splitlines()
                    with open(os.path.join(db, "functions", f"{sha}.{SCHEME}")) as f:
                        spans = [tuple(s) for s in json.load(f)]
                except (OSError, ValueError):
                    recorded, spans = None, None
                if recorded is not None:
                    lines = touched(recorded, new_lines)
                    mapped = same_lines(recorded, new_lines)
                    lines |= {mapped[j] for j in changed_new if j in mapped}
                    cache[sha] = (lines, spans)
                else:
                    cache[sha] = None
            if cache[sha] is None:
                chosen.setdefault(t, []).append(f"{path} (its recorded source is gone)")
                continue
            lines, spans = cache[sha]
            hit = any(lo <= line <= hi for line in lines for lo, hi in ran["ranges"])
            outside = any(not any(lo <= line <= hi for lo, hi in spans) for line in lines)
            if hit or outside:
                chosen.setdefault(t, []).append(path)
    result["tests"] = sorted(chosen)
    return result


def seconds(tests):
    try:
        with open(os.path.join(ROOT, "target", "ios-linux", "isim-times.json")) as f:
            times = json.load(f)
    except (OSError, ValueError):
        times = {}
    return sum(times.get(t, {}).get("seconds", 1.0) for t in tests)


def main():
    args = sys.argv[1:]
    if args[:1] == ["record"] and len(args) == 3:
        record(os.path.abspath(args[1]), os.path.abspath(args[2]))
        return 0
    if args[:1] == ["select"] and len(args) >= 2:
        rest = args[1:]
        paths = None
        if "--" in rest:
            paths = rest[rest.index("--") + 1:]
            rest = rest[:rest.index("--")]
        base, head = rest[0], rest[1] if len(rest) > 1 else None
        result = select(base, head, paths)
        result["seconds"] = round(seconds(result["tests"]), 1)
        print(json.dumps(result))
        return 0
    if args[:1] == ["report"] and len(args) >= 2:
        for commit in args[1:]:
            result = select(f"{commit}^", commit)
            print(f"{git('log', '-1', '--format=%h %s', commit).strip()[:90]}")
            print(f"  {len(result['tests'])} tests, about {seconds(result['tests']):.0f} s of test time"
                  + (f": every test ({result['full']})" if result["full"] else ""))
        return 0
    sys.exit(__doc__)


if __name__ == "__main__":
    sys.exit(main())
