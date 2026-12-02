import { describe, expect, it } from "vitest";
import { elapsedText, fromWire, turnStart } from "./models";
import type * as Wire from "./wire";

function wire(fields: Partial<Wire.Message> & Pick<Wire.Message, "id" | "from" | "ts">): Wire.Message {
  return { kind: "text", text: "x", format: "plain", topic: "t", ...fields };
}

describe("the working line's elapsed time", () => {
  it("reads seconds, then minutes and seconds, then hours and minutes", () => {
    expect(elapsedText(0)).toBe("0s");
    expect(elapsedText(12_400)).toBe("12s");
    expect(elapsedText(80_000)).toBe("1m 20s");
    expect(elapsedText(3_780_000)).toBe("1h 3m");
    expect(elapsedText(-5)).toBe("0s");
  });

  it("counts from the newest prompt, else from when this device saw the turn run", () => {
    const prompt = fromWire(wire({ id: "1", from: "owner", ts: 1_000 }));
    const step = fromWire(wire({ id: "2", from: "agent", ts: 2_000, format: "progress" }));
    const final = fromWire(wire({ id: "3", from: "agent", ts: 3_000, format: "markdown" }));
    expect(turnStart([prompt, step], 9_000)).toBe(1_000);
    // A turn someone else started after the last reply: when it was first seen.
    expect(turnStart([prompt, final, step], 9_000)).toBe(9_000);
    expect(turnStart([], 9_000)).toBe(9_000);
  });

  it("counts from the worker's turn start whenever it says, whatever the messages", () => {
    const prompt = fromWire(wire({ id: "1", from: "owner", ts: 1_000 }));
    const final = fromWire(wire({ id: "3", from: "agent", ts: 3_000, format: "markdown" }));
    // A turn a manager or background work started: no prompt after the last reply.
    expect(turnStart([prompt, final], 9_000, 4_000)).toBe(4_000);
    expect(turnStart([], 9_000, 4_000)).toBe(4_000);
    expect(turnStart([prompt], 9_000, 1_200)).toBe(1_200);
  });
});
