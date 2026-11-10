import { describe, expect, it } from "vitest";
import { fromWire, interruptedAt, isStatus } from "./models";
import type * as Wire from "./wire";

function wire(fields: Partial<Wire.Message> & Pick<Wire.Message, "id" | "from" | "ts">): Wire.Message {
  return { kind: "text", text: "", format: "plain", topic: "t", ...fields };
}

describe("interruptedAt", () => {
  const prompt = fromWire(wire({ id: "1", from: "owner", ts: 1, text: "Run it" }));
  const reply = fromWire(wire({ id: "2", from: "agent", ts: 2, text: "Running" }));
  const status = fromWire(wire({ id: "3", from: "agent", ts: 3, format: "progress", plan: { title: "Todo", done: 0, total: 1, phases: [] } }));

  it("marks an interrupted message where it shows", () => {
    const marked = fromWire(wire({ id: "2", from: "agent", ts: 2, text: "Running", interrupted: true }));
    expect([...interruptedAt([prompt, marked], [prompt, marked])]).toEqual(["2"]);
  });

  it("puts the mark of a message not shown, the working line's status, under the last one shown before it", () => {
    const marked = { ...status, interrupted: true };
    expect(isStatus(marked)).toBe(true);
    expect([...interruptedAt([prompt, reply, marked], [prompt, reply])]).toEqual(["2"]);
  });

  it("marks nothing when nothing was interrupted", () => {
    expect(interruptedAt([prompt, reply, status], [prompt, reply]).size).toBe(0);
  });
});
