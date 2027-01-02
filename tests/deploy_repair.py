#!/usr/bin/env python3
"""scripts/deploy/repair.py on files as this version writes them. A file it repaired is byte for byte the one the
version before would have written, which knows no key it does not write (`deny_unknown_fields`)."""

import hashlib
import json
import os
import sqlite3
import subprocess
import sys
import tempfile
from pathlib import Path

REPAIR = Path(__file__).resolve().parent.parent / "scripts/deploy/repair.py"
WORDS = "meet me at the dentist"


def compact(value) -> bytes:
    return json.dumps(value, ensure_ascii=False, separators=(",", ":")).encode()


def place(thread: str) -> dict:
    return {"channel": "app", "thread": thread, "group": "g1"}


def chats(owed=(), marked={}, held=()) -> bytes:
    """A chats file of the router's, its keys in its order: MARKED chats have a message whose sending was cut short."""
    topics = [{"conversation_key": f"k{at}", "destination": place(f"t{at}"), "name": "n", "title": title, "cursor": "é",
               "pending": {"kind": "input", "sequence": marked[at]} if at in marked else None}
              for at, title in enumerate(("Groceries – März", "Boat"))]
    on_their_way = [{"request": f"r{at}", "sequence": at, "destination": place(thread), "message": f"m{at}"}
                    for at, thread in enumerate(owed)]
    return compact({"version": 9, "topics": topics, "held_inputs": [{"destination": place("t0"), "sequences": list(held)}] if held else [], **({"owed": on_their_way} if owed else {}), "generation": 7})


def cursors(of: bytes) -> bytes:
    return compact({"generation": 7, "state": hashlib.sha256(of).hexdigest(), "cursors": [{"topic": 0, "cursor": "9"}]})


def workers(removed: bool) -> bytes:
    former = [{"identity_pub": "a", "id": "w1", "name": "old laptop", **({"removed": True} if removed else {})},
              {"identity_pub": "b", "id": "w2", "name": "attic", "icon": "x"}]
    return json.dumps({"workers": [{"id": "w3", "tags": []}], "former": former}, indent=2).encode()


def leases(**library) -> bytes:
    grant = {"job": "library", "holder": "w1", "epoch": 3, "expires_ms": 1}
    return json.dumps({"grants": [grant], "epochs": {"library": 3, "ntfy": 1}, **library}, indent=2).encode()


def main() -> None:
    with tempfile.TemporaryDirectory(prefix="vendetta-repair-") as folder:
        home = Path(folder).resolve()
        state = home / ".local/state"
        deploy = home / ".cache/vendetta-deploy/state"
        coordinator = state / "vendetta-coordinator"

        def write(path, raw):
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(raw)
            path.chmod(0o600)

        def files():
            return {path: path.read_bytes() for path in home.rglob("*") if path.is_file()}

        def run(*args, ok=True):
            done = subprocess.run([sys.executable, str(REPAIR), *args], env={**os.environ, "HOME": str(home)}, capture_output=True, text=True, timeout=60)
            said = done.stdout + done.stderr
            assert (done.returncode == 0) == ok, said
            assert WORDS not in said, said
            return said

        own = state / "vendetta/notifications/messaging-app-native-owner.json"
        ann = state / "vendetta/people/ann/state/vendetta/notifications/messaging-app-native-owner.json"
        edge = coordinator / "plugins/vendetta/notifications/messaging-app-native-owner.json"
        beside = own.with_name(own.name + ".cursors")
        for path, owed in ((own, ("t0", "t1", "t1")), (ann, ("gone",)), (edge, ())):
            write(path, chats(owed))
        write(beside, cursors(own.read_bytes()))
        write(own.with_name("messaging-telegram-1-2.json"), b"cut sho")
        write(coordinator / "workers.json", workers(removed=True))
        write(coordinator / "leases.json", leases(library={"id": "a", "revision": 38}, named="w1"))
        before = files()
        after = chats(marked={0: 0, 1: 2})  # each chat says that a message may not have arrived

        # Nothing changes before a deploy, by a look, or on a machine that does not go back.
        run("--try")
        said = run("--look", ok=False)
        assert "NOT free" in said and "removed computer again: old laptop" in said, said
        assert "takes out 3 messages" in said and "Boat (2), Groceries – März (1)" in said, said
        assert "1 messages on their way of ann's, from" in said, said
        assert "only a machine that goes back" in run(ok=False)
        write(deploy, b"asked=x\nreached=done\\ ended\n")
        assert "only a machine that goes back" in run(ok=False)
        deploy.unlink()
        assert files() == before

        # Cut short between the two files that belong together, then done again and once more.
        write(beside, cursors(after))
        write(deploy, b"asked=x\nreached=back\n")
        said = run()
        assert own.read_bytes() == after and beside.read_bytes() == cursors(after)
        assert "a chat without a name" not in said and "left alone" in said, said
        write(own, before[own])
        write(beside, before[beside])
        for copy in own.parent.glob("*.before-back-*"):
            copy.unlink()
        run()
        assert "took" not in run()
        for path, now in ((own, after), (ann, chats()), (edge, chats()), (beside, cursors(after)), (coordinator / "workers.json", workers(removed=False)),
                          (coordinator / "leases.json", leases())):
            assert path.read_bytes() == now, path
            assert path.stat().st_mode & 0o777 == 0o600
        # What it changed is beside it, and what it had no part in is as it was.
        for path, raw in before.items():
            copies = [copy.read_bytes() for copy in path.parent.glob(path.name + ".before-back-*")]
            assert copies == ([raw] if path.read_bytes() != raw else []), path

        # One the file still tells of is not told twice, and an older mark stays.
        write(own, chats(("t0", "t1"), marked={1: 9}, held=(0,)))
        run()
        assert own.read_bytes() == chats(marked={1: 9}, held=(0,))
        # What can't be repaired is named and keeps nothing else from it, nor does an odd message on its way.
        folder = ann.parent
        write(ann, chats(("t0",)))
        write(own, chats().replace(b'"generation"', b'"owed":[7,{"sequence":"x"}],"generation"'))
        write(coordinator / "workers.json", workers(removed=True))
        folder.chmod(0o500)
        said = run(ok=False)
        folder.chmod(0o700)
        assert f"NOT REPAIRED: ~/{ann.relative_to(home)}: Permission denied" in said and "Groceries" not in said, said
        assert ann.read_bytes() == chats(("t0",)) and own.read_bytes() == chats()
        assert (coordinator / "workers.json").read_bytes() == workers(removed=False)
        run()
        assert ann.read_bytes() == chats(marked={0: 0}) and not list(home.rglob(".repair-*"))

        # An open card for several computers goes, one for a single computer stays, and that alone keeps nobody waiting.
        def carded(*cards):
            listed = [{"request": f"c{at}", **({"also": ["c9"]} if also else {}), "destination": place("t1"), "message": f"m{at}"}
                      for at, also in enumerate(cards)]
            return chats().replace(b'"generation"', b'"secret_cards":' + compact(listed) + b',"generation"')
        write(own, carded(False, True))
        write(ann, carded(False, True).replace(b'{"request":"c0","destination":{"channel":"app","thread":"t1","group":"g1"},"message":"m0"},', b""))
        said = run("--look")
        assert "going back is free" in said and "1 open cards for several computers (a change to `agents_may` then waits for `vendetta owner confirm` on each, and shared launch settings are not known there): Boat (1)" in said, said
        assert "1 open cards for several computers (a change to `agents_may` then waits for `vendetta owner confirm` on each, and shared launch settings are not known there) of ann's, from" in said, said
        run()
        assert own.read_bytes() == carded(False) and ann.read_bytes() == chats()
        # A stop or deletion under way goes on without the mark that its agent was kept.
        ending = lambda kept: chats(marked={1: 5}).replace(b'{"kind":"input","sequence":5}', b'{"kind":"terminate","sequence":5,"delete":true' + kept + b"}")
        write(own, ending(b',"kept":true'))
        said = run("--look")
        assert "going back is free" in said and "1 `kept` marks of stops or deletions under way: Boat (1)" in said, said
        run()
        assert own.read_bytes() == ending(b"")
        # What asked something and may not have arrived is asked anew: nothing counts it as told.
        def asking(told):
            value = json.loads(chats())
            first, second = value["topics"]
            first.update(state="approval" if told else None, question_id="q" if told else None, question_pending=told, dialog={"id": "d"})
            second.update(state="approval", question_id="q", question_pending=True, **({"dialog": {"id": "d"}} if told else {}))
            if told:
                asks = (("question", "t0", "q"), ("approval", "t0", ""), ("dialog", "t1", "d"), ("approval", "t1", "a"), ("secret", "t1", "r"))
                value["unseen"] = [{"ask": ask, "destination": place(thread), "id": one, "tries": 0} for ask, thread, one in asks]
            return compact(value)
        for path in (own, ann, edge):
            write(path, asking(True))
        said = run("--look")
        assert "going back is free" in said and "5 marks of what asked something and may not have arrived (it is asked anew): Boat (3), Groceries – März (2)" in said, said
        run()
        assert [path.read_bytes() for path in (own, ann, edge)] == [asking(False)] * 3
        write(edge, chats())
        write(ann, chats())
        write(own, carded(False))
        # Updates for a manager elsewhere are counted, on going back too, and left there.
        updates = state / "vendetta/updates.json"
        write(updates, compact([{"manager": "m", "id": "i", "events": [{"member": WORDS}, {}]}, {"manager": "", "id": "", "events": [{}]}]))
        said = run("--look", ok=False)
        assert "3 updates for managers on other computers wait and are lost" in said and "NOT free" in said, said
        assert "3 updates for managers" in run() and updates.exists()
        write(updates, b"[")
        assert "NOT KNOWN whether updates" in run("--look", ok=False)
        write(updates, b"[]")

        # Saved messages their agents did not read, in a log the worker holds, part of it in the file beside it.
        path = state / "vendetta/log/log.db"
        path.parent.mkdir(parents=True)
        log = sqlite3.connect(path)
        log.executescript("PRAGMA locking_mode = EXCLUSIVE; PRAGMA journal_mode = WAL; PRAGMA wal_autocheckpoint = 0;"
                          "CREATE TABLE chat (no INTEGER, title TEXT);"
                          "CREATE TABLE row (chat INTEGER, state TEXT, request TEXT, text TEXT, data TEXT, id INTEGER PRIMARY KEY, n INTEGER, rev INTEGER, why TEXT);"
                          "CREATE TABLE log (rev INTEGER); INSERT INTO log VALUES (40);"
                          "INSERT INTO chat VALUES (1, 'Groceries'), (2, NULL);")
        kept = json.dumps({"kept": {"owners": True}, "attempt": "a"})
        before = {name: raw for name, raw in files().items() if name.parent != path.parent}
        log.executemany("INSERT INTO row (chat, state, request, text, data) VALUES (?, ?, ?, ?, ?)", [
            (1, "read", "r1", WORDS, kept), (1, "given", "r2", WORDS, json.dumps({"attempt": "a"})), (1, "given", None, WORDS, None)])
        log.commit()
        assert "going back is free" in run("--look")
        log.execute("INSERT INTO row (chat, state, request, text, data) VALUES (2, 'given', 'r0', ?, '{\"kept\":null}')", (WORDS,))
        log.commit()
        assert "1 saved messages are with their agents" in run("--look", ok=False)
        log.execute("DELETE FROM row WHERE request = 'r0'")
        log.executemany("INSERT INTO row (chat, state, request, text, data) VALUES (?, ?, ?, ?, ?)", [
            (1, "waiting", "r3", WORDS, kept), (1, "waiting", "r4", WORDS, kept), (2, "waiting", "r5", WORDS, kept), (2, "given", "r6", WORDS, kept)])
        log.commit()
        said = run("--look", ok=False)
        assert "3 saved messages were never given to their agents, and will not be once this goes back: Groceries (2), a chat without a name (1)" in said, said
        assert "1 saved messages are with their agents, not read yet" in said and "NOT free" in said, said
        assert log.execute("SELECT count(*) FROM row").fetchone() == (7,)
        # One an older version marked, with no process noted, is told of; one that was given to a process is settled.
        given = json.dumps({"kept": {"owners": True, "to": [7, "start"]}, "attempt": "a"})
        log.executemany("INSERT INTO row (chat, state, request, text, data) VALUES (?, ?, ?, ?, ?)", [(2, "may_have_arrived", "r8", WORDS, kept), (1, "may_have_arrived", "r9", WORDS, given)])
        log.commit()
        said = run("--look", ok=False)
        assert "1 saved messages were marked by an older version, may never have been given, and are not sent again: tell their owner: a chat" in said, said
        # Said on going back too, whose services are stopped by then. A new chat's first message ends there, in its place.
        first = json.dumps({"kept": {"owners": True, "starts_by": 9}})
        log.execute("INSERT INTO row (chat, state, request, text, data) VALUES (2, 'waiting', 'first', ?, ?)", (WORDS, first))
        log.execute("UPDATE row SET n = 5 WHERE request = 'r8'")
        log.commit()
        log.close()
        said = run()
        assert "1 first messages of new chats whose agent did not get them are marked as not sent" in said, said
        assert "3 saved messages were never given" in said and "first messages" not in run(), said
        log = sqlite3.connect(path)
        ended = "SELECT request, n, rev, why FROM row WHERE state = 'refused'"
        assert log.execute(ended).fetchall() == [("first", 6, 41, "not_started")]
        assert log.execute("SELECT rev FROM log").fetchall() == [(41,)]
        # One in a state this program does not know is not free, and stops nothing.
        log.execute("INSERT INTO row (chat, state, request, text, data) VALUES (1, 'waiting', 'r7', ?, 'cut sho')", (WORDS,))
        log.commit()
        assert "NOT KNOWN whether 1 saved messages wait" in run()
        log.close()
        assert {name: raw for name, raw in files().items() if name.parent != path.parent} == before
        path.write_bytes(b"no database, or one of a later version")
        assert "NOT KNOWN whether saved messages wait" in run("--look", ok=False)
        path.unlink()

        # Launch settings the coordinator shares are named, and left to the owner.
        config = home / ".config/vendetta/coordinator.toml"
        write(config, b"[[shared]]\nsettings.harnesses.claude.args = ['x']\nsettings.harnesses.default = 'claude'\n"
                      b"[[shared]]\n[shared.settings.harnesses.codex.env]\nA = 'b'\n")
        said = run("--look", ok=False)
        assert "refuses whole: harnesses.claude.args, harnesses.codex.env\n" in said, said
        write(config, b"[[shared]]\nsettings.icons = 'nerd'\n# settings.harnesses.claude.args = ['x']\n")
        assert "going back is free" in run("--look")

        # The apps' files lose the group chats, and that they were ever shown; a look says how many and is free.
        def app(groups, saved=6):
            topic = {"id": "t1", "name": "Boat – März", "group": "g1"}
            group = {"t2": {"id": "t2", "name": "n", "group_chat": {"chat": {"id": "g", "title": WORDS}, "counted": 4}}} if groups else {}
            return compact({"topics": {"t1": topic, **group}, "forgotten_ms": 5, **({"groups_shown": True} if groups is not None else {}), "saved_ms": saved})
        shown = [path.with_name("app-topics.json") for path in (own, ann, edge)]
        for path, groups in zip(shown, (True, False, None)):
            write(path, app(groups))
        said = run("--look")
        assert "hides 1 group chats" in said and said.count("group chats") == 1 and "going back is free" in said, said
        for _ in range(2):
            run()
            for path, groups in zip(shown, (True, False, None)):
                saved = json.loads(path.read_bytes())["saved_ms"]
                assert path.read_bytes() == app(None, saved), path
                # Not taken for an old copy put back: it was saved when the file was.
                assert saved == 6 if groups is None else abs(path.stat().st_mtime * 1000 - saved) < 5000, (path, saved)
        assert [len(list(path.parent.glob("app-topics.json.before-back-*"))) for path in shown] == [1, 1, 0]

        # `[coordinator] agents`, either way it is set, is the owner's to take out.
        for on in (b"true", b"false"):
            write(config, b"[coordinator]\nlisten = '127.0.0.1:1'\nagents = " + on + b"\n")
            said = run("--look", ok=False)
            assert "first take agents out of [coordinator]" in said and "NOT free" in said, said
        write(config, b"[coordinator]\nlisten = '127.0.0.1:1'\n[features]\n")
        said = run("--look", ok=False)
        assert "first take [features] out" in said and "NOT free" in said, said
        write(config, b"[coordinator]\nlisten = '127.0.0.1:1'\n# agents = true\n")
        assert "going back is free" in run("--look")
    print("deploy_repair: ok")


if __name__ == "__main__":
    main()
