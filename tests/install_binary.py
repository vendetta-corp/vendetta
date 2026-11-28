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


def listed_binaries():
    """install_binaries places a list's binaries in order into an owned folder."""
    with tempfile.TemporaryDirectory(prefix="vendetta-install-list-") as temporary:
        root = Path(temporary)
        (root / "target/release").mkdir(parents=True)
        (root / "integrations").mkdir()
        log = root / "order"
        for name in ("vendetta-harness-x", "vendetta", "vendetta-gtk"):
            path = root / "target/release" / name
            path.write_text(f'#!/bin/sh\necho "{name} $1 $(ls {root}/bin | tr "\\n" " ")" >> {log}\n')
            path.chmod(0o755)
        (root / "integrations/autostart").write_text("#!/bin/sh\n")
        (root / "list.txt").write_text(
            "# a comment\n\nbin vendetta-harness-x install\nbin vendetta\nbin vendetta-gtk optional\n"
            "bin vendetta-autostart from=integrations/autostart\ndata web\n")
        (root / "bin").mkdir()
        result = subprocess.run(
            ["bash", "-c", 'source "$1"; install_binaries "$2" "$3"', "install-binaries",
             str(ROOT / "install.sh"), "list.txt", str(root / "bin")],
            cwd=root, capture_output=True, text=True)
        assert result.returncode == 0, result.stderr
        names = sorted(path.name for path in (root / "bin").iterdir())
        assert names == ["vendetta", "vendetta-autostart", "vendetta-harness-x", "vt"], names
        assert (root / "bin/vt").is_symlink() and (root / "bin/vt").readlink() == Path("vendetta")
        # The harness's install ran once placed, before vendetta was.
        assert log.read_text().split() == ["vendetta-harness-x", "install", "vendetta-harness-x"], log.read_text()
        (root / "list.txt").write_text("bin vendetta odd\n")
        result = subprocess.run(
            ["bash", "-c", 'source "$1"; install_binaries "$2" "$3"', "install-binaries",
             str(ROOT / "install.sh"), "list.txt", str(root / "bin")],
            cwd=root, capture_output=True, text=True)
        assert result.returncode != 0 and "unknown flag" in result.stderr, result.stderr
    print("PASS: install_binaries places a list in order, runs harness installs first, skips optional ones")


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
    listed_binaries()
    integration_commands(parser.parse_args().binary)
