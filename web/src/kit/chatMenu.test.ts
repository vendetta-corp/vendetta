// The kit decides the menu (fixtures/kit/chat_menu.json); these check what web passes it from a Topic.
import { describe, expect, it } from "vitest";
import { chatLeaving, chatMenu, loginOffered, restartOffered } from "./chatMenu";
import { setKnownHarnesses } from "./harnesses";
import { engineTopic } from "../test/topic";
import type * as Wire from "./wire";

const topic = (fields: Partial<Wire.Topic> = {}) => engineTopic({ id: "t", title: "Docs", state: "idle", master: false, manager: false, read: "0", created_ms: 0, muted: false, kept: false, ephemeral: false, reload_pending: false, ...fields });
const actions = (...args: Parameters<typeof chatMenu>) => chatMenu(...args).map((s) => s.map((i) => i.action));

describe("a chat's menu from its topic", () => {
  it("reads its toggles, state, and team", () => {
    expect(actions(topic({ muted: true, kept: true, ephemeral: true, manager: true }), { pinned: true, voice: true })).toEqual([
      ["voiceNote", "unpin", "unmute", "unkeep", "notEphemeral", "usage", "terminal", "rename", "picture", "snooze", "settle", "managers", "teamUpdatesOn", "teamChoices", "stopManaging", "restart", "stop", "delete"],
    ]);
    const running = chatMenu(topic({ state: "running", managers: ["lead"] }), { interrupt: true, under: "lead" }, { lead: "Lead" });
    expect(running[0]).toEqual([{ action: "interrupt", title: "Interrupt", destructive: false, enabled: true, badge: null }]);
    expect(running[1].find((i) => i.action === "removeFromManager")?.title).toBe("Remove from Lead's team");
  });

  it("reads a declared agent, a start, a share, a stop, and an update", () => {
    expect(actions(topic({ state: "exited", declared: { folder: "/p", id: "d", paused: true, idle_stopped: false } }), {})).toEqual([["pin", "mute", "keep", "usage", "terminal", "picture", "snooze", "settle", "start", "delete"]]);
    expect(actions(topic({ state: "exited", start: { phase: "failed", since_ms: 0, retry: true } }), {})[0]).toContain("retry");
    expect(actions(topic({ shared: { by: "Ana", state: "unreachable" } }), { voice: true })).toEqual([["mute", "usage", "terminal", "snooze", "settle"]]);
    const over = topic({ state: "exited", ended: "Its conversation was never saved." });
    for (const kind of ["row", "bar", "swipes"] as const) expect(chatMenu(over, { voice: true, voiceMode: true }, {}, kind).flat().map((i) => i.action)).not.toEqual(expect.arrayContaining([expect.stringMatching(/^voice/)]));
    const restart = chatMenu(topic({ state: "running", stopping_ms: 1, stale_build: { running: "1" } }), {})[0].find((i) => i.action === "restart");
    expect(restart).toMatchObject({ title: "Restart · update available", badge: "1", enabled: false });
  });

  it("leaves the team it is drawn beneath, else its only one, and offers Restart as the bar does", () => {
    const member = topic({ managers: ["a", "b"] });
    expect(chatLeaving(member, "b")).toBe("b");
    expect(chatLeaving(member, undefined)).toBeUndefined();
    expect(chatLeaving(topic({ managers: ["a"] }), undefined)).toBe("a");
    expect(restartOffered(topic({ state: "running" }), false)).toBe(true);
    expect(restartOffered(topic({ state: "running" }), true)).toBe(false);
    expect(restartOffered(topic({ state: "running", stopping_ms: 1 }), false)).toBe(false);
    expect(restartOffered(topic({ state: "exited" }), false)).toBe(false);
    expect(restartOffered(topic({ state: "running", shared: { by: "Ana", state: "linked" } }), false)).toBe(false);
    expect(loginOffered(topic(), false, true)).toBe(true);
    expect(loginOffered(topic(), false, false)).toBe(false);
    expect(loginOffered(topic(), true, true)).toBe(false);
  });

  it("offers Go on headless or Go on in a terminal beside Restart only when allowed", () => {
    setKnownHarnesses([
      { id: "claude", name: "Claude", capabilities: ["launch", "headless"], efforts: [], launchable: true, running: true },
      { id: "codex", name: "Codex", capabilities: ["launch"], efforts: [], launchable: true, running: true },
    ]);
    const regular = topic({ provider: "claude" });
    const headless = topic({ provider: "claude", headless: true });
    for (const kind of ["row", "bar"] as const) {
      const regItems = chatMenu(regular, { restartHeadless: true }, {}, kind).flat();
      expect(regItems.find((i) => i.action === "goHeadless")).toMatchObject({ title: "Go on headless", enabled: true });
      const headItems = chatMenu(headless, { restartHeadless: true }, {}, kind).flat();
      expect(headItems.find((i) => i.action === "goTerminal")).toMatchObject({ title: "Go on in a terminal", enabled: true });
    }
    // Hidden without server feature, without harness capability, or for Master / sandbox / declared / shared.
    const hasSwitch = (t: ReturnType<typeof topic>, restartHeadless = true) =>
      chatMenu(t, { restartHeadless }).flat().some((i) => i.action === "goHeadless" || i.action === "goTerminal");
    expect(hasSwitch(regular, false)).toBe(false);
    expect(hasSwitch(topic({ provider: "codex" }))).toBe(false);
    expect(hasSwitch(topic({ provider: "claude", master: true }))).toBe(false);
    expect(hasSwitch(topic({ provider: "claude", sandbox: { name: "box", state: "running" } }))).toBe(false);
    expect(hasSwitch(topic({ provider: "claude", declared: { folder: "/p", id: "d", paused: false, idle_stopped: false } }))).toBe(false);
    expect(hasSwitch(topic({ provider: "claude", shared: { by: "Ana", state: "linked" } }))).toBe(false);
  });

  it("gates headless switch by computer and harness from launch_options.headless", async () => {
    const { canHeadlessOn } = await import("./launch");
    const options = {
      default_provider: "claude",
      ephemeral_after_ms: 0,
      providers: [],
      headless: { host: { claude: false }, mac: { claude: true } },
    };
    expect(canHeadlessOn(options, undefined, undefined, "claude")).toBe(true);
    expect(canHeadlessOn(options, undefined, undefined, "codex")).toBe(false);
    expect(canHeadlessOn(options, "mac", undefined, "claude")).toBe(true);
    expect(canHeadlessOn(options, "mac", undefined, "codex")).toBe(false);
    expect(canHeadlessOn(options, "old-box", undefined, "claude")).toBe(false);
    expect(canHeadlessOn(options, "desk", "desk", "claude")).toBe(true);
    expect(canHeadlessOn(undefined, undefined, undefined, "claude")).toBe(false);
  });
});
