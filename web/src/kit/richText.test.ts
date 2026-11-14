import { describe, expect, it } from "vitest";
import { END, type Line, START, linesHtml, markdownHtml, parseInline, parseMarkdown, putMarkers, setLink, takeMarkers, toggleCode, toggleCodeBlock, toggleLines, writeInline, writeMarkdown } from "./richText";

describe("rich text", () => {
  it("reads inline Markdown into styled runs", () => {
    expect(parseInline("a **bold** and _it_ ~~gone~~ `x*y`")).toEqual([
      { text: "a ", marks: [] },
      { text: "bold", marks: ["b"] },
      { text: " and ", marks: [] },
      { text: "it", marks: ["i"] },
      { text: " ", marks: [] },
      { text: "gone", marks: ["s"] },
      { text: " ", marks: [] },
      { text: "x*y", marks: ["code"] },
    ]);
    expect(parseInline("see [the **docs**](https://x.dev)")).toEqual([
      { text: "see ", marks: [] },
      { text: "the ", marks: [], href: "https://x.dev" },
      { text: "docs", marks: ["b"], href: "https://x.dev" },
    ]);
    // Lone markers stay text.
    expect(parseInline("2 * 3 = 6, a_b_c")).toEqual([{ text: "2 * 3 = 6, a_b_c", marks: [] }]);
  });

  it("writes styles as a stack, with spaces outside markers", () => {
    expect(writeInline([{ text: "all ", marks: ["b"] }, { text: "of", marks: ["b", "i"] }, { text: " it", marks: ["b"] }])).toBe("**all _of_ it**");
    expect(writeInline([{ text: "bold ", marks: ["b"] }, { text: "plain", marks: [] }])).toBe("**bold** plain");
    expect(writeInline([{ text: " lead", marks: ["i"] }])).toBe(" _lead_");
    expect(writeInline([{ text: "a`b", marks: ["code"] }])).toBe("``a`b``");
    expect(writeInline([{ text: "x", marks: ["b"], href: "https://a.b" }])).toBe("[**x**](https://a.b)");
  });

  it("reads blocks: quotes, bullets, and fenced code", () => {
    const lines = parseMarkdown("Hi\n> quoted\n- one\n- **two**\n```\nlet a = 1;\n\nb\n```\nend");
    expect(lines.map((l) => l.kind)).toEqual(["p", "quote", "bullet", "bullet", "code", "p"]);
    expect(lines[4].runs[0].text).toBe("let a = 1;\n\nb");
  });

  it("keeps the Markdown it can show the same through a round trip", () => {
    for (const md of [
      "plain",
      "**bold** _italic_ ~~strike~~ `code`",
      "**all _of_ it**",
      "[link](https://example.com) after",
      "> a quote\n> two lines",
      "- one\n- two\n\nafter a blank",
      "```\ncode *not styled*\n```",
      "2 * 3 and snake_case_name",
    ])
      expect(writeMarkdown(parseMarkdown(md))).toBe(md);
  });

  it("writes the editor's HTML for each kind of line", () => {
    const lines: Line[] = [
      { kind: "p", runs: [{ text: "a<b", marks: ["b"] }] },
      { kind: "p", runs: [] },
      { kind: "quote", runs: [{ text: "q", marks: [] }] },
      { kind: "bullet", runs: [{ text: "x", marks: [] }] },
      { kind: "bullet", runs: [{ text: "y", marks: [] }] },
      { kind: "code", runs: [{ text: "c", marks: [] }] },
    ];
    expect(linesHtml(lines)).toBe("<div><strong>a&lt;b</strong></div><div><br></div><blockquote><div>q</div></blockquote><ul><li>x</li><li>y</li></ul><pre>c</pre>");
    expect(markdownHtml("")).toBe("");
    expect(writeMarkdown(lines)).toBe("**a<b**\n\n> q\n- x\n- y\n```\nc\n```");
  });
});

describe("rich text changes over a selection", () => {
  const md = (edit: { lines: Line[] }) => writeMarkdown(edit.lines);
  it("toggles inline code and links over part of a line", () => {
    const lines = parseMarkdown("run cargo test now");
    const on = toggleCode({ lines, start: { line: 0, offset: 4 }, end: { line: 0, offset: 14 } });
    expect(md(on)).toBe("run `cargo test` now");
    expect(md(toggleCode(on))).toBe("run cargo test now");
    expect(md(setLink({ lines, start: { line: 0, offset: 0 }, end: { line: 0, offset: 3 } }, "https://a.dev"))).toBe("[run](https://a.dev) cargo test now");
  });
  it("toggles quotes and bullets over whole lines", () => {
    const lines = parseMarkdown("one\ntwo\nthree");
    const quoted = toggleLines({ lines, start: { line: 0, offset: 1 }, end: { line: 1, offset: 0 } }, "quote");
    expect(md(quoted)).toBe("> one\n> two\nthree");
    expect(md(toggleLines(quoted, "quote"))).toBe("one\ntwo\nthree");
    expect(md(toggleLines(quoted, "bullet"))).toBe("- one\n- two\nthree");
  });
  it("makes lines a code block and back, keeping the selection on the same text", () => {
    const lines = parseMarkdown("a\nbc\nd");
    const code = toggleCodeBlock({ lines, start: { line: 0, offset: 1 }, end: { line: 1, offset: 1 } });
    expect(md(code)).toBe("```\na\nbc\n```\nd");
    expect(code.start).toEqual({ line: 0, offset: 1 });
    expect(code.end).toEqual({ line: 0, offset: 3 });
    const back = toggleCodeBlock(code);
    expect(md(back)).toBe("a\nbc\nd");
    expect(back.end).toEqual({ line: 1, offset: 1 });
  });
  it("finds the selection's markers and puts them back", () => {
    const edit = takeMarkers(parseMarkdown(`a**b${START}c**${END}d`))!;
    expect(edit.start).toEqual({ line: 0, offset: 2 });
    expect(edit.end).toEqual({ line: 0, offset: 3 });
    expect(writeMarkdown(edit.lines)).toBe("a**bc**d");
    expect(writeMarkdown(putMarkers(edit))).toBe(`a**b${START}c${END}**d`);
  });
});
