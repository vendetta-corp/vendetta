// Agent Markdown as the shared kit reads it (crates/kit/src/markdown.rs): blocks of styled runs,
// their links already checked. Clients only draw them.
import { markdownLinked, markdownRendered } from "./rust";

/** A stretch of text in one style. */
export interface Run {
  text: string;
  bold?: boolean;
  italic?: boolean;
  strike?: boolean;
  code?: boolean;
  /** An image, by its description. */
  image?: boolean;
  /** Where it leads: the kit's `link_target` lets no other scheme through. */
  link?: string;
}

export interface ListItem {
  marker: string;
  checked?: boolean;
  blocks: MarkdownBlock[];
}

export type Callout = "note" | "tip" | "important" | "warning" | "caution";

export type MarkdownBlock =
  | { type: "heading"; level: number; runs: Run[] }
  | { type: "paragraph"; runs: Run[] }
  | { type: "code"; language?: string; text: string }
  | { type: "quote"; callout?: Callout; blocks: MarkdownBlock[] }
  /** `joined` goes on from the list before it, parted only where a collapsed message is cut. */
  | { type: "list"; items: ListItem[]; joined?: boolean }
  | { type: "table"; header: Run[][]; rows: Run[][][] }
  | { type: "rule" }
  /** A tool call, as a terminal agent shows it; `described` when `detail` is its own description, in words. */
  | { type: "tool"; name: string; detail?: string; described?: true };

/** The blocks that show collapsed, `start..end`; collapsible once the text is long enough. */
export interface Cut {
  start: number;
  end: number;
  collapsible: boolean;
}

/** A message's blocks and where they cut collapsed: from the start, and for live progress from the end. */
export interface Rendered {
  blocks: MarkdownBlock[];
  start: Cut;
  end: Cut;
}

/** A message's Markdown parsed once, with its cuts (`excerpt::rendered`). */
export function rendered(text: string): Rendered {
  return JSON.parse(markdownRendered(text)) as Rendered;
}

/** Plain text with its bare web and email addresses as links (`markdown::linked`). */
export function linked(text: string): Run[] {
  // Every address has one of these: most text crosses to the kit for nothing.
  return /:\/\/|www\.|@/i.test(text) ? (JSON.parse(markdownLinked(text)) as Run[]) : [{ text }];
}
