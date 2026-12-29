#!/usr/bin/env python3
"""install.sh's plugin groups (integrations/plugins.txt), on owned temporary paths: the
defaults and what they detect, groups pulling in what they need, unknown names refused,
conditions, removing groups left out, the install record, and every binary of
integrations/binaries.txt in exactly one group.

Run: python3 tests/install_plugins.py
"""
import functools
import hashlib
import http.server
import os
import re
from pathlib import Path
import subprocess
import tempfile
import threading

ROOT = Path(__file__).resolve().parents[1]
GROUPS = ROOT / "integrations/plugins.txt"


def sh(script, *args, env=None, success=True):
    result = subprocess.run(
        ["bash", "-c", f'source "$1"; shift; {script}', "install-plugins", str(ROOT / "install.sh"), *map(str, args)],
        capture_output=True, text=True, env={**os.environ, **(env or {})},
    )
    assert (result.returncode == 0) == success, (script, result.stdout, result.stderr)
    return result


def groups():
    found, group = {}, None
    for line in GROUPS.read_text().splitlines():
        words = line.split()
        if not words or words[0].startswith("#"):
            continue
        if words[0] == "group":
            group = words[1]
            found[group] = {"default": words[2], "bin": [], "data": [], "needs": [], "runs": []}
        else:
            found[group][words[0]].append(words[1])
    return found


def every_binary_in_one_group():
    listed = groups()
    placed = {}
    for name, group in listed.items():
        for entry in group["bin"] + group["data"]:
            assert entry not in placed, f"{entry} is in {placed.get(entry)} and {name}"
            placed[entry] = name
        for needed in group["needs"]:
            assert needed in listed, f"{name} needs {needed}, which is no group"
    shipped = set()
    for line in (ROOT / "integrations/binaries.txt").read_text().splitlines():
        words = line.split()
        if words and words[0] in ("bin", "data"):
            shipped.add(words[1])
    assert shipped == set(placed), (
        f"in binaries.txt alone: {sorted(shipped - set(placed))}; in plugins.txt alone: {sorted(set(placed) - shipped)}"
    )
    assert [name for name, group in listed.items() if group["default"] == "always"] == ["core"]


def defaults(path, env):
    return sh('default_plugins "$1"', GROUPS, env={"PATH": path, **env}).stdout.strip().split(",")


def defaults_detect():
    with tempfile.TemporaryDirectory(prefix="vendetta-plugins-") as temporary:
        bare = Path(temporary) / "bare"
        bare.mkdir()
        for tool in ("awk", "sed", "bash", "cat", "printf"):
            found = subprocess.run(["bash", "-c", f"command -v {tool}"], capture_output=True, text=True).stdout.strip()
            if found.startswith("/"):
                (bare / tool).symlink_to(found)
        plain = defaults(str(bare), {"KITTY_WINDOW_ID": "", "TERM": "dumb"})
        assert plain == ["app", "telegram", "tui", "overview", "speech", "dictation"], plain
        (bare / "tmux").write_text("#!/bin/sh\n")
        (bare / "tmux").chmod(0o755)
        found = defaults(str(bare), {"KITTY_WINDOW_ID": "1", "TERM": "dumb"})
        assert found == plain + ["tmux", "kitty"], found


def resolve():
    out = sh('resolve_plugins "$1" "$2"', GROUPS, "voice-calls,telegram")
    assert out.stdout.strip() == "app,telegram,voice-calls", out.stdout
    assert "Adding app: voice-calls needs it." in out.stderr, out.stderr
    # A plugin's own name picks its group; core and none add nothing.
    out = sh('resolve_plugins "$1" "$2"', GROUPS, "vendetta-dictation-hyprland,core,none")
    assert out.stdout.strip() == "speech,dictation", out.stdout
    out = sh('resolve_plugins "$1" "$2"', GROUPS, "telegrm", success=False)
    assert "No plugin telegrm" in out.stderr, out.stderr
    for nothing in ("", "none", ","):
        assert sh('resolve_plugins "$1" "$2"', GROUPS, nothing).stdout.strip() == "", nothing


def entries():
    # Without GTK layer shell the Hyprland frontend is skipped, said as its group's.
    lines = sh('condition_holds() { return 1; }; plugin_entries "$1" "$2"', GROUPS, "dictation").stdout.splitlines()
    assert "bin vendetta-dictation vendetta-dictation-plugin" in lines, lines
    assert "skip dictation vendetta-dictation-hyprland" in lines, lines
    assert "bin vendetta vendetta" in lines and "data marketplace/vendetta" in lines, lines
    assert not any("telegram" in line for line in lines), lines
    lines = sh('condition_holds() { return 0; }; plugin_entries "$1" "$2"', GROUPS, "dictation").stdout.splitlines()
    assert "bin vendetta-dictation-hyprland vendetta-dictation-hyprland" in lines, lines
    # A binary installed from the repository is built by no package.
    assert "bin vendetta-master-autostart -" in lines, lines


def removal_and_record():
    with tempfile.TemporaryDirectory(prefix="vendetta-plugins-") as temporary:
        root = Path(temporary)
        bin_dir, data = root / "bin", root / "data"
        bin_dir.mkdir()
        # The core alone, under the installer's own `set -u`.
        assert sh('set -euo pipefail; present_plugins "$1" "$2"', GROUPS, bin_dir).stdout.strip() == ""
        for name in ("vendetta", "vendetta-telegram", "vendetta-discord", "vendetta-app"):
            (bin_dir / name).write_text("")
        env = {"XDG_DATA_HOME": str(data), "XDG_CONFIG_HOME": str(root / "config")}
        present = sh('present_plugins "$1" "$2"', GROUPS, bin_dir, env=env).stdout.strip()
        assert present == "app,telegram,discord", present
        out = sh('remove_unchosen "$1" "$2" "$3"', GROUPS, bin_dir, "telegram", env=env)
        assert "Removed app, discord" in out.stdout, out.stdout
        assert sorted(p.name for p in bin_dir.iterdir()) == ["vendetta", "vendetta-telegram"]
        record = root / "config/vendetta/install.toml"
        sh('save_record "$1" "$2" "$3" "$4"', record, "app,telegram", '/src/with "quote"', "abc123", env=env)
        assert sh('record_value "$1" plugins', record).stdout.strip() == "app,telegram"
        assert sh('record_value "$1" source', record).stdout.strip() == '/src/with "quote"'
        assert sh('record_value "$1" revision', record).stdout.strip() == "abc123"
        assert sh('record_value "$1" plugins', root / "absent.toml").stdout == ""
        # Read as nothing, it would remove every plugin.
        for line in ('plugins = "app" # note', 'plugins = "app" # "note"', 'plugins = ["app"]', "plugins = 'app'", 'plugins="app"', ' plugins = "app"', 'plugins = ['):
            record.write_text(line + '\n')
            out = sh('record_value "$1" plugins || echo stopped', record)
            assert out.stdout == "stopped\n" and "cannot read" in out.stderr, (line, out)
        # The core alone, and a record without the line, are no such thing.
        for line in ('plugins = ""', 'source = "/src"'):
            record.write_text(line + '\n')
            assert sh('set -e; record_value "$1" plugins; echo read', record).stdout.strip() == "read", line
        # The install itself stops before it downloads or removes anything.
        record.write_text('plugins = ["app"]\n')
        out = subprocess.run(["bash", str(ROOT / "install.sh"), "--release", "v0", "--yes"], capture_output=True, text=True,
                             env={**os.environ, "HOME": str(root / "home"), "XDG_CONFIG_HOME": str(root / "config")})
        assert out.returncode and "cannot read" in out.stderr and "Installing" not in out.stdout, out


def picker():
    # Enter keeps the list; numbers and names switch entries; a word it doesn't know is said.
    out = subprocess.run(
        ["bash", "-c", 'source "$1"; pick_plugins "$2" "app,telegram"', "pick", str(ROOT / "install.sh"), str(GROUPS)],
        input="telegram discord 1\nnope\n\n", capture_output=True, text=True,
    )
    assert out.returncode == 0, out.stderr
    assert out.stdout.strip() == "discord", out.stdout
    assert "No plugin nope" in out.stderr, out.stderr


class Quiet(http.server.SimpleHTTPRequestHandler):
    def log_message(self, *args):
        pass


def release():
    # A release packed by scripts/release/pack.sh from stand-in binaries, served over HTTP:
    # the groups asked for are downloaded and checked; a changed archive is refused.
    target = sh('release_target').stdout.strip()
    with tempfile.TemporaryDirectory(prefix='vendetta-release-') as temporary:
        root = Path(temporary)
        built = root / 'built'
        built.mkdir()
        for name, group in groups().items():
            for entry in group['bin']:
                (built / entry).write_text(f'#!/bin/sh\necho {entry}\n')
        served = root / 'served'
        pack = lambda out, target: subprocess.run(['bash', str(ROOT / 'scripts/release/pack.sh'), 'binaries', str(out), target,
                                                   str(built)], capture_output=True, text=True)
        packed = pack(served, target)
        assert packed.returncode == 0, packed.stderr
        # A program that was not built is named and fails it, but for the Hyprland one on a Mac.
        (built / 'vendetta-dictation-hyprland').unlink()
        assert pack(root / 'mac', 'aarch64-apple-darwin').returncode == 0
        (built / 'vendetta-discord').unlink()
        packed = pack(root / 'short', 'x86_64-unknown-linux-gnu')
        assert packed.returncode and 'vendetta-discord' in packed.stderr and 'vendetta-dictation-hyprland' in packed.stderr, packed
        # What build.yml builds in parts is every package, each once, with vendetta alone in 1/3 and vendetta-web in 3/3.
        names = lambda *part: subprocess.run(['bash', str(ROOT / 'scripts/release/pack.sh'), 'packages', *part],
                                             capture_output=True, text=True, check=True).stdout.replace('-p', '').split()
        build_yml = (ROOT / '.github/workflows/build.yml').read_text()
        part_names = re.search(r'^ +part: \[(.*?)\]', build_yml, re.M)[1].split(', ') + re.findall(r'^ +PART: (\d+/\d+)$', build_yml, re.M)
        parts = [names(part) for part in part_names]
        assert all(parts) and sorted(sum(parts, [])) == sorted(names()), parts
        assert names('1/3') == ['vendetta'] and 'vendetta-web' in names('3/3') and 'vendetta-web' not in names('2/3'), parts
        # Two archives: the core, and every other group in a folder of its own.
        archives = sorted(path.name for path in served.iterdir())
        assert archives == [f'vendetta-core-{target}.tar.gz', f'vendetta-plugins-{target}.tar.gz'], archives
        (served / 'SHA256SUMS').write_text(''.join(
            f'{hashlib.sha256(path.read_bytes()).hexdigest()}  {path.name}\n' for path in sorted(served.iterdir())))
        handler = functools.partial(Quiet, directory=str(served))
        server = http.server.ThreadingHTTPServer(('127.0.0.1', 0), handler)
        threading.Thread(target=server.serve_forever, daemon=True).start()
        try:
            env = {'VENDETTA_RELEASE_URL': f'http://127.0.0.1:{server.server_address[1]}', 'TMPDIR': str(root)}
            folder = Path(sh('download_binaries v0 core telegram', env=env).stdout.strip())
            have = sorted(path.name for path in folder.iterdir())
            assert 'vendetta' in have and 'vendetta-telegram' in have and 'vendetta-harness-claude' in have, have
            assert 'vendetta-discord' not in have and 'vendetta-master-autostart' not in have, have
            assert 'vendetta-dashboard' not in have and 'plugins' not in have, have
            # A plugin alone needs no core.
            folder = Path(sh('download_binaries v0 overview', env=env).stdout.strip())
            assert sorted(path.name for path in folder.iterdir()) == ['vendetta-dashboard'], list(folder.iterdir())
            # A group the release does not have is passed over.
            folder = Path(sh('download_binaries v0 nothing', env=env).stdout.strip())
            assert list(folder.iterdir()) == [], list(folder.iterdir())
            archive = served / f'vendetta-plugins-{target}.tar.gz'
            archive.write_bytes(archive.read_bytes() + b'changed')
            out = sh('download_binaries v0 telegram', env=env, success=False)
            assert 'does not match' in out.stderr, out.stderr
        finally:
            server.shutdown()


def kit():
    # The kit `vendetta plugin install` uses is the installed programs': an install that stops before
    # it replaces them puts it back.
    with tempfile.TemporaryDirectory(prefix='vendetta-kit-') as temporary:
        root = Path(temporary)
        folder = root / "it's data/vendetta"
        release = root / 'release'
        release.mkdir()

        def get(version, script):
            (release / 'install.sh').write_text(f'# {version}\n{script}\n')
            subprocess.run(['tar', '-czf', 'vendetta-kit.tar.gz', 'install.sh'], cwd=release, check=True)
            archive = release / 'vendetta-kit.tar.gz'
            (release / 'SHA256SUMS').write_text(f'{hashlib.sha256(archive.read_bytes()).hexdigest()}  {archive.name}\n')
            out = subprocess.run(['bash', str(ROOT / 'integrations/get.sh'), '--yes'], capture_output=True, text=True,
                                 env={**os.environ, 'HOME': str(root), 'XDG_DATA_HOME': str(folder.parent),
                                      'VENDETTA_VERSION': version, 'VENDETTA_RELEASE_URL': release.as_uri()})
            left = sorted(path.name for path in folder.iterdir()) if folder.exists() else []
            kept = (folder / 'kit/install.sh').read_text().split()[1] if 'kit' in left else None
            return out.returncode, kept, left

        runs = 'grep -q "^# $2" "$(dirname "$0")/install.sh" && [ "$1 $3" = "--release --yes" ]'
        assert get('v1', runs) == (0, 'v1', ['kit'])
        assert get('v2', 'exit 3') == (3, 'v1', ['kit'])
        assert get('v2', 'kill -TERM $PPID; exit 1')[1:] == ('v1', ['kit'])
        assert get('v2', runs) == (0, 'v2', ['kit'])
        places = 'mkdir -p "$HOME/.local/bin"; echo > "$HOME/new"; mv "$HOME/new" "$HOME/.local/bin/vendetta"'
        assert get('v3', f'{places}; exit 3') == (3, 'v3', ['kit'])
        assert get('v4', 'exit 3') == (3, 'v3', ['kit'])
        assert get('v2', f'{places}; {runs}') == (0, 'v2', ['kit'])
        # An uninstall takes the kit, a purge the whole folder.
        assert get('v2', 'rm -rf "$XDG_DATA_HOME/vendetta/kit"') == (0, None, [])
        assert get('v2', runs) == (0, 'v2', ['kit'])
        assert get('v3', 'rm -rf "$XDG_DATA_HOME/vendetta"') == (0, None, [])


def main():
    every_binary_in_one_group()
    defaults_detect()
    resolve()
    entries()
    removal_and_record()
    picker()
    release()
    kit()
    print("PASS install.sh plugin groups")


if __name__ == "__main__":
    main()
