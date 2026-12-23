import { describe, expect, test } from "vitest";
import { type HistoryEntry, historyMoved as moved, historySections, shownEntry, unmutedFirst } from "./support";
import type { ChatState } from "./chatState";
import type * as Wire from "./wire";
import { engineTopic } from "../test/topic";

const topic = (id: string, state: Wire.TopicState, fields: Partial<Wire.Topic> = {}) => engineTopic({ id, title: id, state, master: false, manager: false, read: "0", created_ms: 0, muted: false, kept: false, ephemeral: false, reload_pending: false, ...fields });

describe("when a held history is read again", () => {
  const ceo = topic("t1", "running");
  const lead = topic("t2", "idle");
  const before = { t1: ceo, t2: lead };
  const historyMoved = (was: ChatState["topics"], now: ChatState["topics"]) => moved({ topics: was, groups: {} }, { topics: now, groups: {} });

  test("a turn's end, a new chat, or one gone moves history", () => {
    expect(historyMoved(before, { ...before, t1: topic("t1", "idle") })).toBe(true);
    expect(historyMoved(before, { ...before, t3: topic("t3", "starting") })).toBe(true);
    expect(historyMoved(before, { t1: ceo })).toBe(true);
  });

  test("the same chats, or a change that keeps each state, do not", () => {
    expect(historyMoved(before, before)).toBe(false);
    expect(historyMoved(before, { ...before })).toBe(false);
    expect(historyMoved(before, { ...before, t2: topic("t2", "idle", { title: "Renamed" }) })).toBe(false);
  });

  test("a sharer who goes out of reach or comes back does, with none of their chats here", () => {
    const at = (sharedState: "linked" | "unreachable", name = "recipes") => ({ topics: before, groups: { g: { id: "g", name, sharedBy: "Ana", sharedState } } });
    expect(moved(at("linked"), at("unreachable"))).toBe(true);
    expect(moved(at("unreachable"), at("linked"))).toBe(true);
    expect(moved(at("linked"), at("linked", "cooking"))).toBe(false);
  });
});

describe("History's sections", () => {
  const entry = (id: string, exited: boolean, muted: boolean, topic?: string): HistoryEntry => ({ id, title: id, provider: "claude", project: "p", state: exited ? "exited" : "idle", exited, updatedMs: 0, conversationKey: `k-${id}`, muted, kept: false, ephemeral: false, ...(topic ? { topic } : {}) });

  test("the unmuted on top, live then exited, the muted below, each in the order given", () => {
    const entries = [entry("a", false, true), entry("b", false, false), entry("c", true, true), entry("d", true, false), entry("e", false, false)];
    const { live, exited, muted } = historySections(entries);
    expect(live.map((e) => e.id)).toEqual(["b", "e"]);
    expect(exited.map((e) => e.id)).toEqual(["d"]);
    expect(muted.map((e) => e.id)).toEqual(["a", "c"]);
    expect(unmutedFirst(entries).map((e) => e.id)).toEqual(["b", "d", "e", "a", "c"]);
  });

  test("a chat muted or unmuted since history was read moves its entry", () => {
    const listed = entry("a", false, false, "t1");
    const muted = shownEntry(listed, new Map(), { t1: topic("t1", "idle", { muted: true }) });
    expect(muted.muted).toBe(true);
    expect(shownEntry({ ...listed, muted: true }, new Map(), { t1: topic("t1", "idle") }).muted).toBe(false);
  });
});
