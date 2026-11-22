// Agent Markdown: headings, lists, quotes, tables, tool lines, and code with
// copy. Long text shows a part (the start, or for live progress the end).
import { agentLine, agentLineLabel } from "../model/command";
import { AgentRow, UnknownAgentRow, useAgentRow, useInCommand } from "./AgentRow";
import { Check, ChevronDown, ChevronUp, Copy, FilePen, FileText, Globe, ListChecks, Search, SquareTerminal, Users, Wrench } from "lucide-react";
import { Fragment, type ReactNode, memo, useMemo, useState } from "react";
import { type MarkdownBlock, blocks, excerpt, totalLength } from "../kit/markdown";
import { photoLink } from "../kit/mentions";
import { type MentionLink, type ToolKind, kindOf } from "../kit/models";
import { parseReference, webLink } from "../kit/references";
import { appLink, store, useApp } from "../model/store";
import { cx } from "./common";

const KEYWORDS = new Set(
  "fn let mut pub impl struct enum match if else for while loop return use mod trait const static async await func var class import def self Self true false nil None Some Ok Err in where type function export interface extends new try catch throw guard case switch break continue package from as do then fi echo".split(
    " ",
  ),
);

function highlight(code: string, language?: string): ReactNode[] {
  if (code.length > 20_000) return [code];
  const hash = ["python", "py", "sh", "bash", "fish", "toml", "yaml", "yml", "ruby", "zsh"].includes(language ?? "");
  const comment = hash ? "#" : "//";
  const out: ReactNode[] = [];
  let k = 0;
  code.split("\n").forEach((line, index) => {
    if (index > 0) out.push("\n");
    let rest = line;
    let tail: string | undefined;
    const at = line.indexOf(comment);
    if (at >= 0 && !line.slice(0, at).includes('"') && !line.slice(0, at).includes("'")) {
      rest = line.slice(0, at);
      tail = line.slice(at);
    }
    const pattern = /("(?:[^"\\]|\\.)*"?|'(?:[^'\\]|\\.)*'?|`[^`]*`?)|([A-Za-z_][A-Za-z0-9_]*)|(\d[\d_.]*)|([^A-Za-z0-9_"'`]+)/g;
    for (const match of rest.matchAll(pattern)) {
      const [text, string, word, number] = match;
      if (string) out.push(<span key={k++} className="tok-string">{text}</span>);
      else if (word && KEYWORDS.has(word)) out.push(<span key={k++} className="tok-keyword">{text}</span>);
      else if (word && /^[A-Z]/.test(word)) out.push(<span key={k++} className="tok-type">{text}</span>);
      else if (number) out.push(<span key={k++} className="tok-number">{text}</span>);
      else out.push(text);
    }
    if (tail) out.push(<span key={k++} className="tok-comment">{tail}</span>);
  });
  return out;
}

export type LinkHandler = (href: string, event: React.MouseEvent) => boolean;

/** Inline Markdown: code, bold, italic, strikethrough, links, and bare web and email addresses. */
export function inline(text: string, onLink?: LinkHandler, keyPrefix = ""): ReactNode[] {
  const out: ReactNode[] = [];
  const pattern =
    /(`+)([\s\S]*?[^`])\1(?!`)|!\[([^\]]*)\]\(([^)\s]+)\)|\[([^\]]+)\]\(([^)\s]+)(?:\s+"[^"]*")?\)|(\*\*|__)(?=\S)([\s\S]+?)(?<=\S)\7|~~(?=\S)([\s\S]+?)(?<=\S)~~|(?<![\w*])\*(?=[^\s*])([^*]+?)(?<=\S)\*(?![\w*])|(?<![\w_])_(?=[^\s_])([^_]+?)(?<=\S)_(?![\w_])|(https?:\/\/[^\s<>()]+[^\s<>().,;:!?'"]|vendetta:\/\/[a-z][a-z-]*(?:\/[^\s<>()]*[^\s<>().,;:!?'\"])?)|(?<![\w.+-])([\w.+-]+@[\w-]+(?:\.[\w-]+)*\.[a-z]{2,})(?![\w-])/gi;
  let last = 0;
  let k = 0;
  const key = () => `${keyPrefix}${k++}`;
  for (const match of text.matchAll(pattern)) {
    const index = match.index ?? 0;
    if (index > last) out.push(text.slice(last, index));
    last = index + match[0].length;
    const [, , code, imageAlt, imageSrc, linkText, linkHref, , strong, strike, em, em2, url, email] = match;
    if (code !== undefined) {
      const shown = code.trim() ? code.replace(/^ (.*) $/, "$1") : code;
      // Code that is one link, as agents often quote them, still opens it.
      const only = shown.match(/^(https?:\/\/[^\s<>()]+|vendetta:\/\/[a-z][a-z-]*(?:\/[^\s<>()]*)?)$/i);
      out.push(only ? <Anchor key={key()} href={only[1]} onLink={onLink}><code>{shown}</code></Anchor> : <code key={key()}>{shown}</code>);
    }
    else if (imageSrc) out.push(<Anchor key={key()} href={imageSrc} onLink={onLink}>{imageAlt || imageSrc}</Anchor>);
    else if (linkHref) out.push(<Anchor key={key()} href={linkHref} onLink={onLink}>{inline(linkText, onLink, key())}</Anchor>);
    else if (strong !== undefined) out.push(<strong key={key()}>{inline(strong, onLink, key())}</strong>);
    else if (strike !== undefined) out.push(<s key={key()}>{inline(strike, onLink, key())}</s>);
    else if (em !== undefined || em2 !== undefined) out.push(<em key={key()}>{inline(em ?? em2, onLink, key())}</em>);
    else if (url) out.push(<Anchor key={key()} href={url} onLink={onLink}>{url}</Anchor>);
    else if (email) out.push(<Anchor key={key()} href={`mailto:${email}`} onLink={onLink}>{email}</Anchor>);
  }
  if (last < text.length) out.push(text.slice(last));
  return out;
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
  const out: ReactNode[] = [];
  let last = 0;
  let k = 0;
  for (const match of text.matchAll(/(https?:\/\/[^\s<>()]+[^\s<>().,;:!?'"]|vendetta:\/\/[a-z][a-z-]*(?:\/[^\s<>()]*[^\s<>().,;:!?'\"])?)|(?<![\w.+-])([\w.+-]+@[\w-]+(?:\.[\w-]+)*\.[a-z]{2,})(?![\w-])/gi)) {
    const index = match.index ?? 0;
    if (index > last) out.push(text.slice(last, index));
    last = index + match[0].length;
    const [, url, email] = match;
    out.push(<Anchor key={k++} href={url ?? `mailto:${email}`} onLink={onLink}>{match[0]}</Anchor>);
  }
  if (last < text.length) out.push(text.slice(last));
  return out;
}

function Anchor({ href, children, onLink }: { href: string; children: ReactNode; onLink?: LinkHandler }) {
  const reference = parseReference(href);
  if (reference) {
    // Another chat, or a reply in it, opened here; a new tab opens this client's own link to it.
    return (
      <a
        href={webLink(reference, location.href)}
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
  const safe = /^(https?:|mailto:|file:)/i.test(href) ? href : undefined;
  if (!safe) return <span className="link-text">{children}</span>;
  return (
    <a
      href={safe}
      target="_blank"
      rel="noopener noreferrer"
      onClick={(event) => {
        if (onLink?.(safe, event)) event.preventDefault();
      }}
    >
      {children}
    </a>
  );
}

function CodeBlock({ language, code }: { language?: string; code: string }) {
  const [copied, setCopied] = useState(false);
  const highlighted = useMemo(() => highlight(code, language), [code, language]);
  return (
    <figure className="code">
      <figcaption>
        <span>{language ?? "code"}</span>
        <button
          type="button"
          className="code__copy"
          aria-label="Copy code"
          title="Copy code"
          onClick={() => {
            navigator.clipboard?.writeText(code);
            setCopied(true);
            setTimeout(() => setCopied(false), 1500);
          }}
        >
          {copied ? <Check size={14} /> : <Copy size={14} />}
        </button>
      </figcaption>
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
export function ToolIcon({ name, className, size = 13 }: { name: string; className?: string; size?: number }) {
  const Icon = TOOL_ICONS[kindOf(name)];
  return <Icon className={className} size={size} strokeWidth={2} aria-hidden data-kind={kindOf(name)} />;
}

export function ToolLine({ name, detail, done, title, className }: { name: string; detail?: string; done?: boolean; title?: string; className?: string }) {
  return (
    <span className={cx("tool-line", done && "is-done", className)} title={title ?? (detail ? `${name}(${detail})` : name)}>
      <ToolIcon name={name} className="tool-line__icon" />
      <span className="tool-line__name">
        {name}
        {/* Read straight after the name or its summary, with no space before the comma: never "AskUserQuestion , done". */}
        {done && !detail && <span className="visually-hidden">, done</span>}
      </span>
      {/* A call with no summary shows its name alone, not empty brackets. */}
      {!!detail && (
        <span className="tool-line__detail">
          ({detail}){done && <span className="visually-hidden">, done</span>}
        </span>
      )}
    </span>
  );
}

/** In the command screen, a paragraph or list item that is one agent's link is that agent's live row. */
function AgentLine({ text, children }: { text: string; children: ReactNode }) {
  const hash = agentLine(text);
  const topic = useAgentRow(hash);
  const inCommand = useInCommand();
  if (topic && hash) return <AgentRow topic={topic} hash={hash} />;
  // One this client has no chat for: a quiet line, never the raw address.
  if (hash && inCommand) return <UnknownAgentRow label={agentLineLabel(text)} />;
  return <>{children}</>;
}

function Block({ block, dimQuotes, onLink, index }: { block: MarkdownBlock; dimQuotes?: boolean; onLink?: LinkHandler; index: number }) {
  // Simple mode shows what the agent says, never its tool calls; nor does this device with them hidden.
  const hidesTools = useApp((s) => s.simple || !s.showToolCalls);
  switch (block.type) {
    case "heading": {
      const Tag = (block.level <= 2 ? "h4" : "h5") as "h4";
      return <Tag className={cx("md-heading", `md-h${Math.min(block.level, 3)}`)}>{inline(block.text, onLink, `h${index}`)}</Tag>;
    }
    case "paragraph":
      return (
        <AgentLine text={block.text}>
          <p>{inline(block.text, onLink, `p${index}`)}</p>
        </AgentLine>
      );
    case "code":
      return <CodeBlock language={block.language} code={block.text} />;
    case "quote":
      return <blockquote className={cx(dimQuotes && "is-dim")}>{inline(block.text, onLink, `q${index}`)}</blockquote>;
    case "list":
      return (
        <ul className="md-list">
          {block.items.map((item, i) => (
            <li key={i} style={{ paddingInlineStart: item.depth * 18 }}>
              {item.checked !== undefined ? (
                <span className={cx("md-check", item.checked && "is-done")} aria-label={item.checked ? "Done" : "Open"} role="img">
                  {item.checked ? <Check size={11} strokeWidth={3} /> : null}
                </span>
              ) : (
                <span className="md-marker">{item.marker}</span>
              )}
              <span className="md-item">
                <AgentLine text={item.text}>{inline(item.text, onLink, `l${index}-${i}`)}</AgentLine>
              </span>
            </li>
          ))}
        </ul>
      );
    case "table":
      return (
        <div className="md-table">
          <table>
            <thead>
              <tr>
                {block.header.map((cell, i) => (
                  <th key={i}>{inline(cell, onLink, `th${index}-${i}`)}</th>
                ))}
              </tr>
            </thead>
            <tbody>
              {block.rows.map((row, r) => (
                <tr key={r}>
                  {row.map((cell, c) => (
                    <td key={c}>{inline(cell, onLink, `td${index}-${r}-${c}`)}</td>
                  ))}
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      );
    case "rule":
      return <hr />;
    case "tool":
      return hidesTools ? null : <ToolLine name={block.name} detail={block.detail} />;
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

const cache = new Map<string, MarkdownBlock[]>();
function parsed(text: string): MarkdownBlock[] {
  let value = cache.get(text);
  if (!value) {
    value = blocks(text);
    cache.set(text, value);
    if (cache.size > 600) cache.delete(cache.keys().next().value as string);
  }
  return value;
}

/** Long messages can collapse to an excerpt; without a toggle the whole text shows. */
export const Markdown = memo(function Markdown({
  text,
  dimQuotes,
  limit,
  tail,
  collapsed,
  onToggle,
  onLink,
}: {
  text: string;
  dimQuotes?: boolean;
  limit?: number;
  tail?: boolean;
  collapsed?: boolean;
  onToggle?: () => void;
  onLink?: LinkHandler;
}) {
  const all = parsed(text);
  const collapsible = !!onToggle && limit !== undefined && totalLength(all) > limit + 200;
  const shown = collapsible && collapsed ? excerpt(all, limit, !!tail) : all;
  return (
    <div className="md">
      {collapsible && collapsed && tail && (
        <MoreButton expand onClick={onToggle!}>
          Earlier updates
        </MoreButton>
      )}
      {shown.map((block, index) => (
        <Block key={index} block={block} dimQuotes={dimQuotes} onLink={onLink} index={index} />
      ))}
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
