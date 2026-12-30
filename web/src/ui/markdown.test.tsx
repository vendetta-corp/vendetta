// What web draws of the kit's Markdown, code colors and excerpts (fixtures/kit/markdown.json, highlight.json, excerpt.json).
import { render } from "@testing-library/react";
import { expect, test } from "vitest";
import { linkified, Markdown } from "./Markdown";

test("code shows the kit's runs, colored by kind, joined back to the code", () => {
  const { container } = render(<Markdown text={"```rust\nlet x = 42; // n\n```"} />);
  const code = container.querySelector("code")!;
  expect(code.textContent).toBe("let x = 42; // n");
  expect([...code.querySelectorAll("span")].map((s) => [s.className, s.textContent])).toEqual([
    ["tok-keyword", "let"],
    ["tok-number", "42"],
    ["tok-comment", "// n"],
  ]);
});

test("a long message collapses to the kit's blocks, from the end for progress", () => {
  const text = ["a".repeat(1000), "b".repeat(300), "c".repeat(200)].join("\n\n");
  const paragraphs = (el: HTMLElement) => [...el.querySelectorAll("p")].map((p) => p.textContent?.[0]);
  const head = render(<Markdown text={text} cut="start" collapsed onToggle={() => {}} />);
  expect(paragraphs(head.container)).toEqual(["a"]);
  expect(head.getByRole("button", { name: /Show more/ })).toBeTruthy();
  const tail = render(<Markdown text={text} cut="end" collapsed onToggle={() => {}} />);
  expect(paragraphs(tail.container)).toEqual(["b", "c"]);
  const short = render(<Markdown text={["a".repeat(300), "b".repeat(200)].join("\n\n")} cut="start" collapsed onToggle={() => {}} />);
  expect(paragraphs(short.container)).toEqual(["a", "b"]);
});

const draw = (text: string) => render(<Markdown text={text} />).container.querySelector(".md")!;

test("a link in several styles is one link, inside the emphasis around it", () => {
  const md = draw("**see [the *docs* `x`](https://a.io/b)** and ~~no~~");
  const links = [...md.querySelectorAll("a")];
  expect(links.map((a) => [a.getAttribute("href"), a.textContent])).toEqual([["https://a.io/b", "the docs x"]]);
  expect(links[0].querySelector("em")?.textContent).toBe("docs");
  expect(links[0].querySelector("code")?.textContent).toBe("x");
  expect(md.querySelector("strong")?.textContent).toBe("see ");
  expect(md.querySelector("s")?.textContent).toBe("no");
});

test("a numbered step holds its code, its next paragraph, and its list", () => {
  const md = draw("1. Build:\n\n   ```sh\n   make\n   ```\n\n   Then wait.\n   - [x] a\n2. Run.");
  const items = [...md.querySelectorAll(":scope > .md-list > li")];
  expect(items.map((li) => li.querySelector(".md-marker")?.textContent)).toEqual(["1.", "2."]);
  expect([...items[0].querySelector(".md-item")!.children].map((e) => e.tagName)).toEqual(["P", "FIGURE", "P", "UL"]);
  expect(items[0].querySelector("figure code")?.textContent).toBe("make");
});

test("a long list collapses between its items, and whole is one list to the eye", () => {
  const text = Array.from({ length: 11 }, (_, k) => `${k + 1}. Step\n   \`\`\`sh\n   ${"a".repeat(500)}\n   \`\`\``).join("\n");
  const items = (collapsed: boolean) => render(<Markdown text={text} cut="start" collapsed={collapsed} onToggle={() => {}} />).container;
  const markers = (md: HTMLElement) => [...md.querySelectorAll(".md-marker")].map((e) => e.textContent);
  expect(markers(items(true))).toEqual(["1.", "2."]);
  const whole = items(false);
  expect(markers(whole)).toHaveLength(11);
  const lists = [...whole.querySelectorAll(".md-list")];
  expect(lists.map((e) => e.classList.contains("md-list--joined"))).toEqual(lists.map((_, k) => k > 0));
});

test("a callout is a quote under its name", () => {
  const quote = draw("> [!WARNING]\n> Mind *this*.").querySelector("blockquote")!;
  expect(quote.className).toContain("md-callout--warning");
  expect([...quote.children].map((e) => e.textContent)).toEqual(["Warning", "Mind this."]);
});

test("no text of a message becomes an element, or a link the kit refused", () => {
  const hostile = "<img src=x onerror=alert(1)> [a](javascript:alert(1)) [b](java&#10;script:alert(1)) ![c](data:text/html,x) <javascript:x>";
  for (const text of [hostile, `# ${hostile}`, `- ${hostile}`, `> ${hostile}`, `| ${hostile} |\n|---|\n| ${hostile} |`, `<div>\n${hostile}`]) {
    const md = draw(text);
    expect(md.querySelector("a, img, script, iframe")).toBeNull();
    expect(md.textContent).toContain(hostile);
  }
  // One of this app's own scheme that it has no screen for is text too.
  expect(draw("[x](vendetta://nowhere/at/all)").querySelector("a")).toBeNull();
});

test("plain text links its bare addresses", () => {
  const { container } = render(<p>{linkified("**see** https://a.io/x_(y)_z, or me@a.io.")}</p>);
  expect([...container.querySelectorAll("a")].map((a) => a.getAttribute("href"))).toEqual(["https://a.io/x_(y)_z", "mailto:me@a.io"]);
  expect(container.textContent).toBe("**see** https://a.io/x_(y)_z, or me@a.io.");
});

test("the block still being written has no working link or Copy, the ones before it do", () => {
  const code = "```sh\nmake\n```";
  const md = (text: string, streaming: boolean) => render(<Markdown text={text} streaming={streaming} />).container;
  const hrefs = (el: HTMLElement) => [...el.querySelectorAll("a")].map((a) => a.getAttribute("href"));
  const links = "[one](https://a.io)\n\n- [two](https://b.io/half)";
  expect(hrefs(md(links, true))).toEqual(["https://a.io", null]);
  expect(hrefs(md(links, false))).toEqual(["https://a.io", "https://b.io/half"]);
  expect(md(`${code}\n\n${code}`, true).querySelectorAll(".code__copy")).toHaveLength(1);
  expect(md(`${code}\n\n${code}`, false).querySelectorAll(".code__copy")).toHaveLength(2);
});
