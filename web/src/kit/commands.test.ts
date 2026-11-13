import { describe, expect, it } from "vitest";
import { parseCommands } from "./commands";

describe("parsing a command list", () => {
  it("reads each command with its hint and source", () => {
    expect(
      parseCommands({
        live: true,
        commands: [
          { name: "compact", description: "Free up context", hint: "<optional custom summarization instructions>", source: "builtin" },
          { name: "marketing-skills:copywriting", description: "Write copy", hint: null, source: "plugin" },
        ],
      }),
    ).toEqual({
      live: true,
      commands: [
        { name: "compact", description: "Free up context", hint: "<optional custom summarization instructions>", source: "builtin" },
        { name: "marketing-skills:copywriting", description: "Write copy", hint: undefined, source: "plugin" },
      ],
    });
  });

  it("tolerates missing and extra fields", () => {
    expect(parseCommands({ commands: [{ name: "review", extra: 1 }], provider: "claude" })).toEqual({ live: false, commands: [{ name: "review", description: "", hint: undefined, source: "builtin" }] });
    expect(parseCommands({ live: true })).toEqual({ live: true, commands: [] });
    expect(parseCommands({ commands: [{ name: "init", description: 4, hint: "  ", source: "Skill" }] })?.commands).toEqual([{ name: "init", description: "", hint: undefined, source: "skill" }]);
  });

  it("drops commands that could not be typed, and repeats", () => {
    const list = parseCommands({
      commands: [{ name: "" }, { description: "no name" }, { name: "two words" }, { name: "/rename", source: "builtin" }, { name: "rename", source: "skill" }, "compact", null],
    });
    expect(list?.commands).toEqual([{ name: "rename", description: "", hint: undefined, source: "builtin" }]);
  });

  it("is not a list when the value is not an object", () => {
    expect(parseCommands(null)).toBeUndefined();
    expect(parseCommands("compact")).toBeUndefined();
    expect(parseCommands([{ name: "compact" }])).toBeUndefined();
  });
});
