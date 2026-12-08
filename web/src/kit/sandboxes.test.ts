import { describe, expect, test } from "vitest";
import * as chat from "./chatState";
import { sandboxDown, parseSandbox } from "./models";
import { parseHistory, shownEntry } from "./support";
import type * as Wire from "./wire";
import { engineTopic } from "../test/topic";

const topic = (fields: Partial<Wire.Topic> = {}): Wire.Topic => ({ id: "t1", title: "fixer", state: "idle", master: false, manager: false, read: "0", created_ms: 0, muted: false, kept: false, ephemeral: false, reload_pending: false, ...fields });
const entry = (fields: Partial<Wire.HistoryEntry> = {}): Wire.HistoryEntry => ({ id: "h1", title: "fixer", provider: "claude", project: "groceries", state: "idle", updated_ms: 0, conversation_key: "k1", muted: false, kept: false, ephemeral: false, ...fields });

describe("project sandboxes", () => {
  test("a sandbox has a name Vendetta would give; a state this client does not know reads unreachable", () => {
    expect(parseSandbox({ name: "groceries", state: "stopped" })).toEqual({ name: "groceries", state: "stopped" });
    expect(parseSandbox({ name: "groceries", state: "rebooting" })).toEqual({ name: "groceries", state: "unreachable" });
    expect(parseSandbox({ name: "groceries" })).toEqual({ name: "groceries", state: "unreachable" });
    expect(parseSandbox(undefined)).toBeUndefined();
    expect(parseSandbox({ name: "../x", state: "running" })).toBeUndefined();
    expect(parseSandbox({ name: "Big", state: "running" })).toBeUndefined();
    expect(parseSandbox({ name: "a".repeat(64), state: "running" })).toBeUndefined();
    expect(sandboxDown({ name: "g", state: "running" })).toBe(false);
    expect(sandboxDown({ name: "g", state: "unavailable" })).toBe(true);
    expect(parseSandbox({ name: "g", state: "updating" })).toEqual({ name: "g", state: "updating" });
    expect(sandboxDown({ name: "g", state: "updating" })).toBe(true);
    expect(sandboxDown(undefined)).toBe(false);
  });

  test("chats and history carry the sandbox; local agents have none", () => {
    expect(engineTopic(topic({ sandbox: { name: "groceries", state: "running" } })).sandbox).toEqual({ name: "groceries", state: "running" });
    expect("sandbox" in engineTopic(topic())).toBe(false);

    const [inside, local] = parseHistory({ entries: [entry({ sandbox: { name: "groceries", state: "stopped" }, state: "exited" }), entry({ id: "h2" })] });
    expect(inside.sandbox).toEqual({ name: "groceries", state: "stopped" });
    expect("sandbox" in local).toBe(false);

  });

  test("history follows the chat's newer sandbox state", () => {
    const [stale] = parseHistory({ entries: [entry({ topic: "t1", sandbox: { name: "groceries", state: "running" } })] });
    const topics = { t1: engineTopic(topic({ sandbox: { name: "groceries", state: "unreachable" } })) };
    expect(shownEntry(stale, new Map(), topics).sandbox).toEqual({ name: "groceries", state: "unreachable" });
    const same = { t1: engineTopic(topic({ sandbox: { name: "groceries", state: "running" } })) };
    expect(shownEntry(stale, new Map(), same)).toBe(stale);
  });
});

describe("sandbox refusals", () => {
  const sending = () => chat.addOutgoing(chat.emptyState(), { clientId: "c1", topic: "t1", text: "go", kind: "text", blobs: [] });

  test("a refused send keeps the worker's sentence and its reason", () => {
    const [next, effects] = chat.apply(sending(), { type: "send_failed", client_id: "c1", reason: "sandbox_stopped", message: "The sandbox groceries is stopped." });
    expect(effects).toEqual([{ type: "sendFailed", clientId: "c1", message: "The sandbox groceries is stopped.", reason: "sandbox_stopped" }]);
    expect(chat.findLocal(next, "c1")).toMatchObject({ delivery: "failed", error: "The sandbox groceries is stopped.", refusal: "sandbox_stopped" });
    // A failure without a known reason is an ordinary one.
    const [plain] = chat.apply(sending(), { type: "send_failed", client_id: "c1", reason: "other", message: "Unknown topic" });
    expect(chat.findLocal(plain, "c1")?.refusal).toBeUndefined();
  });

  test("a refused request is never uncertain", () => {
    for (const type of ["agents_result", "page_result", "schedule_result", "task_result"]) {
      const [, effects] = chat.apply(chat.emptyState(), { type, request: "r1", ok: false, uncertain: true, reason: "sandbox_unreachable", message: "The sandbox groceries is out of reach." });
      expect(effects).toEqual([{ type: "result", result: { request: "r1", ok: false, value: null, message: "The sandbox groceries is out of reach.", uncertain: false, reason: "sandbox_unreachable" } }]);
    }
    const [, uncertain] = chat.apply(chat.emptyState(), { type: "agents_result", request: "r2", ok: false, uncertain: true, message: "Timed out" });
    expect(uncertain).toEqual([{ type: "result", result: { request: "r2", ok: false, value: null, message: "Timed out", uncertain: true } }]);
  });
});
