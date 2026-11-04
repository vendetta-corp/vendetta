import { describe, expect, test } from "vitest";
import { RULE, chatMenu } from "./chatMenu";

describe("a chat's menu", () => {
  test("on a chat row: a voice note first, then its other actions", () => {
    expect(chatMenu({ unread: true })).toEqual(["voice", "pin", "mute", "keep", "read", RULE, "status", "usage", "terminal", "voiceMode", "rename", "picture", RULE, "stop", "delete"]);
  });

  test("on the board: its chat and a voice note first, then Interrupt and the rest in their order, the voice note not again", () => {
    const items = chatMenu({ window: true, interrupt: true, unread: true });
    expect(items).toEqual(["open", "voice", RULE, "interrupt", RULE, "pin", "mute", "keep", "read", RULE, "status", "usage", "terminal", "voiceMode", "rename", "picture", RULE, "stop", "delete"]);
    const actions = items.filter((item) => item !== RULE);
    expect(new Set(actions).size).toBe(actions.length);
  });

  test("Master's is never renamed, kept, or deleted, and an agent no longer there is not stopped", () => {
    expect(chatMenu({ window: true, interrupt: true, master: true, live: false })).toEqual(["open", "voice", RULE, "interrupt", RULE, "pin", "mute", RULE, "status", "usage", "terminal", "voiceMode", "picture", RULE]);
  });
});
