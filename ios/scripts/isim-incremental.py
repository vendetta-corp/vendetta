#!/usr/bin/env python3
"""`isim test` with Swift modules compiled incrementally.

isim compiles each Swift module whole-module on one thread, so a one-line change in the app
compiles all of it again. This runs isim's own `isim test` with one step replaced: a module's
compile goes to swiftc's incremental driver in parallel batches, one object a source under
OBJ.parts (OBJ is the object isim asked for), and a source compiles again only when it, or what
it depends on, changed. OBJ becomes a thin archive of those objects for isim's
checks, and its link and archive commands get the objects themselves. Everything else is isim's.

  isim-incremental.py ARGS...   as `isim test ARGS...`

ISIM_INCREMENTAL_JOBS (else CARGO_BUILD_JOBS, else the core count) sets the parallel compiles;
ISIM_INCREMENTAL=0 runs isim unchanged. ISIM_COVERAGE=1 builds the app's module with profile
counters and links isim-coverage.c, which writes them at exit (isim-impact.py reads them).
"""
import importlib.util
import json
import os
import subprocess
import sys
import time

ISIM = os.path.expanduser("~/.local/bin/isim")
BIN = os.path.dirname(os.path.realpath(ISIM))
HERE = os.path.dirname(os.path.abspath(__file__))
# ISIM_COVERAGE=1: the app's module counts what runs (isim-coverage.c, isim-impact.py).
COVERAGE = os.environ.get("ISIM_COVERAGE") == "1"
COVERED = "Vendetta"
JOBS = os.environ.get("ISIM_INCREMENTAL_JOBS") or os.environ.get("CARGO_BUILD_JOBS") or str(os.cpu_count())


def load():
    spec = importlib.util.spec_from_file_location("isim_test", os.path.join(BIN, "isim-test.py"))
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def parts_of(path):
    """The objects an incremental compile wrote for OBJ, or None for any other file."""
    try:
        with open(path + ".parts.list") as f:
            return f.read().split()
    except OSError:
        return None


def patch(ib):
    original_compile, original_run = ib.run_compiler, ib.run

    def run_compiler(cmd):
        if len(cmd) < 2 or cmd[1] != "swiftc" or "-wmo" not in cmd or "-c" not in cmd or "-o" not in cmd[:-1]:
            return original_compile(cmd)
        if COVERAGE and cmd[cmd.index("-module-name") + 1] == COVERED:
            # Counters for isim-coverage.c, and line tables to place each function in its source.
            cmd = cmd[:2] + ["-profile-generate", "-gline-tables-only"] + cmd[2:]
        obj = os.path.abspath(cmd[cmd.index("-o") + 1])
        stamp = obj + ".isimdeps"
        if ib._compile_up_to_date(stamp, cmd, ib._compile_outputs(cmd)) and parts_of(obj) is not None:
            return
        if os.path.exists(stamp):
            os.remove(stamp)
        folder = obj + ".parts"
        os.makedirs(folder, exist_ok=True)
        args, sources, skip = [], [], False
        for i, a in enumerate(cmd[1:], 1):
            if skip:
                skip = False
            elif a == "-o":
                skip = True
            elif a == "-wmo":
                pass
            elif a.endswith(".swift") and cmd[i - 1] not in ("-o", "-emit-module-path"):
                sources.append(os.path.abspath(a))
            else:
                args.append(a)
        entries = {"": {"swift-dependencies": os.path.join(folder, "module.swiftdeps")}}
        for source in sources:
            # Named by its path in the project, so a new source leaves the others' outputs in place.
            base = os.path.join(folder, os.path.relpath(source, os.getcwd())[: -len(".swift")].replace("/", "+"))
            entries[source] = {"object": base + ".o", "swift-dependencies": base + ".swiftdeps", "dependencies": base + ".d"}
        ofm = os.path.join(folder, "output-file-map.json")
        text = json.dumps(entries, indent=1)
        ib.write_if_changed(ofm, text)
        started = time.time()
        run = [ISIM, *args, "-incremental", "-enable-batch-mode", "-j", JOBS,
               "-output-file-map", ofm, "-emit-dependencies", *sources]
        p = subprocess.Popen(run, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, errors="replace")
        for line in p.stdout:
            sys.stderr.write(line)
        if p.wait():
            sys.exit(f"isim build: command failed ({p.returncode}): incremental swiftc for {os.path.basename(obj)}")
        objects = [e["object"] for k, e in entries.items() if k]
        if os.path.exists(obj):
            os.remove(obj)
        subprocess.run(["llvm-ar", "rcsT", obj, *objects], check=True)
        deps = set()
        for k, e in entries.items():
            if k:
                deps.update(ib._depfile_inputs(e["dependencies"], os.getcwd()) or [k])
        with open(obj + ".parts.list", "w") as f:
            f.write("\n".join(objects) + "\n")
        with open(stamp, "w") as f:
            json.dump({"cmd": cmd, "cwd": os.getcwd(), "env": ib._compile_env(), "t": started, "deps": sorted(deps)}, f)

    def run(cmd, **kw):
        if COVERAGE and len(cmd) > 1 and cmd[1] == "cc" and "-o" in cmd[:-1] \
                and cmd[cmd.index("-o") + 1].endswith(f"/{COVERED}.app/{COVERED}"):
            stub = os.path.join(os.path.dirname(cmd[cmd.index("-o") + 1]), "..", "obj", "isim-coverage.o")
            original_compile([ISIM, "cc", "-c", os.path.join(HERE, "isim-coverage.c"), "-o", os.path.abspath(stub)])
            cmd = cmd + [os.path.abspath(stub)]
        out = []
        for a in cmd:
            parts = parts_of(a) if isinstance(a, str) and a.endswith(".o") else None
            out += parts if parts is not None else [a]
        return original_run(out, **kw)

    ib.run_compiler, ib.run = run_compiler, run


def main():
    if os.environ.get("ISIM_INCREMENTAL") == "0":
        os.execv(ISIM, [ISIM, "test", *sys.argv[1:]])
    isim_test = load()
    patch(isim_test.ib)
    sys.argv = [os.path.join(BIN, "isim-test.py"), *sys.argv[1:]]
    return isim_test.main()


if __name__ == "__main__":
    sys.exit(main())
