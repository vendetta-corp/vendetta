// Agent Markdown: headings, lists, quotes, tables, tool lines, and code with
// copy. Long text shows a part (the start, or for live progress the end).
import { agentLine } from "../model/command";
import { AgentRow, UnknownAgentRow, useAgentRow, useInCommand } from "./AgentRow";
import { Check, ChevronDown, ChevronUp, Copy, FilePen, FileText, Globe, ListChecks, Search, SquareTerminal, Users, Wrench } from "lucide-react";
import { Fragment, type ReactNode, memo, useMemo, useState } from "react";
import { type Callout, linked, type MarkdownBlock, type Rendered, rendered, type Run } from "../kit/markdown";
import { codeTokens } from "../kit/rust";
import { photoLink } from "../kit/mentions";
import { type MentionLink, type ToolKind, kindOf } from "../kit/models";
import { parseReference, webLink } from "../kit/references";
import { hostOf } from "../kit/serverLink";
import { appLink, store, useApp } from "../model/store";
import { cx } from "./common";

// The kit colors code (crates/kit/src/highlight.rs, fixtures/kit/highlight.json).
function highlight(code: string, language?: string): ReactNode[] {
  const tokens = JSON.parse(codeTokens(code, language)) as { text: string; kind: string }[];
  return tokens.map((token, k) => (token.kind === "plain" ? token.text : <span key={k} className={`tok-${token.kind}`}>{token.text}</span>));
}

export type LinkHandler = (href: string, event: React.MouseEvent) => boolean;

/** Runs as the kit styled them; a link's, in as many styles as its text has, are one link. `unfinished` ones are still
 *  being written: their links, whose addresses may be half there, lead nowhere yet. */
export function drawRuns(runs: readonly Run[], onLink?: LinkHandler, unfinished?: boolean): ReactNode[] {
  const out: ReactNode[] = [];
  for (let at = 0; at < runs.length; ) {
    const { link } = runs[at];
    let end = at + 1;
    while (link !== undefined && runs[end]?.link === link) end++;
    if (link === undefined) out.push(styled(runs[at], at));
    else if (unfinished) out.push(<a key={at}>{runs.slice(at, end).map(styled)}</a>);
    else
      out.push(
        <Anchor key={at} href={link} onLink={onLink}>
          {runs.slice(at, end).map(styled)}
        </Anchor>,
      );
    at = end;
  }
  return out;
}

function styled(run: Run, key: number): ReactNode {
  let node: ReactNode = run.text;
  if (run.code) node = <code key={key}>{node}</code>;
  if (run.strike) node = <s key={key}>{node}</s>;
  if (run.italic) node = <em key={key}>{node}</em>;
  if (run.bold) node = <strong key={key}>{node}</strong>;
  return node;
}

/** Plain text whose `@Name`s link to the agents and tasks they name, and its addresses as links. `text` may be the start of the shown text. */
export function mentionLinked(text: string, mentions: readonly MentionLink[], onLink?: LinkHandler): ReactNode[] {
  const spans = mentions
    .flatMap((mention) => mention.at.map(([start, end]) => ({ start, end, mention })))
    .filter(({ start, end, mention }) => end <= text.length && text.slice(start, end) === `@${mention.name}`)
    .sort((a, b) => a.start - b.start);
  const out: ReactNode[] = [];
  let last = 0;
  spans.forEach(({ start, end, mention }, index) => {
    if (start < last) return;
    if (start > last) out.push(<Fragment key={`text-${index}`}>{linkified(text.slice(last, start), onLink)}</Fragment>);
    out.push(
      <Anchor key={`mention-${index}`} href={mention.link} onLink={onLink}>
        {text.slice(start, end)}
      </Anchor>,
    );
    last = end;
  });
  if (last < text.length) out.push(<Fragment key="text-end">{linkified(text.slice(last), onLink)}</Fragment>);
  return out;
}

/** Markdown whose `@Name`s are links to the agents and tasks they name. */
export function mentionMarkdown(text: string, mentions: readonly MentionLink[]): string {
  const spans = mentions
    .flatMap((mention) => mention.at.map(([start, end]) => ({ start, end, mention })))
    .filter(({ start, end, mention }) => text.slice(start, end) === `@${mention.name}` && !/[[\]]/.test(mention.name))
    .sort((a, b) => b.start - a.start);
  let out = text;
  let before = text.length;
  for (const { start, end, mention } of spans) {
    if (end > before) continue;
    out = `${out.slice(0, start)}[${out.slice(start, end)}](${mention.link})${out.slice(end)}`;
    before = start;
  }
  return out;
}

/** Plain text with its bare web and email addresses as links. */
export function linkified(text: string, onLink?: LinkHandler): ReactNode[] {
  return drawRuns(linked(text), onLink);
}

/** A link the kit let through (`markdown::link_target`), or one of the message's own mentions. */
function Anchor({ href, children, onLink }: { href: string; children: ReactNode; onLink?: LinkHandler }) {
  const reference = parseReference(href);
  if (reference) {
    // Another chat, or a reply in it, opened here; a new tab opens the web app's own link to it.
    return (
      <a
        href={webLink(reference, location.href, hostOf(store.server ?? "") ?? "")}
        title={reference.anchor ? "Open that reply" : "Open that chat"}
        onClick={(event) => {
          if (event.button !== 0 || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
          event.preventDefault();
          if (!onLink?.(href, event)) store.openReference(href);
        }}
      >
        {children}
      </a>
    );
  }
  if (photoLink(href)) {
    // The message's own photo, `@Photo N`: a chip, as in the composer, that opens it.
    return (
      <button type="button" className="photo-ref" onClick={(event) => onLink?.(href, event)}>
        {children}
      </button>
    );
  }
  const own = appLink(href);
  if (own) {
    // One of this app's screens, as iOS opens `vendetta://` links.
    return (
      <a
        href={own}
        onClick={(event) => {
          if (onLink?.(href, event)) event.preventDefault();
        }}
      >
        {children}
      </a>
    );
  }
  // A `vendetta://` link this client has no screen for.
  if (/^vendetta:/i.test(href)) return <>{children}</>;
  return (
    <a
      href={href}
      target="_blank"
      rel="noopener noreferrer"
      onClick={(event) => {
        if (onLink?.(href, event)) event.preventDefault();
      }}
    >
      {children}
    </a>
  );
}

function CodeBlock({ language, code, unfinished }: { language?: string; code: string; unfinished?: boolean }) {
  const [copied, setCopied] = useState(false);
  const highlighted = useMemo(() => highlight(code, language), [code, language]);
  return (
    <figure className="code" aria-label={language ? `Code, ${language}` : "Code"}>
      {!unfinished && (
        <button
          type="button"
          className="code__copy"
          aria-label="Copy code"
          title={copied ? "Copied" : "Copy code"}
          onClick={() => {
            navigator.clipboard?.writeText(code);
            setCopied(true);
            setTimeout(() => setCopied(false), 1500);
          }}
        >
          {copied ? <Check size={14} /> : <Copy size={14} />}
        </button>
      )}
      <pre>
        <code>{highlighted}</code>
      </pre>
    </figure>
  );
}

/** A tool call, as a terminal agent shows it: `⏺ Bash(cargo test)`; `more` counts other calls in flight beside it.
 *  A `done` call is the last one the agent made, dimmed, as it thinks before the next. */
const TOOL_ICONS: Record<ToolKind, typeof Wrench> = {
  terminal: SquareTerminal,
  read: FileText,
  edit: FilePen,
  search: Search,
  web: Globe,
  agent: Users,
  todo: ListChecks,
  other: Wrench,
};

/** A tool call's icon: what its tool does, as the shared kit tells by its name. */
export function ToolIcon({ name, className, size = 14 }: { name: string; className?: string; size?: number }) {
  const Icon = TOOL_ICONS[kindOf(name)];
  return <Icon className={cx("kind", className)} size={size} aria-hidden data-kind={kindOf(name)} />;
}

/** `described`: `detail` is the call's own description, drawn as words rather than code. */
export function ToolLine({ name, detail, described, done, title, className }: { name: string; detail?: string; described?: boolean; done?: boolean; title?: string; className?: string }) {
  const whole = detail && (described ? `${name}: ${detail}` : `${name}(${detail})`);
  return (
    <span className={cx("tool-line", done && "is-done", className)} title={title ?? (whole || name)}>
      <ToolIcon name={name} className="tool-line__icon" />
      <span className="tool-line__name">
        {name}
        {/* Read straight after the name or its summary, with no space before the comma: never "AskUserQuestion , done". */}
        {done && !detail && <span className="visually-hidden">, done</span>}
      </span>
      {/* A call with no summary shows its name alone, not empty brackets. */}
      {!!detail && (
        <span className={cx("tool-line__detail", described ? "is-words" : "mono")}>
          {detail}
          {done && <span className="visually-hidden">, done</span>}
        </span>
      )}
    </span>
  );
}

/** The agent a paragraph is one link to. */
function agentAlone(runs: readonly Run[]): string | undefined {
  const link = runs[0]?.link;
  return link !== undefined && runs.every((run) => run.link === link) ? agentLine(link) : undefined;
}

/** In the command screen, a paragraph that is one agent's link is that agent's live row. */
function AgentParagraph({ hash, runs, onLink, unfinished }: { hash: string; runs: Run[]; onLink?: LinkHandler; unfinished?: boolean }) {
  const { link } = runs[0];
  const topic = useAgentRow(hash);
  const inCommand = useInCommand();
  if (topic) return <AgentRow topic={topic} />;
  if (inCommand) {
    // One this client has no chat for: a quiet line, never the raw address.
    const label = runs.map((run) => run.text).join("").trim();
    return <UnknownAgentRow label={label === link ? undefined : label} />;
  }
  return <p>{drawRuns(runs, onLink, unfinished)}</p>;
}

const CALLOUTS: Record<Callout, string> = { note: "Note", tip: "Tip", important: "Important", warning: "Warning", caution: "Caution" };

function drawBlocks(blocks: readonly MarkdownBlock[], dimQuotes?: boolean, onLink?: LinkHandler, unfinished?: boolean): ReactNode[] {
  return blocks.map((block, index) => drawBlock(block, index, dimQuotes, onLink, unfinished));
}

/** A tool call, unless this device hides them and shows only what the agent says. */
function ToolCall({ name, detail, described }: { name: string; detail?: string; described?: boolean }) {
  return useApp((s) => s.toolCallsShown) ? <ToolLine name={name} detail={detail} described={described} /> : null;
}

/** `unfinished`: it is still being written, so its links and Copy wait for the rest of it. */
function drawBlock(block: MarkdownBlock, key: number, dimQuotes?: boolean, onLink?: LinkHandler, unfinished?: boolean): ReactNode {
  switch (block.type) {
    case "heading": {
      const Tag = (block.level <= 2 ? "h4" : "h5") as "h4";
      return <Tag key={key} className={cx("md-heading", `md-h${Math.min(block.level, 3)}`)}>{drawRuns(block.runs, onLink, unfinished)}</Tag>;
    }
    case "paragraph": {
      const hash = agentAlone(block.runs);
      if (hash) return <AgentParagraph key={key} hash={hash} runs={block.runs} onLink={onLink} unfinished={unfinished} />;
      return <p key={key}>{drawRuns(block.runs, onLink, unfinished)}</p>;
    }
    case "code":
      return <CodeBlock key={key} language={block.language} code={block.text} unfinished={unfinished} />;
    case "quote":
      return (
        <blockquote key={key} className={cx(dimQuotes && "is-dim", block.callout && `md-callout md-callout--${block.callout}`)}>
          {block.callout && <p className="md-callout__name">{CALLOUTS[block.callout]}</p>}
          {drawBlocks(block.blocks, dimQuotes, onLink, unfinished)}
        </blockquote>
      );
    case "list":
      return (
        <ul key={key} className={cx("md-list", block.joined && "md-list--joined")}>
          {block.items.map((item, i) => (
            <li key={i}>
              {item.checked !== undefined ? (
                <span className={cx("md-check", item.checked && "is-done")} aria-label={item.checked ? "Done" : "Open"} role="img">
                  {item.checked ? <Check size={11} strokeWidth={3} /> : null}
                </span>
              ) : (
                <span className="md-marker">{item.marker}</span>
              )}
              <div className="md-item">{drawBlocks(item.blocks, dimQuotes, onLink, unfinished)}</div>
            </li>
          ))}
        </ul>
      );
    case "table":
      return (
        <div key={key} className="md-table">
          <table>
            <thead>
              <tr>
                {block.header.map((cell, i) => (
                  <th key={i}>{drawRuns(cell, onLink, unfinished)}</th>
                ))}
              </tr>
            </thead>
            <tbody>
              {block.rows.map((row, r) => (
                <tr key={r}>
                  {row.map((cell, c) => (
                    <td key={c}>{drawRuns(cell, onLink, unfinished)}</td>
                  ))}
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      );
    case "rule":
      return <hr key={key} />;
    case "tool":
      return <ToolCall key={key} name={block.name} detail={block.detail} described={block.described} />;
  }
}

export function MoreButton({ expand, onClick, children }: { expand: boolean; onClick: () => void; children: ReactNode }) {
  return (
    <button type="button" className="more-button" onClick={onClick} aria-expanded={!expand}>
      {children}
      {expand ? <ChevronDown size={14} /> : <ChevronUp size={14} />}
    </button>
  );
}

const cache = new Map<string, Rendered>();
function parsed(text: string): Rendered {
  let value = cache.get(text);
  if (!value) {
    value = rendered(text);
    cache.set(text, value);
    if (cache.size > 600) cache.delete(cache.keys().next().value as string);
  }
  return value;
}

/** Long messages can collapse where the kit cuts them; without a toggle the whole text shows. */
export const Markdown = memo(function Markdown({
  text,
  dimQuotes,
  cut,
  collapsed,
  onToggle,
  onLink,
  streaming,
}: {
  text: string;
  dimQuotes?: boolean;
  /** Where it cuts collapsed: from the start, or for live progress from the end. */
  cut?: "start" | "end" | null;
  collapsed?: boolean;
  onToggle?: () => void;
  onLink?: LinkHandler;
  /** Still being written: its last block waits, and its prefixes, which change every frame, skip the shared parse cache
   *  so earlier messages aren't evicted. */
  streaming?: boolean;
}) {
  const { blocks: all, ...cuts } = streaming ? rendered(text) : parsed(text);
  const range = onToggle && cut ? cuts[cut] : undefined;
  const collapsible = !!range?.collapsible;
  const tail = cut === "end";
  const shown = collapsible && collapsed ? all.slice(range!.start, range!.end) : all;
  return (
    <div className="md">
      {collapsible && collapsed && tail && (
        <MoreButton expand onClick={onToggle!}>
          Earlier updates
        </MoreButton>
      )}
      {shown.map((block, index) => drawBlock(block, index, dimQuotes, onLink, streaming && block === all.at(-1)))}
      {collapsible && !(collapsed && tail) && (
        <MoreButton expand={!!collapsed} onClick={onToggle!}>
          {collapsed ? "Show more" : "Show less"}
        </MoreButton>
      )}
    </div>
  );
});

/** Bold ranges are UTF-16 offsets, exactly as the server counts them; JS strings are UTF-16 too. */
export function StyledText({ text, bold }: { text: string; bold: [number, number][] }) {
  if (!bold.length) return <>{text}</>;
  const out: ReactNode[] = [];
  let last = 0;
  [...bold]
    .filter(([s, e]) => s < e && e <= text.length)
    .sort((a, b) => a[0] - b[0])
    .forEach(([start, end], i) => {
      if (start < last) return;
      if (start > last) out.push(text.slice(last, start));
      out.push(<strong key={i}>{text.slice(start, end)}</strong>);
      last = end;
    });
  if (last < text.length) out.push(text.slice(last));
  return <>{out}</>;
}
