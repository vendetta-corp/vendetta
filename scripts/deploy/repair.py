#!/usr/bin/env python3
"""Makes what this version saved readable for the one before, on a machine that goes back (docs/deploy.md).

    repair.py           host.sh runs it with the services stopped: takes out what the version before can't read
    repair.py --try     whether it runs here; changes nothing
    repair.py --look    whether going back is free, while all runs; changes nothing

It takes out seven things, each file copied beside itself first: of the chats' files `owed`, the ids of messages on
their way to their computer, the open cards that stand for several computers (a change to `agents_may` then waits for
`vendetta owner confirm` on each, and shared launch settings are not known there), and `kept` of a stop or deletion under way, which the version before ends as asked without it; `unseen`, what asked something and may not have arrived, with what counts it as told, so that the version before asks it anew; `removed` of computers
the owner took from the coordinator; `library` and `named` of its grants, which keeps the grants and their epochs; and, of the apps' files, the group chats (the groups themselves stay, unseen until the newer version is back). In the message log, which is too large to copy, a new chat's first message that
its agent never got is marked as not sent: the version before would keep it waiting for ever. A chat that has no other trace of such a message is marked, so that the version
before says there that it may not have arrived. A new field gets its rule here: only what it means tells whether it
goes alone or with what holds it. What fails is named and the rest is done. It says which of the owner's chats, of a person's only how many, never what was
written. macOS's Python 3.9 runs it."""

import hashlib
import json
import os
import re
import shutil
import signal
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
RETIRED = 64  # how many settled messages the version before keeps of a chat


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


def why(error):
    """What went wrong, without what an error quotes of a file."""
    return getattr(error, "strerror", None) or type(error).__name__


def person(path):
    """Whose PATH is on this machine; nothing for the owner's."""
    found = re.search(r"/vendetta/people/([^/]+)/state/", str(path))
    return found[1] if found else ""


def chats_files():
    """The chats files of this machine."""
    folders = [*(worker / "notifications" for worker in workers()), COORDINATOR / "plugins/vendetta/notifications"]
    return sorted(path for folder in folders for path in folder.glob("messaging-*.json"))


def app_files():
    """What the apps of this machine keep of their chats."""
    folders = [*(worker / "notifications" for worker in workers()), COORDINATOR / "plugins/vendetta/notifications"]
    return [path for folder in folders if (path := folder / "app-topics.json").exists()]


def group_chats(value):
    """The chats of an app that are groups."""
    topics = value.get("topics")
    return [name for name, topic in topics.items() if isinstance(topic, dict) and "group_chat" in topic] if isinstance(topics, dict) else []


def counted(names):
    return ", ".join(f"{name} ({count})" for name, count in sorted(Counter(names).items()))


def objects(value):
    return [one for one in value if isinstance(one, dict)] if isinstance(value, list) else []


def open_cards(value):
    """The cards on screen that stand for several computers, which the version before can't read."""
    return [card for card in objects(value.get("secret_cards")) if "also" in card]


def kept_ends(value):
    """The chats whose stop or deletion under way says that its agent was kept."""
    return [topic for topic in objects(value.get("topics")) if isinstance(topic.get("pending"), dict) and "kept" in topic["pending"]]


def ask_anew(value):
    """Forgets that each question, dialog and approval in `unseen` was told: the version before tells it as new."""
    for one in objects(value.get("unseen")):
        for topic in objects(value.get("topics")):
            if topic.get("destination") != one.get("destination"):
                continue
            if one.get("ask") == "question":
                topic["question_id"], topic["question_pending"] = None, False
            elif one.get("ask") == "dialog":
                topic.pop("dialog", None)
            elif one.get("ask") == "approval" and one.get("id") == "":  # one with an id has a card, noted once it arrived
                topic["state"] = None


def taken_out(path, value):
    """What of a chats file the version before can't read: how many of each, and in which chats."""
    titles = {written(topic.get("destination")): topic.get("title") or topic.get("name") for topic in objects(value.get("topics"))}
    whose = f" of {person(path)}'s" if person(path) else ""
    owed, found = value.get("owed"), []
    for count, what, all_of in ((len(owed) if isinstance(owed, list) else "unreadable", "messages on their way", objects(owed) if "owed" in value else None),
                                (len(objects(value.get("unseen"))), "marks of what asked something and may not have arrived (it is asked anew)", objects(value.get("unseen")) if "unseen" in value else None),
                                (len(open_cards(value)), "open cards for several computers (a change to `agents_may` then waits for `vendetta owner confirm` on each, and shared launch settings are not known there)", open_cards(value) or None),
                                (len(kept_ends(value)), "`kept` marks of stops or deletions under way", kept_ends(value) or None)):
        if all_of is not None:
            named = counted(str(titles.get(written(one.get("destination"))) or "a chat without a name") for one in all_of)
            found.append(f"{count} {what}{whose}" + ("" if whose else f": {named}"))
    return found


def mark(value):
    """Marks each chat of whose message on its way `owed` was the only trace: the version before tells the owner
    of one it finds marked, as of any whose sending was cut short."""
    told = {one.get("sequence") for one in [*objects(value.get("spoken")), *objects([value.get("update")])]}
    told |= {at for held in objects(value.get("held_inputs")) for at in held.get("sequences", [])}
    left = {written(one.get("destination")): one["sequence"] for one in objects(value["owed"])
            if isinstance(one.get("sequence"), int) and one["sequence"] not in told}
    for topic in objects(value.get("topics")):
        # Full of older ones, the version before could not settle this one.
        if topic.get("pending") is None and len(topic.get("retired_operations", [])) < RETIRED:
            if (sequence := left.get(written(topic.get("destination")))) is not None:
                topic["pending"] = {"kind": "input", "sequence": sequence}


def removed_workers():
    value, _ = read(COORDINATOR / "workers.json")
    return value, [former for former in objects((value or {}).get("former")) if "removed" in former]


def keep(path, stamp):
    copy = path.with_name(f"{path.name}.before-back-{stamp}")
    replace(copy, path.read_bytes(), path)
    print(f"  as it was: {short(copy)}")


def replace(path, raw, like):
    """Writes RAW in PATH's place, whole or not at all, with the mode of LIKE."""
    there, new = tempfile.mkstemp(prefix=".repair-", dir=path.parent)
    try:
        with os.fdopen(there, "wb") as file:
            file.write(raw)
            file.flush()
            os.fsync(file.fileno())
        shutil.copymode(like, new)
        os.replace(new, path)
    except BaseException:
        os.unlink(new)
        raise


def repair_workers(path, stamp):
    value, removed = removed_workers()
    if removed:
        print(f"no longer noted as removed for good: {', '.join(str(former.get('name')) for former in removed)}; the version before shows their chats again")
        keep(path, stamp)
        for former in removed:
            del former["removed"]
        replace(path, written(value, indent=2), path)


def repair_leases(path, stamp):
    value, _ = read(path)
    if value and ("library" in value or "named" in value):
        print("the coordinator forgets which library of skills and MCP servers is the fleet's; its grants stay")
        keep(path, stamp)
        value.pop("library", None)
        value.pop("named", None)
        replace(path, written(value, indent=2), path)


def repair_chats(path, stamp):
    value, raw = read(path)
    if not value or not (found := taken_out(path, value)):
        return
    print(f"from {short(path)} it takes out {'; '.join(found)}")
    keep(path, stamp)
    try:
        if "owed" in value:
            mark(value)
    except Exception as error:  # the file opens all the same
        print(f"  not every chat says that a message may not have arrived: {why(error)}")
    value.pop("owed", None)
    ask_anew(value)
    value.pop("unseen", None)
    for topic in kept_ends(value):
        del topic["pending"]["kept"]
    if cards := open_cards(value):
        value["secret_cards"] = [card for card in value["secret_cards"] if card not in cards]
        if not value["secret_cards"]:
            del value["secret_cards"]
    new = written(value)
    # The small file beside it, how far each chat was read, names the bytes it belongs to. First, so that a
    # repair cut short here finds the chats file as it was and does both again.
    beside = path.with_name(path.name + ".cursors")
    side, _ = read(beside)
    if side and side.get("state") == hashlib.sha256(raw).hexdigest():
        keep(beside, stamp)
        side["state"] = hashlib.sha256(new).hexdigest()
        replace(beside, written(side), beside)
    replace(path, new, path)


def repair_app(path, stamp):
    value, _ = read(path)
    if not value or not (groups := group_chats(value)) and "groups_shown" not in value:
        return
    print(f"from {short(path)} it takes out {len(groups)} group chats, which the version before doesn't know")
    keep(path, stamp)
    for name in groups:
        del value["topics"][name]
    value.pop("groups_shown", None)
    if "saved_ms" in value:  # one much older than its file is taken for an old copy, which lacks the last sends
        value["saved_ms"] = int(time.time() * 1000)
    replace(path, written(value), path)


def end_first(log):
    """Marks the first messages of new chats that wait in LOG as not sent, as the worker does; says how many."""
    if not log.exists():
        return
    db = sqlite3.connect(log, timeout=5, isolation_level=None)
    try:
        db.execute("BEGIN IMMEDIATE")
        rows = db.execute("SELECT id, chat, data FROM row WHERE state = 'waiting' AND request IS NOT NULL").fetchall()
        first = [(row, chat) for row, chat, data in rows if '"starts_by"' in (data or "") and (json.loads(data).get("kept") or {}).get("starts_by")]
        for row, chat in first:
            db.execute("UPDATE log SET rev = rev + 1")
            db.execute("UPDATE row SET state = 'refused', why = 'not_started', rev = (SELECT rev FROM log), "
                       "n = (SELECT coalesce(max(n), 0) + 1 FROM row WHERE chat = ?) WHERE id = ?", (chat, row))
        db.execute("COMMIT")
    finally:
        db.close()
    if first:
        print(f"{len(first)} first messages of new chats{f' of {person(log)}' if person(log) else ''} whose agent did not get them are marked as not sent")


def repair():
    """Each file by itself, the coordinator's first, without which it does not start; whether all went well."""
    stamp, well = time.strftime("%Y%m%d-%H%M%S"), True
    for one, path in [(repair_workers, COORDINATOR / "workers.json"), (repair_leases, COORDINATOR / "leases.json"), *((repair_chats, path) for path in chats_files()), *((repair_app, path) for path in app_files())]:
        try:
            one(path, stamp)
        except Exception as error:
            print(f"NOT REPAIRED: {short(path)}: {why(error)}")
            well = False
    for worker in workers():
        try:
            end_first(worker / "log" / "log.db")
        except Exception as error:
            print(f"NOT REPAIRED: new chats' first messages: {short(worker)}: {why(error)}")
            well = False
    all_read()  # said, for a machine that went back with nobody watching: the words stay in the log
    no_updates()
    return well


def saved(log):
    """The messages saved in LOG that their agents did not read yet, by chat: those that wait here, those given,
    and those that ended unread with no agent's process noted, which an older version marked and may never have given.
    One that waited again after a try keeps that try's process, and counts as tried. The worker holds its log for itself: a copy is read, made while it stood still. Last, how many can't be read."""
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
                              "WHERE row.state IN ('waiting', 'given', 'may_have_arrived') AND row.request IS NOT NULL").fetchall()
        finally:
            db.close()
    # One from before messages were saved has no `kept`: the version before follows it as this one does.
    names, odd = {"waiting": [], "given": [], "may_have_arrived": []}, 0
    for state, title, data in rows:
        try:
            data = json.loads(data or "{}")
            if "kept" in data and (state != "may_have_arrived" or not (data["kept"] or {}).get("to")):
                names[state].append(str(title or "a chat without a name"))
        except (AttributeError, TypeError, ValueError):
            odd += 1
    return *names.values(), odd


def all_read():
    """Whether every saved message was read by its agent; says which chats have others. The version before notes one that
    waits as given, and gives it to no one; a later version does not either."""
    known = True
    for worker in workers():
        log = worker / "log" / "log.db"
        try:
            if not log.exists():
                continue
            waiting, given, marked, odd = saved(log)
        except Exception as error:
            print(f"NOT KNOWN whether saved messages wait: {short(log)}: {why(error)}")
            known = False
            continue
        whose = f" of {person(log)}'s" if person(log) else ""
        for names, what in ((waiting, "were never given to their agents, and will not be once this goes back"),
                            (given, "are with their agents, not read yet, and may be lost once this goes back"),
                            (marked, "were marked by an older version, may never have been given, and are not sent again: tell their owner")):
            if names:
                print(f"{len(names)} saved messages{whose} {what}" + ("" if whose else f": {counted(names)}"))
        if odd:
            print(f"NOT KNOWN whether {odd} saved messages{whose} wait: they are not as this program knows them")
        known = known and not waiting and not given and not odd
    return known


def no_updates():
    """Whether no team's update waits for its manager on another computer; says how many do. The version before
    does not know their file."""
    none = True
    for worker in workers():
        path = worker / "updates.json"
        whose = f" of {person(path)}'s" if person(path) else ""
        try:
            if count := sum(len(update["events"]) for update in json.loads(path.read_bytes())):
                print(f"{count} updates{whose} for managers on other computers wait and are lost once this goes back: "
                      f"if the coordinator is new already, wait until {short(path)} is empty ([])")
                none = False
        except FileNotFoundError:
            pass
        except Exception as error:
            print(f"NOT KNOWN whether updates for managers on other computers wait: {short(path)}: {why(error)}")
            none = False
    return none


def look():
    """Says what going back would meet; whether nothing has to be done first."""
    free = no_updates() & all_read()
    keys = launch_settings()
    if keys is None:
        print(f"NOT KNOWN whether {short(CONFIG)} shares settings the version before refuses: this Python reads no TOML")
    elif keys:
        print(f"first put these into each computer's own config.toml and take them out of {short(CONFIG)}, which the version before refuses whole: {', '.join(keys)}")
    free = free and keys == []
    extra = worker_coordinator_plugins()
    if extra is None:
        print(f"NOT KNOWN whether {short(CONFIG)} has plugin tables the version before refuses: this Python reads no TOML")
    elif extra:
        print(f"first move these plugin tables out of {short(CONFIG)} into config.toml, which the version before refuses: {', '.join(extra)}")
    free = free and extra == []
    agents = agents_setting()
    if agents is None:
        print(f"NOT KNOWN whether {short(CONFIG)} sets [coordinator] agents, which the version before refuses: this Python reads no TOML")
    elif agents:
        print(f"first take agents out of [coordinator] in {short(CONFIG)}: the version before refuses it, and lets agents start on this computer unless a [[placement]] rule denies it")
    free = free and agents is False
    for name, fix in (("features", "take [features] out of"), ("app", "rename [app] to [plugins.app] in")):
        table = top_table(name)
        if table is None:
            print(f"NOT KNOWN whether {short(CONFIG)} has [{name}], which the version before refuses: this Python reads no TOML")
        elif table:
            print(f"first {fix} {short(CONFIG)}, which the version before refuses whole")
        free = free and table is False
    for path in chats_files():
        try:
            value, _ = read(path)
            for found in taken_out(path, value) if value else ():
                print(f"going back takes out {found}, from {short(path)}")
            free = free and "owed" not in (value or {})
        except Exception as error:
            print(f"NOT KNOWN whether messages are on their way: {short(path)}: {why(error)}")
            free = False
    for path in app_files():
        if groups := group_chats(read(path)[0] or {}):
            print(f"going back hides {len(groups)} group chats until this version is back, from {short(path)}")
    if removed := removed_workers()[1]:
        print(f"going back shows the chats of a removed computer again: {', '.join(str(former.get('name')) for former in removed)}")
    print("going back is free" if free else "going back is NOT free: see to the above, and look again")
    return free


OLD_SHARED_CORE = (
    "icons",
    "tui",
    "notifications",
    "schedules.keep_finished",
    "auto_delete",
    "teams",
    "harnesses.default",
    "harnesses.restart_stale_when_idle",
    "harnesses.resume_after_limit",
    "harnesses.*.models",
    "harnesses.*.login",
    "harnesses.*.logins",
    "launch.terminal",
    "claude.login",
    "workflows",
    "plugins.*.enabled",
    "plugins.*.secret_approvals",
    "plugins.*.source",
    "plugins.*.commit",
)
OLD_HOST_ONLY_CORE = ("notifications.label", "workflows.*.path")
OLD_SHIPPED_PLUGINS = {
    "app": {"idle_timeout.enabled", "idle_timeout.timeout_secs", "progress.commentary", "progress.reasoning", "progress.separate_responses", "progress.tool_calls", "voice.brain", "voice.max_minutes", "voice.max_seconds", "voice.provider", "web_address", "web_push.preview"},
    "apps": set(),
    "claude-proxy": set(),
    "dashboard": set(),
    "desktop-alerts": set(),
    "dictation": {"delivery", "recording.max_seconds"},
    "diff": set(),
    "discord": {"idle_timeout.enabled", "idle_timeout.timeout_secs", "progress.commentary", "progress.reasoning", "progress.separate_responses", "progress.tool_calls", "voice.max_seconds"},
    "forges": set(),
    "git-proxy": set(),
    "github": set(),
    "harness-agy": set(),
    "harness-claude": set(),
    "harness-codex": set(),
    "harness-omp": set(),
    "harness-opencode": set(),
    "hud": {"collapse", "font_size", "layer", "opacity"},
    "hud-kitty": {"font_family", "font_size", "max_agents"},
    "local-secrets": set(),
    "ntfy": {"app_links"},
    "personal-hub": {"poll_seconds"},
    "pictures": set(),
    "proton-pass": set(),
    "resources": set(),
    "scopes": {"cpu_weight", "io_weight", "tasks_max"},
    "shortcuts": {"keys.*"},
    "speech": set(),
    "tailscale": set(),
    "telegram": {"idle_timeout.enabled", "idle_timeout.timeout_secs", "progress.commentary", "progress.reasoning", "progress.separate_responses", "progress.tool_calls", "voice.max_seconds"},
    "telegram-group": set(),
    "terminal-kitty": {"keys.agents", "keys.chooser", "keys.history", "keys.layout", "keys.master", "keys.overview", "keys.previous", "popup", "tab_labels"},
    "terminal-tmux": {"keys.agents", "keys.chooser", "keys.history", "keys.layout", "keys.master", "keys.overview", "keys.previous", "program_status", "tab_label_width", "tab_labels"},
    "tools": set(),
    "usage": set(),
    "voice-brain": {"effort", "model", "model_harness", "progress_seconds"},
    "voice-elevenlabs": {"eagerness", "language", "model", "transcription", "voice"},
    "webhooks": set(),
}


def _matches_prefix(pattern, parts):
    pat = pattern.split(".")
    return len(pat) <= len(parts) and all(p in ("*", part) for p, part in zip(pat, parts))


def _matches_leaf(pattern, parts):
    pat = pattern.split(".")
    return len(pat) == len(parts) and all(p in ("*", part) for p, part in zip(pat, parts))


def _old_coordinator_accepts(parts):
    if any(_matches_prefix(p, parts) for p in OLD_HOST_ONLY_CORE):
        return False
    if any(_matches_prefix(p, parts) for p in OLD_SHARED_CORE):
        return True
    if len(parts) >= 3 and parts[0] == "plugins" and parts[1] in OLD_SHIPPED_PLUGINS:
        return any(_matches_leaf(leaf, parts[2:]) for leaf in OLD_SHIPPED_PLUGINS[parts[1]])
    return False


def _leaves(table, prefix=()):
    for key, value in table.items():
        path = (*prefix, key)
        if len(path) == 3 and path[0] == "harnesses" and path[2] == "env":
            yield path
        elif isinstance(value, dict) and value:
            yield from _leaves(value, path)
        else:
            yield path


OLD_COORDINATOR_PLUGINS = {
    "app",
    "ntfy",
    "claude-proxy",
    "git-proxy",
    "tools",
    "local-secrets",
    "webhooks",
    "places",
}


def worker_coordinator_plugins():
    """The [plugins.NAME] tables in coordinator.toml outside the eight the version before accepts;
    None when this Python reads no TOML."""
    if not CONFIG.exists():
        return []
    try:
        import tomllib  # not in macOS's Python
    except ImportError:
        return None
    plugins = tomllib.loads(CONFIG.read_text()).get("plugins")
    if not isinstance(plugins, dict):
        return []
    return sorted(name for name in plugins if name not in OLD_COORDINATOR_PLUGINS)


def agents_setting():
    """Whether coordinator.toml sets [coordinator] agents, which the version before refuses;
    None when this Python reads no TOML."""
    if not CONFIG.exists():
        return False
    try:
        import tomllib  # not in macOS's Python
    except ImportError:
        return None
    coordinator = tomllib.loads(CONFIG.read_text()).get("coordinator")
    return isinstance(coordinator, dict) and "agents" in coordinator


def top_table(name):
    """Whether coordinator.toml has [NAME], which the version before refuses; None when this Python reads no TOML."""
    if not CONFIG.exists():
        return False
    try:
        import tomllib  # not in macOS's Python
    except ImportError:
        return None
    return name in tomllib.loads(CONFIG.read_text())


def launch_settings():
    """The shared settings in coordinator.toml that the version before refuses whole; none known without a TOML reader."""
    if not CONFIG.exists():
        return []
    try:
        import tomllib  # not in macOS's Python
    except ImportError:
        return None
    found = set()
    for entry in tomllib.loads(CONFIG.read_text()).get("shared", []):
        settings = entry.get("settings")
        if isinstance(settings, dict):
            for parts in _leaves(settings):
                if not _old_coordinator_accepts(parts):
                    found.add(".".join(parts))
    return sorted(found)


def too_long(*_):
    """host.sh's time for the whole is over: what runs now fails, and each thing after it has 5 s."""
    signal.alarm(5)
    raise TimeoutError(0, "it took too long")


def main():
    asked = sys.argv[1:]
    if asked == ["--look"]:
        sys.exit(not look())
    if asked == ["--try"]:
        for path in chats_files():
            read(path)
        removed_workers()
        read(COORDINATOR / "leases.json")
    elif asked:
        sys.exit(__doc__)
    elif not DEPLOY.exists() or not re.search(r"^reached=back$", DEPLOY.read_text(), re.M):
        sys.exit("only a machine that goes back is repaired: deploy.py --back COMMIT")
    else:
        signal.signal(signal.SIGALRM, too_long)
        sys.exit(not repair())


if __name__ == "__main__":
    main()
