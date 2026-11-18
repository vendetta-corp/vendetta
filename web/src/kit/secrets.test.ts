import { describe, expect, it } from "vitest";
import { itemWords, outcomeWords, requesterWords, saveWords, scopeWords, secretProvider, secretVerb, secretWhat, timeLeft } from "./secrets";
import type * as Wire from "./wire";

const NOW = 1_800_000_000_000;

const item = (title: string): Wire.SecretItem => ({ reference: `pass://Agents/${title}/password`, provider: "Proton Pass", vault: "Agents", title, kind: "login", field: "password" });

const read: Wire.SecretCard = {
  request: "r1",
  access: "read",
  requester: { kind: "agent", name: "Release", provider: "claude", project: "vendetta" },
  items: [item("GitHub PAT")],
  reason: "publish v1.2",
  command: "gh release create v1.2",
  expires_ms: NOW + 9.5 * 60_000,
  choices: [{ scope: "session", label: "This session", data: "a" }],
  deny: "d",
};

const save: Wire.SecretCard = {
  request: "r2",
  access: "save",
  requester: { kind: "agent", name: "Deploy", provider: "omp", machine: "box", person: "Ana" },
  save: { provider: "Proton Pass", title: "CI token", fields: ["password", "username"], vault: "v2", vaults: [{ id: "v1", name: "Agents", data: "x" }, { id: "v2", name: "Ops", data: "y" }] },
  expires_ms: NOW + 30_000,
  choices: [{ scope: "once", label: "Once", data: "o" }],
  deny: "d",
};

describe("secret cards, in the iOS app's words", () => {
  it("names what is asked for: a save's item, one item, or how many", () => {
    expect(secretWhat(read)).toBe("GitHub PAT");
    expect(secretWhat(save)).toBe("CI token");
    expect(secretWhat({ ...read, items: [item("GitHub PAT"), item("GitHub PAT")] })).toBe("GitHub PAT");
    expect(secretWhat({ ...read, items: [item("a"), item("b")] })).toBe("2 secrets");
    expect(secretWhat({ ...read, items: [] })).toBe("a secret");
  });

  it("says who asks and how", () => {
    expect(secretVerb(read)).toBe("asks for");
    expect(secretVerb(save)).toBe("asks to save");
    expect(secretVerb({ ...read, requester: { kind: "plugin", name: "telegram", path: ["token"] } })).toBe("reads");
    expect(requesterWords(read.requester)).toBe("Claude · vendetta");
    expect(requesterWords(save.requester)).toBe("OMP · in box · Ana's agent");
    expect(requesterWords({ kind: "plugin", name: "telegram", path: ["bot", "token"] })).toBe("Plugin · config bot.token");
    expect(secretProvider(read)).toBe("Proton Pass");
    expect(secretProvider({ ...read, items: [] })).toBe("Secret");
  });

  it("words an item and a save", () => {
    expect(itemWords(read.items![0])).toBe("password · Agents · Proton Pass");
    expect(saveWords(save.save!)).toBe("password, username · Proton Pass");
  });

  it("words how it ended", () => {
    expect(outcomeWords({ state: "allowed", scope: "session" })).toBe("Allowed · this session");
    expect(outcomeWords({ state: "allowed", scope: "project" })).toBe("Allowed · project, 8 h");
    expect(outcomeWords({ state: "allowed", scope: "once", vault: "Ops" })).toBe("Allowed · once · to Ops");
    expect(outcomeWords({ state: "allowed" })).toBe("Allowed");
    expect(outcomeWords({ state: "denied" })).toBe("Denied");
    expect(outcomeWords({ state: "expired" })).toBe("Expired");
    expect(outcomeWords({ state: "closed" })).toBe("Closed");
    expect(scopeWords("always")).toBe("always");
  });

  it("counts down in whole minutes, rounded up, then says it is expiring", () => {
    expect(timeLeft(read.expires_ms, NOW)).toBe("10 min left");
    expect(timeLeft(save.expires_ms, NOW)).toBe("1 min left");
    expect(timeLeft(NOW, NOW)).toBe("expiring");
  });
});
