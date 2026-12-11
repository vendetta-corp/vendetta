#!/usr/bin/env python3
"""install.sh's runtime programs (`runs` in integrations/plugins.txt), on a stubbed PATH:
nothing installed when all are there; missing ones installed through the package manager
(apt, dnf's own package name); ffmpeg without its fd protocol refused; and, when nothing
can install them, a stop naming each program and the command that installs it.

Run: python3 tests/install_runtime.py
"""
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
GROUPS = ROOT / "integrations/plugins.txt"
TOOLS = ("bash", "awk", "sed", "cat", "printf", "id", "uname", "touch", "chmod", "cp")
FD = "#!/bin/sh\nprintf 'Supported file protocols:\\nInput:\\n  fd\\n  pipe\\nOutput:\\n  fd\\n'\n"
NO_FD = "#!/bin/sh\nprintf 'Supported file protocols:\\nInput:\\n  pipe\\nOutput:\\n  fd\\n'\n"


def stub(folder, name, body="#!/bin/sh\n"):
    path = folder / name
    path.write_text(body)
    path.chmod(0o755)


def host(temporary, *programs):
    """A bin folder with the shell's tools, the core's programs, and PROGRAMS."""
    folder = Path(temporary) / "bin"
    folder.mkdir()
    for tool in TOOLS:
        (folder / tool).symlink_to(shutil.which(tool))
    for program in ("git", "curl", "tar", *programs):
        stub(folder, program)
    return folder


def install_runtime(folder, groups):
    result = subprocess.run(
        ["bash", "-c", 'source "$1"; install_runtime "$2" "$3"', "install-runtime",
         str(ROOT / "install.sh"), str(GROUPS), groups],
        capture_output=True, text=True, env={"PATH": str(folder), "HOME": str(folder.parent)},
    )
    return result


def package_manager(folder, name, installs):
    """A package manager stub logging its arguments to `log`; when INSTALLS, it puts an
    ffmpeg with the fd protocol in place."""
    log = folder.parent / "log"
    body = f'#!/bin/sh\nprintf "%s\\n" "{name} $*" >>"{log}"\n'
    if installs:
        ready = folder.parent / "ffmpeg.ready"
        ready.write_text(FD)
        ready.chmod(0o755)
        body += f'case "$*" in *install*) cp "{ready}" "{folder}/ffmpeg" ;; esac\n'
    stub(folder, name, body)
    stub(folder, "sudo", '#!/bin/sh\nexec "$@"\n')
    return log


def all_present_installs_nothing():
    with tempfile.TemporaryDirectory(prefix="vendetta-runtime-") as temporary:
        folder = host(temporary)
        stub(folder, "ffmpeg", FD)
        log = package_manager(folder, "apt-get", installs=False)
        result = install_runtime(folder, "app,telegram")
        assert result.returncode == 0, result
        assert not log.exists(), log.read_text()


def core_alone_needs_no_ffmpeg():
    with tempfile.TemporaryDirectory(prefix="vendetta-runtime-") as temporary:
        folder = host(temporary)
        result = install_runtime(folder, "tui")
        assert result.returncode == 0, result


def apt_installs_what_is_missing():
    with tempfile.TemporaryDirectory(prefix="vendetta-runtime-") as temporary:
        folder = host(temporary)
        log = package_manager(folder, "apt-get", installs=True)
        result = install_runtime(folder, "app")
        assert result.returncode == 0, result
        assert log.read_text().splitlines() == ["apt-get update", "apt-get install -y ffmpeg"], log.read_text()
        assert "Installing what Vendetta runs: sudo apt-get update && sudo apt-get install -y ffmpeg" in result.stdout


def a_failed_install_stops_naming_each_and_its_command():
    with tempfile.TemporaryDirectory(prefix="vendetta-runtime-") as temporary:
        folder = host(temporary)
        (folder / "curl").unlink()
        log = package_manager(folder, "dnf", installs=False)
        result = install_runtime(folder, "speech")
        assert result.returncode == 1, result
        assert log.read_text().splitlines() == ["dnf install -y curl ffmpeg-free"], log.read_text()
        assert "  - curl is not installed: sudo dnf install -y curl\n" in result.stderr, result.stderr
        assert "  - ffmpeg is not installed: sudo dnf install -y ffmpeg-free\n" in result.stderr, result.stderr
        assert "run install.sh again" in result.stderr


def ffmpeg_without_fd_is_refused():
    with tempfile.TemporaryDirectory(prefix="vendetta-runtime-") as temporary:
        folder = host(temporary)
        stub(folder, "ffmpeg", NO_FD)
        package_manager(folder, "pacman", installs=False)
        result = install_runtime(folder, "discord")
        assert result.returncode == 1, result
        assert "  - ffmpeg lacks the fd protocol (ffmpeg 6.0 or newer has it): sudo pacman -S --needed ffmpeg" \
            in result.stderr, result.stderr


def no_package_manager_says_so():
    with tempfile.TemporaryDirectory(prefix="vendetta-runtime-") as temporary:
        folder = host(temporary)
        result = install_runtime(folder, "app")
        assert result.returncode == 1, result
        assert "  - ffmpeg is not installed: install ffmpeg with your package manager" in result.stderr, result.stderr


for check in (all_present_installs_nothing, core_alone_needs_no_ffmpeg, apt_installs_what_is_missing,
              a_failed_install_stops_naming_each_and_its_command, ffmpeg_without_fd_is_refused,
              no_package_manager_says_so):
    check()
    print(f"ok {check.__name__}")
