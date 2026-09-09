#!/usr/bin/env python3
"""Persistent activity history and navigation on an isolated tmux server."""
import fcntl
import os
from pathlib import Path
import pty
import re
import select
import shlex
import struct
import subprocess
import tempfile
import termios
import time

ROOT = Path(__file__).resolve().parents[1]
BINARY = ROOT / "target/release/muxscope"
SERVER = f"codex-tui-muxscope-history-{os.getpid()}"
ENV = {**os.environ, "TERM": "xterm-256color"}
ENV.pop("TMUX", None)
wire = bytearray()


def tmux(*args):
    return subprocess.check_output(["tmux", "-L", SERVER, *args], env=ENV, text=True).strip()


def wait_for(fn, description, timeout=8):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        drain()
        result = fn()
        if result:
            return result
        time.sleep(0.06)
    raise AssertionError(description)


def drain():
    while select.select([master], [], [], 0)[0]:
        try:
            wire.extend(os.read(master, 65536))
        except OSError:
            break


def screen():
    return tmux("capture-pane", "-p", "-t", chooser)


def key(*keys):
    tmux("send-keys", "-t", chooser, *keys)
    time.sleep(0.16)  # Separate Escape from following characters (Alt encoding).
    drain()


def text(value):
    tmux("send-keys", "-t", chooser, "-l", "--", value)
    time.sleep(0.16)


def current():
    return tmux("display-message", "-p", "-c", client_name, "#{session_name}:#{window_name}:#{pane_id}")


master, slave = pty.openpty()
fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", 44, 160, 0, 0))
client = None
with tempfile.TemporaryDirectory(prefix="muxscope-smoke-") as temp:
    config = Path(temp) / "config.toml"
    try:
        tmux("-f", "/dev/null", "new-session", "-d", "-s", "alpha", "-n", "editor", "sleep 300")
        first = tmux("display-message", "-p", "-t", "alpha:editor", "#{pane_id}")
        second = tmux("split-window", "-h", "-t", first, "-P", "-F", "#{pane_id}", "sleep 300")
        tmux("new-window", "-t", "alpha:", "-n", "server", "sleep 300")
        tmux("new-session", "-d", "-s", "beta", "-n", "terminal", "sleep 300")
        tmux("new-session", "-d", "-s", "chooser-home", "-n", "home", "sleep 300")
        socket = tmux("display-message", "-p", "#{socket_path}")

        def controlling_terminal():
            os.setsid()
            fcntl.ioctl(slave, termios.TIOCSCTTY, 0)

        client = subprocess.Popen(["tmux", "-L", SERVER, "attach-session", "-t", "chooser-home"],
                                  stdin=slave, stdout=slave, stderr=slave, env=ENV,
                                  preexec_fn=controlling_terminal)
        client_name = wait_for(lambda: tmux("list-clients", "-F", "#{client_name}"), "no test client")

        import json
        history_dir = Path(temp) / "state" / "muxscope" / "history"
        history_dir.mkdir(parents=True)
        ENV["XDG_STATE_HOME"] = str(Path(temp) / "state")
        server = tmux("display-message", "-p", "#{socket_path},#{pid}")
        beta = tmux("display-message", "-p", "-t", "beta:terminal", "#{pane_id}")
        server_stat = Path("/proc/" + server.rsplit(",", 1)[1] + "/stat").read_text()
        server += "," + server_stat.rsplit(")", 1)[1].split()[19]
        now = int(time.time() * 1000)
        entries = []
        for target, state, detail, when in [
            (first, "input", "Question needs an answer", now),
            (beta, "idle", "Interrupted", now - 1000),
            (second, "approval", "Permission: exec_command", now - 2000),
        ]:
            pid = int(tmux("display-message", "-p", "-t", target, "#{pane_pid}"))
            start = Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)[1].split()[19]
            tmux("select-pane", "-t", target, "-T", "History task")
            entries.append(dict(server=server, pane=target, tmux_session=tmux("display-message", "-p", "-t", target, "#{session_id}"), provider="codex", pid=pid,
                process_start=start, session_id="fixture", state=state, detail=detail,
                updated_ms=when, title="History task", project="alpha", tab="editor"))

        def update_agent(entry):
            (history_dir.parent / f'{entry["pid"]}.json').write_text(json.dumps(entry))

        for entry in entries:
            update_agent(entry)
        # Journals must not resurrect exited agents, reused PIDs, or closed panes.
        entries.extend([
            {**entries[0], "pid": 42424242, "title": "Stale exited agent"},
            {**entries[0], "process_start": "previous lifetime", "title": "Stale reused PID"},
            {**entries[0], "pid": 42424243, "pane": "%99999", "title": "Stale closed pane"},
        ])
        journal = history_dir / "fixture.json"
        journal.write_text(json.dumps(entries))

        def open_history(extra="", width=160, height=44, compact=False, focus=None):
            global chooser
            config.write_text('view = "all"\nicons = "text"\nrefresh_ms = 250\n' + extra)
            command = ["env", "XDG_STATE_HOME=" + str(Path(temp) / "state"), str(BINARY), "--socket", socket, "--client", client_name, "--config", str(config)]
            if focus:
                command.extend(['--focus', focus])
            chooser = tmux("new-window", "-P", "-F", "#{pane_id}", "-t", "chooser-home:", "-n", "chooser", *command)
            tmux("switch-client", "-c", client_name, "-t", chooser)
            tmux("resize-window", "-t", chooser, "-x", str(width), "-y", str(height))
            if compact:
                wait_for(lambda: "Sessions" in screen() and "History" in screen() and "○ alpha:0" in screen(), "compact history did not load")
                return
            wait_for(lambda: "MUXSCOPE" in screen() and (height < 15 or ("Activity history" in screen() and "History task" in screen())), "history did not load persisted activity")

        def history_selected(position):
            wait_for(lambda: re.search(r"Activity history\s+" + str(position) + r"/", screen()), "wrong history selection")
            assert current().endswith(chooser), "history hint opened before confirmation"

        open_history()
        assert "Projects / tabs / panes" in screen() and "Preview" in screen()
        assert "History task" in screen() and "exec_command" in screen()
        assert "Stale" not in screen(), "history resurrected agents absent from the live monitor"
        assert "Activity history  1/3" in screen(), screen()
        for label in ("asked for input", "started working", "requested permission"):
            assert label not in screen(), label
        key("g")
        key("1")
        history_selected(2)
        wait_for(lambda: f"Preview · {beta}" in screen(), "history selection did not update preview")
        key("1")
        history_selected(3)
        key("g")
        key("1")
        history_selected(3)  # Tree navigation preserves the history selection.
        key("g")
        key("Home")
        key("Tab")
        history_selected(2)
        key("BTab")
        history_selected(1)  # Previous different project is alpha.
        key("Home")
        key("!")
        wait_for(lambda: "Activity history  1/2" in screen(), "needs-you filter kept non-attention history")
        key("1")
        history_selected(2)
        key("Enter")
        wait_for(lambda: current().endswith(second), "history jump did not open its exact pane")
        print("PASS history focus, relative hints, previews, project navigation, needs-you filter, and exact pane jump")

        open_history()
        key("g")
        key("1")
        history_selected(2)
        entries.insert(0, {**entries[0], "updated_ms": now + 1000, "state": "idle", "detail": "Interrupted"})
        update_agent(entries[0])
        journal.write_text(json.dumps(entries))
        history_selected(2)
        wait_for(lambda: f"Preview · {beta}" in screen(), "new activity moved the selected target")
        assert "Activity history  2/3" in screen(), 'duplicate events remained in history'
        # A newer turn updates the selected row without moving it to the top.
        entries.insert(0, {**next(entry for entry in entries if entry['pane'] == beta),
                           "updated_ms": now + 2000, "state": "input", "detail": "Question needs an answer"})
        update_agent(entries[0])
        journal.write_text(json.dumps(entries))
        history_selected(2)
        wait_for(lambda: f"Preview · {beta}" in screen(), "updated event lost the selected agent")
        assert "Activity history  2/3" in screen()
        key("!")
        wait_for(lambda: re.search(r"Activity history\s+\d/2", screen()), "needs-you filter revived an older request")
        assert "○ alpha" not in screen().split('Activity history', 1)[1]
        key("!")
        key("Home")
        key("a")  # No letter label exists in this small list; remain in normal mode.
        key("/")
        text("permission")
        key("Enter")
        wait_for(lambda: "Activity history  1/1" in screen(), "history search did not match the activity")
        key("Escape")
        key("q")
        print("PASS one latest event per agent, fixed order and selection across turns, request filtering, and search")

        open_history('confirm_jumps = false\n[keys]\nfocus_history = ["F4"]\n')
        key("F4")
        key("1")  # Alpha's latest interruption follows beta's new question.
        wait_for(lambda: current().endswith(first), "remapped history focus / immediate hint failed")

        open_history(width=40, height=24, compact=True)
        compact_screen = screen()
        assert "alpha" in compact_screen and "○ alpha:0" in compact_screen
        for auxiliary in ("MUXSCOPE", "Preview", "Projects / tabs / panes", "Activity history", "move", "exec_command", "question", "approval", "working", "paused"):
            assert auxiliary not in compact_screen, auxiliary
        key("g")
        key("Home")
        key("0")  # Beta's latest question is first after deduplication.
        assert any(re.match(r"^[›]\s+0\s", line) and "beta:" in line for line in screen().splitlines()), screen()
        assert current().endswith(chooser)
        key("?")
        wait_for(lambda: "Move down" in screen(), "compact help missing shortcuts")
        key("End")
        wait_for(lambda: "Esc returns." in screen(), "compact help cannot reach its final line")
        key("Home")
        wait_for(lambda: "Move down" in screen(), "compact help cannot return to its first line")
        key("Escape")
        key("/")
        text("permission")
        key("Enter")
        key("0")
        wait_for(lambda: "/permission" in screen() and "! alpha:0" in screen(), "compact search lost its query or activity")
        print("Phone-sized capture (40 × 24):\n" + screen())
        tmux("resize-window", "-t", chooser, "-x", "160", "-y", "44")
        wait_for(lambda: "MUXSCOPE" in screen() and f"Preview · {second}" in screen(), "resize lost selected history target or preview")
        tmux("resize-window", "-t", chooser, "-x", "40", "-y", "24")
        wait_for(lambda: "History" in screen() and "MUXSCOPE" not in screen(), "compact layout did not return")
        key("Enter")
        wait_for(lambda: current().endswith(second), "compact history opened the wrong pane")
        open_history('[compact]\nmode = "always"\n', compact=True)
        assert "MUXSCOPE" not in screen() and "Preview" not in screen()
        key("q")
        print("PASS compact startup, history hints, search, scrollable help, resizing, forced mode, and exact pane jump")

        open_history('[compact]\nmode = "never"\n', width=80, height=12)
        key("g")
        wait_for(lambda: "Activity history" in screen() and "Projects / tabs / panes" not in screen(), "short terminal did not switch list areas")
        key("Home")
        key("End")  # Permission entry for second pane.
        tmux("respawn-pane", "-k", "-t", second, "sleep 300")
        wait_for(lambda: re.search(r"Activity history\s+\d/2", screen()), "exited agent remained in history")
        assert "(closed)" not in screen() and "Stale" not in screen()
        tmux("kill-pane", "-t", second)
        key("q")
        print("PASS remapped history key, immediate jumps, short-terminal layout, and exited-agent removal")
        for extra, focus in [('focus = "history"\n', None), ('focus = "tree"\n', 'history')]:
            open_history(extra, focus=focus)
            key('1')
            history_selected(2)
            key('q')
        print('PASS configured history focus and CLI override')
    finally:
        # This unique server contains only sessions created by this test.
        subprocess.run(["tmux", "-L", SERVER, "kill-server"], env=ENV, capture_output=True)
        if client:
            client.wait(timeout=5)
        os.close(master)
        os.close(slave)
