// Block structure of agent Markdown, and what a response sounds like read aloud.

export interface ListItem {
  marker: string;
  depth: number;
  text: string;
  checked?: boolean;
}

export type MarkdownBlock =
  | { type: "heading"; level: number; text: string }
  | { type: "paragraph"; text: string }
  | { type: "code"; language?: string; text: string }
  | { type: "quote"; text: string }
  | { type: "list"; items: ListItem[] }
  | { type: "table"; header: string[]; rows: string[][] }
  | { type: "rule" }
  /** A tool call, as Claude Code shows it: `⏺ Bash(cargo test)`. */
  | { type: "tool"; name: string; detail?: string };

function tool(line: string): MarkdownBlock | undefined {
  if (!line.startsWith("⏺ ")) return undefined;
  const rest = line.slice(2);
  const open = rest.indexOf("(");
  if (open < 0 || !rest.endsWith(")")) {
    return !rest || rest.includes(" ") ? undefined : { type: "tool", name: rest };
  }
  const name = rest.slice(0, open);
  if (!name || name.includes(" ")) return undefined;
  return { type: "tool", name, detail: rest.slice(open + 1, -1) };
}

function heading(line: string): MarkdownBlock | undefined {
  const match = /^(#{1,6}) (.*)$/.exec(line);
  return match ? { type: "heading", level: match[1].length, text: match[2].trim() } : undefined;
}

function listItem(line: string): ListItem | undefined {
  const indent = /^[ \t]*/.exec(line)![0].length;
  const body = line.slice(indent);
  let marker: string;
  let rest: string;
  const bullet = /^[-*+] (.*)$/.exec(body);
  if (bullet) {
    marker = "•";
    rest = bullet[1];
  } else {
    const ordered = /^(\d{1,4})[.)] (.*)$/.exec(body);
    if (!ordered) return undefined;
    marker = `${ordered[1]}.`;
    rest = ordered[2];
  }
  let checked: boolean | undefined;
  if (rest.startsWith("[ ] ")) {
    checked = false;
    rest = rest.slice(4);
  } else if (rest.startsWith("[x] ") || rest.startsWith("[X] ")) {
    checked = true;
    rest = rest.slice(4);
  }
  if (checked !== undefined) marker = "";
  return { marker, depth: Math.floor(indent / 2), text: rest, checked };
}

function isTableDivider(line: string): boolean {
  const t = line.trim();
  return t.startsWith("|") && t.includes("-") && /^[|\-: ]+$/.test(t);
}

function cells(line: string): string[] {
  let t = line;
  if (t.startsWith("|")) t = t.slice(1);
  if (t.endsWith("|")) t = t.slice(0, -1);
  return t.split("|").map((c) => c.trim());
}

export function blocks(text: string): MarkdownBlock[] {
  const out: MarkdownBlock[] = [];
  let paragraph: string[] = [];
  let quote: string[] = [];
  let items: ListItem[] = [];
  const lines = text.replace(/\r\n/g, "\n").split("\n");
  const flushParagraphAndList = () => {
    if (paragraph.length) out.push({ type: "paragraph", text: paragraph.join("\n") });
    paragraph = [];
    if (items.length) out.push({ type: "list", items });
    items = [];
  };
  const flush = () => {
    if (paragraph.length) out.push({ type: "paragraph", text: paragraph.join("\n") });
    paragraph = [];
    if (quote.length) out.push({ type: "quote", text: quote.join("\n") });
    quote = [];
    if (items.length) out.push({ type: "list", items });
    items = [];
  };
  let index = 0;
  while (index < lines.length) {
    const line = lines[index];
    const trimmed = line.trim();
    if (trimmed.startsWith("```") || trimmed.startsWith("~~~")) {
      flush();
      const fence = trimmed.slice(0, 3);
      const language = trimmed.slice(3).trim();
      const body: string[] = [];
      index++;
      while (index < lines.length && !lines[index].trim().startsWith(fence)) body.push(lines[index++]);
      out.push({ type: "code", language: language || undefined, text: body.join("\n") });
      index++;
      continue;
    }
    if (!trimmed) {
      flush();
      index++;
      continue;
    }
    const h = heading(trimmed);
    if (h) {
      flush();
      out.push(h);
      index++;
      continue;
    }
    const t = tool(trimmed);
    if (t) {
      flush();
      out.push(t);
      index++;
      continue;
    }
    if (trimmed.length >= 3 && new Set(trimmed.replaceAll(" ", "")).size === 1 && "-*_".includes(trimmed[0]) && !paragraph.length) {
      flush();
      out.push({ type: "rule" });
      index++;
      continue;
    }
    if (trimmed.startsWith(">")) {
      if (paragraph.length || items.length) flushParagraphAndList();
      let body = trimmed.slice(1);
      if (body.startsWith(" ")) body = body.slice(1);
      quote.push(body);
      index++;
      continue;
    }
    if (trimmed.startsWith("|") && index + 1 < lines.length && isTableDivider(lines[index + 1])) {
      flush();
      const header = cells(trimmed);
      const rows: string[][] = [];
      index += 2;
      while (index < lines.length && lines[index].trim().startsWith("|")) rows.push(cells(lines[index++].trim()));
      out.push({ type: "table", header, rows });
      continue;
    }
    const item = listItem(line);
    if (item) {
      if (paragraph.length || quote.length) {
        const pending = items;
        items = [];
        flush();
        items = pending;
      }
      items.push(item);
      index++;
      continue;
    }
    if (items.length && line.startsWith("  ")) {
      items[items.length - 1].text += "\n" + trimmed;
      index++;
      continue;
    }
    if (quote.length || items.length) flush();
    paragraph.push(line);
    index++;
  }
  flush();
  return out;
}

export function blockLength(block: MarkdownBlock): number {
  switch (block.type) {
    case "heading":
    case "paragraph":
    case "quote":
    case "code":
      return block.text.length;
    case "list":
      return block.items.reduce((sum, i) => sum + i.text.length, 0);
    case "table":
      return block.rows.reduce((sum, r) => sum + r.join("").length, block.header.join("").length);
    case "rule":
      return 1;
    case "tool":
      return block.name.length + (block.detail?.length ?? 0);
  }
}

/** Whole blocks from the start (or end) totalling about `limit` characters, at least one. */
export function excerpt(all: MarkdownBlock[], limit: number | undefined, tail: boolean): MarkdownBlock[] {
  const total = all.reduce((sum, b) => sum + blockLength(b), 0);
  if (limit === undefined || total <= limit) return all;
  let sum = 0;
  let count = 0;
  for (const block of tail ? all.slice().reverse() : all) {
    if (count > 0 && sum + blockLength(block) > limit) break;
    sum += blockLength(block);
    count++;
  }
  return tail ? all.slice(all.length - count) : all.slice(0, count);
}

export function totalLength(all: MarkdownBlock[]): number {
  return all.reduce((sum, b) => sum + blockLength(b), 0);
}

/** Plain words from inline Markdown: link text instead of links, no emphasis marks or backticks. */
function inlineWords(text: string): string {
  const replacements: [RegExp, string][] = [
    [/!\[([^\]]*)\]\([^)]*\)/g, "$1"],
    [/\[([^\]]+)\]\([^)]*\)/g, "$1"],
    [/https?:\/\/\S+/g, "link"],
    [/(\*\*|__)(.+?)\1/g, "$2"],
    [/(?<![\w*])\*(?!\s)(.+?)(?<!\s)\*(?![\w*])/g, "$1"],
    [/~~(.+?)~~/g, "$1"],
    [/`+/g, ""],
    [/\s+/g, " "],
  ];
  let value = text;
  for (const [pattern, template] of replacements) value = value.replace(pattern, template);
  return value.trim();
}

/** Ends a line with a stop so separate lines are not read as one sentence. */
function sentence(text: string): string {
  const last = text[text.length - 1];
  return !last || ".!?:;…".includes(last) ? text : text + ".";
}

/** What a response sounds like read aloud: prose only; code, tables, quotes, and tool lines are left out. */
export function speakable(markdown: string): string {
  const parts: string[] = [];
  for (const block of blocks(markdown.replaceAll(" ", "\n\n"))) {
    if (block.type === "heading" || block.type === "paragraph") parts.push(sentence(inlineWords(block.text)));
    else if (block.type === "list") parts.push(...block.items.map((i) => sentence(inlineWords(i.text))));
  }
  return parts.filter(Boolean).join(" ");
}
