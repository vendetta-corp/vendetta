import { describe, expect, test } from "vitest";
import { RULE, chatMenu } from "./chatMenu";

describe("a chat's menu", () => {
  test("on a chat row: a voice note first, then its other actions", () => {
    expect(chatMenu({ unread: true })).toEqual(["voice", "pin", "mute", "keep", "read", RULE, "status", "usage", "terminal", "voiceMode", "rename", "picture", RULE, "stop", "delete"]);
    // Without transcription, neither a voice note nor voice mode.
    expect(chatMenu({ unread: true, voice: false })).toEqual(["pin", "mute", "keep", "read", RULE, "status", "usage", "terminal", "rename", "picture", RULE, "stop", "delete"]);
    expect(chatMenu({ window: true, voice: false }).slice(0, 2)).toEqual(["open", RULE]);
  });

  test("on the board: its chat and a voice note first, then Interrupt and the rest in their order, the voice note not again", () => {
    const items = chatMenu({ window: true, interrupt: true, unread: true });
    expect(items).toEqual(["open", "voice", RULE, "interrupt", RULE, "pin", "mute", "keep", "read", RULE, "status", "usage", "terminal", "voiceMode", "rename", "picture", RULE, "stop", "delete"]);
    const actions = items.filter((item) => item !== RULE);
    expect(new Set(actions).size).toBe(actions.length);
  });

  test("a manager's changes what its agents run on and stops managing; a member's leaves its team", () => {
    expect(chatMenu({ manager: true })).toEqual(["voice", "pin", "mute", "keep", RULE, "status", "usage", "terminal", "voiceMode", "rename", "picture", RULE, "teamChoices", "stopManaging", RULE, "stop", "delete"]);
    expect(chatMenu({ member: true })).toContain("removeFromManager");
    // A sub-manager leaves its manager's team and keeps its own; releasing it never dissolves that.
    expect(chatMenu({ member: true, manager: true })).toEqual(["voice", "pin", "mute", "keep", RULE, "status", "usage", "terminal", "voiceMode", "rename", "picture", RULE, "removeFromManager", "teamChoices", RULE, "stop", "delete"]);
    expect(chatMenu({ member: true })).not.toContain("teamChoices");
    // The Master is never in a team.
    expect(chatMenu({ master: true, manager: true })).not.toContain("teamChoices");
  });

  test("Master's is never renamed, kept, or deleted, and an agent no longer there is not stopped", () => {
    expect(chatMenu({ window: true, interrupt: true, master: true, live: false })).toEqual(["open", "voice", RULE, "interrupt", RULE, "pin", "mute", RULE, "status", "usage", "terminal", "voiceMode", "picture", RULE]);
  });

  test("a declared agent's file names it and keeps its team: no rename, no leaving it, no stop managing; Start while paused or failed", () => {
    expect(chatMenu({ declared: true, member: true, manager: true })).toEqual(["voice", "pin", "mute", "keep", RULE, "status", "usage", "terminal", "voiceMode", "picture", RULE, "teamChoices", RULE, "stop", "delete"]);
    expect(chatMenu({ declared: true, manager: true })).not.toContain("stopManaging");
    expect(chatMenu({ declared: true, startable: true, live: false }).slice(-3)).toEqual([RULE, "start", "delete"]);
    // Only a declared agent starts here.
    expect(chatMenu({ startable: true })).not.toContain("start");
  });

  test("a shared chat's lists only what its role allows, never the sharer's own actions", () => {
    const viewer = { by: "Georgi", role: "viewer", kind: "chat", state: "linked" } as const;
    expect(chatMenu({ window: true, interrupt: true, unread: true, manager: true, member: true, shared: viewer })).toEqual(["open", RULE, "pin", "mute", "read", RULE, "status", "usage", "terminal"]);
    const collaborator = { ...viewer, role: "collaborator" } as const;
    expect(chatMenu({ interrupt: true, shared: collaborator })).toEqual(["interrupt", RULE, "voice", "pin", "mute", RULE, "status", "usage", "terminal", "voiceMode"]);
    // Out of reach, nothing that writes.
    expect(chatMenu({ interrupt: true, shared: { ...collaborator, state: "unreachable" } })).toEqual(["pin", "mute", RULE, "status", "usage", "terminal"]);
  });
});
