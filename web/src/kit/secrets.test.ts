import { beforeEach, describe, expect, it } from "vitest";
import { setKnownHarnesses } from "./harnesses";
import { agentName, agentText, itemWords, outcomeWords, requesterWords, saveWords, scopeWords, secretProvider, secretVerb, secretWhat, timeLeft } from "./secrets";
import type * as Wire from "./wire";

const NOW = 1_800_000_000_000;

const harness = (id: string, name: string) => ({ id, name, capabilities: [], efforts: [], launchable: true, running: true });

beforeEach(() => setKnownHarnesses([harness("claude", "Claude"), harness("omp", "OMP")]));

const item = (title: string): Wire.SecretItem => ({ reference: `pass://Agents/${title}/password`, provider: "Proton Pass", vault: "Agents", title, kind: "login", field: "password" });

const read: Wire.SecretCard = {
  request: "r1",
  access: "read",
  requester: { name: "Release", provider: "claude", project: "vendetta" },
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
  requester: { name: "Deploy", provider: "omp", sandbox: "pantry", person: "Ana" },
  save: { provider: "Proton Pass", title: "CI token", fields: ["password", "username"], vault: "v2", vaults: [{ id: "v1", name: "Agents" }, { id: "v2", name: "Ops" }] },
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
    expect(requesterWords(read.requester)).toBe("Claude · vendetta");
    expect(requesterWords(save.requester)).toBe("OMP · in pantry · Ana's agent");
    expect(requesterWords({ name: "Solo" })).toBe("");
    expect(secretProvider(read)).toBe("Proton Pass");
    expect(secretProvider({ ...read, items: [] })).toBe("Secret");
  });

  it("words an item and a save", () => {
    expect(itemWords(read.items![0])).toBe("password · Agents · Proton Pass");
    expect(saveWords(save.save!)).toBe("password, username · Proton Pass");
  });

  it("words how it ended", () => {
    expect(outcomeWords({ state: "allowed", scope: "session" })).toBe("Allowed · this session");
    // How long a project grant lasts is the worker's to word; the line names the scope alone.
    expect(outcomeWords({ state: "allowed", scope: "project" })).toBe("Allowed · project");
    expect(outcomeWords({ state: "allowed", scope: "once", vault: "Ops" })).toBe("Allowed · once · to Ops");
    expect(outcomeWords({ state: "allowed" })).toBe("Allowed");
    expect(outcomeWords({ state: "denied" })).toBe("Denied");
    expect(outcomeWords({ state: "expired" })).toBe("Expired");
    expect(outcomeWords({ state: "closed" })).toBe("Closed");
    expect(scopeWords("always")).toBe("always");
  });

  it("words an ask and a confirmation", () => {
    const ask: Wire.SecretCard = { ...read, access: "ask", items: [], ask: { label: "GitHub\u202E 2FA code", origin: "https://github.com" }, choices: [{ scope: "once", label: "Send", data: "s" }] };
    const confirm: Wire.SecretCard = { ...read, access: "confirm", items: [], confirm: { title: "config's secrets", changes: [{ title: "pass://Builds", detail: "Agents see this vault" }] } };
    expect(secretVerb(ask)).toBe("asks you for");
    expect(secretWhat(ask)).toBe("“GitHub 2FA code”");
    expect(secretProvider(ask)).toBe("A value from you");
    expect(secretVerb(confirm)).toBe("asks you to confirm");
    expect(secretWhat(confirm)).toBe("config's secrets");
    expect(outcomeWords({ state: "allowed", scope: "once" }, "ask")).toBe("Sent");
    expect(outcomeWords({ state: "allowed", scope: "once" }, "confirm")).toBe("Confirmed");
    expect(outcomeWords({ state: "denied" }, "ask")).toBe("Denied");
  });

  it("counts down in whole minutes, rounded up, then says it is expiring", () => {
    expect(timeLeft(read.expires_ms, NOW)).toBe("10 min left");
    expect(timeLeft(save.expires_ms, NOW)).toBe("1 min left");
    expect(timeLeft(NOW, NOW)).toBe("expiring");
  });

  it("takes bidi controls and invisible characters out of the agent's words, keeping joiners", () => {
    expect(agentText("echo safe \u202E;~ fr- mr\u202C")).toBe("echo safe ;~ fr- mr");
    expect(agentText("a\u2066b\u2069c\u200Bd\u200Ee\u200Ff\u061Cg\u2060h\uFEFF")).toBe("abcdefgh");
    // A family emoji keeps its joiners; Persian keeps its non-joiner.
    expect(agentText("👨\u200D👩\u200D👧")).toBe("👨\u200D👩\u200D👧");
    expect(agentText("می\u200Cخواهم")).toBe("می\u200Cخواهم");
  });

  it("quotes the agent's title, so one called You never reads as the owner", () => {
    expect(agentName("Release")).toBe("“Release”");
    expect(agentName("Y\u200Bou\u202E")).toBe("“You”");
    expect(agentName(" \u200B ")).toBe("An agent");
    expect(secretWhat({ ...save, save: { ...save.save!, title: "CI\u202E token" } })).toBe("CI token");
    expect(saveWords({ ...save.save!, fields: ["pass\u200Bword"] })).toBe("password · Proton Pass");
  });
});
