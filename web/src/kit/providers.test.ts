import { describe, expect, test } from "vitest";
import * as chat from "./chatState";
import { OWN_MACHINES, parseInstances, parseMachinesShared } from "./sharing";
import { buttons, connectFlow, entryEveryone, entryGroups, entryStatus, entrySwitch, expiry, flowOf, needsReload, parseEntries, reloadSummary, iconSymbol, isSwitch, ownLine, parseIcon, parseProvider, parseProviderItems, parseProviders, projectSources, statusLine, statusTone } from "./providers";

const base = { id: "acme", name: "Acme Code", icon: { symbol: "code" }, origin: "own", state: { status: "not_connected" }, actions: ["connect"], offers: [] };
const provider = (over: Record<string, unknown> = {}) => parseProvider({ ...base, ...over })!;

describe("providers", () => {
  test("a list keeps the worker's order, each id once, and drops ones it cannot read", () => {
    const parsed = parseProviders({
      version: 1,
      providers: [base, { ...base, name: "Again" }, { id: "Bad Id", name: "x" }, { id: "vault" }, { ...base, id: "vault", name: "Vault" }, "nope"],
    });
    expect(parsed?.version).toBe(1);
    expect(parsed?.providers.map((p) => [p.id, p.name])).toEqual([
      ["acme", "Acme Code"],
      ["vault", "Vault"],
    ]);
    expect(parseProviders({})).toBeUndefined();
  });

  test("unknown offer kinds and actions are skipped, known ones kept", () => {
    const p = provider({
      actions: ["connect", "teleport", "connect", "disconnect"],
      offers: [{ kind: "project_source", label: "Copy from Acme" }, { kind: "issues", label: "x" }, { kind: "git_host", hosts: ["acme.test", 3] }, { kind: "project_source" }],
    });
    expect(p.actions).toEqual(["connect", "disconnect"]);
    expect(p.offers).toEqual([
      { kind: "project_source", label: "Copy from Acme" },
      { kind: "git_host", hosts: ["acme.test"] },
    ]);
  });

  test("icons: known symbols, any other as box, and only small PNG or SVG data URLs", () => {
    expect(parseIcon({ symbol: "mic" })).toEqual({ symbol: "mic" });
    expect(parseIcon({ symbol: "rocket" })).toEqual({ symbol: "box" });
    expect(parseIcon(undefined)).toEqual({ symbol: "box" });
    expect(parseIcon({ image: "data:image/png;base64,AAAA" })).toEqual({ image: "data:image/png;base64,AAAA" });
    expect(parseIcon({ image: "data:image/svg+xml;base64,AAAA", symbol: "key" })).toEqual({ image: "data:image/svg+xml;base64,AAAA" });
    expect(parseIcon({ image: "https://example.test/x.png", symbol: "key" })).toEqual({ symbol: "key" });
    expect(parseIcon({ image: "data:text/html,<b>" })).toEqual({ symbol: "box" });
    expect(parseIcon({ image: "data:image/png;base64," + "A".repeat(30_000) })).toEqual({ symbol: "box" });
    expect(iconSymbol(undefined)).toBe("box");
  });

  test("status lines: known ones in words, an unknown one as its detail or Unavailable", () => {
    expect(statusLine(provider())).toBe("Not connected");
    expect(statusLine(provider({ state: { status: "connected", account: "octo", detail: "Expires in 3 days" } }))).toBe("Connected as octo · Expires in 3 days");
    expect(statusLine(provider({ state: { status: "shared", detail: "From Georgi" } }))).toBe("On · From Georgi");
    expect(statusLine(provider({ state: { status: "unavailable" } }))).toBe("Unavailable");
    expect(statusLine(provider({ state: { status: "hibernating", detail: "Asleep until Monday" } }))).toBe("Asleep until Monday");
    expect(statusLine(provider({ state: { status: "hibernating" } }))).toBe("Unavailable");
    expect(statusLine(provider({ state: {} }))).toBe("Unavailable");
    expect(statusTone(provider({ state: { status: "connected" } }))).toBe("live");
    expect(statusTone(provider({ state: { status: "error", detail: "Token revoked" } }))).toBe("alarm");
  });

  test("a person's own provider on People reads as one line", () => {
    expect(ownLine(provider({ state: { status: "connected", account: "octocat" } }))).toBe("Acme Code: connected as octocat");
    expect(ownLine(provider())).toBe("Acme Code: not connected");
    expect(ownLine(provider({ state: { status: "weird", detail: "Asleep" } }))).toBe("Acme Code: asleep");
  });

  test("buttons: known ones only, and none for what the admin gives", () => {
    expect(buttons(provider({ actions: ["disconnect", "submit", "connect", "share"] }))).toEqual(["disconnect", "connect"]);
    expect(buttons(provider({ origin: "admin", actions: ["connect"] }))).toEqual([]);
    expect(buttons(provider({ origin: "martian", actions: ["connect"] }))).toEqual([]);
    expect(isSwitch(provider({ origin: "admin", actions: ["share"] }))).toBe(true);
    expect(isSwitch(provider())).toBe(false);
  });

  test("flows: known kinds walked through, an unknown kind said so, only while connecting", () => {
    const code = provider({ state: { status: "connecting", flow: { kind: "device_code", code: "ABCD-1234", url: "https://acme.test/device", expires_ms: 5 } } });
    expect(flowOf(code)).toEqual({ kind: "device_code", code: "ABCD-1234", url: new URL("https://acme.test/device"), expiresMs: 5 });
    expect(flowOf(provider({ state: { status: "connecting", flow: { kind: "carrier_pigeon" } } }))?.kind).toBe("unknown");
    expect(flowOf(provider({ state: { status: "connected", flow: { kind: "secret" } } }))).toBeUndefined();
    // Only web addresses open; a flow without what it needs reads as unknown, as on iOS.
    expect(connectFlow({ kind: "open_url", url: "javascript:alert(1)" }).kind).toBe("unknown");
    expect(connectFlow({ kind: "open_url", url: "file:///etc/passwd" }).kind).toBe("unknown");
    expect(connectFlow({ kind: "device_code", code: "X", url: "data:text/html,hi" }).kind).toBe("unknown");
    expect(connectFlow({ kind: "device_code", url: "https://a.test" }).kind).toBe("unknown");
    expect(connectFlow({ kind: "secret", help_url: "javascript:alert(1)" })).toEqual({ kind: "secret", label: "Secret" });
    expect(flowOf(provider({ state: { status: "connecting", flow: { kind: "secret", label: "Token", placeholder: "tok_…" } } }))).toMatchObject({ kind: "secret", label: "Token", placeholder: "tok_…" });
  });

  test("project sources: connected providers offering one, labelled by the offer", () => {
    const source = { kind: "project_source", label: "Copy from Acme" };
    const list = [
      provider({ state: { status: "connected" }, offers: [source] }),
      provider({ id: "off", offers: [source] }),
      provider({ id: "given", origin: "admin", state: { status: "connected" }, offers: [source] }),
      provider({ id: "plain", state: { status: "connected" } }),
    ];
    expect(projectSources(list)).toEqual([
      { provider: "acme", label: "Copy from Acme" },
      { provider: "given", label: "Copy from Acme" },
    ]);
  });

  test("items need an id, a title, and something to clone", () => {
    expect(
      parseProviderItems({
        items: [
          { id: "1", title: "shop", subtitle: "A shop", private: true, updated_ms: 9, clone_url: "https://acme.test/me/shop.git" },
          { id: "2", title: "nothing to clone" },
          { id: "1", title: "again", clone_url: "x" },
          { id: "3", title: "notes", private: "yes", clone_url: "https://acme.test/me/notes.git" },
        ],
        cursor: "next",
      }),
    ).toEqual({
      items: [
        { id: "1", title: "shop", subtitle: "A shop", private: true, updated_ms: 9, clone_url: "https://acme.test/me/shop.git" },
        { id: "3", title: "notes", clone_url: "https://acme.test/me/notes.git" },
      ],
      cursor: "next",
    });
  });

  test("a code's time left", () => {
    expect(expiry({ kind: "open_url", url: new URL("https://a.test"), expiresMs: 10_000 + 125_000 }, 10_000)).toBe("Expires in 3 min");
    expect(expiry({ kind: "open_url", url: new URL("https://a.test"), expiresMs: 10_000 + 41_200 }, 10_000)).toBe("Expires in 42 s");
    expect(expiry({ kind: "open_url", url: new URL("https://a.test"), expiresMs: 10_000 }, 10_000)).toBe("Expired");
    expect(expiry({ kind: "open_url", url: new URL("https://a.test") }, 10_000)).toBeUndefined();
  });

  test("the providers event and feature reach the state", () => {
    let [state] = chat.apply(chat.emptyState(), { type: "welcome", epoch: "e", seq: 0, device: "d", features: { personal_hub: false, narration: false, narration_rewrite: false, voice_max_seconds: 900, providers: 1 } });
    expect(state.providersVersion).toBe(1);
    [state] = chat.apply(state, { type: "providers", seq: 1, version: 1, providers: [base, { kind: "nope" }] });
    expect(state.providers?.map((p) => p.id)).toEqual(["acme"]);
    // A frame it cannot read leaves what was there.
    [state] = chat.apply(state, { type: "providers", seq: 2 });
    expect(state.providers?.map((p) => p.id)).toEqual(["acme"]);
    [state] = chat.apply(state, { type: "welcome", epoch: "e", seq: 2, device: "d", features: { personal_hub: false, narration: false, narration_rewrite: false, voice_max_seconds: 900 } });
    expect(state.providersVersion).toBeUndefined();
  });

  describe("items", () => {
    const rows = [
      { id: "mcp:one", title: "one", subtitle: "Server", status: "shared", detail: "Runs as you", everyone: false, reload: true, actions: ["unshare", "share_all"] },
      { id: "skill:two", title: "two", subtitle: "Recipe", status: "off", detail: "Writes things", actions: ["share", "share_all", "levitate"] },
      { id: "skill:three", title: "three", subtitle: "Recipe", status: "shared", everyone: true, actions: ["unshare_all"] },
      { id: "skill:four", title: "four", subtitle: "Recipe", status: "unavailable", detail: "Holds something secret-shaped", actions: [] },
      { id: "skill:five", title: "five", status: "glowing", detail: "Glows in the dark", actions: [] },
      { id: "skill:six", title: "six", subtitle: "Recipe", status: "own", detail: "Theirs", actions: ["unshare"] },
      { id: "skill:two", title: "again", status: "off", actions: [] },
      { id: "skill:seven", status: "off" },
      { title: "eight", status: "off" },
      { id: "skill:nine", title: "nine" },
      "nope",
    ];

    test("a provider's rows: malformed ones and repeats left out, unknown actions skipped", () => {
      const p = provider({ items: rows });
      expect(p.items?.map((i) => i.id)).toEqual(["mcp:one", "skill:two", "skill:three", "skill:four", "skill:five", "skill:six"]);
      expect(p.items?.[1]).toEqual({ id: "skill:two", title: "two", subtitle: "Recipe", status: "off", detail: "Writes things", everyone: false, reload: false, actions: ["share", "share_all"] });
      expect(provider({}).items).toBeUndefined();
      expect(provider({ items: "nope" }).items).toBeUndefined();
      expect(parseEntries([])).toEqual([]);
    });

    test("status words, and an unknown one read as its detail", () => {
      const [one, two, three, four, five, six] = parseEntries(rows);
      expect(entryStatus(one)).toEqual({ text: "On", tone: "live", known: true });
      expect(entryStatus(two).text).toBe("Off");
      expect(entryStatus(three).text).toBe("On");
      expect(entryStatus(four).text).toBe("Unavailable");
      expect(entryStatus(six).text).toBe("Theirs wins");
      expect(entryStatus(five)).toEqual({ text: "Glows in the dark", tone: "muted", known: false });
    });

    test("switches from the actions: on when picked, locked while everyone has it, none without them", () => {
      const [one, two, three, four, , six] = parseEntries(rows);
      expect(entrySwitch(one)).toEqual({ on: true, locked: false });
      expect(entrySwitch(two)).toEqual({ on: false, locked: false });
      expect(entrySwitch(three)).toEqual({ on: true, locked: true });
      expect(entrySwitch(four)).toBeUndefined();
      expect(entrySwitch(six)).toEqual({ on: true, locked: false });
      expect(entryEveryone(one)).toEqual({ on: false });
      expect(entryEveryone(three)).toEqual({ on: true });
      expect(entryEveryone(six)).toBeUndefined();
      expect(needsReload(one)).toBe(true);
      expect(needsReload(two)).toBe(false);
      // The row's flag decides, never its id.
      expect(needsReload(parseEntries([{ id: "mcp:x", title: "x", status: "off", actions: [] }])[0])).toBe(false);
      expect(needsReload(parseEntries([{ id: "y", title: "y", status: "off", reload: true, actions: [] }])[0])).toBe(true);
    });

    test("grouped by subtitle in order, and searched by title, detail, or group", () => {
      const entries = parseEntries(rows);
      expect(entryGroups(entries).map((g) => [g.title, g.entries.map((e) => e.title)])).toEqual([
        ["Server", ["one"]],
        ["Recipe", ["two", "three", "four", "six"]],
        ["", ["five"]],
      ]);
      expect(entryGroups(entries, " WRITES ").map((g) => g.entries.map((e) => e.title))).toEqual([["two"]]);
      expect(entryGroups(entries, "server").map((g) => g.title)).toEqual(["Server"]);
      expect(entryGroups(entries, "zzz")).toEqual([]);
    });

    test("a reload's answer in one line, one person's or everyone's", () => {
      expect(reloadSummary({ name: "ana", sessions: [{ key: "a", state: "reloaded" }, { key: "b", state: "pending" }, { key: "c", state: "pending" }, { key: "d", state: "by_hand" }] })).toBe(
        "1 reloaded · 2 reload when idle · 1 started by hand, told to restart",
      );
      expect(reloadSummary({ item: "mcp:one", on: true, reloads: [{ name: "ana", sessions: [{ key: "a", state: "pending" }] }, { name: "ben", error: "not reachable" }] })).toBe("1 reloads when idle");
      expect(reloadSummary({ name: "ana", sessions: [] })).toBe("No running conversations to reload");
      expect(reloadSummary({ sessions: [{ state: "melted" }] })).toBe("1 melted");
    });

    test("instances carry the admin's own container projects' picker, and each person's rows", () => {
      const shared = { ...base, id: "picks", name: "Picks", origin: "admin", state: { status: "off", detail: "Nothing shared" }, actions: ["reload", "warp"], items: rows.slice(0, 2) };
      const value = { instances: [{ name: "ana", display_name: "Ana", providers: [shared] }], machines_shared: shared };
      const [ana] = parseInstances(value);
      expect(ana.providers[0].items?.map((i) => i.id)).toEqual(["mcp:one", "skill:two"]);
      expect(ana.providers[0].actions).toEqual(["reload"]);
      expect(parseMachinesShared(value)?.items?.length).toBe(2);
      expect(parseMachinesShared({ instances: [] })).toBeUndefined();
      expect(OWN_MACHINES).toBe("_machines");
    });
  });
});
