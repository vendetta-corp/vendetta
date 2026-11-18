import { describe, expect, it } from "vitest";
import { askWords, itemDetail, outcomeWords, requesterDetail, requesterName, saveDetail, saveVault, secretStatus, secretSummary, secretTitle, timeLeft } from "./secrets";
import type * as Wire from "./wire";

const NOW = 1_800_000_000_000;

const read: Wire.SecretCard = {
  request: "r1",
  access: "read",
  requester: { kind: "agent", name: "Release", provider: "Claude", project: "vendetta" },
  items: [{ reference: "pass://Agents/GitHub PAT/password", provider: "Proton Pass", vault: "Agents", title: "GitHub PAT", kind: "login", field: "password" }],
  reason: "publish v1.2",
  command: "gh release create v1.2",
  expires_ms: NOW + 9.5 * 60_000,
  choices: [{ scope: "session", label: "This session", data: "a" }],
  deny: "d",
};

const save: Wire.SecretCard = {
  request: "r2",
  access: "save",
  requester: { kind: "agent", name: " ", machine: "box" },
  save: { provider: "Proton Pass", title: "CI token", fields: ["password", "username"], vault: "v2", vaults: [{ id: "v1", name: "Agents", data: "x" }, { id: "v2", name: "Ops", data: "y" }] },
  expires_ms: NOW + 30_000,
  choices: [{ scope: "once", label: "Once", data: "o" }],
  deny: "d",
};

describe("secret cards", () => {
  it("is open until it has a decision or its time is up", () => {
    expect(secretStatus(read, NOW)).toBe("open");
    expect(secretStatus(read, read.expires_ms)).toBe("expired");
    expect(secretStatus({ ...read, decision: { state: "denied" } }, NOW)).toBe("denied");
    expect(secretStatus({ ...read, decision: { state: "closed" } }, NOW)).toBe("closed");
  });

  it("names who asks: an agent by title and what runs it, a plugin by name and config key", () => {
    expect(requesterName(read.requester)).toBe("Release");
    expect(requesterDetail(read.requester)).toBe("Claude, vendetta");
    expect(requesterName(save.requester)).toBe("An agent");
    expect(requesterDetail(save.requester)).toBe("box");
    const plugin: Wire.SecretRequester = { kind: "plugin", name: "telegram", path: ["bot", "token"] };
    expect(requesterName(plugin)).toBe("telegram plugin");
    expect(requesterDetail(plugin)).toBe("bot.token in its config");
    expect(requesterDetail({ kind: "plugin", name: "ntfy" })).toBe("its config");
  });

  it("says what is asked for", () => {
    expect(askWords(read)).toBe("asks for");
    expect(askWords(save)).toBe("asks to save");
    expect(secretTitle(read)).toBe("GitHub PAT");
    expect(secretTitle(save)).toBe("CI token");
    expect(secretTitle({ ...read, items: [...read.items!, { ...read.items![0], title: "npm" }] })).toBe("GitHub PAT, npm");
    expect(itemDetail(read.items![0])).toBe("password · Agents · Proton Pass");
    expect(saveDetail(save.save!)).toBe("password, username · Proton Pass");
    expect(saveVault(save.save!)?.name).toBe("Ops");
    expect(secretSummary(read)).toBe("Release asks for GitHub PAT");
  });

  it("words how it ended", () => {
    expect(outcomeWords({ ...read, decision: { state: "allowed", scope: "session" } }, "allowed")).toBe("Allowed for this session");
    expect(outcomeWords({ ...read, decision: { state: "allowed", scope: "once" } }, "allowed")).toBe("Allowed once");
    expect(outcomeWords({ ...read, decision: { state: "allowed", scope: "project" } }, "allowed")).toBe("Allowed for the project");
    expect(outcomeWords({ ...read, decision: { state: "allowed", scope: "always" } }, "allowed")).toBe("Always allowed");
    expect(outcomeWords({ ...read, decision: { state: "allowed" } }, "allowed")).toBe("Allowed");
    expect(outcomeWords({ ...save, decision: { state: "allowed", scope: "once", vault: "Ops" } }, "allowed")).toBe("Saved to Ops");
    expect(outcomeWords(read, "denied")).toBe("Denied");
    expect(outcomeWords(read, "expired")).toBe("Expired");
    expect(outcomeWords(read, "closed")).toBe("Closed");
  });

  it("counts down in whole minutes", () => {
    expect(timeLeft(read.expires_ms, NOW)).toBe("9 min left");
    expect(timeLeft(save.expires_ms, NOW)).toBe("Under a minute left");
    expect(timeLeft(NOW, NOW)).toBe("Expired");
  });
});
