import { describe, expect, test } from "vitest";
import { parseInstances } from "./sharing";
import { buttons, connectFlow, entryGroups, entryStatus, expiry, flowOf, flowUrl, iconSymbol, isSwitch, ownLine, parseIcon, parseProvider, parseProviderItems, parseProviderNode, parseRows, statusLine, statusTone } from "./providers";
import { askOf, providerKey } from "./ui";

const base = { name: "Acme Code", icon: { symbol: "code" }, origin: "own", state: { status: "not_connected" }, actions: [{ id: "connect", on: { action: "connect" } }] };
const node = (over: Record<string, unknown> = {}) => parseProviderNode({ kind: "provider", ...base, ...over })!;
const given = (over: Record<string, unknown> = {}) => parseProvider({ id: "speech", name: "Speech", icon: { symbol: "server" }, origin: "admin", state: { status: "shared" }, actions: ["unshare"], ...over })!;

describe("the provider element", () => {
  test("a node needs a name; its actions by id, each once, known ones only, with their index", () => {
    expect(parseProviderNode({ kind: "provider" })).toBeUndefined();
    const p = node({
      actions: [{ id: "connect", on: { action: "go" } }, { id: "teleport", on: { action: "t" } }, { id: "connect", on: { action: "again" } }, { id: "disconnect" }, { id: "submit", on: { action: "s" } }, "nope"],
    });
    expect(p.actions).toEqual([
      { id: "connect", item: 0 },
      { id: "submit", item: 4 },
    ]);
    expect(node({ origin: "martian" }).origin).toBe("admin");
    expect(node().items).toBeUndefined();
  });

  test("the page's provider node: its root when it is one, else the first it holds", () => {
    expect(providerKey({ rev: 1, title: "", root: "p", nodes: { p: { kind: "provider" } } })).toBe("p");
    expect(providerKey({ rev: 1, title: "", root: "top", nodes: { top: { kind: "stack", children: ["x"] }, x: { kind: "provider" } } })).toBe("x");
    expect(providerKey({ rev: 1, title: "", root: "top", nodes: { top: { kind: "stack" } } })).toBeUndefined();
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
    expect(node({ icon: { image: "javascript:alert(1)" } }).icon).toEqual({ symbol: "box" });
  });

  test("status lines: known ones in words, an unknown one as its detail or Unavailable", () => {
    expect(statusLine(node())).toBe("Not connected");
    expect(statusLine(node({ state: { status: "connected", account: "octo", detail: "Expires in 3 days" } }))).toBe("Connected as octo · Expires in 3 days");
    expect(statusLine(node({ state: { status: "shared", detail: "From Georgi" } }))).toBe("On · From Georgi");
    expect(statusLine(node({ state: { status: "unavailable" } }))).toBe("Unavailable");
    expect(statusLine(node({ state: { status: "hibernating", detail: "Asleep until Monday" } }))).toBe("Asleep until Monday");
    expect(statusLine(node({ state: { status: "hibernating" } }))).toBe("Unavailable");
    expect(statusLine(node({ state: {} }))).toBe("Unavailable");
    expect(statusTone(node({ state: { status: "connected" } }))).toBe("live");
    expect(statusTone(node({ state: { status: "error", detail: "Token revoked" } }))).toBe("alarm");
  });

  test("buttons: known ones only, and none for what the admin gives", () => {
    const actions = ["disconnect", "submit", "connect"].map((id) => ({ id, on: { action: id } }));
    expect(buttons(node({ actions }))).toEqual(["disconnect", "connect"]);
    expect(buttons(node({ origin: "admin" }))).toEqual([]);
    expect(buttons(node({ origin: "martian" }))).toEqual([]);
  });

  test("flows: known kinds walked through, an unknown kind said so, only while connecting", () => {
    const code = node({ state: { status: "connecting", flow: { kind: "device_code", code: "ABCD-1234", url: "https://acme.test/device", expires_ms: 5 } } });
    expect(flowOf(code)).toEqual({ kind: "device_code", code: "ABCD-1234", url: new URL("https://acme.test/device"), expiresMs: 5 });
    expect(flowOf(node({ state: { status: "connecting", flow: { kind: "carrier_pigeon" } } }))?.kind).toBe("unknown");
    expect(flowOf(node({ state: { status: "connected", flow: { kind: "secret" } } }))).toBeUndefined();
    // Only https, or http on this computer, opens; a flow without what it needs reads as unknown, as on iOS.
    expect(connectFlow({ kind: "open_url", url: "javascript:alert(1)" }).kind).toBe("unknown");
    expect(connectFlow({ kind: "open_url", url: "file:///etc/passwd" }).kind).toBe("unknown");
    expect(connectFlow({ kind: "open_url", url: "http://acme.test/login" }).kind).toBe("unknown");
    expect(connectFlow({ kind: "open_url", url: "http://127.0.0.1:8123/login" })).toMatchObject({ kind: "open_url" });
    expect(connectFlow({ kind: "device_code", code: "X", url: "data:text/html,hi" }).kind).toBe("unknown");
    expect(connectFlow({ kind: "device_code", url: "https://a.test" }).kind).toBe("unknown");
    expect(connectFlow({ kind: "secret", help_url: "javascript:alert(1)" })).toEqual({ kind: "secret", label: "Secret" });
    expect(connectFlow({ kind: "secret", help_url: "http://vault.test/tokens" })).toEqual({ kind: "secret", label: "Secret" });
    expect(flowOf(node({ state: { status: "connecting", flow: { kind: "secret", label: "Token", placeholder: "tok_…" } } }))).toMatchObject({ kind: "secret", label: "Token", placeholder: "tok_…" });
    expect(flowUrl("http://localhost:9/x")?.host).toBe("localhost:9");
    expect(flowUrl("http://[::1]/x")?.hostname).toBe("[::1]");
    expect(flowUrl("http://127.evil.test/x")).toBeUndefined();
    expect(flowUrl("ftp://acme.test")).toBeUndefined();
  });

  test("a code's time left", () => {
    expect(expiry({ kind: "open_url", url: new URL("https://a.test"), expiresMs: 10_000 + 125_000 }, 10_000)).toBe("Expires in 3 min");
    expect(expiry({ kind: "open_url", url: new URL("https://a.test"), expiresMs: 10_000 + 41_200 }, 10_000)).toBe("Expires in 42 s");
    expect(expiry({ kind: "open_url", url: new URL("https://a.test"), expiresMs: 10_000 }, 10_000)).toBe("Expired");
    expect(expiry({ kind: "open_url", url: new URL("https://a.test") }, 10_000)).toBeUndefined();
  });

  describe("items", () => {
    const rows = [
      { id: "mcp:one", title: "one", subtitle: "Server", status: "shared", detail: "Runs as you" },
      { id: "skill:two", title: "two", subtitle: "Recipe", status: "off", detail: "Writes things" },
      { id: "skill:three", title: "three", subtitle: "Recipe", status: "shared" },
      { id: "skill:four", title: "four", subtitle: "Recipe", status: "unavailable", detail: "Holds something secret-shaped" },
      { id: "skill:five", title: "five", status: "glowing", detail: "Glows in the dark" },
      { id: "skill:six", title: "six", subtitle: "Recipe", status: "own", detail: "Theirs" },
      { id: "skill:two", title: "again", status: "off" },
      { id: "skill:seven", status: "off" },
      { title: "eight", status: "off" },
      { id: "skill:nine", title: "nine" },
      "nope",
    ];

    test("a provider's rows: malformed ones and repeats left out", () => {
      const p = node({ items: rows });
      expect(p.items?.map((i) => i.id)).toEqual(["mcp:one", "skill:two", "skill:three", "skill:four", "skill:five", "skill:six"]);
      expect(p.items?.[1]).toEqual({ id: "skill:two", title: "two", subtitle: "Recipe", status: "off", detail: "Writes things" });
      expect(node({ items: "nope" }).items).toBeUndefined();
      expect(parseRows([])).toEqual([]);
    });

    test("status words, and an unknown one read as its detail", () => {
      const [one, two, three, four, five, six] = parseRows(rows);
      expect(entryStatus(one)).toEqual({ text: "On", tone: "live", known: true });
      expect(entryStatus(two).text).toBe("Off");
      expect(entryStatus(three).text).toBe("On");
      expect(entryStatus(four).text).toBe("Unavailable");
      expect(entryStatus(six).text).toBe("Theirs wins");
      expect(entryStatus(five)).toEqual({ text: "Glows in the dark", tone: "muted", known: false });
    });

    test("grouped by subtitle in order, and searched by title, detail, or group", () => {
      const entries = parseRows(rows);
      expect(entryGroups(entries).map((g) => [g.title, g.entries.map((e) => e.title)])).toEqual([
        ["Server", ["one"]],
        ["Recipe", ["two", "three", "four", "six"]],
        ["", ["five"]],
      ]);
      expect(entryGroups(entries, " WRITES ").map((g) => g.entries.map((e) => e.title))).toEqual([["two"]]);
      expect(entryGroups(entries, "server").map((g) => g.title)).toEqual(["Server"]);
      expect(entryGroups(entries, "zzz")).toEqual([]);
    });
  });
});

describe("asks", () => {
  test("text, note, Cancel, and each choice by its index; one this client cannot follow is left out", () => {
    expect(
      askOf({
        title: "Share almanac",
        text: "Reload them now?",
        note: "Each reloads once idle.",
        choices: [{ label: "Later", on: { action: "share" } }, { label: "Beam", on: { teleport: {} } }, { label: "Now", style: "primary", on: { action: "share_reload" } }, { label: "Close" }, { on: { action: "x" } }],
      }),
    ).toEqual({
      title: "Share almanac",
      text: "Reload them now?",
      note: "Each reloads once idle.",
      cancel: "Cancel",
      choices: [
        { index: 0, label: "Later", on: { action: "share" } },
        { index: 2, label: "Now", style: "primary", on: { action: "share_reload" } },
        { index: 3, label: "Close" },
      ],
    });
    expect(askOf({ text: "Sure?", cancel: "Later", choices: [{ label: "Now", on: { action: "go" } }] })?.cancel).toBe("Later");
    expect(askOf({ text: "Sure?", choices: [] })).toBeUndefined();
    expect(askOf({ choices: [{ label: "Now" }] })).toBeUndefined();
    expect(askOf(undefined)).toBeUndefined();
  });
});

describe("a person's providers on People", () => {
  test("what the admin gives is a switch; their own a line", () => {
    expect(isSwitch(given())).toBe(true);
    expect(isSwitch(given({ origin: "own", actions: [] }))).toBe(false);
    expect(given({ actions: ["share", "teleport", "reload"] }).actions).toEqual(["share"]);
    const own = given({ id: "acme", name: "Acme Code", origin: "own", actions: [], state: { status: "connected", account: "octocat" } });
    expect(ownLine(own)).toBe("Acme Code: connected as octocat");
    expect(ownLine(given({ name: "Acme Code", state: { status: "not_connected" } }))).toBe("Acme Code: not connected");
    expect(ownLine(given({ name: "Acme Code", state: { status: "weird", detail: "Asleep" } }))).toBe("Acme Code: asleep");
    const [ana] = parseInstances({ instances: [{ name: "ana", providers: [{ id: "speech", name: "Speech", origin: "admin", state: { status: "off" }, actions: ["share"] }, { id: "Bad Id", name: "x" }] }] });
    expect(ana.providers.map((p) => p.id)).toEqual(["speech"]);
  });
});

describe("project sources", () => {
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
});
