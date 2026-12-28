#!/usr/bin/env python3
"""Persistent live/exited history, navigation, restore and delete on an owned server."""
import contextlib
import fcntl
import json
import os
from pathlib import Path
import pty
import re
import select
import shlex
import struct
import subprocess
import sys
import tempfile
import termios
import time

from tmux_control import assert_native_launch
import owned_worker
from fixtures import pane_input  # noqa: E402
from fixtures import build  # noqa: E402
from fixtures import chooser_rows  # noqa: E402

BOOT = Path('/proc/sys/kernel/random/boot_id').read_text().strip()

ROOT = Path(__file__).resolve().parents[1]
BINARY = build.BIN / 'vendetta'
TUI = BINARY.with_name('vendetta-tui')
SERVER = f"codex-tui-vendetta-history-{os.getpid()}"
ENV = {**os.environ, "TERM": "xterm-256color"}
ENV.pop("TMUX", None)
ENV.pop("OPENCODE_PERMISSION", None)
ENV.pop("VENDETTA_NATIVE_FIXTURE", None)
# This scenario verifies gray archive rendering even under a colorless CI runner.
ENV.pop("NO_COLOR", None)
wire = bytearray()


# Sessions start outside every repository unless a test gives one: a tmux
# session never names its project.
TMUX_CWD = None


def tmux(*args):
    return subprocess.check_output(["tmux", "-L", SERVER, *args], env=ENV, text=True, cwd=TMUX_CWD).strip()


def wait_for(fn, description, timeout=20):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        drain()
        result = fn()
        if result:
            return result
        time.sleep(0.06)
    raise AssertionError(f"{description}\n{screen()}")


def drain():
    while select.select([master], [], [], 0)[0]:
        try:
            wire.extend(os.read(master, 65536))
        except OSError:
            break


def screen():
    return tmux("capture-pane", "-p", "-t", chooser).replace("\u00a0", " ")


def key(*keys):
    tmux("send-keys", "-t", chooser, *keys)
    pane_input.read_by(tmux, chooser)
    drain()


def press(*keys):
    """As `key`, for a key whose effect the next step waits for, or after which the
    chooser quits: that wait separates it from any following key."""
    tmux("send-keys", "-t", chooser, *keys)


def text(value):
    tmux("send-keys", "-t", chooser, "-l", "--", value)
    pane_input.read_by(tmux, chooser)


def current():
    return tmux("display-message", "-p", "-c", client_name, "#{session_name}:#{window_name}:#{pane_id}")


master, slave = pty.openpty()
fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", 44, 160, 0, 0))
client = None
client_name = None
stack = contextlib.ExitStack()
with tempfile.TemporaryDirectory(prefix="vendetta-smoke-") as temp:
    # Launch-time Claude workspace trust stays in the test's own config.
    ENV["CLAUDE_CONFIG_DIR"] = str(Path(temp) / "claude-config")
    TMUX_CWD = temp
    config = Path(temp) / "config.toml"
    # Native resume commands are observed locally; never contact real providers.
    fake_bin = Path(temp) / "bin"
    fake_bin.mkdir()
    launch_log = Path(temp) / "launches.jsonl"
    fake_provider = fake_bin / "provider"
    fake_provider.write_text(
        f"#!{sys.executable}\n"
        "import http.client, json, os, signal, socket as unixsocket, subprocess, sys, time\n"
        "from pathlib import Path\n"
        "socket, server_pid, session = os.environ['TMUX'].rsplit(',', 2)\n"
        "start = Path('/proc/' + server_pid + '/stat').read_text().rsplit(')', 1)[1].split()[19]\n"
        "server_key = socket + ',' + server_pid + ',' + start + ',' + Path('/proc/sys/kernel/random/boot_id').read_text().strip()\n"
        "target = subprocess.check_output(['tmux', '-S', socket, 'display-message', '-p', '-t', os.environ['TMUX_PANE'], '#{session_id}:#{window_id}.#{pane_id}'], text=True).strip()\n"
        "bridge = None\n"
        "if os.path.basename(sys.argv[0]) == 'claude':\n"
        "    identity = Path(sys.argv[sys.argv.index('--resume') + 1]).stem\n"
        f"    bridge = subprocess.Popen([{str(BINARY.with_name('vendetta-harness-claude'))!r}, 'bridge'], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=open({str(Path(temp) / 'claude-helper.log')!r}, 'w'), text=True, env={{**os.environ, 'XDG_STATE_HOME': {str(Path(temp) / 'state')!r}}})\n"
        "    bridge.stdin.write(json.dumps(dict(v=1, session_id=identity, cwd=os.getcwd())) + '\\n')\n"
        "    bridge.stdin.flush()\n"
        "    control = json.loads(bridge.stdout.readline())['control_socket']\n"
        "    sequence = 0\n"
        f"with open({str(launch_log)!r}, 'a') as log:\n"
        "    log.write(json.dumps(dict(provider=os.path.basename(sys.argv[0]), "
        "argv=sys.argv[1:], cwd=os.getcwd(), pid=os.getpid(), "
        "fixture_env=os.environ.get('VENDETTA_NATIVE_FIXTURE'), "
        "pane=os.environ['TMUX_PANE'], server_key=server_key, target=target, opencode_permission=os.environ.get('OPENCODE_PERMISSION'))) + '\\n')\n"
        "while True:\n"
        "    if bridge is None:\n"
        "        signal.pause()\n"
        "        continue\n"
        "    sequence += 1\n"
        "    body = json.dumps(dict(v=1, seq=sequence, session_id=identity, cwd=os.getcwd(), state='idle', can_submit=True, question=None, todos=None, todos_supported=False, tools=[])).encode()\n"
        "    with unixsocket.socket(unixsocket.AF_UNIX, unixsocket.SOCK_STREAM) as connection:\n"
        "        connection.settimeout(2)\n"
        "        connection.connect(control)\n"
        "        connection.sendall(('POST /state HTTP/1.1\\r\\nContent-Length: ' + str(len(body)) + '\\r\\n\\r\\n').encode() + body)\n"
        "        response = http.client.HTTPResponse(connection)\n"
        "        response.begin()\n"
        "        assert response.status == 200 and json.loads(response.read())['ok']\n"
        "    time.sleep(.5)\n"
    )
    fake_provider.chmod(0o755)
    for provider in ("codex", "omp", "claude", "opencode"):
        (fake_bin / provider).symlink_to(fake_provider)
    ENV["PATH"] = str(fake_bin) + os.pathsep + ENV["PATH"]
    workdir = Path(temp) / "project with spaces #{pane_id}"
    workdir.mkdir()
    try:
        # Each project its own repository: a tmux session never names one.
        repos = {}
        for name in ("alpha", "beta"):
            repos[name] = Path(temp) / name
            repos[name].mkdir()
            subprocess.run(["git", "init", "-q", str(repos[name])], check=True)
        # Its panes' processes report to the owned worker's state; another state's agents are never listed.
        ENV["XDG_STATE_HOME"] = str(Path(temp) / "state")
        tmux("-f", "/dev/null", "new-session", "-d", "-s", "alpha", "-c", str(repos["alpha"]), "-n", "editor", "sleep 300")
        first = tmux("display-message", "-p", "-t", "alpha:editor", "#{pane_id}")
        second = tmux("split-window", "-h", "-t", first, "-c", str(repos["alpha"]), "-P", "-F", "#{pane_id}", "sleep 300")
        tmux("new-window", "-t", "alpha:", "-c", str(repos["alpha"]), "-n", "server", "sleep 300")
        tmux("new-session", "-d", "-s", "beta", "-c", str(repos["beta"]), "-n", "terminal", "sleep 300")
        tmux("new-session", "-d", "-s", "chooser-home", "-c", temp, "-n", "home", "sleep 300")
        socket = tmux("display-message", "-p", "#{socket_path}")

        def controlling_terminal():
            os.setsid()
            fcntl.ioctl(slave, termios.TIOCSCTTY, 0)

        client = subprocess.Popen(["tmux", "-L", SERVER, "attach-session", "-t", "chooser-home"],
                                  stdin=slave, stdout=slave, stderr=slave, env=ENV,
                                  preexec_fn=controlling_terminal)
        client_name = wait_for(lambda: tmux("list-clients", "-F", "#{client_name}"), "no test client")

        # Do not alter HOME or provider session directories.
        history_dir = Path(temp) / "state" / "vendetta" / "history"
        history_dir.mkdir(parents=True)
        history_dir.parent.chmod(0o700)
        # The chooser restores and deletes through the owned worker, which reads
        # provider session files from the test's own data directory.
        ENV["XDG_DATA_HOME"] = str(Path(temp) / "provider-data")
        worker_config = Path(temp) / "worker.toml"
        # Telegram with no token and the app with no device: each only says which
        # chats its checkpoints bind.
        worker_config.write_text(f"[plugins.terminal-tmux]\nsocket = {socket!r}\n"
                                 '[plugins.app]\nlisten = "127.0.0.1:0"\npublic_url = "wss://127.0.0.1/v1"\n'
                                 '[plugins.telegram]\nowner_id = 1\n'
                                 'token = { env = "VENDETTA_TEST_TELEGRAM_TOKEN_UNSET" }\n'
                                 "[plugins.dashboard]\n")
        stack.enter_context(owned_worker.worker(BINARY, socket, worker_config, ENV, Path(temp) / "worker.log"))
        services = owned_worker.Control(ENV, "history-test")
        wait_for(lambda: {"app", "telegram"} <= {service["name"]
                             for service in services.call("services")["services"]},
                 "app and telegram never served bound_topics", timeout=30)
        server = tmux("display-message", "-p", "#{socket_path},#{pid}")
        beta = tmux("display-message", "-p", "-t", "beta:terminal", "#{pane_id}")
        server_stat = Path("/proc/" + server.rsplit(",", 1)[1] + "/stat").read_text()
        server += "," + server_stat.rsplit(")", 1)[1].split()[19]
        server += "," + Path("/proc/sys/kernel/random/boot_id").read_text().strip()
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
            entries.append(dict(boot=BOOT, server=server, pane=target, tmux_session=tmux("display-message", "-p", "-t", target, "#{session_id}"), provider="codex", pid=pid,
                process_start=start, session_id=f"fixture-{target.lstrip('%')}", state=state, detail=detail,
                updated_ms=when, title="History task", project="alpha", tab="editor",
                cwd=str(workdir), session_file=""))

        def update_agent(entry):
            (history_dir.parent / f'{entry["pid"]}.json').write_text(json.dumps(entry))

        for entry in entries:
            update_agent(entry)
        # Add exited fixtures later so existing navigation/filter counts stay exact.
        journal = history_dir / "fixture.json"
        owned_worker.write_journal(journal, entries)

        def open_history(extra="", width=160, height=44, compact=False, focus=None):
            global chooser
            # The worker's rows, never a snapshot of the last chooser's (tests/tmux_jump.py has
            # those): a wait here or a key after it could take rows the worker's first read then
            # replaces. A chooser saves its snapshot as it closes, so the last one closes first.
            if "chooser" in globals():
                deadline = time.monotonic() + 10
                while chooser in tmux("list-panes", "-a", "-F", "#{pane_id}").splitlines() and time.monotonic() < deadline:
                    time.sleep(.05)
            (Path(temp) / "state/vendetta/chooser-snapshot.json").unlink(missing_ok=True)
            config.write_text('tui.view = "all"\nicons = "text"\ntui.refresh_ms = 250\n' + extra + '\n'
                              + owned_worker.TREE_LAYOUT)
            command = ["env", "XDG_STATE_HOME=" + str(Path(temp) / "state"), str(TUI), "--socket", socket, "--client", client_name, "--config", str(config), "--picker"]
            if focus:
                command.extend(['--focus', focus])
            chooser = tmux("new-window", "-P", "-F", "#{pane_id}", "-t", "chooser-home:", "-n", "chooser", *command)
            tmux("switch-client", "-c", client_name, "-t", chooser)
            # Keys go only to the chooser as drawn at its new size: before that redraw its
            # first, smaller layout may show no history rows, and a hint key there selects nothing.
            chooser_rows.resize(tmux, wait_for, chooser, width, height)
            if compact:
                wait_for(lambda: "Sessions" in screen() and "History" in screen() and "○ alpha:0" in screen(), "compact history did not load")
                return
            # A loaded computer's worker can take a while to list the first chooser's panes.
            wait_for(lambda: "VENDETTA" in screen() and (height < 15 or re.search(r"Activity history\s+\d+/[1-9]\d*", screen())), "history did not load persisted activity",
                     timeout=60)

        def history_selected(position):
            wait_for(lambda: re.search(r"Activity history\s+" + str(position) + r"/", screen()), "wrong history selection")
            assert current().endswith(chooser), "history hint opened before confirmation"

        open_history()
        assert "Projects / tabs / panes" in screen() and "Preview" in screen()
        assert "History task" in screen() and "exec_command" in screen()
        assert "(exited)" not in screen(), "live fixtures were archived"
        assert "Activity history  1/3" in screen(), screen()
        for label in ("asked for input", "started working", "requested permission"):
            assert label not in screen(), label
        key("g")
        press("1")
        history_selected(2)
        wait_for(lambda: f"Preview · {beta}" in screen(), "history selection did not update preview")
        press("1")
        history_selected(3)
        key("g")
        key("1")
        history_selected(3)  # Tree navigation preserves the history selection.
        key("g")
        key("Home")
        press("Tab")
        history_selected(2)
        press("BTab")
        history_selected(1)  # Previous different project is alpha.
        key("Home")
        press("!")
        wait_for(lambda: "Activity history  1/2" in screen(), "needs-you filter kept non-attention history")
        press("1")
        history_selected(2)
        press("Enter")
        wait_for(lambda: current().endswith(second), "history jump did not open its exact pane")
        print("PASS history focus, relative hints, previews, project navigation, needs-you filter, and exact pane jump")

        open_history()
        press("w")
        wait_for(lambda: "Needs you" in screen() and "History task" in screen(),
                 "w did not open the dashboard's page with the live agents")
        # The selected card's agent takes the tree's keys, confirmed over the overview.
        press("S")
        wait_for(lambda: "Stop this agent?" in screen(), "S did not confirm stopping the overview's agent")
        press("Escape")
        wait_for(lambda: "Stop this agent?" not in screen() and "Needs you" in screen(),
                 "Esc did not return from the stop to the overview")
        press("x")
        wait_for(lambda: "Close 1 terminal" in screen(), "x did not confirm closing the overview's agent")
        press("Escape")
        wait_for(lambda: "Close 1 terminal" not in screen() and "Needs you" in screen(),
                 "Esc did not return from the close to the overview")
        press("Escape")
        wait_for(lambda: "Activity history" in screen() and "Needs you" not in screen(),
                 "Esc did not return from the overview to the chooser")
        press("q")
        print("PASS the overview shows the live agents on the dashboard's page, stops and closes one, and returns with Esc")

        open_history()
        key("g")
        press("1")
        history_selected(2)
        entries.insert(0, {**entries[0], "updated_ms": now + 1000, "state": "idle", "detail": "Interrupted"})
        update_agent(entries[0])
        owned_worker.write_journal(journal, entries)
        history_selected(2)
        wait_for(lambda: f"Preview · {beta}" in screen(), "new activity moved the selected target")
        assert "Activity history  2/3" in screen(), 'duplicate events remained in history'
        # A newer turn updates the selected row without moving it to the top.
        entries.insert(0, {**next(entry for entry in entries if entry['pane'] == beta),
                           "updated_ms": now + 2000, "state": "input", "detail": "Question needs an answer"})
        update_agent(entries[0])
        owned_worker.write_journal(journal, entries)
        history_selected(2)
        wait_for(lambda: f"Preview · {beta}" in screen(), "updated event lost the selected agent")
        assert "Activity history  2/3" in screen()
        press("!")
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
        press("q")
        print("PASS one latest event per agent, fixed order and selection across turns, request filtering, and search")

        open_history('tui.confirm_jumps = false\n[tui.keys]\nfocus_history = ["F4"]\n')
        key("F4")
        press("1")  # Alpha's latest interruption follows beta's new question.
        wait_for(lambda: current().endswith(first), "remapped history focus / immediate hint failed")

        open_history(width=40, height=24, compact=True)
        compact_screen = screen()
        assert "alpha" in compact_screen and "○ alpha:0" in compact_screen
        for auxiliary in ("VENDETTA", "Preview", "Projects / tabs / panes", "Activity history", "move", "exec_command", "question", "approval", "working", "paused"):
            assert auxiliary not in compact_screen, auxiliary
        key("g")
        key("Home")
        key("0")  # Beta's latest question is first after deduplication.
        wait_for(lambda: any(re.match(r"^[›]\s+0\s", line) and "beta:" in line for line in screen().splitlines()),
                 "hint 0 did not select beta's latest question")
        assert current().endswith(chooser)
        press("?")
        wait_for(lambda: "Move down" in screen(), "compact help missing shortcuts")
        press("End")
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
        wait_for(lambda: "VENDETTA" in screen() and f"Preview · {second}" in screen(), "resize lost selected history target or preview")
        tmux("resize-window", "-t", chooser, "-x", "40", "-y", "24")
        wait_for(lambda: "History" in screen() and "VENDETTA" not in screen(), "compact layout did not return")
        press("Enter")
        wait_for(lambda: current().endswith(second), "compact history opened the wrong pane")
        open_history('[tui.compact]\nmode = "always"\n', compact=True)
        assert "VENDETTA" not in screen() and "Preview" not in screen()
        press("q")
        print("PASS compact startup, history hints, search, scrollable help, resizing, forced mode, and exact pane jump")

        open_history('[tui.compact]\nmode = "never"\n', width=80, height=12)
        press("g")
        wait_for(lambda: "Activity history" in screen() and "Projects / tabs / panes" not in screen(), "short terminal did not switch list areas")
        key("Home")
        key("End")  # Permission entry for second pane.
        tmux("respawn-pane", "-k", "-t", second, "sleep 300")
        wait_for(lambda: "(exited)" in screen() and re.search(r"Activity history\s+\d/3", screen()),
                 "exited agent was not retained")
        assert f"Preview · {second}" not in screen(), "exited row previewed its replacement shell"
        before = current()
        key("0")
        pane_input.quiet()
        assert current() == before, "confirmation-mode hint navigated to the replacement process"
        tmux("kill-pane", "-t", second)
        press("q")
        print("PASS remapped history key, immediate jumps, short-terminal layout, and retained exited agent")
        for extra, focus in [('tui.focus = "history"\n', None), ('tui.focus = "tree"\n', 'history')]:
            open_history(extra, focus=focus)
            press('1')
            history_selected(2)
            press('q')
        print('PASS configured history focus and CLI override')

        # A stale pane/PID is archive metadata, not permission to open that shell.
        archive_base = {**entries[0], "state": "idle", "detail": "Interrupted",
                        "updated_ms": now + 3000}
        archives = [
            {**archive_base, "pid": 42424242, "session_id": "archive-exited",
             "title": "Archived exited agent"},
            {**archive_base, "process_start": "previous lifetime", "session_id": "archive-reused",
             "title": "Archived reused PID"},
            {**archive_base, "pid": 42424243, "pane": "%99999", "session_id": "archive-closed",
             "title": "Archived closed pane"},
        ]
        entries.extend(archives)

        def search_history(query, confirm="Enter"):
            key("Escape")
            # In order, and waited on by the search result: no pause between them.
            tmux("send-keys", "-t", chooser, "/")
            tmux("send-keys", "-t", chooser, "-l", "--", query)
            tmux("send-keys", "-t", chooser, confirm)
            wait_for(lambda: "Activity history  1/1" in screen() and query in screen(),
                     f"could not select unique history row {query!r}")

        def launches():
            if not launch_log.exists():
                return []
            return [json.loads(line) for line in launch_log.read_text().splitlines()]

        def pane_ids():
            return set(tmux("list-panes", "-a", "-F", "#{pane_id}").splitlines())

        def physical(launch, *args):
            return subprocess.check_output(["tmux", "-S", launch["server_key"].rsplit(",", 3)[0], *args],
                                           env=ENV, text=True).strip()

        def opened(launch, project):
            if not current().startswith(project + ":"):
                return False
            session = launch["target"].split(":", 1)[0]
            return (session in physical(launch, "list-clients", "-F", "#{session_id}").splitlines()
                    and current().endswith(launch["pane"])
                    and (physical(launch, "display-message", "-p", "-t", launch["target"],
                                  "#{window_zoomed_flag}") == "1"
                         or len(physical(launch, "list-panes", "-t", launch["target"],
                                         "-F", "#{pane_id}").splitlines()) == 1))

        def assert_managed(launch, project):
            pane = launch["pane"]
            location = physical(launch, "display-message", "-p", "-t", launch["target"],
                                "#{socket_path}\t#{session_id}\t#{session_name}\t#{pane_pid}").split("\t")
            assert location[0] == socket and location[2] == project, location
            assert launch["server_key"].rsplit(",", 3)[0] == socket, launch
            assert str(launch["pid"]) in tmux("list-panes", "-a", "-F", "#{pane_pid}").splitlines()
            assert physical(launch, "display-message", "-p", "-t", pane, "#{window_index}") == "0"
            owner = physical(launch, "show-options", "-wqv", "-t", pane, "@vendetta_agents")
            metadata = json.loads(physical(launch, "show-options", "-pqv", "-t", pane, "@vendetta_launch"))
            assert owner.startswith("v1-") and metadata["owner"] == owner, metadata
            assert metadata["project"] == project, metadata
            assert metadata["pid"] == int(location[3]), metadata
            start = Path(f'/proc/{metadata["pid"]}/stat').read_text().rsplit(")", 1)[1].split()[19]
            assert metadata["start"] == start, metadata
            return location[1]

        def confirm_deletion():
            wait_for(lambda: "Enter delete" in screen(), "missing explicit deletion confirmation")
            press("Enter")  # Each caller waits for what it deletes.

        def lifecycle_key(kind, *values):
            return "vendetta:" + kind + ":v1" + "".join(f"/{len(value.encode())}:{value}" for value in values)

        notifications = history_dir.parent / "notifications"
        notifications.mkdir(mode=0o700, exist_ok=True)

        def topic_checkpoint(agents):
            path = notifications / "messaging-telegram-100-200.json"
            path.write_text(json.dumps(dict(platform="telegram", account="100", owner="200",
                topics=[dict(conversation_key=lifecycle_key("conversation", entry["provider"], entry["session_id"]),
                    process_key=lifecycle_key("process", entry["boot"], entry["provider"], str(entry["pid"]), entry["process_start"]),
                    destination=dict(channel="200", thread=str(topic)), deleted=False) for entry, topic in agents])))
            path.chmod(0o600)

        def app_checkpoint(entry, chat, name):
            # Another account's checkpoint than the running app plugin's own, so its
            # router leaves the deletion request queued.
            path = notifications / "messaging-app-fixture-owner.json"
            path.write_text(json.dumps(dict(platform="app", account="fixture", owner="owner",
                topics=[dict(conversation_key=lifecycle_key("conversation", entry["provider"], entry["session_id"]),
                    process_key=lifecycle_key("process", entry["boot"], entry["provider"], str(entry["pid"]), entry["process_start"]),
                    destination=dict(channel="app", thread=chat), name=name, deleted=False)])))
            path.chmod(0o600)

        def deletion_receipts():
            return [json.loads(path.read_text()) for path in (notifications / "lifecycle").glob("*.json")]

        open_history('tui.focus = "history"\n')
        wait_for(lambda: f"Preview · {beta}" in screen(), "the newest agent is not selected")
        # Written while it is open: an open chooser keeps its order, so even newer archives
        # must not displace the first running agent. One opened later lists them first.
        owned_worker.write_journal(journal, entries)
        wait_for(lambda: "Activity history  1/6" in screen(), "exited fixtures were discarded or duplicated")
        assert f"Preview · {beta}" in screen(), "archives displaced the selected agent"
        for archived in archives:
            search_history(archived["title"])
            wait_for(lambda: "(exited)" in screen(), "archive lacks exited label")
            assert "Preview · %" not in screen(), "archive previewed a reused/closed pane"
            before = current()
            key("0")
            pane_input.quiet()
            assert current() == before, "confirmation-mode hint opened an exited conversation"
        press("q")
        print("PASS retained stale PID/closed-pane rows, running-first order, and selection without preview or launch")

        # Delete only metadata, even when the historical PID is currently reused.
        conversation_file = workdir / "retained-conversation.jsonl"
        conversation_file.write_text("owned conversation sentinel\n")
        deleted = archives[1]
        deleted["session_file"] = str(conversation_file)
        topic_checkpoint([(deleted, 777)])
        app_checkpoint(deleted, "55", "■ project / Owned app chat")
        owned_worker.write_journal(journal, entries)
        open_history('tui.focus = "history"\n')
        search_history(deleted["title"])
        panes_before = pane_ids()
        reused_pid = deleted["pid"]
        press("x")
        wait_for(lambda: "topic 777" in screen() and "archive-reused" in screen()
                 and "app chat project / Owned app chat" in screen(),
                 "confirmation did not enumerate exact conversation, Telegram topic, and app chat")
        key("Escape")
        wait_for(lambda: "topic 777" not in screen(), "Escape did not cancel the deletion")
        assert "Activity history  1/1" in screen(), "cancel deleted history"
        assert deletion_receipts() == [], "cancel wrote deletion authority"
        key("x")
        confirm_deletion()
        wait_for(lambda: "Activity history  0/0" in screen(), "x did not remove archived metadata")
        assert pane_ids() == panes_before, "history deletion closed a pane"
        os.kill(reused_pid, 0)
        assert conversation_file.read_text() == "owned conversation sentinel\n"
        # The row goes first, then each receipt is readied.
        def readied():
            found = [item for item in deletion_receipts() if item["entry"]["session_id"] == "archive-reused"]
            return found if found and all(item["state"] == "ready" for item in found) else None

        receipts = wait_for(readied, "the deletion receipts were not readied")
        assert sorted(receipt["topics"][0]["destination"]["thread"] for receipt in receipts) == ["55", "777"], receipts
        press("q")
        open_history('tui.focus = "history"\n')
        key("/")
        text(deleted["title"])
        key("Enter")
        wait_for(lambda: "Activity history  0/0" in screen(), "deleted archive resurrected on reopen")
        press("q")
        print("PASS default x, durable tombstone, live process and conversation-file preservation")

        open_history('tui.focus = "history"\n[tui.keys]\nclose = ["F6"]\n')
        search_history(archives[0]["title"])
        key("x")
        pane_input.quiet()
        assert "Activity history  1/1" in screen(), "remapping left default x enabled"
        key("F6")
        confirm_deletion()
        wait_for(lambda: "Activity history  0/0" in screen(), "remapped history deletion failed")
        press("q")

        # Live history cannot be deleted; live tree x keeps its confirmation.
        open_history('tui.focus = "history"\n')
        key("Home")

        def selected_history_row():
            lines = screen().splitlines()
            top = next(i for i, line in enumerate(lines) if "Activity history" in line)
            return next((line for line in lines[top + 1:] if "›" in line), "")

        # History lists newest first whatever the state: a newer archive can
        # lead it, so move down to the first live row.
        for _ in range(8):
            if "(exited)" not in selected_history_row():
                break
            key("Down")
        assert "History task" in selected_history_row() and "(exited)" not in selected_history_row(), screen()
        live_before = current()
        count_before = re.search(r"Activity history\s+\d/(\d+)", screen()).group(1)
        panes_before = pane_ids()
        key("x")
        pane_input.quiet()
        assert current() == live_before and pane_ids() == panes_before
        assert re.search(r"Activity history\s+\d/" + count_before, screen())
        assert launches() == [], "restore launched a currently running conversation"
        key("g")
        # Another project than the chooser's own, which it never closes.
        key("/")
        text("alpha")
        key("Enter")
        key("x")
        # Closing terminals alone says close; with conversations, delete.
        wait_for(lambda: "Enter close" in screen() or "Enter delete" in screen(),
                 "tree x lost its close confirmation")
        assert current() == live_before and pane_ids() == panes_before
        key("Escape")
        press("q")
        print("PASS configurable x, live history guards, and preserved tree close confirmation")

        # Invalid metadata must produce a visible error without any provider launch.
        rejected = [
            # Codex names a conversation only once it records one: an exited
            # Codex process without one is no conversation and not listed.
            ("Missing resume identity", {"session_id": "", "provider": "omp"}),
            ("Missing working directory", {"cwd": ""}),
            ("Missing directory on disk", {"cwd": str(workdir / "does-not-exist")}),
            ("Unsafe resume identity", {"session_id": "--latest"}),
            ("Unknown resume provider", {"provider": "unknown"}),
        ]
        for index, (title, override) in enumerate(rejected):
            invalid = {**archive_base, "pid": 42424300 + index, "pane": "%99998",
                       "session_id": f"invalid-{index}", "title": title, **override}
            (history_dir / f"invalid-{index}.json").write_text(json.dumps([invalid]))
            open_history('tui.focus = "history"\n')
            search_history(title)
            panes_before = pane_ids()
            footer_before = screen().splitlines()[-1]
            press("Enter")
            wait_for(lambda: screen().splitlines()[-1] != footer_before,
                     f"restore rejection had no visible error for {title}")
            assert current().endswith(chooser) and pane_ids() == panes_before
            assert launches() == [], f"invalid restore launched {title}"
            key("x")
            confirm_deletion()
            wait_for(lambda: "Activity history  0/0" in screen(), "invalid archive could not be deleted")
            press("q")
        print("PASS missing/unsafe resume metadata and unknown provider errors without launch")

        # Argument vectors and cwd are verified at the provider process boundary.
        # A transcript filename with spaces and shell metacharacters stays one argv.
        transcript = workdir / "omp session ; literal.jsonl"
        transcript.write_text("owned omp sentinel\n")
        claude_identity = "22222222-2222-4222-8222-222222222222"
        claude_transcript = workdir / f"{claude_identity}.jsonl"
        claude_transcript.write_text(json.dumps({
            "type": "user", "sessionId": claude_identity, "isSidechain": False,
            "cwd": str(workdir), "message": {"role": "user", "content": "Owned restore fixture"},
        }) + "\n")
        restore_cases = [
            ("codex", "codex-exact-identity", "", ["resume", "codex-exact-identity"], False, False),
            ("omp", "omp-file-identity", str(transcript), ["--resume", str(transcript)], False, True),
            ("omp", "omp-fallback-identity", "", ["--resume", "omp-fallback-identity"], False, False),
            ("claude", claude_identity, str(claude_transcript), ["--resume", str(claude_transcript)], True, False),
            ("opencode", "opencode-exact-identity", "", ["--session", "opencode-exact-identity"], False, False),
        ]
        for index, (provider, identity, session_file, expected_argv, close_original, remapped) in enumerate(restore_cases):
            name = f"restore-origin-{index}"
            original = tmux("new-session", "-d", "-P", "-F", "#{session_id}", "-s", name, "sleep 300")
            original_pane = tmux("display-message", "-p", "-t", original, "#{pane_id}")
            title = f"RestoreCase{index}Task"
            archived = {**archive_base, "provider": provider, "pid": 42424400 + index,
                        "pane": original_pane, "tmux_session": original, "project": name,
                        "title": title, "session_id": identity, "session_file": session_file}
            (history_dir / f"restore-{index}.json").write_text(json.dumps([archived]))
            preserved_session = original
            if close_original:
                tmux("kill-session", "-t", original)
                # Same name, different session: restore must not attach to the impostor.
                impostor = tmux("new-session", "-d", "-P", "-F", "#{session_id}", "-s", name, "sleep 300")
                preserved_session = impostor
            preserved_panes = tmux("list-panes", "-s", "-t", preserved_session,
                                   "-F", "#{pane_id} #{pane_pid}").splitlines()
            preserved_windows = tmux("list-windows", "-t", preserved_session, "-F", "#{window_id}").splitlines()
            extra = 'tui.focus = "history"\n'
            if remapped:
                extra += '[tui.keys]\nconfirm = ["F5"]\nclose = ["F6"]\n'
            open_history(extra)
            search_history(title, "F5" if remapped else "Enter")
            assert "(exited)" in screen()
            panes_before = pane_ids()
            if remapped:
                key("Enter")
                pane_input.quiet()
                assert len(launches()) == index, "remapping left default Enter enabled"
                assert current().endswith(chooser)
            press("F5" if remapped else "Enter")
            launch = wait_for(lambda: launches()[index] if len(launches()) > index else None,
                              f"{provider} restore did not launch")
            assert_native_launch(launch, provider, expected_argv)
            assert launch["cwd"] == str(workdir), launch
            wait_for(lambda: opened(launch, name), "restore did not open its exact native pane zoomed")
            destination = assert_managed(launch, name)
            assert set(preserved_panes) <= set(tmux("list-panes", "-s", "-t", preserved_session,
                        "-F", "#{pane_id} #{pane_pid}").splitlines())
            assert set(preserved_windows) <= set(tmux("list-windows", "-t", preserved_session,
                        "-F", "#{window_id}").splitlines())
            os.kill(launch["pid"], 0)
            physical(launch, "select-pane", "-t", launch["target"], "-T", title)
            # Before its provider reports, the process Vendetta resumed is
            # already that conversation: one live row, no exited one beside it.
            open_history('tui.focus = "history"\n')
            search_history(title)
            wait_for(lambda: "(exited)" not in screen() and f'Preview · {launch["pane"]}' in screen(),
                     "the resumed process was not its conversation before the provider reported")
            press("q")

            # Hook metadata may be sparse after restore. The same conversation
            # must have one live row, rather than the old PID plus the new PID.
            live = {**archived, "pid": launch["pid"], "pane": launch["pane"],
                    "server": launch["server_key"],
                    "tmux_session": destination, "updated_ms": now + 10000 + index,
                    "process_start": Path(f'/proc/{launch["pid"]}/stat').read_text().rsplit(")", 1)[1].split()[19],
                    "cwd": "", "session_file": ""}
            update_agent(live)
            open_history('tui.focus = "history"\n')
            search_history(title)
            wait_for(lambda: "(exited)" not in screen() and f'Preview · {launch["pane"]}' in screen(),
                     "restored conversation did not replace its archived process")
            press("q")
        assert transcript.read_text() == "owned omp sentinel\n"
        print("PASS all native resume argv/cwd, remapped restore, Agents placement, original-window preservation, and conversation dedupe")

        # Re-exiting a restored process must retain metadata absent from its hook.
        prior_omp = launches()[1]
        physical(prior_omp, "kill-pane", "-t", prior_omp["target"])
        native_args = ["--fixture-option", "two words", "$HOME; #{pane_id} | & *",
                       "$(printf must-not-expand)", '"quoted"', ""]
        native_env = {"VENDETTA_NATIVE_FIXTURE": "restore value; $HOME #{pane_id}"}
        inherited_env = "inherited restore value"
        tmux("set-environment", "-g", "VENDETTA_NATIVE_FIXTURE", inherited_env)
        open_history('tui.focus = "history"\n[harnesses.omp]\nargs = '
                     + json.dumps(native_args) + '\nenv = {VENDETTA_NATIVE_FIXTURE = '
                     + json.dumps(native_env["VENDETTA_NATIVE_FIXTURE"]) + '}\n')
        search_history("RestoreCase1Task")
        wait_for(lambda: "(exited)" in screen(), "restored process did not return to exited history")
        press("Enter")
        try:
            relaunched = wait_for(lambda: launches()[5] if len(launches()) > 5 else None,
                                  "sparse hook lost the saved omp resume metadata")
        except AssertionError as error:
            # Which live agent holds the conversation, if one does.
            held = [(a.get("pid"), a.get("provider"), a.get("session_id"), a.get("pane"), a.get("state"))
                    for a in services.call("list_agents")["agents"]]
            stat = Path(f'/proc/{prior_omp["pid"]}/stat')
            raise AssertionError(f"{error}\nlive agents {held}\nkilled omp {prior_omp['pid']}: "
                                 f"{stat.read_text() if stat.exists() else 'gone'}") from None
        assert relaunched["provider"] == "omp"
        assert_native_launch(relaunched, "omp", ["--resume", str(transcript)])
        assert relaunched["fixture_env"] == inherited_env, "later explicit overrides replaced the saved launch"
        assert tmux("show-environment", "-g", "VENDETTA_NATIVE_FIXTURE") == (
            "VENDETTA_NATIVE_FIXTURE=" + inherited_env), "restore changed tmux environment"
        tmux("set-environment", "-gu", "VENDETTA_NATIVE_FIXTURE")
        assert relaunched["cwd"] == str(workdir), relaunched
        wait_for(lambda: opened(relaunched, "restore-origin-1"), "second restore did not navigate")
        assert_managed(relaunched, "restore-origin-1")
        assert transcript.read_text() == "owned omp sentinel\n"
        print("PASS saved session filename/cwd and immutable launch settings survive sparse hooks and later config changes")

        # Restart the actual owned server, not just the chooser. Its session IDs
        # are reused by unrelated sessions; only the socket namespace survives.
        restart_archive = {**archive_base, "pid": 42424500, "tmux_session": "$0",
                           "project": "restart-project", "tab": "1: previous-agent",
                           "pane": "%0", "session_id": "restart-exact-conversation",
                           "title": "RestartArchiveTask", "updated_ms": now + 20000}
        (history_dir / "restart.json").write_text(json.dumps([restart_archive]))
        tmux("detach-client", "-t", client_name)
        client.wait(timeout=5)
        client_name = None
        old_server = tmux("display-message", "-p", "#{pid}")
        tmux("kill-server")
        # The old server answers on its socket until its process ends: a new server
        # started before then reads, to the worker, as the old one for a while, and a
        # later deletion planned on one and checked on the other is refused.
        wait_for(lambda: not Path(f"/proc/{old_server}").exists(), "old server process did not exit")
        wait_for(lambda: subprocess.run(["tmux", "-L", SERVER, "list-sessions"],
                                       env=ENV, capture_output=True).returncode != 0,
                 "old server still accepts clients")
        tmux("-f", "/dev/null", "new-session", "-d", "-s", "unrelated", "sleep", "300")
        wait_for(lambda: all(not Path(f"/proc/{item['pid']}").exists() for item in launches()),
                 "Native managed providers survived their tmux server shutdown")
        tmux("new-session", "-d", "-s", "chooser-home", "sleep", "300")
        unrelated_pane = tmux("display-message", "-p", "-t", "unrelated:", "#{pane_id}")
        unrelated_pid = tmux("display-message", "-p", "-t", unrelated_pane, "#{pane_pid}")
        client = subprocess.Popen(["tmux", "-L", SERVER, "attach-session", "-t", "chooser-home"],
                                  stdin=slave, stdout=slave, stderr=slave, env=ENV,
                                  preexec_fn=controlling_terminal)
        client_name = wait_for(lambda: tmux("list-clients", "-F", "#{client_name}"), "no restarted test client")
        open_history('tui.focus = "history"\n')
        search_history("RestartArchiveTask")
        assert "(exited)" in screen(), "restart archive vanished"
        assert "Preview · %" not in screen(), "restarted IDs previewed an unrelated pane"
        key("g")
        key("Home")
        key("Down")
        wait_for(lambda: any("›" in line and "RestartArchiveTask" in line
                             for line in screen().split("Activity history", 1)[0].splitlines()),
                 "archive missing at original project/window in tree")
        assert "1:" in screen().split("Activity history", 1)[0], screen()
        press("Enter")
        restarted = wait_for(lambda: launches()[6] if len(launches()) > 6 else None,
                             "tree restore after server restart did not launch")
        assert_native_launch(restarted, "codex", ["resume", "restart-exact-conversation"])
        assert restarted["cwd"] == str(workdir), restarted
        wait_for(lambda: opened(restarted, "restart-project"), "tree restore did not navigate")
        assert_managed(restarted, "restart-project")
        assert tmux("display-message", "-p", "-t", unrelated_pane, "#{pane_pid}") == unrelated_pid, \
            "restore replaced the process in an unrelated reused session ID"
        assert tmux("display-message", "-p", "-t", unrelated_pane, "#{session_name}") == "unrelated"
        print("PASS actual server restart, archived tree placement, stale-ID isolation, and exact tree restore")

        # An ordinary shell leaves the historical location visible; a real new
        # process hides it in the tree but must not hide its history entry.
        occupied = tmux("new-session", "-d", "-P", "-F", "#{session_id}",
                        "-s", "shell-project", "sh")
        shell_pane = tmux("new-window", "-d", "-P", "-F", "#{pane_id}",
                          "-t", occupied + ":1", "sh")
        shell_archive = {**restart_archive, "pid": 42424501, "session_id": "shell-archive-exact",
                         "project": "shell-project", "tab": "1: old-agent",
                         "title": "ShellArchiveTask"}
        (history_dir / "shell.json").write_text(json.dumps([shell_archive]))
        open_history('tui.focus = "history"\n')
        search_history("ShellArchiveTask")
        wait_for(lambda: "1: ShellArchiveTask" in screen().split("Activity history", 1)[0],
                 "shell-only location did not show its archive")
        key("g")
        key("Home")
        key("Down")
        pane_input.quiet()
        assert "Preview · %" not in screen(), "archive previewed the surviving shell"
        escaped = tmux("capture-pane", "-p", "-e", "-t", chooser)
        # An ended agent's row has the chooser's muted colour.
        muted = re.search(r"pub const MUTED: Color = Color::Rgb\((\d+), (\d+), (\d+)\)",
                          (ROOT / "apps/tui/src/dialog.rs").read_text()).groups()
        assert any("1: ShellArchiveTask" in line and "38;2;" + ";".join(muted) in line
                   for line in escaped.split("Activity history", 1)[0].splitlines()), repr(escaped)
        tmux("respawn-pane", "-k", "-t", shell_pane, "sleep", "300")
        wait_for(lambda: tmux("display-message", "-p", "-t", shell_pane, "#{pane_current_command}") == "sleep",
                 "direct replacement process did not start")
        wait_for(lambda: "1: ShellArchiveTask" not in screen().split("Activity history", 1)[0],
                 "new non-shell process failed to take precedence")
        assert "ShellArchiveTask" in screen().split("Activity history", 1)[1], "occupied archive lost from history"
        press("q")
        tmux("respawn-pane", "-k", "-t", shell_pane, "sh")
        open_history('tui.focus = "tree"\n')
        key("/")
        text("ShellArchiveTask")
        key("Enter")
        wait_for(lambda: "1: ShellArchiveTask" in screen().split("Activity history", 1)[0], "shell archive did not return")
        key("Home")
        key("Down")
        panes_before = pane_ids()
        key("x")
        confirm_deletion()
        wait_for(lambda: "Activity history  0/0" in screen()
                 and not any("ShellArchiveTask" in line and "1:" in line for line in screen().splitlines()),
                 "tree x did not delete archive")
        assert pane_ids() == panes_before and shell_pane in pane_ids(), "tree archive deletion killed shell"
        press("q")
        open_history('tui.focus = "history"\n')
        key("/")
        text("ShellArchiveTask")
        key("Enter")
        wait_for(lambda: "Activity history  0/0" in screen(), "tree deletion was not durable")
        press("q")
        print("PASS gray shell-only archive, occupied-process precedence, history fallback and safe durable tree deletion")

        # Older journals omitted cwd. Recover only the exact session header,
        # then prove the provider receives that file and directory.
        recovery_root = Path(temp) / "provider-data"
        recovery_id = f"recovery-fixture-{os.getpid()}"
        recovery_file = recovery_root / "omp" / "sessions" / "owned-project" / f"2026-09-13_{recovery_id}.jsonl"
        recovery_file.parent.mkdir(parents=True)
        recovery_file.write_text(json.dumps({"type": "session", "id": recovery_id, "cwd": str(workdir)}) + "\n")
        tmux("set-environment", "-g", "XDG_DATA_HOME", str(recovery_root))
        recoverable = {**restart_archive, "provider": "omp", "pid": 42424502,
                       "session_id": recovery_id, "cwd": "", "session_file": "",
                       "title": "RecoverMetadataTask", "project": "recovery-project"}
        (history_dir / "recovery.json").write_text(json.dumps([recoverable]))
        open_history('tui.focus = "history"\n')
        search_history("RecoverMetadataTask")
        launch_count = len(launches())
        press("Enter")
        recovered = wait_for(lambda: launches()[launch_count] if len(launches()) > launch_count else None,
                             "old cwd-less archive failed exact metadata recovery")
        assert_native_launch(recovered, "omp", ["--resume", str(recovery_file)])
        assert recovered["cwd"] == str(workdir), recovered
        wait_for(lambda: opened(recovered, "recovery-project"), "recovered archive failed navigation")
        assert_managed(recovered, "recovery-project")
        print("PASS legacy cwd-less archive restores using exact provider header metadata")

        # Both immediate-hint dispatch paths use the same archive opener as
        # Enter: direct history hints and explicit tree hints.
        for index, (focus, explicit) in enumerate([("history", False), ("tree", True)]):
            title = f"HintRestoreTask{index}"
            hinted = {**restart_archive, "pid": 42424600 + index,
                      "project": f"hint-project-{index}", "title": title,
                      "session_id": f"hint-exact-{index}"}
            (history_dir / f"hint-{index}.json").write_text(json.dumps([hinted]))
            open_history(f'tui.focus = "{focus}"\ntui.confirm_jumps = false\n')
            search_history(title)
            if focus == "tree":
                key("Home")
                key("Down")
            launch_count = len(launches())
            panes_before = pane_ids()
            if explicit:
                key("f")
            press("0")
            launched = wait_for(lambda: launches()[launch_count] if len(launches()) > launch_count else None,
                                f"{focus} immediate hint did not restore the archive")
            assert_native_launch(launched, "codex", ["resume", hinted["session_id"]])
            wait_for(lambda: opened(launched, hinted["project"]), "hint failed to open its restored conversation")
            assert_managed(launched, hinted["project"])
        print("PASS direct and explicit immediate hints restore archives in history and tree")

        # Restores always get new managed panes. Historical shell/dead/split
        # locations and busy processes remain untouched in their project session.
        current_server = tmux("display-message", "-p", "#{socket_path},#{pid}")
        server_pid = current_server.rsplit(",", 1)[1]
        current_server += "," + Path(f"/proc/{server_pid}/stat").read_text().rsplit(")", 1)[1].split()[19]
        current_server += "," + Path("/proc/sys/kernel/random/boot_id").read_text().strip()
        for index, mode in enumerate(("shell", "split", "dead", "missing", "restart", "background", "busy")):
            project = f"placement-{mode}"
            origin = tmux("new-session", "-d", "-P", "-F", "#{session_id}", "-s", project, "sleep", "300")
            original_pane = tmux("new-window", "-d", "-P", "-F", "#{pane_id}",
                                 "-t", origin + ":1", "-n", "original", "sh", "-i")
            last_pane = tmux("new-window", "-P", "-F", "#{pane_id}",
                             "-t", origin + ":3", "-n", "last", "sleep", "300")
            last_pid = tmux("display-message", "-p", "-t", last_pane, "#{pane_pid}")
            if mode == "split":
                tmux("split-window", "-h", "-t", original_pane, "sleep", "300")
            elif mode == "dead":
                tmux("set-option", "-p", "-t", original_pane, "remain-on-exit", "on")
                tmux("respawn-pane", "-k", "-t", original_pane, "true")
                wait_for(lambda: tmux("display-message", "-p", "-t", original_pane, "#{pane_dead}") == "1",
                         "placement fixture did not exit")
            elif mode == "missing":
                tmux("kill-pane", "-t", original_pane)
            elif mode == "background":
                tmux("send-keys", "-t", original_pane, "sleep 300 &", "Enter")
                shell_pid = tmux("display-message", "-p", "-t", original_pane, "#{pane_pid}")
                children = Path(f"/proc/{shell_pid}/task/{shell_pid}/children")
                wait_for(lambda: children.read_text().strip(), "background job did not start")
                background_pid = int(children.read_text().split()[0])
            elif mode == "busy":
                tmux("respawn-pane", "-k", "-t", original_pane, "sleep", "300")
            tmux("select-window", "-t", origin + ":3")
            protected = tmux("list-panes", "-s", "-t", origin, "-F", "#{pane_id} #{pane_pid}").splitlines()
            windows_before = tmux("list-windows", "-t", origin, "-F", "#{window_id}").splitlines()
            title = f"PlacementTask{index}"
            archived = {**restart_archive, "server": server if mode == "restart" else current_server,
                        "pid": 42424700 + index, "tmux_session": "$99999" if mode == "restart" else origin,
                        "pane": "%99999" if mode == "restart" else original_pane,
                        "project": project, "title": title, "tab": "1: original",
                        "session_id": f"placement-exact-{index}"}
            (history_dir / f"placement-{index}.json").write_text(json.dumps([archived]))
            open_history('tui.focus = "history"\n')
            search_history(title)
            launch_count = len(launches())
            press("Enter")
            restored = wait_for(lambda: launches()[launch_count] if len(launches()) > launch_count else None,
                                f"{mode} placement restore did not launch")
            wait_for(lambda: opened(restored, project), "placement restore did not navigate")
            assert_native_launch(restored, "codex", ["resume", archived["session_id"]])
            assert restored["cwd"] == str(workdir), restored
            assert_managed(restored, project)
            windows_after = tmux("list-windows", "-t", origin, "-F", "#{window_id}").splitlines()
            assert set(windows_before) <= set(windows_after), f"{mode}: restore replaced project windows"
            after = tmux("list-panes", "-s", "-t", origin, "-F", "#{pane_id} #{pane_pid}").splitlines()
            assert set(protected) <= set(after), f"{mode}: restore moved or replaced an original pane"
            if mode == "dead":
                assert tmux("display-message", "-p", "-t", original_pane, "#{pane_dead}") == "1"
            assert tmux("display-message", "-p", "-t", last_pane, "#{pane_pid}") == last_pid
            if mode == "background":
                os.kill(background_pid, 0)
        print("PASS managed restore leaves original shell/dead/split/missing tabs and busy/background processes unchanged")

        # Project headers open ordinary sessions even when every conversation
        # is archived. They must not depend on provider resume metadata.
        for index, (closed, immediate) in enumerate(((False, False), (True, False), (True, True))):
            project = f"header-project-{index}"
            # Its own repository: conversations in no repository are in Chats.
            folder = Path(temp) / project
            folder.mkdir()
            subprocess.run(["git", "init", "-q", str(folder)], check=True)
            origin = tmux("new-session", "-d", "-P", "-F", "#{session_id}",
                          "-s", project, "-c", str(folder), "sh", "-i")
            first_shell = tmux("display-message", "-p", "-t", origin, "#{pane_id}")
            active_shell = tmux("new-window", "-P", "-F", "#{pane_id}", "-t", origin + ":1", "sh", "-i")
            shells = tmux("list-panes", "-s", "-t", origin, "-F", "#{pane_id} #{pane_pid}").splitlines()
            project_archives = [
                {**restart_archive, "server": current_server, "pid": 42424800 + index * 2 + tab,
                 "tmux_session": origin, "pane": pane, "project": project, "tab": f"{tab}: old-agent",
                 "cwd": str(folder),
                 # Without a session ID: omp's, as Codex lists none without one.
                 "title": f"ProjectHeaderTask{index}-{tab}", "session_id": "", "provider": "omp"}
                for tab, pane in enumerate((first_shell, active_shell))
            ]
            (history_dir / f"header-{index}.json").write_text(json.dumps(project_archives))
            subprocess.run(
                [str(BINARY), "--socket", socket, "--config", str(worker_config), "schedule", "add",
                 "--id", f"header-cron-{index}", "--cron", "0 0 29 2 *",
                 "--provider", "omp", "--new", "--cwd", str(folder),
                 "--tmux-session", project, "--prompt", "Owned header fixture; never dispatch"],
                env={**ENV, "XDG_STATE_HOME": str(Path(temp) / "state")},
                capture_output=True, text=True, check=True)
            if closed:
                tmux("kill-session", "-t", origin)
            open_history('tui.focus = "tree"\n' + ('tui.confirm_jumps = false\n' if immediate else ''))
            key("/")
            text(project)
            key("Enter")
            key("Home")
            wait_for(lambda: f"cron header-cron-{index}" in screen(),
                     "archive-only project did not retain its scheduled job")
            launch_count = len(launches())
            press("0" if immediate else "Enter")
            wait_for(lambda: current().startswith(project + ":"),
                     "project header did not open its ordinary tmux session")
            destination = tmux("display-message", "-p", "-c", client_name, "#{session_id}")
            assert len(launches()) == launch_count, "project header resumed an archived conversation"
            if closed:
                assert destination != origin, "closed project reused its old session ID"
                assert tmux("display-message", "-p", "-c", client_name, "#{pane_current_path}") == str(folder)
                assert tmux("list-windows", "-t", destination, "-F", "#{window_id}").count("\n") == 0
            else:
                assert destination == origin and current().endswith(active_shell)
                assert tmux("list-panes", "-s", "-t", origin, "-F", "#{pane_id} #{pane_pid}").splitlines() == shells
            open_history('tui.focus = "tree"\n')
            key("/")
            text(project)
            key("Enter")
            key("Home")
            wait_for(lambda: "ProjectHeaderTask" in screen(), "opening the project discarded its archives")
            press("Enter")
            wait_for(lambda: current().startswith(project + ":"), "reopened project header did not navigate")
            assert tmux("display-message", "-p", "-c", client_name, "#{session_id}") == destination
            assert len(launches()) == launch_count
        print("PASS archive-only project headers open existing sessions or ordinary shells without resuming conversations")

        # Actual confirmed multi-agent/tagged deletion stays local while the worker
        # is offline, retaining exact topic authority for later synthetic delivery.
        project = "lifecycle-owned"
        # Its own repository: conversations in no repository are in Chats.
        lifecycle = Path(temp) / project
        lifecycle.mkdir()
        subprocess.run(["git", "init", "-q", str(lifecycle)], check=True)
        owned = tmux("new-session", "-d", "-P", "-F", "#{pane_id}", "-s", project, "-c", str(lifecycle), "sleep 300")
        sibling = tmux("split-window", "-h", "-t", owned, "-c", str(lifecycle), "-P", "-F", "#{pane_id}", "sleep 300")
        selected = []
        for index, pane in enumerate((owned, sibling)):
            pid = int(tmux("display-message", "-p", "-t", pane, "#{pane_pid}"))
            start = Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)[1].split()[19]
            entry = {**archive_base, "server": current_server, "pane": pane, "pid": pid, "process_start": start,
                     "tmux_session": tmux("display-message", "-p", "-t", pane, "#{session_id}"),
                     "session_id": f"local-deletion-{index}", "title": f"Lifecycle agent {index}",
                     "cwd": str(lifecycle),
                     "project": project, "tab": "0: agents", "updated_ms": int(time.time() * 1000)}
            update_agent(entry)
            selected.append(entry)
        topic_checkpoint([(selected[0], 778), (selected[1], 779)])
        # The app binds each new agent's chat by itself: one bound after X planned the
        # deletion has the owner asked again, and this confirms what X showed.
        def app_chats():
            topics = [topic for path in notifications.glob("messaging-app-*.json")
                      for topic in json.loads(path.read_text())["topics"]]
            return {topic["conversation_key"] for topic in topics if topic.get("destination")}
        wait_for(lambda: {lifecycle_key("conversation", entry["provider"], entry["session_id"])
                          for entry in selected} <= app_chats(),
                 "the app bound no chat to the lifecycle agents")
        open_history('tui.focus = "tree"\n')
        key("/")
        text(project)
        key("Enter")
        key("Home")
        survivors = pane_ids() - {owned, sibling}
        # X plans the deletion from the agents the chooser lists: both, first.
        wait_for(lambda: "Codex ○ 2" in screen(), "the chooser did not list both lifecycle agents")
        # X names the conversations from the chooser's history, which comes apart from its
        # panes: both must be in it, or the plan closes their terminals alone.
        wait_for(lambda: re.search(r"Activity history  \d+/2\b", screen()),
                 "the chooser's history did not list both lifecycle agents")
        key("t")
        press("X")
        wait_for(lambda: "local-deletion-0" in screen() and "local-deletion-1" in screen()
                 and "topic 778" in screen() and "topic 779" in screen(),
                 "tagged confirmation omitted a conversation or exact topic")
        assert {owned, sibling} <= pane_ids(), "confirmation terminated before Yes"
        # A newly added unconfirmed descendant invalidates the whole operation.
        replacement = tmux("split-window", "-v", "-t", owned, "-P", "-F", "#{pane_id}", "sleep 300")
        confirm_deletion()
        wait_for(lambda: "Selected panes changed" in screen(), "stale selected scope was not rejected")
        assert {owned, sibling, replacement} <= pane_ids(), "stale confirmation killed a selected or replacement pane"
        assert not any(item["entry"]["session_id"].startswith("local-deletion-") for item in deletion_receipts())
        tmux("kill-pane", "-t", replacement)
        # Refresh selection and explicitly accept the same tagged scope anew,
        # once the chooser has seen the replacement close.
        wait_for(lambda: re.search(rf"\b{len(pane_ids())} panes\b", screen()), "the chooser did not see the replacement close")
        key("Home")
        key("t")
        for _ in range(40):
            key("X")
            shown = wait_for(lambda: s if "topic 779" in (s := screen()) else None,
                             "fresh tagged confirmation did not load")
            if shown.count("✕ ") == 2:
                break
            key("Escape")
            time.sleep(0.25)
        confirm_deletion()
        wait_for(lambda: not ({owned, sibling} & pane_ids()), "confirmed tagged session did not close")
        assert survivors <= pane_ids(), "tagged deletion removed unselected panes"
        wait_for(lambda: len([item for item in deletion_receipts()
            if item["entry"]["session_id"].startswith("local-deletion-") and item["state"] == "ready"]) == 2,
            "worker downtime lost exact durable topic cleanup")
        assert conversation_file.read_text() == "owned conversation sentinel\n"
        press("q")
        print("PASS confirmed tagged multi-agent deletion, exact topic enumeration, stale scope rejection, offline receipts")
    finally:
        stack.close()
        helper_log = Path(temp) / "claude-helper.log"
        if helper_log.exists() and helper_log.stat().st_size:
            print(helper_log.read_text())
        # Detach the owned client before terminating only this unique test server.
        if client and client.poll() is None and client_name:
            subprocess.run(["tmux", "-L", SERVER, "detach-client", "-t", client_name],
                           env=ENV, capture_output=True)
        subprocess.run(["tmux", "-L", SERVER, "kill-server"], env=ENV, capture_output=True)
        if client:
            # Its last output must not block it on a full terminal.
            deadline = time.monotonic() + 5
            while client.poll() is None and time.monotonic() < deadline:
                drain()
                time.sleep(.02)
            client.wait(timeout=1)
        os.close(master)
        os.close(slave)
