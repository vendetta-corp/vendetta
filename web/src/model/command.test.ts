import { describe, expect, it } from "vitest";
import * as chat from "../kit/chatState";
import type * as Wire from "../kit/wire";
import { engineState } from "../test/messages";
import { agentLine, agentLineLabel, agentLines, commandFrame, withoutAgentLines } from "./command";

const A = "0123456789abcdef0123456789abcdef";
const B = "fedcba9876543210fedcba9876543210";

describe("agent lines", () => {
  it("is a paragraph or item whose whole content is one conversation link", () => {
    expect(agentLine(`vendetta://conversation/${A}`)).toBe(A);
    expect(agentLine(` [Login refactor](vendetta://conversation/${A.toUpperCase()}) `)).toBe(A);
    expect(agentLine(`[reply](vendetta://conversation/${A}/reply/0123456789abcdef)`)).toBeUndefined();
    expect(agentLine(`See [Login](vendetta://conversation/${A})`)).toBeUndefined();
    expect(agentLine(`[Login](vendetta://conversation/${A}) and [Docs](vendetta://conversation/${B})`)).toBeUndefined();
    expect(agentLine("https://example.com")).toBeUndefined();
  });

  it("finds them as paragraphs and list items, never inside a sentence", () => {
    const text = `Two agents work.\n\n[Login refactor](vendetta://conversation/${A})\n\n- vendetta://conversation/${B}\n- Docs is [here](vendetta://conversation/${B})`;
    expect(agentLines(text)).toEqual([`[Login refactor](vendetta://conversation/${A})`, `vendetta://conversation/${B}`]);
  });
});

describe("what is read aloud", () => {
  it("skips agent lines and reads the rest, as the kit speaks it", () => {
    const text = `Login refactor has a question; **Forgejo** runs.\n\n[Login refactor](vendetta://conversation/${A})\n\nvendetta://conversation/${B}\n\nNothing else waits.`;
    const state = engineState([{ id: "1", topic: "m", from: "agent", ts: 1, kind: "text", text, format: "markdown" } as Wire.Message]);
    const message = state.messages.m![0];
    const spoken = chat.spokenText(state, message);
    expect(spoken).toContain("Login refactor has a question");
    expect(withoutAgentLines(text, spoken)).toBe("Login refactor has a question; Forgejo runs. Nothing else waits.");
  });

  it("keeps a link inside a sentence", () => {
    const text = `Ask [Login refactor](vendetta://conversation/${A}) about it.`;
    const state = engineState([{ id: "1", topic: "m", from: "agent", ts: 1, kind: "text", text, format: "markdown" } as Wire.Message]);
    const spoken = chat.spokenText(state, state.messages.m![0]);
    expect(withoutAgentLines(text, spoken)).toBe(spoken);
  });
});

describe("the command request", () => {
  it("names the agent looked at only while on", () => {
    expect(commandFrame(true, A)).toEqual({ type: "command", on: true, looking_at: A });
    expect(commandFrame(true)).toEqual({ type: "command", on: true });
    expect(commandFrame(false, A)).toEqual({ type: "command", on: false });
  });
});

describe("agentLineLabel", () => {
  it("is a link line's own text, never the address", () => {
    expect(agentLineLabel("[Old deploy](vendetta://conversation/11111111111111111111111111111111)")).toBe("Old deploy");
    expect(agentLineLabel("vendetta://conversation/00000000000000000000000000000000")).toBeUndefined();
  });
});
