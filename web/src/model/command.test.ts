import { describe, expect, it } from "vitest";
import { agentLine, agentLines, commandFrame } from "./command";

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

describe("the command request", () => {
  it("names the agent looked at only while on", () => {
    expect(commandFrame(true, A)).toEqual({ type: "command", on: true, looking_at: A });
    expect(commandFrame(true)).toEqual({ type: "command", on: true });
    expect(commandFrame(false, A)).toEqual({ type: "command", on: false });
  });
});
