#!/usr/bin/env python3
"""Makes what this version saved readable for the one before, on a machine that goes back (docs/deploy.md).

    repair.py           host.sh runs it with the services stopped: takes out what the version before can't read
    repair.py --try     whether it runs here; changes nothing
    repair.py --look    whether going back is free, while all runs; changes nothing

It takes out two things, each file copied beside itself first: `owed`, the ids of messages on their way to their
computer, of the chats' files, and `removed` of computers the owner took from the coordinator. It says which chats,
never what was written. macOS's Python 3.9 runs it."""

import hashlib
import json
import os
import re
import shutil
import sqlite3
import sys
import tempfile
import time
from collections import Counter
from pathlib import Path

STATE = Path.home() / ".local" / "state"
COORDINATOR = STATE / "vendetta-coordinator"
CONFIG = Path.home() / ".config" / "vendetta" / "coordinator.toml"
DEPLOY = Path.home() / ".cache" / "vendetta-deploy" / "state"


def workers():
    """The state folders of this machine's worker and of people's."""
    return [STATE / "vendetta", *sorted(STATE.glob("vendetta/people/*/state/vendetta"))]


def short(path):
    return str(path).replace(str(Path.home()), "~", 1)


def written(value, indent=None):
    """VALUE as Vendetta writes it, so that a file is what it would be had the key never been there."""
    return json.dumps(value, ensure_ascii=False, indent=indent, separators=None if indent else (",", ":")).encode()


def read(path):
    """What the JSON file PATH holds and its bytes; nothing for one no version reads."""
    try:
        raw = path.read_bytes()
        value = json.loads(raw)
    except FileNotFoundError:
        return None, b""
    except ValueError:
        print(f"left alone, as it is no JSON: {short(path)}")
        return None, b""
    return (value, raw) if isinstance(value, dict) else (None, b"")


def chats_files():
    """Each chats file with messages on their way: its path, what it holds, and its bytes."""
    folders = [*(worker / "notifications" for worker in workers()), COORDINATOR / "plugins/vendetta/notifications"]
    for path in sorted(path for folder in folders for path in folder.glob("messaging-*.json")):
        value, raw = read(path)
        if value and value.get("owed"):
            yield path, value, raw


def counted(names):
    return ", ".join(f"{name} ({count})" for name, count in sorted(Counter(names).items()))


def owed_chats(value):
    """The chats whose messages are on their way in a chats file, by name and with how many."""
    titles = {written(topic.get("destination")): topic.get("title") or topic.get("name") for topic in value.get("topics", [])}
    return counted(titles.get(written(owed.get("destination"))) or "a chat without a name" for owed in value["owed"])


def removed_workers():
    value, _ = read(COORDINATOR / "workers.json")
    return value, [former for former in (value or {}).get("former", []) if "removed" in former]


def keep(path, stamp):
    copy = path.with_name(f"{path.name}.before-back-{stamp}")
    shutil.copy2(path, copy)
    print(f"  as it was: {short(copy)}")


def replace(path, raw):
    """Writes RAW in PATH's place, whole or not at all, for its owner alone."""
    there, new = tempfile.mkstemp(prefix=".repair-", dir=path.parent)
    with os.fdopen(there, "wb") as file:
        file.write(raw)
        file.flush()
        os.fsync(file.fileno())
    shutil.copymode(path, new)
    os.replace(new, path)


def repair():
    all_read()  # said, for a machine that went back with nobody watching: the words stay in the log
    stamp = time.strftime("%Y%m%d-%H%M%S")
    for path, value, raw in chats_files():
        print(f"took {len(value['owed'])} messages on their way out of {short(path)}: {owed_chats(value)}")
        keep(path, stamp)
        del value["owed"]
        new = written(value)
        # The small file beside it, how far each chat was read, names the bytes it belongs to. First, so that a
        # repair cut short here finds the chats file as it was and does both again.
        beside = path.with_name(path.name + ".cursors")
        side, _ = read(beside)
        if side and side.get("state") == hashlib.sha256(raw).hexdigest():
            keep(beside, stamp)
            side["state"] = hashlib.sha256(new).hexdigest()
            replace(beside, written(side))
        replace(path, new)
    value, removed = removed_workers()
    if removed:
        path = COORDINATOR / "workers.json"
        print(f"no longer noted as removed for good: {', '.join(former['name'] for former in removed)}; the version before shows their chats again")
        keep(path, stamp)
        for former in removed:
            del former["removed"]
        replace(path, written(value, indent=2))


def saved(log):
    """The messages saved in LOG that their agents did not read yet, by chat: those that wait here, and those given.
    The worker holds its log for itself: a copy is read, made while it stood still."""
    with tempfile.TemporaryDirectory(prefix="vendetta-look-") as folder:
        copy = Path(folder) / "log.db"
        files = [(path, copy.with_name("log.db" + path.name[len(log.name):])) for path in (log, log.with_name(log.name + "-wal"))]

        def stands():
            return [(stat.st_size, stat.st_mtime_ns) if (stat := path.stat() if path.exists() else None) else None for path, _ in files]

        for _ in range(20):
            before = stands()
            for path, to in files:
                if path.exists():
                    shutil.copyfile(path, to)
            if before == stands():
                break
            time.sleep(0.3)
        else:
            raise OSError("it is written to without a pause")
        db = sqlite3.connect(copy)
        try:
            rows = db.execute("SELECT row.state, chat.title, row.data FROM row JOIN chat ON chat.no = row.chat "
                              "WHERE row.state IN ('waiting', 'given') AND row.request IS NOT NULL").fetchall()
        finally:
            db.close()
    # One from before messages were saved has no `kept`: the version before follows it as this one does.
    names = {"waiting": [], "given": []}
    for state, title, data in rows:
        if "kept" in json.loads(data or "{}"):
            names[state].append(title or "a chat without a name")
    return names["waiting"], names["given"]


def all_read():
    """Whether every saved message was read by its agent; says which chats have others. The version before notes one that
    waits as given, and gives it to no one; a later version does not either."""
    known = True
    for worker in workers():
        log = worker / "log" / "log.db"
        if not log.exists():
            continue
        try:
            waiting, given = saved(log)
        except (OSError, ValueError, sqlite3.Error) as error:
            print(f"NOT KNOWN whether saved messages wait: {short(log)}: {error}")
            known = False
            continue
        whose = f" of {worker.parent.parent.name}" if worker != STATE / "vendetta" else ""
        if waiting:
            print(f"{len(waiting)} saved messages{whose} were never given to their agents, and will not be once this goes back: {counted(waiting)}")
        if given:
            print(f"{len(given)} saved messages{whose} are with their agents, not read yet, and may be lost once this goes back: {counted(given)}")
        known = known and not waiting and not given
    return known


def look():
    """Says what going back would meet; whether nothing has to be done first."""
    free = all_read()
    keys = launch_settings()
    if keys is None:
        print(f"NOT KNOWN whether {short(CONFIG)} shares launch settings: this Python reads no TOML")
    elif keys:
        print(f"first put these into each computer's own config.toml and take them out of {short(CONFIG)}, which the version before refuses whole: {', '.join(keys)}")
    free = free and keys == []
    for path, value, _ in chats_files():
        print(f"going back takes {len(value['owed'])} messages on their way out of {short(path)}: {owed_chats(value)}")
    if removed := removed_workers()[1]:
        print(f"going back shows the chats of a removed computer again: {', '.join(former['name'] for former in removed)}")
    print("going back is free" if free else "going back is NOT free: see to the above, and look again")
    return free


def launch_settings():
    """The launch settings the coordinator shares, which the version before knows nothing of; none known without a TOML reader."""
    if not CONFIG.exists():
        return []
    try:
        import tomllib  # not in macOS's Python
    except ImportError:
        return None
    found = set()
    for entry in tomllib.loads(CONFIG.read_text()).get("shared", []):
        for name, harness in entry.get("settings", {}).get("harnesses", {}).items():
            if isinstance(harness, dict):
                found |= {f"harnesses.{name}.{key}" for key in ("args", "env") if key in harness}
    return sorted(found)


def main():
    asked = sys.argv[1:]
    if asked == ["--look"]:
        sys.exit(not look())
    if asked == ["--try"]:
        for _ in chats_files():
            pass
        removed_workers()
    elif asked:
        sys.exit(__doc__)
    elif not DEPLOY.exists() or not re.search(r"^reached=back$", DEPLOY.read_text(), re.M):
        sys.exit("only a machine that goes back is repaired: deploy.py --back COMMIT")
    else:
        repair()


if __name__ == "__main__":
    main()
