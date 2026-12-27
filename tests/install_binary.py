#!/usr/bin/env python3
"""Exercise atomic binary installation on owned temporary paths, and check that each
integration command install.sh runs is one the built vendetta has.

Run: python3 tests/install_binary.py [--binary target/itest/vendetta]
"""
import argparse
import os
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


def purge():
    """--purge deletes a folder whole, the shared library's read-only copies too, and nothing outside it."""
    with tempfile.TemporaryDirectory(prefix="vendetta-install-purge-") as temporary:
        root = Path(temporary)
        state, outside = root / "state of mine", root / "outside"
        skill = state / "tools/store/0a1b/scripts"
        skill.mkdir(parents=True)
        (skill / "run.sh").write_text("echo\n")
        (skill / "run.sh").chmod(0o444)
        outside.mkdir()
        # A copy elsewhere is a hard link to the store's file, and a link leads out of the folder.
        os.link(skill / "run.sh", outside / "run.sh")
        (state / "tools/out").symlink_to(outside)
        outside.chmod(0o555)
        for folder in (skill, skill.parent, skill.parents[1]):
            folder.chmod(0o555)
        subprocess.run(["bash", "-c", 'set -euo pipefail; source "$1"; remove_whole "$2" "$3"', "purge",
                        str(ROOT / "install.sh"), str(state), str(root / "missing")], check=True)
        assert not state.exists(), "the purge left the state folder"
        assert (outside / "run.sh").stat().st_mode & 0o777 == 0o444, "a file outside lost its mode"
        assert outside.stat().st_mode & 0o777 == 0o555, "a folder outside lost its mode"
        # A folder that can't go fails the purge, and the rest goes all the same.
        outside.chmod(0o755)
        (outside / "stuck").mkdir()
        outside.chmod(0o555)
        state.mkdir()
        stuck = subprocess.run(["bash", "-c", 'set -euo pipefail; source "$1"; remove_whole "$2" "$3"', "purge",
                                str(ROOT / "install.sh"), str(outside / "stuck"), str(state)], capture_output=True)
        assert stuck.returncode != 0 and not state.exists(), stuck
        outside.chmod(0o755)
    print("PASS: --purge deletes read-only folders, and touches nothing a link in them leads to")


def old_skills():
    """The install takes out only Vendetta's own links and the old skill file in the Mod's folder (the folder on uninstall), never anything
    under ~/.agents and never inside a git work tree."""
    with tempfile.TemporaryDirectory(prefix="vendetta-install-skills-") as temporary:
        home = Path(temporary) / "home"
        agents = home / ".agents/skills"
        for name in ("vendetta", "vendetta-pages", "mine"):
            (agents / name).mkdir(parents=True)
            (agents / name / "SKILL.md").write_text(f"name: {name}\n")
        (home / ".claude/skills").mkdir(parents=True)
        (home / ".codex/skills").mkdir(parents=True)
        (home / ".claude/skills/vendetta-pages").symlink_to(agents / "vendetta-pages")
        (home / ".claude/skills/mine").symlink_to(agents / "mine")
        # A link of that name to somewhere else is not Vendetta's.
        (home / "elsewhere").mkdir()
        (home / ".codex/skills/vendetta-pages").symlink_to(home / "elsewhere")
        # The Mod's folder.
        (home / ".claude/skills/vendetta/hooks").mkdir(parents=True)
        (home / ".claude/skills/vendetta/hooks/bridge.js").write_text("// the Mod\n")
        (home / ".claude/skills/vendetta/.claude-plugin").mkdir()
        (home / ".claude/skills/vendetta/.claude-plugin/plugin.json").write_text('{\n  "name": "vendetta",\n  "version": "1.0.0"\n}\n')
        (home / ".claude/skills/vendetta/SKILL.md").write_text("name: vendetta\n")
        # A skills folder that is a link into a git checkout is left alone.
        dotfiles = Path(temporary) / "dotfiles"
        (dotfiles / ".git").mkdir(parents=True)
        (dotfiles / "codex").mkdir()
        (dotfiles / "codex/vendetta-pages").symlink_to(agents / "vendetta-pages")
        (home / ".codex/skills/vendetta-teams").symlink_to(agents / "vendetta-teams")
        subprocess.run(["bash", "-c", 'source "$1"; remove_old_skills', "skills", str(ROOT / "install.sh")],
                       check=True, env={**os.environ, "HOME": str(home)}, capture_output=True)
        assert not (home / ".claude/skills/vendetta-pages").exists() and not (home / ".claude/skills/vendetta-pages").is_symlink()
        assert (home / ".claude/skills/mine").is_symlink(), "a link to a skill that is not Vendetta's went"
        assert (home / ".codex/skills/vendetta-pages").is_symlink(), "a link elsewhere went"
        assert not (home / ".claude/skills/vendetta/SKILL.md").exists(), "the old skill file stayed"
        assert (home / ".claude/skills/vendetta/hooks/bridge.js").is_file(), "an install removed the live Mod"
        subprocess.run(["bash", "-c", 'source "$1"; remove_old_skills whole', "skills", str(ROOT / "install.sh")],
                       check=True, env={**os.environ, "HOME": str(home)}, capture_output=True)
        assert not (home / ".claude/skills/vendetta").exists(), "the uninstall left the Mod's folder"
        assert (agents / "vendetta/SKILL.md").is_file() and (agents / "vendetta-pages/SKILL.md").is_file(), \
            "something under ~/.agents went"
        # Now the same links inside a git checkout.
        (home / ".claude/skills").rename(home / ".claude/skills-old")
        (dotfiles / "claude").mkdir()
        (dotfiles / "claude/vendetta-pages").symlink_to(agents / "vendetta-pages")
        (dotfiles / "claude/vendetta").mkdir()
        (dotfiles / "claude/vendetta/SKILL.md").write_text("name: vendetta\n")
        (home / ".claude/skills").symlink_to(dotfiles / "claude")
        subprocess.run(["bash", "-c", 'source "$1"; remove_old_skills', "skills", str(ROOT / "install.sh")],
                       check=True, env={**os.environ, "HOME": str(home)}, capture_output=True)
        assert (dotfiles / "claude/vendetta-pages").is_symlink(), "a link in a git checkout went"
        assert (dotfiles / "claude/vendetta/SKILL.md").is_file(), "a folder in a git checkout went"
        # CLAUDE_CONFIG_DIR is Claude's folder: its links and skill file go, ~/.claude's stay.
        config = Path(temporary) / "claude-config"
        (config / "skills/vendetta").mkdir(parents=True)
        (config / "skills/vendetta/SKILL.md").write_text("name: vendetta\n")
        (home / ".claude/skills").unlink()
        (home / ".claude/skills").mkdir()
        (home / ".claude/skills/vendetta").mkdir()
        (home / ".claude/skills/vendetta/SKILL.md").write_text("name: vendetta\n")
        subprocess.run(["bash", "-c", 'source "$1"; remove_old_skills', "skills", str(ROOT / "install.sh")],
                       check=True, env={**os.environ, "HOME": str(home), "CLAUDE_CONFIG_DIR": str(config)},
                       capture_output=True)
        assert not (config / "skills/vendetta/SKILL.md").exists(), "CLAUDE_CONFIG_DIR's old skill file stayed"
        assert (home / ".claude/skills/vendetta/SKILL.md").is_file(), "~/.claude was touched under CLAUDE_CONFIG_DIR"
    print("PASS: the install removes only Vendetta's own old links, never under ~/.agents or in a git tree")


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
            "bin vendetta-autostart from=integrations/autostart\ndata marketplace/vendetta\n")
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


def gone_binaries():
    """An install removes what the list says is gone, and nothing else; no name ever installed is forgotten."""
    with tempfile.TemporaryDirectory(prefix="vendetta-install-gone-") as temporary:
        root = Path(temporary)
        for name in ("vendetta", "vendetta-old", "vendetta-mine"):
            (root / name).write_text("#!/bin/sh\n")
        (root / "list").write_text("# gone vendetta-mine\nbin vendetta\ngone vendetta-old\ngone vendetta-older\n")
        subprocess.run(["bash", "-c", 'source "$1"; remove_gone "$2" "$3"', "remove-gone",
                        str(ROOT / "install.sh"), str(root / "list"), str(root)], check=True)
        assert sorted(path.name for path in root.iterdir()) == ["list", "vendetta", "vendetta-mine"]
    lines = [line.split() for line in (ROOT / "integrations/binaries.txt").read_text().splitlines()]
    listed = {kind: {words[1] for words in lines if words[:1] == [kind]} for kind in ("bin", "gone")}
    assert not listed["bin"] & listed["gone"], listed["bin"] & listed["gone"]
    # A shallow checkout has less history to look through.
    log = subprocess.run(["git", "log", "--format=", "-p", "--", "integrations/binaries.txt"],
                         cwd=ROOT, capture_output=True, text=True, check=True).stdout
    ever = {line.split()[1] for line in log.splitlines() if line.startswith("-bin ")}
    missing = ever - listed["bin"] - listed["gone"]
    assert not missing, f"no longer installed, and not `gone` in integrations/binaries.txt: {sorted(missing)}"
    print("PASS: an install removes the binaries it no longer has, and every such one is listed")


def web_target():
    """The wasm32 target is looked for in the compiler that builds, whichever rustup is around."""
    with tempfile.TemporaryDirectory(prefix="vendetta-install-wasm-") as temporary:
        root = Path(temporary).resolve()
        toolchain = "disk/rustup/toolchains/stable"
        for name in ("system", "linked", toolchain, "bin", "crates/kit", "web"):
            (root / name).mkdir(parents=True)
        # Its folder is on another disk, and one toolchain is only linked into it.
        (root / ".rustup").symlink_to(root / "disk/rustup")
        (root / "disk/rustup/toolchains/own").symlink_to(root / "linked")

        def stand_in(name, body):
            (root / "bin" / name).write_text(f"#!/bin/sh\n{body}\n")
            (root / "bin" / name).chmod(0o755)

        def missing(sysroot):
            stand_in("rustc", f'[ "$1 $2" = "--print sysroot" ] && echo {root / sysroot}')
            result = subprocess.run(["bash", "-c", 'source "$1"; web_missing "$2"', "web-missing",
                                     str(ROOT / "install.sh"), str(root / "web")], capture_output=True, text=True,
                                    check=True, env={"PATH": f"{root / 'bin'}:/usr/bin:/bin", "HOME": str(root)})
            return [line for line in result.stdout.splitlines() if "wasm32" in line]

        stand_in("rustup", "exit 1")
        assert missing(toolchain) == ["the wasm32 target: rustup target add --toolchain stable wasm32-unknown-unknown"]
        for name in ("system", "linked"):
            lines = missing(name)
            assert len(lines) == 1 and str(root / "bin/rustc") in lines[0] and "target add" not in lines[0], lines
        for name in ("system", toolchain):
            (root / name / "lib/rustlib/wasm32-unknown-unknown").mkdir(parents=True)
            assert missing(name) == [], name
    print("PASS: the web client's wasm32 target is the building compiler's")


def release_folder():
    """install.sh installs from the folder cargo builds in, which CARGO_TARGET_DIR moves."""
    def release(**env):
        result = subprocess.run(["bash", "-c", 'source "$1"; release_dir', "release-dir", str(ROOT / "install.sh")],
                                cwd=ROOT, capture_output=True, text=True,
                                env={k: v for k, v in os.environ.items() if k != "CARGO_TARGET_DIR"} | env)
        assert result.returncode == 0, result.stderr
        return result.stdout.strip()
    with tempfile.TemporaryDirectory(prefix="vendetta-install-target-") as temporary:
        root = Path(temporary)
        assert release() == str(ROOT / "target/release"), release()
        assert release(CARGO_TARGET_DIR=str(root / "elsewhere")) == str(root / "elsewhere/release")
        # install_binaries takes that folder.
        (root / "elsewhere/release").mkdir(parents=True)
        (root / "elsewhere/release/vendetta").write_text("#!/bin/sh\n")
        (root / "list.txt").write_text("bin vendetta\n")
        (root / "bin").mkdir()
        result = subprocess.run(
            ["bash", "-c", 'source "$1"; install_binaries "$2" "$3" "$4"', "install-binaries",
             str(ROOT / "install.sh"), "list.txt", str(root / "bin"), str(root / "elsewhere/release")],
            cwd=root, capture_output=True, text=True)
        assert result.returncode == 0, result.stderr
        assert (root / "bin/vendetta").read_text() == "#!/bin/sh\n"
    print("PASS: install.sh installs from cargo's target folder, CARGO_TARGET_DIR's when set")


def listed_units():
    """install_units places each `unit` line for its platform, enabling and starting none:
    a stand-in systemctl logs every call, and `uname` is stood in for macOS."""
    with tempfile.TemporaryDirectory(prefix="vendetta-install-units-") as temporary:
        root = Path(temporary)
        fake = root / "fake-bin"
        fake.mkdir()
        log = root / "systemctl.log"
        (fake / "systemctl").write_text(f'#!/bin/sh\necho "$*" >> {log}\n')
        (fake / "systemctl").chmod(0o755)
        home, config = root / "home", root / "config"
        home.mkdir()
        env = {**os.environ, "HOME": str(home), "XDG_CONFIG_HOME": str(config),
               "PATH": f"{fake}{os.pathsep}/usr/bin{os.pathsep}/bin"}

        def run(system):
            script = 'source "$1"; ' + (f'uname() {{ echo {system}; }}; ' if system else '') \
                + 'install_units integrations/binaries.txt "$2"'
            result = subprocess.run(["bash", "-c", script, "install-units", str(ROOT / "install.sh"),
                                     "/Users/a&b|c/.local/bin/vendetta"],
                                    cwd=ROOT, env=env, capture_output=True, text=True)
            assert result.returncode == 0, result.stderr

        units = config / "systemd/user"
        units.mkdir(parents=True)
        (units / "vendetta-notify.service").write_text("# the owner's own\n")
        run(None)
        assert (units / "vendetta-notify.service").read_text() == "# the owner's own\n", "an existing unit was replaced"
        (units / "vendetta-notify.service").unlink()
        log.write_text("")
        run(None)
        unit = units / "vendetta-coordinator.service"
        assert unit.read_text() == (ROOT / "integrations/vendetta-coordinator.service").read_text()
        assert unit.stat().st_mode & 0o777 == 0o644
        notify = (units / "vendetta-notify.service").read_text()
        assert f'Environment="PATH={env["PATH"]}"' in notify and "# Provider executables" not in notify, notify
        assert "ExecStart=%h/.local/bin/vendetta notify run" in notify, notify
        assert log.read_text().split("\n")[:-1] == ["--user show-environment", "--user daemon-reload"], log.read_text()
        assert not (home / "Library").exists()
        assert not list((config / "systemd/user").glob("*.tmp.*"))
        run("Darwin")
        plist = (home / "Library/LaunchAgents/dev.vendetta.coordinator.plist").read_text()
        assert "<string>/Users/a&amp;b|c/.local/bin/vendetta</string>" in plist, plist
        assert "<key>Disabled</key><true/>" in plist and "@" not in plist, plist
        # The omp Master's auth broker, which its launcher enables and starts.
        broker = (home / "Library/LaunchAgents/dev.vendetta.auth-broker.plist").read_text()
        assert f"<string>{env['PATH']}</string>" in broker and "<key>Disabled</key><true/>" in broker, broker
        assert not any(path.suffix == ".service" for path in (home / "Library/LaunchAgents").iterdir())
        assert "enable" not in log.read_text() and "start" not in log.read_text(), log.read_text()

        # A deploy writes the coordinator's agent anew. The one before takes 30 s to go: `print`
        # finds it 300 times, a tenth of a second apart.
        jobs = root / "launchctl.log"
        script = ('source "$1"; sleep() { :; }; launchctl() { echo "$1" >>"$JOBS"; '
                  '[[ "$1" != print ]] || (( $(grep -c print "$JOBS") <= 300 )); }; '
                  'install_launch_agent coordinator')
        result = subprocess.run(["bash", "-c", script, "install-agent", str(ROOT / "install.sh")],
                                cwd=ROOT, env={**env, "JOBS": str(jobs)}, capture_output=True, text=True)
        assert result.returncode == 0, result.stderr
        assert jobs.read_text().split() == ["bootout", *["print"] * 301, "bootstrap"], jobs.read_text()
        limit = "<key>ExitTimeOut</key><integer>35</integer>"
        written = (home / "Library/LaunchAgents/dev.vendetta.coordinator.plist").read_text()
        assert limit in plist and limit in written, written

        # One that does not start is told to the caller, in a list too, where set -e does not count.
        for fails, said in ((1, "started"), (2, "failed")):
            jobs.unlink()
            script = ('source "$1"; sleep() { :; }; launchctl() { echo "$1" >>"$JOBS"; [[ "$1" != print ]] || return 1; '
                      f'[[ "$1" != bootstrap ]] || (( $(grep -c bootstrap "$JOBS") > {fails} )); }}; '
                      'install_launch_agent coordinator >/dev/null && echo started || echo failed')
            result = subprocess.run(["bash", "-c", script, "install-agent", str(ROOT / "install.sh")],
                                    cwd=ROOT, env={**env, "JOBS": str(jobs)}, capture_output=True, text=True)
            assert result.stdout.split() == [said], (fails, result.stdout, result.stderr)
            assert jobs.read_text().split() == ["bootout", "print", "bootstrap", "bootstrap"], jobs.read_text()
    print("PASS: install_units places the notify and coordinator units (PATH captured) or the disabled launchd agents, keeps existing ones, starts none")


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
    old_skills()
    purge()
    listed_binaries()
    gone_binaries()
    web_target()
    release_folder()
    listed_units()
    integration_commands(parser.parse_args().binary)
