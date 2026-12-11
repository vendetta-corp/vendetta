#!/usr/bin/env python3
"""Check the installed chooser on the current tmux server using only owned sessions."""
import argparse
import base64
import re
import fcntl
import json
import os
from pathlib import Path
import pty
import select
import shlex
import struct
import subprocess
import tempfile
import termios
import time
import zlib

import owned_worker
from fixtures import pane_input  # noqa: E402

BOOT = Path('/proc/sys/kernel/random/boot_id').read_text().strip()

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("--kitty", action="store_true", help="Check Kitty graphics passthrough and cleanup")
parser.add_argument("--binary", type=Path, default=Path.home() / ".local/bin/vendetta")
args = parser.parse_args()
BINARY = args.binary
TUI = BINARY.with_name('vendetta-tui')
SESSION = f"codex-tui-vendetta-live-{os.getpid()}"
# Provider badges in text and Nerd Font form, for whichever agents are live.
BADGES = ("Codex", "pi", "Claude", "OpenCode", "Antigravity",
          "\uec81", "\ue22c", "\U0010eeee", "\uec82", "\uf121", "\uf135")
ENV = {**os.environ, "TERM": "xterm-kitty" if args.kitty else "xterm-256color"}
ENV.pop("TMUX", None)
ENV.pop("TMUX_PANE", None)
SOCKET = subprocess.check_output(["tmux", "display-message", "-p", "#{socket_path}"], text=True).strip()
wire = bytearray()
master, slave = pty.openpty()
client = None
owned = False


def tmux(*args):
    return subprocess.check_output(["tmux", "-S", SOCKET, *args], env=ENV, text=True).rstrip("\n")


def drain():
    while select.select([master], [], [], 0)[0]:
        try:
            wire.extend(os.read(master, 65536))
        except OSError:
            break


def wait_for(fn, description, timeout=12):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        drain()
        result = fn()
        if result:
            return result
        time.sleep(0.08)
    raise AssertionError(description() if callable(description) else description)


def screen(ansi=False):
    return tmux("capture-pane", *(["-e"] if ansi else []), "-p", "-t", chooser).replace("\u00a0", " ")


def key(*keys):
    tmux("send-keys", "-t", chooser, *keys)
    pane_input.read_by(tmux, chooser)
    drain()


def raw(data):
    os.write(master, data)
    # Keep consuming terminal output while keys are separated. A blocked PTY
    # otherwise batches Escape and the next key into a spurious Alt chord.
    deadline = time.monotonic() + 0.3
    while time.monotonic() < deadline:
        drain()
        time.sleep(0.01)


def current():
    records = tmux("list-clients", "-F", "#{client_name}\x1f#{pane_id}").splitlines()
    return next((record.split("\x1f")[1] for record in records if record.split("\x1f")[0] == client_name), None)


with tempfile.TemporaryDirectory(prefix="vendetta-live-") as temp:
    try:
        size = tmux("list-clients", "-F", "#{client_width} #{client_height}").splitlines()
        width, height = map(int, size[0].split()) if size else (160, 44)
        # This scenario asserts full-layout chrome. Keep the owned client large
        # enough even when the first live client is a phone-sized terminal.
        width, height = max(width, 160), max(height, 44)
        fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", height, width, 0, 0))
        home = tmux("new-session", "-d", "-P", "-F", "#{pane_id}", "-s", SESSION,
                    "-x", str(width), "-y", str(height), "-n", "home", "sleep", "300")
        owned = True

        def controlling_terminal():
            os.setsid()
            fcntl.ioctl(slave, termios.TIOCSCTTY, 0)

        tty = os.ttyname(slave)
        client = subprocess.Popen(["tmux", "-S", SOCKET, "attach-session", "-t", SESSION],
                                  stdin=slave, stdout=slave, stderr=slave, env=ENV,
                                  preexec_fn=controlling_terminal)
        client_name = wait_for(lambda: next((line for line in tmux("list-clients", "-F", "#{client_name}").splitlines()
                                             if line == tty), None), "temporary client did not attach")
        command = [str(TUI), "--socket", SOCKET, "--client", client_name, "--focus", "tree"]
        chooser = tmux("new-window", "-P", "-F", "#{pane_id}", "-t", SESSION + ":", "-n", "chooser", *command)
        tmux("switch-client", "-c", client_name, "-t", chooser)
        wait_for(lambda: "VENDETTA" in screen() and "AGENTS" in screen(), "installed default view did not render")
        snapshot = json.loads(subprocess.check_output([str(BINARY), "--socket", SOCKET, "snapshot"], text=True))
        agents = [agent for pane in snapshot for agent in pane["agents"]]
        if agents:
            def shown_rows():
                # Folded tab rows, left of the panels beside them. Project rows have no
                # fold in the projects view, and pane rows none in either.
                return [line.split("││")[0] for line in screen().splitlines() if "▸" in line or "\ueab6" in line]

            def titled(rows):
                return any(agent["title"] and any(agent["title"] in row for row in rows) for agent in agents)

            def ready():
                # The Master's project is first; a live list can fill the screen around
                # the owned session the chooser opens on with exited rows.
                key("Home")
                rows = shown_rows()
                # The installed default, the projects view, shows one project's agents
                # at a time, beneath the projects: walk them.
                projects = re.search(r"Projects\s+\d+/(\d+)", screen())
                for _ in range(int(projects[1]) - 1 if projects else 0):
                    if titled(rows):
                        break
                    key("Down")
                    rows += shown_rows()
                return rows if any(any(badge in row for badge in BADGES) for row in rows) else None
            rows = wait_for(ready, "live agent rows missing", timeout=40)
            assert all("└" not in row and "\uea85" not in row for row in rows)
            assert titled(rows), rows
            assert any(any(badge in row[:24] for badge in BADGES) for row in rows)
            assert all("WAITING" not in row and "RUNNING" not in row for row in rows)
        print(f"PASS live server: {len(agents)} agents, default tab depth, provider/status badges beside titles")

        if len({pane["session"] for pane in snapshot if pane["agents"]}) > 1:
            def selected_project():
                for line in screen().splitlines():
                    # A project header: folded or open in the tree, with no fold in the projects view.
                    match = re.match(r"^│[›\uf0da]\s+[0-9a-z]+ {3}(?:[▾▸\ueab4\ueab6] )?(.*?) {2,}", line)
                    if match:
                        return match[1]
                return None

            key("Home")
            first_project = wait_for(selected_project, "first live project was not selected")
            raw(b"\t")
            wait_for(lambda: selected_project() not in (None, first_project), f"Tab did not select the next live project (from {first_project!r})")
            assert current() == chooser, "Tab opened a project instead of selecting it"
            raw(b"\x1b[Z")
            wait_for(lambda: selected_project() == first_project, "Shift+Tab did not return to the previous project")
            assert current() == chooser, "Shift+Tab opened a project instead of selecting it"
            print("PASS Tab/Shift+Tab select project headers on the live server")

        if args.kitty:
            def image_data():
                completed = {}
                current_image = None
                for match in re.finditer(rb"\x1b_G([^;]*);([^\x1b]*)\x1b\\", wire):
                    metadata, chunk = match.groups()
                    fields = dict(field.split(b"=", 1) for field in metadata.split(b",") if b"=" in field)
                    if fields.get(b"a") == b"T":
                        current_image = (fields, bytearray())
                    if current_image is None:
                        continue
                    current_image[1].extend(chunk)
                    if fields.get(b"m", b"0") == b"0":
                        first, encoded = current_image
                        assert first.get(b"o") in (None, b"z"), "unsupported Kitty compression"
                        pixels = base64.b64decode(encoded, validate=True)
                        if first.get(b"o") == b"z":
                            pixels = zlib.decompress(pixels)
                        completed[first[b"i"]] = (first, pixels)
                        current_image = None
                return completed

            def image_ids():
                return set(image_data())

            wait_for(lambda: len(image_ids()) == 2 and "\U0010eeee" in screen(), "provider graphics not transmitted and placed")
            uploaded_ids = image_ids()
            colors = set()
            for metadata, pixels in image_data().values():
                assert metadata[b"f"] == b"32"
                assert len(pixels) == int(metadata[b"s"]) * int(metadata[b"v"]) * 4, "invalid RGBA image dimensions"
                alpha = pixels[3::4]
                assert min(alpha) == 0 and max(alpha) == 255, "provider graphics lost transparency or opacity"
                colors.update(tuple(pixels[offset:offset + 3]) for offset in range(0, len(pixels), 4) if pixels[offset + 3])
            assert colors == {(203, 166, 247), (148, 226, 213)}, "provider graphic colors were not preserved"
            assert all(not a["title"].startswith(("π ", "\ue22c ")) for a in agents if a["provider"] == "omp")
            print("PASS large OpenAI/pi graphics, distinct image IDs and colors, clean omp titles")

        key("!")
        wait_for(lambda: "NEEDS YOU" in screen().splitlines()[2], "waiting filter did not activate")
        key("!")
        wait_for(lambda: "NEEDS YOU" not in screen().splitlines()[2], "waiting filter did not clear")
        key("a")
        assert "NEEDS YOU" not in screen().splitlines()[2]
        key("Escape")
        print("PASS waiting filter uses ! without intercepting a")

        key("?")
        assert "Alt+Up" in screen() and "Scroll preview up" in screen()
        key("Escape")

        fixture_script = Path(temp) / "fixture.py"
        fixture_script.write_text('''import sys, time
sys.stdout.write("\\x1b]2;Vendetta live OSC title\\x07\\x1b[?1049h\\x1b[2J\\x1b[?25l")
for count in range(900):
    sys.stdout.write("\\x1b[78;1H\\x1b[1;38;2;10;200;30;48;2;17;34;51mANSI COLOR FIXTURE 界   ")
    sys.stdout.write(f"\\x1b[0m\\x1b[79;1HLIVE FRAME {count:04}\\x1b[80;1H")
    sys.stdout.flush()
    time.sleep(0.3)
''')
        # The history check's worker lists it: it reports to that worker's state
        # folder, short enough for native bridges' sockets (tests/slot checks).
        history_state = Path(temp) / "h"
        fixture = tmux("new-window", "-d", "-P", "-F", "#{pane_id}", "-t", SESSION + ":", "-n", "fixture",
                       "env", f"XDG_STATE_HOME={history_state}", "python3", str(fixture_script))
        # Wider than any preview the client can show, so there is room to scroll.
        columns = max(200, width)
        tmux("resize-window", "-t", fixture, "-x", str(columns), "-y", "80")
        wait_for(lambda: tmux("display-message", "-p", "-t", fixture, "#{pane_title}") == "Vendetta live OSC title",
                 "OSC title did not reach tmux")
        key("Escape")  # Clear filters; Esc returns to the configured view.
        # Our non-agent terminal fixture shows only in the All view.
        for _ in range(9):
            if screen().splitlines()[2].lstrip().startswith("ALL"):
                break
            key("c")
        assert screen().splitlines()[2].lstrip().startswith("ALL"), screen()
        # The projects view searches the projects by name; the tree, every row.
        projects_view = "Projects  " in screen()
        key("/")
        query = SESSION if projects_view else f"{SESSION} {fixture}"
        tmux("send-keys", "-t", chooser, "-l", "--", query)
        key("Enter")

        def fixture_row():
            return any(fixture in line and any(icon in line for icon in ("└", "\uea85"))
                       for line in screen().splitlines())

        if projects_view:
            # The fixture's tab, listed beneath the only project left once a refresh saw it.
            wait_for(lambda: re.search(r"Projects\s+1/1 ", screen())
                     and any(": fixture" in line for line in screen().splitlines()),
                     "the search did not leave the test's project with its fixture tab")
        else:
            wait_for(fixture_row, "fixture pane row missing")
        # The only project left; in the projects view, into its agents. Its last row
        # is the fixture's pane in either view.
        key("Tab")
        key("Right")
        key("End")
        if projects_view:
            # The projects view previews only agents, and the fixture is a plain
            # terminal: history keeps the column. The tree previews any pane.
            wait_for(lambda: re.search(r"tabs / panes\s+(\d+)/\1 ", screen()), "End did not reach the fixture")
            assert "Preview" not in screen() and "ANSI COLOR FIXTURE" not in screen(), screen()
            key("q")
            preview_config = Path(temp) / "preview-config.toml"
            preview_config.write_text('tui.view = "all"\n' + owned_worker.TREE_LAYOUT)
            chooser = tmux("new-window", "-P", "-F", "#{pane_id}", "-t", SESSION + ":", "-n", "preview-chooser",
                           str(TUI), "--socket", SOCKET, "--client", client_name, "--config", str(preview_config))
            tmux("switch-client", "-c", client_name, "-t", chooser)
            wait_for(lambda: "VENDETTA" in screen(), "tree chooser did not render")
            key("/")
            tmux("send-keys", "-t", chooser, "-l", "--", f"{SESSION} {fixture}")
            key("Enter")
            key("Tab")
            key("Right")
            key("End")
        wait_for(lambda: "ANSI COLOR FIXTURE 界" in screen(), "terminal mirror missing live alternate-screen content")
        ansi = screen(True)
        assert "38;2;10;200;30" in ansi and "48;2;17;34;51" in ansi, "preview lost terminal colors"
        # Pane metadata refreshes separately from the faster terminal capture.
        wait_for(lambda: f"{columns}×80" in screen() and "Vendetta live OSC title" in screen(),
                 "preview dimensions or title did not refresh")
        before = screen()
        wait_for(lambda: screen() != before, "terminal mirror did not refresh")
        key("M-Right")
        assert f"{columns}×80 · 6," in screen(), "horizontal preview scrolling failed"
        key("V")
        assert f"{columns}×80 · 1," in screen() and any(icon in screen() for icon in ("↳", "\U000f01a4"))
        assert tmux("display-message", "-p", "-t", fixture, "#{pane_width}x#{pane_height}") == f"{columns}x80"
        tmux("resize-window", "-t", chooser, "-x", "100", "-y", str(height))
        wait_for(lambda: "Preview" not in screen(), "preview did not hide on a narrow terminal")
        tmux("resize-window", "-t", chooser, "-x", str(width), "-y", str(height))
        wait_for(lambda: "Preview" in screen(), "preview did not return after resize")
        print("PASS live OSC title, alternate screen, RGB colors, Unicode, refresh, scrolling, responsive preview")
        key("Enter")
        wait_for(lambda: current() == fixture, "live pane navigation failed")

        if args.kitty:
            wait_for(lambda: uploaded_ids.issubset(set(re.findall(rb"a=d,d=I,i=(\d+)", wire))), "provider images were not released on close")

        # History uses only an owned target and a temporary state directory.
        history_dir = history_state / "vendetta/history"
        # The worker takes only a private state folder.
        (history_state / "vendetta").mkdir(mode=0o700, parents=True)
        history_dir.mkdir()
        history_server = tmux("display-message", "-p", "#{socket_path},#{pid}")
        server_stat = Path("/proc/" + history_server.rsplit(",", 1)[1] + "/stat").read_text()
        history_server += "," + server_stat.rsplit(")", 1)[1].split()[19]
        history_server += "," + Path("/proc/sys/kernel/random/boot_id").read_text().strip()
        history_pid = int(tmux("display-message", "-p", "-t", fixture, "#{pane_pid}"))
        history_start = Path(f"/proc/{history_pid}/stat").read_text().rsplit(")", 1)[1].split()[19]
        tmux("select-pane", "-t", fixture, "-T", "History live fixture")
        history_entry = dict(boot=BOOT, server=history_server,
            pane=fixture, tmux_session=tmux("display-message", "-p", "-t", fixture, "#{session_id}"), provider="codex", pid=history_pid, process_start=history_start, session_id="history-fixture",
            state="input", detail="Question needs an answer", updated_ms=int(time.time() * 1000),
            title="History live fixture", project=SESSION, tab="fixture")
        (history_dir.parent / f"{history_pid}.json").write_text(json.dumps(history_entry))
        older_entry = {**history_entry, "updated_ms": history_entry["updated_ms"] - 1000,
                       "state": "running", "detail": "Working"}
        (history_dir / "fixture.json").write_text(json.dumps([older_entry, history_entry]))
        # The chooser reads history through a worker: an owned one on the same
        # temporary state, watching this server. It has no plugins and sends
        # no notifications.
        history_config = Path(temp) / "history-worker.toml"
        history_config.write_text(f"[plugins.terminal-tmux]\nsocket = {json.dumps(SOCKET)}\n")
        # The tree and history over a preview, whatever the owner's own layout;
        # Enter on an agent goes to its pane.
        history_tui = Path(temp) / "history-tui.toml"
        history_tui.write_text('tui.enter = "pane"\n' + owned_worker.TREE_LAYOUT)
        history_env = {**os.environ, "XDG_STATE_HOME": str(history_state)}
        history_env.pop("VENDETTA_CONFIG", None)
        with owned_worker.worker(BINARY, SOCKET, history_config, history_env, Path(temp) / "history-worker.log"):
            chooser = tmux("new-window", "-P", "-F", "#{pane_id}", "-t", SESSION + ":", "-n", "history-chooser",
                           # It opens on the live server, so it gets the owned worker's folders.
                           "env", *(f"{name}={value}" for name, value in history_env.items() if name.startswith("XDG_")),
                           str(TUI), "--socket", SOCKET, "--client", client_name, "--config", str(history_tui))
            tmux("switch-client", "-c", client_name, "-t", chooser)
            wait_for(lambda: "Activity history" in screen() and "History live fixture" in screen(),
                     lambda: "live history fixture missing:\n" + screen() + "\n" + (Path(temp) / "history-worker.log").read_text(errors="replace")[-3000:])
            key("g")
            key("Home")
            # Other observed agents may be newer; search isolates our recorded request.
            key("/")
            tmux("send-keys", "-t", chooser, "-l", "--", "History live fixture")
            key("Enter")
            wait_for(lambda: re.search(r"Activity history\s+1/1", screen()), "live history did not dedupe the agent's events")
            key("0")
            pane_input.quiet()
            assert current() == chooser, "history hint opened before confirmation"
            wait_for(lambda: "ANSI COLOR FIXTURE 界" in screen(), "live history preview did not follow selection")
            tmux("resize-window", "-t", chooser, "-x", "40", "-y", "24")
            # Compact, one list over history: the tree's, or the projects view's projects
            # or one project's agents.
            wait_for(lambda: any(title in screen() for title in ("Sessions", "Projects", SESSION))
                     and "History" in screen() and "VENDETTA" not in screen(), "live compact layout missing")
            assert "Preview" not in screen() and "/History live fixture" in screen()
            key("g")
            key("g")
            key("0")
            pane_input.quiet()
            assert current() == chooser, "compact history hint opened before confirmation"
            tmux("resize-window", "-t", chooser, "-x", str(width), "-y", str(height))
            wait_for(lambda: "VENDETTA" in screen() and "ANSI COLOR FIXTURE 界" in screen(), "live resize lost history selection or preview")
            key("Enter")
            wait_for(lambda: current() == fixture, lambda: f"live history opened {current()}, not {fixture}:\n{screen()}")
            print("PASS live history focus, search, jump confirmation, compact resizing, terminal preview, and exact target")

        # Keep all direct-jump targets visible for the 18-row alphabet test.
        jump_config = Path(temp) / "jump-config.toml"
        # All sessions: the jump targets are plain terminals, not agents.
        jump_config.write_text('tui.view = "all"\n[tui.history]\nenabled = false\n' + owned_worker.TREE_LAYOUT)
        command = [str(TUI), "--socket", SOCKET, "--client", client_name, "--config", str(jump_config)]
        chooser = tmux("new-window", "-P", "-F", "#{pane_id}", "-t", SESSION + ":", "-n", "chooser", *command)
        tmux("switch-client", "-c", client_name, "-t", chooser)
        wait_for(lambda: "VENDETTA" in screen(), "direct-jump chooser did not render")
        jump_panes = []
        for index in range(6):
            jump_target = tmux("new-window", "-d", "-P", "-F", "#{pane_id}", "-t", SESSION + ":",
                               "-n", f"jump-{index}", "sleep", "300")
            jump_panes.append(jump_target)
        key("Escape")
        key("/")
        tmux("send-keys", "-t", chooser, "-l", "--", SESSION)
        key("Enter")
        key("+")
        key("Home")
        wait_for(lambda: any("ah" in line and "jump-5" in line for line in screen().splitlines()),
                 "live ah target did not render")

        def selected_position(position):
            wait_for(lambda: re.search(r"Projects / tabs / panes\s+" + str(position) + r"/", screen().splitlines()[3]),
                     f"live selection did not reach row {position}")
            assert any(re.match(r"^│[›\uf0da]\s+0\s", line) for line in screen().splitlines()), "selection did not become hint 0"
            assert current() == chooser, "relative hint opened the target before Enter"

        key("5")
        selected_position(6)
        key("1")
        selected_position(7)
        key("1")
        selected_position(8)
        wait_for(lambda: f"Preview · {jump_panes[0]}" in screen(), "relative navigation did not update the live preview")
        key("Home")
        key("1")
        selected_position(2)
        key("Home")
        key("a")
        wait_for(lambda: "a█" in screen(), "a did not start the live jump")
        assert "NEEDS YOU" not in screen().splitlines()[2]
        key("h")
        selected_position(18)
        assert "Type the hint" not in screen(), "ah did not return to navigation"
        key("Enter")
        wait_for(lambda: current() == jump_target, "Enter did not open the selected live target")
        print("PASS relative 5/1/1 and ah hints update selection and preview; Enter opens on the live server")

        # Exercise the installed global Alt+s binding through a real client PTY.
        tmux("switch-client", "-c", client_name, "-t", home)
        drain()
        wire.clear()
        raw(b"\x1bs")
        wait_for(lambda: b"VENDETTA" in wire, "installed Alt+s popup failed")
        if args.kitty:
            wait_for(lambda: len(image_ids()) == 2, "popup swallowed a provider icon transmission")
        wire.clear()
        raw(b"\x1b")
        # Escape shows every project, the non-agent fixture's too. Pause before
        # typing: Escape and "/" in one read are Alt+/, and the search would
        # then arrive as commands.
        time.sleep(0.5)  # sleep-ok: Escape alone, not Alt+/ with the search after; the popup is no pane to watch
        # The projects view searches the projects by name; the tree, every row.
        raw(b"/" + (SESSION if projects_view else f"{SESSION} {fixture}").encode())
        raw(b"\r")
        # Tab to the only project; in the tree, End to its last row, the fixture's
        # pane; in the projects view, Right into its agents and search them for the
        # fixture's pane. Only the tree previews it; Enter opens it in either.
        raw(b"\t")
        raw(b"\x1b[C")
        if projects_view:
            # Later steps added tabs to the project: search its agents for the fixture's pane.
            time.sleep(0.5)  # sleep-ok: the project's agents, which Right opens, must show before "/" searches them; the popup is no pane to watch
            raw(b"/" + fixture.encode())
            raw(b"\r")
        else:
            raw(b"\x1b[F")
        if not projects_view:
            wait_for(lambda: b"ANSI COLOR FIXTURE" in wire, "popup fixture preview missing")
        raw(b"\r")
        try:
            wait_for(lambda: current() == fixture, "Alt+s popup did not navigate its originating client")
        except AssertionError:
            print("POPUP TARGET", fixture, "ACTUAL", current())
            replay = Path(temp) / "popup.ansi"
            replay.write_bytes(wire)
            replay_pane = tmux("new-window", "-d", "-P", "-F", "#{pane_id}", "-t", SESSION + ":", "-n", "replay", "sh -c " + shlex.quote("cat " + shlex.quote(str(replay)) + "; sleep 10"))
            time.sleep(0.5)  # sleep-ok: the replay window draws before its capture (diagnostics after a failure)
            print("POPUP SCREEN", tmux("capture-pane", "-p", "-t", replay_pane, "-S", "0", "-E", "10"))
            raise
        print("PASS installed Alt+s binding, search, and exact pane jump on the live server")

        tmux("switch-client", "-c", client_name, "-t", home)
        drain()
        wire.clear()
        raw(b"\x1bd")
        wait_for(lambda: b"VENDETTA" in wire and b"Activity history" in wire, "installed Alt+d popup failed")
        raw(b"g")  # History starts focused; switch to the tree for our non-agent fixture.
        wire.clear()
        raw(b"\x1b")
        time.sleep(0.5)  # sleep-ok: Escape alone, not Alt+/ with the search after; the popup is no pane to watch
        raw(b"/" + (SESSION if projects_view else f"{SESSION} {fixture}").encode())
        raw(b"\r")
        raw(b"\t")
        raw(b"\x1b[C")
        if projects_view:
            time.sleep(0.5)  # sleep-ok: the project's agents, which Right opens, must show before "/" searches them; the popup is no pane to watch
            raw(b"/" + fixture.encode())
            raw(b"\r")
        else:
            raw(b"\x1b[F")
        if not projects_view:
            wait_for(lambda: b"ANSI COLOR FIXTURE" in wire, "Alt+d did not return to the list from history focus")
        raw(b"\r")
        wait_for(lambda: current() == fixture, "Alt+d popup did not navigate its originating client")
        print("PASS installed Alt+d binding, initial history focus, and return to tree navigation")

        # The installed Alt+w binding opens the overview alone; Escape closes it.
        tmux("switch-client", "-c", client_name, "-t", home)
        drain()
        wire.clear()
        raw(b"\x1bw")
        # The dashboard plugin's page: its lanes.
        wait_for(lambda: b"Overview" in wire and any(mark in wire for mark in (
            b"Needs you", b"Working", b"Ready")), "installed Alt+w overview popup failed")
        overview = ["pgrep", "-f", "--", f"--overview .*--client {re.escape(client_name)}( |$)"]
        assert subprocess.run(overview, capture_output=True).returncode == 0, "no overview chooser runs"
        raw(b"\x1b")
        wait_for(lambda: subprocess.run(overview, capture_output=True).returncode != 0,
                 "Escape did not close the Alt+w overview")
        print("PASS installed Alt+w binding opens the overview and Escape closes it")

    finally:
        if client:
            subprocess.run(["tmux", "-S", SOCKET, "detach-client", "-t", tty], env=ENV, capture_output=True)
        if owned:
            subprocess.run(["tmux", "-S", SOCKET, "kill-session", "-t", "=" + SESSION], env=ENV, capture_output=True)
        if client:
            # A detached client still writes its last output: read it, or it blocks.
            deadline = time.monotonic() + 10
            while client.poll() is None and time.monotonic() < deadline:
                drain()
                time.sleep(0.05)
            if client.poll() is None:
                client.kill()
                client.wait(timeout=5)
        os.close(master)
        os.close(slave)
