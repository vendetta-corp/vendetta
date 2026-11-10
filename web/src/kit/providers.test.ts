import { describe, expect, test } from "vitest";
import * as chat from "./chatState";
import { buttons, flowOf, iconSymbol, isSwitch, ownLine, parseIcon, parseProvider, parseProviderItems, parseProviders, projectSources, remaining, statusLine, statusTone } from "./providers";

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
    expect(statusLine(provider({ state: { status: "shared", detail: "From Georgi" } }))).toBe("From Georgi");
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
    expect(ownLine(provider({ state: { status: "weird", detail: "Asleep" } }))).toBe("Acme Code: Asleep");
  });

  test("buttons: known ones only, and none for what the admin gives", () => {
    expect(buttons(provider({ actions: ["disconnect", "submit", "connect", "share"] }))).toEqual(["connect", "disconnect"]);
    expect(buttons(provider({ origin: "admin", actions: ["connect"] }))).toEqual([]);
    expect(buttons(provider({ origin: "martian", actions: ["connect"] }))).toEqual([]);
    expect(isSwitch(provider({ origin: "admin", actions: ["share"] }))).toBe(true);
    expect(isSwitch(provider())).toBe(false);
  });

  test("flows: known kinds walked through, an unknown kind said so, only while connecting", () => {
    const code = provider({ state: { status: "connecting", flow: { kind: "device_code", code: "ABCD-1234", url: "https://acme.test/device", expires_ms: 5 } } });
    expect(flowOf(code)).toEqual({ kind: "device_code", flow: { kind: "device_code", code: "ABCD-1234", url: "https://acme.test/device", expires_ms: 5 } });
    expect(flowOf(provider({ state: { status: "connecting", flow: { kind: "carrier_pigeon" } } }))?.kind).toBe("unknown");
    expect(flowOf(provider({ state: { status: "connected", flow: { kind: "secret" } } }))).toBeUndefined();
    expect(flowOf(provider({ state: { status: "connecting", flow: { kind: "secret", label: "Token", placeholder: "tok_…" } } }))?.flow).toMatchObject({ label: "Token", placeholder: "tok_…" });
  });

  test("project sources: connected own providers offering one", () => {
    const source = { kind: "project_source", label: "Copy from Acme" };
    const list = [
      provider({ state: { status: "connected" }, offers: [source] }),
      provider({ id: "off", offers: [source] }),
      provider({ id: "given", origin: "admin", state: { status: "connected" }, offers: [source] }),
      provider({ id: "plain", state: { status: "connected" } }),
    ];
    expect(projectSources(list)).toEqual([{ provider: "acme", label: "Copy from Acme" }]);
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
    expect(remaining(10_000 + 125_000, 10_000)).toBe("2:05");
    expect(remaining(10_000, 10_000)).toBe("Expired");
  });

  test("the providers event and feature reach the state", () => {
    let [state] = chat.apply(chat.emptyState(), { type: "welcome", epoch: "e", device: "d", features: { personal_hub: false, narration: false, narration_rewrite: false, providers: 1 } });
    expect(state.providersVersion).toBe(1);
    [state] = chat.apply(state, { type: "providers", seq: 1, version: 1, providers: [base, { kind: "nope" }] });
    expect(state.providers?.map((p) => p.id)).toEqual(["acme"]);
    // A frame it cannot read leaves what was there.
    [state] = chat.apply(state, { type: "providers", seq: 2 });
    expect(state.providers?.map((p) => p.id)).toEqual(["acme"]);
    [state] = chat.apply(state, { type: "welcome", epoch: "e", device: "d", features: { personal_hub: false, narration: false, narration_rewrite: false } });
    expect(state.providersVersion).toBeUndefined();
  });
});
