import { describe, expect, test } from "vitest";
import { parseCanvas } from "./canvas";
import * as chat from "./chatState";
import { fromWireTopic, machineDown, parseMachine } from "./models";
import { parseOverview } from "./overview";
import { parseHistory, shownEntry } from "./support";
import type * as Wire from "./wire";

const topic = (fields: Partial<Wire.Topic> = {}): Wire.Topic => ({ id: "t1", title: "fixer", state: "idle", master: false, manager: false, read: "0", created_ms: 0, muted: false, kept: false, ephemeral: false, reload_pending: false, ...fields });
const entry = (fields: Partial<Wire.HistoryEntry> = {}): Wire.HistoryEntry => ({ id: "h1", title: "fixer", provider: "claude", project: "groceries", state: "idle", updated_ms: 0, conversation_key: "k1", kept: false, ephemeral: false, ...fields });

describe("project machines", () => {
  test("a machine has a name Muxscope would give; a state this client does not know reads unreachable", () => {
    expect(parseMachine({ name: "groceries", state: "stopped" })).toEqual({ name: "groceries", state: "stopped" });
    expect(parseMachine({ name: "groceries", state: "rebooting" })).toEqual({ name: "groceries", state: "unreachable" });
    expect(parseMachine({ name: "groceries" })).toEqual({ name: "groceries", state: "unreachable" });
    expect(parseMachine(undefined)).toBeUndefined();
    expect(parseMachine({ name: "../x", state: "running" })).toBeUndefined();
    expect(parseMachine({ name: "Big", state: "running" })).toBeUndefined();
    expect(parseMachine({ name: "a".repeat(64), state: "running" })).toBeUndefined();
    expect(machineDown({ name: "g", state: "running" })).toBe(false);
    expect(machineDown({ name: "g", state: "unavailable" })).toBe(true);
    expect(machineDown(undefined)).toBe(false);
  });

  test("chats, history, overview agents, and canvas windows carry the machine; local agents have none", () => {
    expect(fromWireTopic(topic({ machine: { name: "groceries", state: "running" } })).machine).toEqual({ name: "groceries", state: "running" });
    expect("machine" in fromWireTopic(topic())).toBe(false);

    const [inside, local] = parseHistory({ entries: [entry({ machine: { name: "groceries", state: "stopped" }, state: "exited" }), entry({ id: "h2" })] });
    expect(inside.machine).toEqual({ name: "groceries", state: "stopped" });
    expect("machine" in local).toBe(false);

    const agent = (fields: Partial<Wire.OverviewAgent>): Wire.OverviewAgent => ({ id: "", title: "fixer", provider: "claude", project: "groceries", state: "running", detail: "", updated_ms: 0, conversation_key: "k1", kept: false, ephemeral: false, ...fields });
    const overview = parseOverview({
      attention: [],
      running: [agent({ machine: { name: "groceries", state: "running" } }), agent({ conversation_key: "k2" })],
      ready: [],
      ended: [agent({ state: "exited", machine: { name: "groceries", state: "lost" } as unknown as Wire.AgentMachine })],
      projects: [],
      schedules: [],
      tasks: { available: false, items: [] },
    });
    expect(overview?.running.map((a) => a.machine)).toEqual([{ name: "groceries", state: "running" }, undefined]);
    expect(overview?.ended[0].machine).toEqual({ name: "groceries", state: "unreachable" });

    // A machine agent has no host pane, and the server says whether its screen can be read.
    const canvas = parseCanvas({
      windows: [
        { key: "k1", x: 0, y: 0, w: 80, h: 24, state: "running", terminal: true, topic: "t1", machine: { name: "groceries", state: "running" } },
        { key: "k2", x: 0, y: 30, w: 80, h: 24, state: "idle", terminal: false, topic: "t2", machine: { name: "groceries", state: "unreachable" } },
        { key: "k3", x: 0, y: 60, w: 80, h: 24, state: "idle", terminal: true, topic: "t3" },
      ],
      frames: [],
    });
    expect(canvas?.windows.map((w) => [w.terminal, w.machine?.state])).toEqual([
      [true, "running"],
      [false, "unreachable"],
      [true, undefined],
    ]);
  });

  test("history follows the chat's newer machine state", () => {
    const [stale] = parseHistory({ entries: [entry({ topic: "t1", machine: { name: "groceries", state: "running" } })] });
    const topics = { t1: fromWireTopic(topic({ machine: { name: "groceries", state: "unreachable" } })) };
    expect(shownEntry(stale, new Map(), topics).machine).toEqual({ name: "groceries", state: "unreachable" });
    const same = { t1: fromWireTopic(topic({ machine: { name: "groceries", state: "running" } })) };
    expect(shownEntry(stale, new Map(), same)).toBe(stale);
  });
});

describe("machine refusals", () => {
  const sending = () => chat.addOutgoing(chat.emptyState(), { clientId: "c1", topic: "t1", text: "go", kind: "text", blobs: [] });

  test("a refused send keeps the worker's sentence and its reason", () => {
    const [next, effects] = chat.apply(sending(), { type: "send_failed", client_id: "c1", reason: "machine_stopped", message: "The machine groceries is stopped." });
    expect(effects).toEqual([{ type: "sendFailed", clientId: "c1", message: "The machine groceries is stopped.", reason: "machine_stopped" }]);
    expect(chat.findLocal(next, "c1")).toMatchObject({ delivery: "failed", error: "The machine groceries is stopped.", refusal: "machine_stopped" });
    // A failure without a known reason is an ordinary one.
    const [plain] = chat.apply(sending(), { type: "send_failed", client_id: "c1", reason: "other", message: "Unknown topic" });
    expect(chat.findLocal(plain, "c1")?.refusal).toBeUndefined();
  });

  test("a refused request is never uncertain", () => {
    for (const type of ["agents_result", "page_result", "schedule_result", "task_result"]) {
      const [, effects] = chat.apply(chat.emptyState(), { type, request: "r1", ok: false, uncertain: true, reason: "machine_unreachable", message: "The machine groceries is out of reach." });
      expect(effects).toEqual([{ type: "result", result: { request: "r1", ok: false, value: null, message: "The machine groceries is out of reach.", uncertain: false, reason: "machine_unreachable" } }]);
    }
    const [, uncertain] = chat.apply(chat.emptyState(), { type: "agents_result", request: "r2", ok: false, uncertain: true, message: "Timed out" });
    expect(uncertain).toEqual([{ type: "result", result: { request: "r2", ok: false, value: null, message: "Timed out", uncertain: true } }]);
  });
});
