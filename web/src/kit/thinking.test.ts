import { describe, expect, it } from "vitest";
import { type Message, displayed, foldingResponses, fromWire, isStatus, latestLine, preview, rowMessages, rowPreview, spoken } from "./models";
import type * as Wire from "./wire";

function wire(fields: Partial<Wire.Message> & Pick<Wire.Message, "id" | "from">): Wire.Message {
  return { ts: 0, kind: "text", text: "", format: "plain", ...fields };
}

/** A running turn that thought, said something, thought again, and said more. */
const turn: Message = fromWire(
  wire({
    id: "7",
    topic: "t",
    from: "agent",
    format: "progress",
    responses: ["Weighing the **cache** first", "Reading the logs", "Maybe the key is stale", "Found it\n\nin `cache.rs`"],
    thinking: [0, 2],
    plan: { title: "Todo", done: 0, total: 1, phases: [] },
  }),
);

describe("thinking", () => {
  it("marks which responses are thinking as they become rows", () => {
    expect(turn.thinking).toEqual([0, 2]);
    const shown = displayed(turn);
    expect(shown.map((m) => m.id)).toEqual(["7~0", "7~1", "7~2", "7~3", "7"]);
    expect(shown.map((m) => !!m.thought)).toEqual([true, false, true, false, false]);
    expect(shown[0].format).toBe("plain");
    expect(shown[1].format).toBe("markdown");
    expect(shown.every((m) => m.thinking === undefined)).toBe(true);
    expect(isStatus(shown[4])).toBe(true);
    expect(shown[4].plan?.title).toBe("Todo");
    // A message without thinking has none.
    expect(fromWire(wire({ id: "8", from: "agent", format: "progress", responses: ["a"], thinking: [] })).thinking).toBeUndefined();
  });

  it("leaves thinking out entirely when it is hidden", () => {
    const shown = displayed(turn, false);
    expect(shown.map((m) => m.id)).toEqual(["7~1", "7~3", "7"]);
    const rows = foldingResponses(shown.filter((m) => !isStatus(m)));
    expect(rows).toHaveLength(1);
    expect(rowMessages(rows[0]).map((m) => m.text)).toEqual(["Reading the logs", "Found it\n\nin `cache.rs`"]);
    // A history copy of thinking alone leaves only its empty status, which the chat drops.
    const copy = fromWire(wire({ id: "9", from: "agent", format: "progress", responses: ["Considering the order"], thinking: [0], history: true }));
    expect(displayed(copy, false).filter((m) => !isStatus(m))).toEqual([]);
    expect(displayed(copy).filter((m) => !isStatus(m)).map((m) => m.thought)).toEqual([true]);
  });

  it("never reads thinking aloud", () => {
    expect(spoken(turn)).toBe("Reading the logs. Found it. in cache.rs.");
    const [thought, said] = displayed(turn);
    expect(spoken(thought)).toBe("");
    expect(spoken(said)).toBe("Reading the logs.");
    const copy = fromWire(wire({ id: "9", from: "agent", format: "progress", responses: ["Considering the order"], thinking: [0], history: true }));
    expect(spoken(copy)).toBe("");
  });

  it("never previews or summarizes with thinking", () => {
    const thinkingLast = { ...turn, responses: [...turn.responses!, "And whether the TTL is wrong"], thinking: [0, 2, 4] };
    expect(preview(thinkingLast)).toBe("Found it");
    expect(latestLine(thinkingLast)).toBe("in cache.rs");
    const onlyThinking = fromWire(wire({ id: "9", from: "agent", format: "progress", responses: ["Considering the order"], thinking: [0] }));
    expect(preview(onlyThinking)).toBe("Thinking…");
    expect(preview(displayed(turn)[0])).toBe("Thinking…");
  });

  it("never previews tool calls, so a turn of only those previews nothing", () => {
    const tools = fromWire(wire({ id: "10", from: "agent", format: "progress", responses: ["Reading it\n\n\u23FA Read(src/a.rs)", "\u23FA Bash(cargo test)"] }));
    expect(preview(tools)).toBe("Reading it");
    const only = fromWire(wire({ id: "11", from: "agent", format: "progress", responses: ["\u23FA Bash(cargo test)\n\u23FA Edit(src/a.rs)"] }));
    expect(preview(only)).toBe("");
  });

  it("says a turn that only thought is thinking only while the agent runs", () => {
    const onlyThinking = fromWire(wire({ id: "9", from: "agent", format: "progress", responses: ["Considering the order"], thinking: [0] }));
    expect(rowPreview(onlyThinking, "running")).toBe("Thinking…");
    // Interrupted before a word: the row says the agent's state.
    expect(rowPreview(onlyThinking, "idle")).toBe("Ready");
    expect(rowPreview(onlyThinking, "exited")).toBe("Exited");
    expect(rowPreview(displayed(onlyThinking)[0], "idle")).toBe("Ready");
    expect(rowPreview(turn, "idle")).toBe("Found it");
    expect(rowPreview(undefined, "idle")).toBe("Ready");
  });
});
