import { describe, expect, it, test } from "vitest";
import { RULE, chatMenu } from "./chatMenu";

const fixture = Object.values(
  import.meta.glob<{ cases: { options: Record<string, boolean | string | null>; actions: string[] }[] }>("../../../fixtures/kit/chat_menu.json", { eager: true, import: "default" }),
)[0];

describe("a chat's menu", () => {
  test("on a chat row: a voice note first, then its other actions", () => {
    expect(chatMenu({ unread: true })).toEqual(["voice", "pin", "mute", "keep", "ephemeral", "read", RULE, "usage", "terminal", "voiceMode", "rename", "picture", "managers", RULE, "restart", "stop", "delete"]);
    // Without transcription, neither a voice note nor voice mode.
    expect(chatMenu({ unread: true, voice: false })).toEqual(["pin", "mute", "keep", "ephemeral", "read", RULE, "usage", "terminal", "rename", "picture", "managers", RULE, "restart", "stop", "delete"]);
    expect(chatMenu({ window: true, voice: false }).slice(0, 2)).toEqual(["open", RULE]);
  });

  test("on the board: its chat and a voice note first, then Interrupt and the rest in their order, the voice note not again", () => {
    const items = chatMenu({ window: true, interrupt: true, unread: true });
    expect(items).toEqual(["open", "voice", RULE, "interrupt", RULE, "pin", "mute", "keep", "ephemeral", "read", RULE, "usage", "terminal", "voiceMode", "rename", "picture", "managers", RULE, "restart", "stop", "delete"]);
    const actions = items.filter((item) => item !== RULE);
    expect(new Set(actions).size).toBe(actions.length);
  });

  test("a manager's changes what its agents run on and stops managing; a member's leaves its team", () => {
    expect(chatMenu({ manager: true })).toEqual(["voice", "pin", "mute", "keep", "ephemeral", RULE, "usage", "terminal", "voiceMode", "rename", "picture", "managers", RULE, "teamChoices", "stopManaging", RULE, "restart", "stop", "delete"]);
    expect(chatMenu({ member: true })).toContain("removeFromManager");
    // A sub-manager leaves its manager's team and keeps its own; releasing it never dissolves that.
    expect(chatMenu({ member: true, manager: true })).toEqual(["voice", "pin", "mute", "keep", "ephemeral", RULE, "usage", "terminal", "voiceMode", "rename", "picture", "managers", RULE, "removeFromManager", "teamChoices", RULE, "restart", "stop", "delete"]);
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
    expect(chatMenu({ window: true, interrupt: true, master: true, live: false })).toEqual(["open", "voice", RULE, "interrupt", RULE, "pin", "mute", RULE, "usage", "terminal", "voiceMode", "picture"]);
  });

  test("only a declared agent or the Master is never ephemeral", () => {
    expect(chatMenu({ declared: true })).not.toContain("ephemeral");
    expect(chatMenu({ master: true })).not.toContain("ephemeral");
  });

  test("a declared agent's file names it and keeps its team: no rename, no leaving it, no stop managing; Start while paused or failed", () => {
    expect(chatMenu({ declared: true, member: true, manager: true })).toEqual(["voice", "pin", "mute", "keep", RULE, "usage", "terminal", "voiceMode", "picture", RULE, "teamChoices", RULE, "restart", "stop", "delete"]);
    expect(chatMenu({ declared: true, manager: true })).not.toContain("stopManaging");
    expect(chatMenu({ declared: true, startable: true, live: false }).slice(-3)).toEqual([RULE, "start", "delete"]);
    // Only a declared agent starts here.
    expect(chatMenu({ startable: true })).not.toContain("start");
  });

  test("another worker's, out of reach while the app is direct, offers no terminal and no stop", () => {
    const menu = chatMenu({ unreachable: true });
    expect(menu).not.toContain("terminal");
    expect(menu).not.toContain("stop");
    expect(menu).not.toContain("restart");
    expect(menu).toContain("delete");
    expect(menu.at(-1)).not.toBe(RULE);
  });

  test("a shared chat's lists what a shared project gives, never the sharer's own actions", () => {
    const shared = { by: "Georgi", state: "linked" } as const;
    expect(chatMenu({ interrupt: true, manager: true, member: true, shared })).toEqual(["interrupt", RULE, "voice", "pin", "mute", RULE, "usage", "terminal", "voiceMode"]);
    // Out of reach, nothing that writes.
    expect(chatMenu({ interrupt: true, shared: { ...shared, state: "unreachable" } })).toEqual(["pin", "mute", RULE, "usage", "terminal"]);
  });

});

describe("Simple mode's menus", () => {
  const advanced = ["restart", "pin", "keep", "ephemeral", "usage", "terminal", "voiceMode", "picture", "interrupt", "removeFromManager", "teamChoices", "stopManaging"];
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

describe("a starting chat's menu", () => {
  it("leaves out Interrupt, a voice note, and Stop, as iOS does, and keeps Delete", () => {
    const actions = chatMenu({ window: true, interrupt: true, voice: true, starting: true });
    for (const hidden of ["interrupt", "voice", "restart", "stop"]) expect(actions).not.toContain(hidden);
    expect(actions).toContain("delete");
    expect(actions[0]).not.toBe(RULE);
    expect(actions.at(-1)).not.toBe(RULE);
    expect(actions.some((a, i) => a === RULE && actions[i + 1] === RULE)).toBe(false);
  });
});

// The kit's Rust chat_menu tests read the same cases (web/scripts/chat-menu-fixture.ts writes them).
test("every case of the shared fixture lists what it says", () => {
  expect(fixture.cases.length).toBeGreaterThan(300);
  for (const { options, actions } of fixture.cases) {
    const { shared, ...flags } = options;
    const asked = { ...flags, ...(shared ? { shared: { by: "Ana", state: shared } } : {}) } as Parameters<typeof chatMenu>[0];
    expect(chatMenu(asked), JSON.stringify(options)).toEqual(actions);
  }
});

test("an ended Master's menu never ends on a rule", () => {
  expect(chatMenu({ master: true, live: false }).at(-1)).not.toBe(RULE);
});
