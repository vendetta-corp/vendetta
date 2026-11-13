import { describe, expect, it, test } from "vitest";
import { RULE, chatMenu } from "./chatMenu";

describe("a chat's menu", () => {
  test("on a chat row: a voice note first, then its other actions", () => {
    expect(chatMenu({ unread: true })).toEqual(["voice", "pin", "mute", "keep", "ephemeral", "read", RULE, "status", "usage", "terminal", "voiceMode", "rename", "picture", RULE, "managers", RULE, "stop", "delete"]);
    // Without transcription, neither a voice note nor voice mode.
    expect(chatMenu({ unread: true, voice: false })).toEqual(["pin", "mute", "keep", "ephemeral", "read", RULE, "status", "usage", "terminal", "rename", "picture", RULE, "managers", RULE, "stop", "delete"]);
    expect(chatMenu({ window: true, voice: false }).slice(0, 2)).toEqual(["open", RULE]);
  });

  test("on the board: its chat and a voice note first, then Interrupt and the rest in their order, the voice note not again", () => {
    const items = chatMenu({ window: true, interrupt: true, unread: true });
    expect(items).toEqual(["open", "voice", RULE, "interrupt", RULE, "pin", "mute", "keep", "ephemeral", "read", RULE, "status", "usage", "terminal", "voiceMode", "rename", "picture", RULE, "managers", RULE, "stop", "delete"]);
    const actions = items.filter((item) => item !== RULE);
    expect(new Set(actions).size).toBe(actions.length);
  });

  test("a manager's changes what its agents run on and stops managing; a member's leaves its team", () => {
    expect(chatMenu({ manager: true })).toEqual(["voice", "pin", "mute", "keep", "ephemeral", RULE, "status", "usage", "terminal", "voiceMode", "rename", "picture", RULE, "managers", "teamChoices", "stopManaging", RULE, "stop", "delete"]);
    expect(chatMenu({ member: true })).toContain("removeFromManager");
    // A sub-manager leaves its manager's team and keeps its own; releasing it never dissolves that.
    expect(chatMenu({ member: true, manager: true })).toEqual(["voice", "pin", "mute", "keep", "ephemeral", RULE, "status", "usage", "terminal", "voiceMode", "rename", "picture", RULE, "managers", "removeFromManager", "teamChoices", RULE, "stop", "delete"]);
    expect(chatMenu({ member: true })).not.toContain("teamChoices");
    // The Master is never in a team.
    expect(chatMenu({ master: true, manager: true })).not.toContain("teamChoices");
    expect(chatMenu({ master: true })).not.toContain("managers");
    // A declared agent's managers are its file's.
    expect(chatMenu({ declared: true, member: true })).not.toContain("managers");
    // Simple has no teams; a shared chat's are the sharer's.
    expect(chatMenu({ simple: true, member: true })).not.toContain("managers");
  });

  test("Master's is never renamed, kept, or deleted, and an agent no longer there is not stopped", () => {
    expect(chatMenu({ window: true, interrupt: true, master: true, live: false })).toEqual(["open", "voice", RULE, "interrupt", RULE, "pin", "mute", RULE, "status", "usage", "terminal", "voiceMode", "picture", RULE]);
  });

  test("only a declared agent or the Master is never ephemeral", () => {
    expect(chatMenu({ declared: true })).not.toContain("ephemeral");
    expect(chatMenu({ master: true })).not.toContain("ephemeral");
  });

  test("a declared agent's file names it and keeps its team: no rename, no leaving it, no stop managing; Start while paused or failed", () => {
    expect(chatMenu({ declared: true, member: true, manager: true })).toEqual(["voice", "pin", "mute", "keep", RULE, "status", "usage", "terminal", "voiceMode", "picture", RULE, "teamChoices", RULE, "stop", "delete"]);
    expect(chatMenu({ declared: true, manager: true })).not.toContain("stopManaging");
    expect(chatMenu({ declared: true, startable: true, live: false }).slice(-3)).toEqual([RULE, "start", "delete"]);
    // Only a declared agent starts here.
    expect(chatMenu({ startable: true })).not.toContain("start");
  });

  test("a shared chat's lists what a shared project gives, never the sharer's own actions", () => {
    const shared = { by: "Georgi", state: "linked" } as const;
    expect(chatMenu({ interrupt: true, manager: true, member: true, shared })).toEqual(["interrupt", RULE, "voice", "pin", "mute", RULE, "status", "usage", "terminal", "voiceMode"]);
    // Out of reach, nothing that writes.
    expect(chatMenu({ interrupt: true, shared: { ...shared, state: "unreachable" } })).toEqual(["pin", "mute", RULE, "status", "usage", "terminal"]);
  });

});

describe("Simple mode's menus", () => {
  const advanced = ["pin", "keep", "ephemeral", "status", "usage", "terminal", "voiceMode", "picture", "interrupt", "removeFromManager", "teamChoices", "stopManaging"];
  it("never offer an advanced action, for any chat", () => {
    for (const options of [
      { unread: true },
      { master: true, interrupt: true },
      { manager: true, member: true, interrupt: true },
      { live: false },
      { declared: true, startable: true },
      { window: true },
      { shared: { by: "Ana", state: "linked" as const } },
    ]) {
      const menu = chatMenu({ ...options, simple: true });
      for (const action of advanced) expect(menu, JSON.stringify(options)).not.toContain(action);
      expect(menu[0]).not.toBe(RULE);
      expect(menu.at(-1)).not.toBe(RULE);
      expect(menu.some((a, i) => a === RULE && menu[i + 1] === RULE)).toBe(false);
    }
  });
  it("keep what a chat needs", () => {
    expect(chatMenu({ unread: true, simple: true, working: true })).toEqual(["voice", "mute", "read", RULE, "rename", RULE, "stop", "delete"]);
    expect(chatMenu({ live: false, simple: true })).toEqual(["voice", "mute", RULE, "rename", RULE, "delete"]);
  });
  it("offer Stop only while the agent works, ready or not running alike", () => {
    expect(chatMenu({ simple: true })).toEqual(["voice", "mute", RULE, "rename", RULE, "delete"]);
    expect(chatMenu({ simple: true, live: false })).toEqual(chatMenu({ simple: true }));
    expect(chatMenu({ simple: true, working: true })).toContain("stop");
    // Advanced is unchanged.
    expect(chatMenu({})).toContain("stop");
  });
});
