import { describe, expect, it } from "vitest";
import * as chat from "./chatState";
import { type Message, displayed, foldingResponses, fromWire, latestLine, rowMessages, notifies, rowsFrom, windowStart } from "./models";
import type * as Wire from "./wire";
import { engineMessage, engineState } from "../test/messages";

function wire(fields: Partial<Wire.Message> & Pick<Wire.Message, "id" | "from">): Wire.Message {
  return { ts: 0, kind: "text", text: "", format: "plain", ...fields };
}

/** A running turn that thought, said something, thought again, and said more. */
const turnWire = wire({
    id: "7",
    topic: "t",
    from: "agent",
    format: "progress",
    responses: ["Weighing the **cache** first", "Reading the logs", "Maybe the key is stale", "Found it\n\nin `cache.rs`"],
    thinking: [0, 2],
    plan: { title: "Todo", done: 0, total: 1, phases: [] },
});
const turn: Message = engineMessage(turnWire);

describe("thinking", () => {
  it("marks which responses are thinking as they become rows", () => {
    expect(turn.thinking).toEqual([0, 2]);
    const shown = displayed(turn);
    expect(shown.map((m) => m.id)).toEqual(["7~0", "7~1", "7~2", "7~3", "7"]);
    expect(shown.map((m) => !!m.thought)).toEqual([true, false, true, false, false]);
    expect(shown[0].format).toBe("plain");
    expect(shown[1].format).toBe("markdown");
    expect(shown.every((m) => m.thinking === undefined)).toBe(true);
    expect(shown.map((m) => !!m.isStatus)).toEqual([false, false, false, false, true]);
    expect(shown.map((m) => !!m.mayBeSpoken)).toEqual([false, true, false, true, false]);
    expect(shown[4].plan?.title).toBe("Todo");
    // A message without thinking has none.
    expect(fromWire(wire({ id: "8", from: "agent", format: "progress", responses: ["a"], thinking: [] })).thinking).toBeUndefined();
  });

  it("leaves thinking out entirely when it is hidden", () => {
    const shown = displayed(turn, false);
    expect(shown.map((m) => m.id)).toEqual(["7~1", "7~3", "7"]);
    const rows = foldingResponses(shown.filter((m) => !m.isStatus));
    expect(rows).toHaveLength(1);
    expect(rowMessages(rows[0]).map((m) => m.text)).toEqual(["Reading the logs", "Found it\n\nin `cache.rs`"]);
    // A history copy of thinking alone leaves only its empty status, which the chat drops.
    const copy = engineMessage(wire({ id: "9", from: "agent", format: "progress", responses: ["Considering the order"], thinking: [0], history: true }));
    expect(displayed(copy, false).filter((m) => !m.isStatus)).toEqual([]);
    expect(displayed(copy).filter((m) => !m.isStatus).map((m) => m.thought)).toEqual([true]);
  });

  it("never reads thinking aloud", () => {
    const state = engineState([turnWire]);
    expect(chat.spokenText(state, turn)).toBe("Reading the logs. Found it. in cache.rs.");
    const [thought, said] = displayed(turn);
    expect(chat.spokenText(state, thought)).toBe("");
    expect(chat.spokenText(state, said)).toBe("Reading the logs.");
    const copy = wire({ id: "9", topic: "t", from: "agent", format: "progress", responses: ["Considering the order"], thinking: [0], history: true });
    expect(chat.spokenText(engineState([copy]), engineMessage(copy))).toBe("");
  });

  it("never previews or summarizes with thinking", () => {
    const thinkingLast = wire({ ...turnWire, responses: [...turnWire.responses!, "And whether the TTL is wrong"], thinking: [0, 2, 4] });
    expect(chat.preview(engineState([thinkingLast]), engineMessage(thinkingLast))).toBe("Found it");
    // The working line is the newest response's, thinking or not, as on iOS.
    expect(latestLine(engineMessage(thinkingLast))).toBe("And whether the TTL is wrong");
    const onlyThinking = wire({ id: "9", topic: "t", from: "agent", format: "progress", responses: ["Considering the order"], thinking: [0] });
    expect(chat.preview(engineState([onlyThinking]), engineMessage(onlyThinking))).toBe("Thinking…");
    expect(chat.preview(engineState([turnWire]), displayed(turn)[0])).toBe("Thinking…");
  });

  it("never previews tool calls, so a turn of only those previews nothing", () => {
    const tools = wire({ id: "10", topic: "t", from: "agent", format: "progress", responses: ["Reading it\n\n\u23FA Read(src/a.rs)", "\u23FA Bash(cargo test)"] });
    expect(chat.preview(engineState([tools]), engineMessage(tools))).toBe("Reading it");
    const only = wire({ id: "11", topic: "t", from: "agent", format: "progress", responses: ["\u23FA Bash(cargo test)\n\u23FA Edit(src/a.rs)"] });
    expect(chat.preview(engineState([only]), engineMessage(only))).toBe("");
  });

  it("says a turn that only thought is thinking only while the agent runs", () => {
    const state = engineState([wire({ id: "9", topic: "t", from: "agent", format: "progress", responses: ["Considering the order"], thinking: [0] })]);
    expect(chat.rowPreview(state, "t", "running")).toBe("Thinking…");
    // Interrupted before a word: the row says the agent's state.
    expect(chat.rowPreview(state, "t", "idle")).toBe("Ready");
    expect(chat.rowPreview(state, "t", "exited")).toBe("Exited");
    expect(chat.rowPreview(engineState([turnWire]), "t", "idle")).toBe("Found it");
    expect(chat.rowPreview(state, "none", "idle")).toBeUndefined();
  });
});

describe("the chat's window", () => {
  const plain = (id: string, from: "owner" | "agent" = "agent") => fromWire(wire({ id, from, text: `said ${id}` }));
  const step = (id: string) => fromWire(wire({ id, from: "agent", format: "progress", text: `step ${id}` }));
  const shown = (m: Message) => displayed(m);

  it("counts a folded run of in-between responses as one row, so a short chat shows whole", () => {
    // The brief, a manager's message, then 60 in-between responses: three rows, all shown.
    const list = [plain("brief", "owner"), plain("manager"), ...Array.from({ length: 60 }, (_, i) => step(`s${i}`))];
    expect(windowStart(list, 60, shown, true)).toBe(0);
    // Unfolded, each response is a row: the window takes the newest 60.
    expect(windowStart(list, 60, shown, false)).toBe(2);
  });

  it("takes no room for what shows nothing, and starts after the newest rows only when older ones exist", () => {
    const hidden = engineMessage(wire({ id: "h", from: "agent", format: "progress", responses: ["Considering"], thinking: [0], history: true }));
    const list = [plain("a"), hidden, hidden, plain("b"), plain("c")];
    expect(windowStart(list, 2, (m) => displayed(m, false), true)).toBe(1);
    expect(windowStart(list, 3, (m) => displayed(m, false), true)).toBe(0);
    expect(windowStart([plain("a"), plain("b")], 60, shown, true)).toBe(0);
  });

  it("counts the rows from a message on, so a jump there fits in the window", () => {
    const list = [plain("a"), step("1"), step("2"), plain("b"), plain("c")];
    expect(rowsFrom(list, 1, shown, true)).toBe(3);
    expect(windowStart(list, rowsFrom(list, 1, shown, true), shown, true)).toBeLessThanOrEqual(1);
  });
});

describe("what notifies the owner", () => {
  it("never a turn's in-between work; its end, a question, and an alert do", () => {
    const running = fromWire(wire({ id: "p1", from: "agent", format: "progress", text: "", responses: ["By V I'll take it you mean B…"] }));
    const step = fromWire(wire({ id: "p2", from: "agent", format: "progress", text: "Looking at the logs" }));
    const final = fromWire(wire({ id: "f1", from: "agent", format: "markdown", text: "Done: the fix is pushed." }));
    const question = fromWire(wire({ id: "q1", from: "agent", format: "question", text: "Which corner?" }));
    const alerted = fromWire(wire({ id: "a1", from: "agent", format: "progress", text: "Rest is over", alert: "bell" }));
    expect([running, step, final, question, alerted].map(notifies)).toEqual([false, false, true, true, true]);
  });
});
