import { describe, expect, it } from "vitest";
import type * as Wire from "./wire";
import { engineRows } from "../test/messages";

function wire(fields: Partial<Wire.Message> & Pick<Wire.Message, "id" | "from" | "ts">): Wire.Message {
  return { kind: "text", text: "", format: "plain", topic: "t", ...fields };
}

describe("interrupt marks", () => {
  const prompt = wire({ id: "1", from: "owner", ts: 1, text: "Run it", history: true });
  const reply = wire({ id: "2", from: "agent", ts: 2, text: "Running" });
  const status = wire({ id: "3", from: "agent", ts: 3, format: "progress", plan: { title: "Todo", done: 0, total: 1, phases: [] } });

  it("marks an interrupted message where it shows", () => {
    const marked = { ...reply, interrupted: true };
    expect([...engineRows([prompt, marked]).interrupted]).toEqual(["2"]);
  });

  it("puts the mark of a message not shown, the working line's status, under the last one shown before it", () => {
    const marked = { ...status, interrupted: true };
    expect([...engineRows([prompt, reply, marked]).interrupted]).toEqual(["2"]);
  });

  it("marks nothing when nothing was interrupted", () => {
    expect(engineRows([prompt, reply, status]).interrupted.size).toBe(0);
  });
});
