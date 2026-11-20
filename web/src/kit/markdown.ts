// Block structure of agent Markdown, from the shared kit (crates/kit), and excerpts of it.
import { markdownBlocks } from "./rust";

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
  /** A tool call, as a terminal agent shows it: `⏺ Bash(cargo test)`. */
  | { type: "tool"; name: string; detail?: string };

/** The blocks of a message's Markdown, from the shared kit. */
export function blocks(text: string): MarkdownBlock[] {
  return JSON.parse(markdownBlocks(text)) as MarkdownBlock[];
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
