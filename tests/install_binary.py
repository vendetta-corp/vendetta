#!/usr/bin/env python3
"""Exercise atomic binary installation on owned temporary paths, and check that each
integration command install.sh runs is one the built vendetta has.

Run: python3 tests/install_binary.py [--binary target/itest/vendetta]
"""
import argparse
from pathlib import Path
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]


def install(source, destination, *, success=True):
    result = subprocess.run(
        ["bash", "-c", 'source "$1"; install_binary "$2" "$3"',
         "install-binary-smoke", str(ROOT / "install.sh"), str(source), str(destination)],
        capture_output=True, text=True,
    )
    assert (result.returncode == 0) == success, result.stderr


def shell_checks():
    with tempfile.TemporaryDirectory(prefix="vendetta-install-") as temporary:
        root = Path(temporary)
        source = root / "build executable"
        destination = root / "installed executable"
        source.write_bytes(b"#!/bin/sh\nprintf 'first\\n'\n")
        install(source, destination)
        assert destination.read_bytes() == source.read_bytes()
        assert destination.stat().st_mode & 0o777 == 0o755
        before = destination.stat()
        install(source, destination)
        assert destination.stat().st_ino == before.st_ino
        assert destination.stat().st_mtime_ns == before.st_mtime_ns
        # An open handle to the previous inode must retain the entire old build.
        with destination.open("rb") as old:
            previous = old.read()
            source.write_bytes(b"#!/bin/sh\nprintf 'replacement\\n'\n")
            install(source, destination)
            assert destination.stat().st_ino != before.st_ino
            assert destination.read_bytes() == source.read_bytes()
            old.seek(0)
            assert old.read() == previous
        before = destination.stat()
        expected = destination.read_bytes()
        install(root / "missing-source", destination, success=False)
        assert destination.read_bytes() == expected
        assert destination.stat().st_ino == before.st_ino
        assert not list(root.glob("*.tmp.*"))
        # Existing source directories are failures, not partial replacements.
        install(root, destination, success=False)
        assert destination.read_bytes() == expected
        assert destination.stat().st_ino == before.st_ino
        assert not list(root.glob("*.tmp.*"))
        # No-op installation restores executable mode without changing the inode.
        destination.chmod(0o600)
        install(source, destination)
        assert destination.stat().st_ino == before.st_ino
        assert destination.stat().st_mode & 0o777 == 0o755
    print("PASS: atomic binary replacement, no-op inode, failed-source preservation")


def integration_commands(binary):
    listed = subprocess.run(
        ["bash", "-c", 'source "$1"; integrations', "install-integrations", str(ROOT / "install.sh")],
        capture_output=True, text=True, check=True,
    ).stdout.splitlines()
    assert listed, "install.sh lists no integration commands"
    for command in listed:
        # --help parses the subcommand and its arguments without running it.
        result = subprocess.run([str(binary), *command.split(), "--help"], capture_output=True, text=True)
        assert result.returncode == 0, f"install.sh runs `vendetta {command}`, which vendetta refuses: {result.stderr}"
    print(f"PASS: install.sh's {len(listed)} integration commands are vendetta's")


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--binary", type=Path, default=ROOT / "target/itest/vendetta")
    shell_checks()
    integration_commands(parser.parse_args().binary)
