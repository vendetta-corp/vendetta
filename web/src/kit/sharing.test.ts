import { describe, expect, test } from "vitest";
import * as chat from "./chatState";
import { originLabel, parseRefusal } from "./models";
import { allows, groupTitle, inputBlocked, parseShared, sharedWith } from "./sharing";
import type * as Wire from "./wire";
import { engineTopic } from "../test/topic";
import { served } from "../test/served";

const topic = (fields: Partial<Wire.Topic> = {}): Wire.Topic => ({ id: "t1", title: "shopper", state: "idle", master: false, manager: false, read: "0", created_ms: 0, muted: false, kept: false, ephemeral: false, reload_pending: false, ...fields });

/** A received chat's `shared` as the wire carries it; any role or kind it still has is ignored. */
const shared = { by: "Georgi", state: "linked" } as const;
const wireShared = (fields: object = {}) => ({ ...shared, ...fields }) as unknown as Wire.SharedFrom;

describe("shared chats", () => {
  test("a received chat carries its sharer and link; a given one, who has its project", () => {
    const received = engineTopic(topic({ shared: wireShared({ role: "collaborator", kind: "project" }), sandbox: { name: "groceries", state: "running" } }));
    expect(received.shared).toEqual(shared);
    expect("shares" in received).toBe(false);
    const given = engineTopic(topic({ shares: [{ id: "s1", name: "Ana" }] as unknown as Wire.ShareTo[] }));
    expect(given.shares).toEqual([{ id: "s1", name: "Ana" }]);
    expect("shared" in engineTopic(topic())).toBe(false);
  });

  test("a share without its sharer is none; an unknown link state reads unreachable", () => {
    expect(parseShared({ state: "linked" })).toBeUndefined();
    expect(parseShared({ by: "Georgi", state: "asleep" })?.state).toBe("unreachable");
    expect(parseShared({ by: "Georgi" })).toEqual({ by: "Georgi", state: "unreachable" });
  });

  test("a shared project lets the person prompt, answer, interrupt, resume, and start agents; never stop, delete, or approve", () => {
    for (const action of ["send", "answer", "interrupt", "commands", "photo", "resume", "create", "mute"] as const) expect(allows(shared, action)).toBe(true);
    for (const action of ["stop", "delete", "rename", "keep", "ephemeral", "team", "approve", "share"] as const) expect(allows(shared, action)).toBe(false);
    // Out of reach, nothing writes; their own mute is still theirs.
    expect(allows({ ...shared, state: "unreachable" }, "send")).toBe(false);
    expect(allows({ ...shared, state: "unreachable" }, "mute")).toBe(true);
    // In one's own chats everything.
    expect(allows(undefined, "delete")).toBe(true);
  });

  test("the composer's place says why a shared chat takes no input: only an unreachable sharer", () => {
    expect(inputBlocked({ ...shared, state: "unreachable" })).toBe("Georgi's Vendetta is not reachable. What shows is the last it sent.");
    expect(inputBlocked(shared)).toBeUndefined();
    expect(inputBlocked(undefined)).toBeUndefined();
  });

  test("a given chat's header names who has its project", () => {
    expect(sharedWith(undefined)).toBeUndefined();
    expect(sharedWith([{ id: "a", name: "Ana" }])).toBe("Shared with Ana");
    expect(sharedWith([{ id: "a", name: "Ana" }, { id: "b", name: "Ana" }, { id: "c", name: "Ben" }])).toBe("Shared with Ana and Ben");
    expect(sharedWith(["Ana", "Ben", "Cy"].map((name, i) => ({ id: String(i), name })))).toBe("Shared with Ana, Ben, and Cy");
  });

  test("a person's prompt is a card labelled with their name", () => {
    const [state] = chat.apply(chat.emptyState(), { type: "message", seq: 1, message: { id: "1", topic: "t1", from: "owner", ts: 1, kind: "text", text: "hi", format: "plain", origin: { kind: "person", name: "Ana", via: { kind: "agent", name: "Shopper" } } } });
    expect(state.messages.t1[0].origin).toEqual({ kind: "person", name: "Ana", via: { kind: "agent", name: "Shopper" } });
    expect(originLabel({ kind: "person", name: "Ana" })).toEqual({ lead: "From", name: "Ana" });
    // As on iOS, what of theirs sent it is not named.
    expect(originLabel({ kind: "person", name: "Ana", via: { kind: "agent", name: "Shopper" } })).toEqual({ lead: "From", name: "Ana" });
    expect(originLabel({ kind: "person", name: "Ana", via: { kind: "app" } })).toEqual({ lead: "From", name: "Ana" });
  });

  test("sharing's refusals are kept as reasons", () => {
    for (const reason of ["sandbox_busy", "sandbox_updating", "share_none", "sharer_only", "share_revoked", "peer_unreachable", "peer_unsupported", "not_sandbox", "not_git", "admin_only"]) expect(parseRefusal(reason)).toBe(reason);
    expect(parseRefusal("nope")).toBeUndefined();
  });
});

describe("groups", () => {
  test("a received project is its own group, titled with its sharer", () => {
    expect(groupTitle({ name: "groceries", sharedBy: "Georgi" })).toBe("groceries · Georgi");
    expect(groupTitle({ name: "groceries" })).toBe("groceries");
  });

  test("the chat list keeps a shared project apart from one's own of the same name", () => {
    let state = chat.emptyState();
    const events = [
      { type: "group", seq: 1, group: { id: "g1", name: "groceries", sandbox: { name: "groceries", state: "running" } } },
      { type: "group", seq: 2, group: { id: "g2", name: "groceries", shared_by: "Georgi" } },
      { type: "topic", seq: 3, topic: topic({ id: "a", group: "g1" }) },
      { type: "topic", seq: 4, topic: topic({ id: "b", group: "g2", shared: wireShared() }) },
    ];
    for (const e of events) [state] = chat.apply(state, e);
    const sections = chat.tree(served(state)).sections;
    expect(sections.map((s) => s.title).sort()).toEqual(["Chats", "groceries", "groceries · Georgi"]);
    expect(sections.find((s) => s.title === "groceries · Georgi")?.group?.sharedBy).toBe("Georgi");
  });
});

describe("events", () => {
  test("the admin feature is kept", () => {
    const [state] = chat.apply(chat.emptyState(), { type: "welcome", epoch: "e", seq: 0, device: "d", features: { personal_hub: false, narration: false, narration_rewrite: false, voice_max_seconds: 900, admin: true } });
    expect(state.admin).toBe(true);
  });

  test("a shared chat that goes says so: its project's share is unchanged", () => {
    let state = chat.emptyState();
    [state] = chat.apply(state, { type: "topic", seq: 1, topic: topic({ id: "s", title: "shopper", shared: wireShared() }) });
    const [after, effects] = chat.apply(state, { type: "topic_deleted", seq: 2, topic: "s" });
    expect(effects).toMatchObject([{ type: "unshared", topic: "s" }]);
    expect(after.topics.s).toBeUndefined();
  });
});
