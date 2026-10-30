import { describe, expect, it } from "vitest";
import { type SlashCommand, matchCommands, parseCommands, slashQuery, sourceBadge } from "./commands";

const command = (name: string, description = "", source = "builtin", hint?: string): SlashCommand => ({ name, description, hint, source });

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

describe("the command being typed", () => {
  it("is the text after a leading slash until whitespace", () => {
    expect(slashQuery("/")).toBe("");
    expect(slashQuery("/re")).toBe("re");
    expect(slashQuery("/marketing-skills:copy")).toBe("marketing-skills:copy");
    expect(slashQuery("/review ")).toBeUndefined();
    expect(slashQuery("/review the diff")).toBeUndefined();
    expect(slashQuery("/a\nb")).toBeUndefined();
    expect(slashQuery(" /review")).toBeUndefined();
    expect(slashQuery("review")).toBeUndefined();
    expect(slashQuery("")).toBeUndefined();
  });
});

describe("matching commands", () => {
  const commands = [
    command("review", "Review a pull request"),
    command("pr-comments", "Get comments from a GitHub pull request"),
    command("compact", "Free up context by summarizing the conversation"),
    command("marketing-skills:copywriting", "Write or rewrite marketing copy", "plugin"),
    command("release-notes", "Draft release notes", "skill"),
    command("rename", "Rename the conversation"),
    command("add-dir", "Add a new working directory"),
    command("init", "Initialize a CLAUDE.md file with codebase documentation"),
    command("Recap", "Summarize the session"),
    command("ultrareview", "Review in depth"),
  ];
  const names = (query: string) => matchCommands(commands, query).map((m) => m.command.name);

  it("lists everything by name for an empty query", () => {
    expect(names("")).toEqual(["add-dir", "compact", "init", "marketing-skills:copywriting", "pr-comments", "Recap", "release-notes", "rename", "review", "ultrareview"]);
    expect(matchCommands(commands, "").every((m) => m.span === undefined)).toBe(true);
  });

  it("ranks name prefixes, then segment prefixes, then names containing it, then descriptions", () => {
    const matches = matchCommands(commands, "re");
    expect(matches.map((m) => [m.command.name, m.rank])).toEqual([
      ["Recap", 0],
      ["release-notes", 0],
      ["rename", 0],
      ["review", 0],
      ["ultrareview", 2],
      ["add-dir", 3],
      ["compact", 3],
      ["marketing-skills:copywriting", 3],
      ["pr-comments", 3],
    ]);
  });

  it("matches a segment after a colon, dash, or underscore", () => {
    expect(matchCommands(commands, "copy").map((m) => [m.command.name, m.rank, m.span])).toEqual([["marketing-skills:copywriting", 1, [17, 21]]]);
    expect(matchCommands(commands, "dir").map((m) => [m.command.name, m.rank, m.span])).toEqual([["add-dir", 1, [4, 7]]]);
    expect(matchCommands([command("my_tool")], "too")[0]).toMatchObject({ rank: 1, span: [3, 6] });
    expect(matchCommands(commands, "skills:co")[0]).toMatchObject({ rank: 1, span: [10, 19] });
  });

  it("ignores case and marks the matched part of the name", () => {
    expect(matchCommands(commands, "REV")[0]).toMatchObject({ command: { name: "review" }, rank: 0, span: [0, 3] });
    expect(matchCommands(commands, "cap")[0]).toMatchObject({ command: { name: "Recap" }, rank: 2, span: [2, 5] });
    expect(matchCommands(commands, "summar").map((m) => [m.command.name, m.rank])).toEqual([
      ["compact", 3],
      ["Recap", 3],
    ]);
  });

  it("matches nothing for a query nothing has", () => {
    expect(matchCommands(commands, "zzz")).toEqual([]);
    expect(matchCommands([], "")).toEqual([]);
  });
});

describe("source badges", () => {
  it("labels only commands that are not the agent's own", () => {
    expect(sourceBadge("builtin")).toBeUndefined();
    expect(sourceBadge("")).toBeUndefined();
    expect(sourceBadge("skill")).toBe("skill");
    expect(sourceBadge("mcp")).toBe("mcp");
    expect(sourceBadge("muxscope")).toBe("Muxscope");
  });
});
