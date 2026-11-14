// The composers' rich text field: styled as it is written, read back as Markdown.
import { Bold, Code, Italic, Link2, List, Quote, SquareCode, Strikethrough } from "lucide-react";
import { type KeyboardEvent, type Ref, useCallback, useEffect, useImperativeHandle, useLayoutEffect, useRef, useState } from "react";
import { readPaste } from "../kit/clipboard";
import { END, type Edit, START, linesHtml, markdownHtml, parseInline, putMarkers, readLines, setLink, takeMarkers, toggleCode, toggleCodeBlock, toggleLines, writeMarkdown } from "../kit/richText";
import { Button, Dialog, cx, mod } from "./common";

export type Format = "b" | "i" | "s" | "code" | "link" | "quote" | "bullet" | "codeblock";

export interface RichFieldHandle {
  element: HTMLDivElement | null;
  /** Focuses the field, with the caret at the end unless it already is inside. */
  focus(): void;
  /** The current line's text before a collapsed caret, or null without one. */
  beforeCaret(): string | null;
  /** Replaces the `count` characters before the caret with `text`, as typing would. */
  replaceBefore(count: number, text: string): void;
  format(format: Format): void;
  /** Draws the content again from its Markdown, keeping the selection, as a just-typed `@Photo N` becomes a chip. */
  redraw(): void;
  /** The formats the selection is in, for a format bar. */
  active(): Set<Format>;
}

const NATIVE: Partial<Record<Format, string>> = { b: "bold", i: "italic", s: "strikeThrough" };

function selectionIn(el: HTMLElement): Range | null {
  const sel = document.getSelection();
  if (!sel || !sel.rangeCount) return null;
  const range = sel.getRangeAt(0);
  return el.contains(range.startContainer) && el.contains(range.endContainer) ? range : null;
}

function within(el: HTMLElement, node: Node | null, tags: string): boolean {
  const start = node && (node.nodeType === 1 ? (node as Element) : node.parentElement);
  const found = start?.closest(tags);
  return !!found && el.contains(found);
}

export function RichField({
  ref,
  value,
  onChange,
  label,
  placeholder,
  className,
  onKeyDown,
  onCaret,
  onFocus,
  onBlur,
  autoFocus,
  ...aria
}: {
  ref?: Ref<RichFieldHandle>;
  value: string;
  onChange: (markdown: string) => void;
  label: string;
  placeholder?: string;
  className?: string;
  onKeyDown?: (event: KeyboardEvent<HTMLDivElement>) => void;
  /** After every change of the caret or the text: the line's text before the caret, or null. */
  onCaret?: (before: string | null, selected: boolean) => void;
  onFocus?: () => void;
  onBlur?: () => void;
  autoFocus?: boolean;
  "aria-autocomplete"?: "list";
  "aria-controls"?: string;
  "aria-activedescendant"?: string;
}) {
  const el = useRef<HTMLDivElement>(null);
  /** The Markdown the field shows, so a new `value` from outside is told from its own echo. */
  const shown = useRef<string | null>(null);
  const [linking, setLinking] = useState<{ range: Range; href: string } | null>(null);

  const emit = useCallback(() => {
    const root = el.current;
    if (!root) return;
    const markdown = writeMarkdown(readLines(root));
    shown.current = markdown;
    onChange(markdown);
  }, [onChange]);

  const report = useCallback(() => {
    const root = el.current;
    if (!root || !onCaret) return;
    const range = selectionIn(root);
    if (!range) return onCaret(null, false);
    if (!range.collapsed) return onCaret(null, true);
    const block = (range.startContainer.nodeType === 1 ? (range.startContainer as Element) : range.startContainer.parentElement)?.closest("div, p, li, pre");
    const head = document.createRange();
    head.setStart(block && root.contains(block) && block !== root ? block : root, 0);
    head.setEnd(range.startContainer, range.startOffset);
    onCaret(head.toString().replace(/ /g, " "), false);
  }, [onCaret]);

  // A value from outside (a draft, a cleared field after sending, a picked command) replaces what shows.
  useLayoutEffect(() => {
    const root = el.current;
    if (!root || value === shown.current) return;
    shown.current = value;
    root.innerHTML = markdownHtml(value);
    if (document.activeElement === root) caretToEnd(root);
  }, [value]);

  useEffect(() => {
    if (autoFocus) el.current?.focus();
  }, [autoFocus]);

  useEffect(() => {
    const onSelection = () => report();
    document.addEventListener("selectionchange", onSelection);
    return () => document.removeEventListener("selectionchange", onSelection);
  }, [report]);

  /** Rewrites the content through the lines, keeping the selection on the same text. */
  const rewrite = (change: (edit: Edit) => Edit) => {
    const root = el.current;
    const range = root && selectionIn(root);
    if (!root || !range) return;
    const end = range.cloneRange();
    end.collapse(false);
    end.insertNode(document.createTextNode(END));
    const start = range.cloneRange();
    start.collapse(true);
    start.insertNode(document.createTextNode(START));
    const edit = takeMarkers(readLines(root));
    if (!edit) return;
    root.innerHTML = linesHtml(putMarkers(change(edit)));
    restoreMarkers(root);
    emit();
  };

  const format = (f: Format) => {
    const root = el.current;
    if (!root) return;
    if (!selectionIn(root)) root.focus();
    const native = NATIVE[f];
    if (native) document.execCommand(native);
    else if (f === "code") rewrite(toggleCode);
    else if (f === "quote") rewrite((e) => toggleLines(e, "quote"));
    else if (f === "bullet") rewrite((e) => toggleLines(e, "bullet"));
    else if (f === "codeblock") rewrite(toggleCodeBlock);
    else if (f === "link") {
      const range = selectionIn(root);
      if (!range) return;
      const anchor = (range.startContainer.nodeType === 1 ? (range.startContainer as Element) : range.startContainer.parentElement)?.closest("a");
      setLinking({ range: range.cloneRange(), href: anchor?.getAttribute("href") ?? "" });
      return;
    }
    emit();
  };

  const finishLink = (href: string | null) => {
    const root = el.current;
    const at = linking;
    setLinking(null);
    if (!root || !at || href === null) return;
    root.focus();
    const sel = document.getSelection()!;
    sel.removeAllRanges();
    sel.addRange(at.range);
    const url = href.trim();
    if (at.range.collapsed) {
      // Nothing selected: the address goes in as its own text.
      if (!url) return;
      document.execCommand("insertHTML", false, `<a href="${url.replace(/"/g, "&quot;")}">${url.replace(/</g, "&lt;")}</a>&nbsp;`);
      emit();
      return;
    }
    rewrite((e) => setLink(e, url));
  };

  useImperativeHandle(ref, () => ({
    element: el.current,
    focus() {
      const root = el.current;
      if (!root) return;
      root.focus();
      if (!selectionIn(root)) caretToEnd(root);
    },
    beforeCaret() {
      const root = el.current;
      const range = root && selectionIn(root);
      if (!root || !range?.collapsed) return null;
      const head = document.createRange();
      const block = (range.startContainer.nodeType === 1 ? (range.startContainer as Element) : range.startContainer.parentElement)?.closest("div, p, li, pre");
      head.setStart(block && root.contains(block) && block !== root ? block : root, 0);
      head.setEnd(range.startContainer, range.startOffset);
      return head.toString();
    },
    replaceBefore(count, text) {
      const root = el.current;
      if (!root) return;
      root.focus();
      const sel = document.getSelection()!;
      for (let i = 0; i < count; i++) sel.modify("extend", "backward", "character");
      document.execCommand("insertText", false, text);
    },
    format,
    redraw() {
      rewrite((edit) => edit);
    },
    active() {
      const root = el.current;
      const range = root && selectionIn(root);
      const on = new Set<Format>();
      if (!root || !range) return on;
      for (const [f, command] of Object.entries(NATIVE)) if (document.queryCommandState(command)) on.add(f as Format);
      const node = range.startContainer;
      if (within(root, node, "code")) on.add("code");
      if (within(root, node, "a")) on.add("link");
      if (within(root, node, "blockquote")) on.add("quote");
      if (within(root, node, "li")) on.add("bullet");
      if (within(root, node, "pre")) on.add("codeblock");
      return on;
    },
  }));

  const keys = (event: KeyboardEvent<HTMLDivElement>) => {
    const command = (event.ctrlKey || event.metaKey) && !event.altKey;
    const key = event.key.toLowerCase();
    // With nothing selected, ⌘K is the chat switcher's, as in other chat apps; on a selection it links it.
    const linksNothing = key === "k" && (window.getSelection()?.isCollapsed ?? true);
    if (command && !event.shiftKey && ["b", "i", "e", "k"].includes(key) && !linksNothing) {
      event.preventDefault();
      format(({ b: "b", i: "i", e: "code", k: "link" } as const)[key as "b" | "i" | "e" | "k"]);
      return;
    }
    if (command && event.shiftKey && key === "x") {
      event.preventDefault();
      format("s");
      return;
    }
    onKeyDown?.(event);
  };

  return (
    <>
      <div
        ref={el}
        role="textbox"
        aria-multiline="true"
        aria-label={label}
        contentEditable="true"
        suppressContentEditableWarning
        spellCheck
        tabIndex={0}
        data-placeholder={placeholder}
        className={cx("rich-field", !value && "is-empty", className)}
        onInput={() => {
          emit();
          report();
          showCaret(el.current);
        }}
        onKeyDown={keys}
        onKeyUp={report}
        onFocus={() => {
          report();
          onFocus?.();
        }}
        onBlur={() => {
          onCaret?.(null, false);
          onBlur?.();
        }}
        onPaste={(event) => {
          // Photos and files are the composer's; text goes in as the Markdown it is, styled.
          event.preventDefault();
          if (!readPaste(event.clipboardData).text) return;
          const text = event.clipboardData.getData("text/plain");
          const simple = !text.includes("\n") && parseInline(text).every((r) => !r.marks.length && !r.href);
          if (simple) document.execCommand("insertText", false, text);
          else document.execCommand("insertHTML", false, markdownHtml(text));
        }}
        onDrop={(event) => {
          // Dropped files are the composer's; dropped text goes in plain.
          if (event.dataTransfer.files.length) event.preventDefault();
        }}
        {...aria}
      />
      {linking && <LinkDialog href={linking.href} onDone={finishLink} />}
    </>
  );
}

/** Scrolls the field so the caret's line shows, as typing at the end of long text needs. */
function showCaret(root: HTMLElement | null) {
  const range = root && selectionIn(root);
  if (!root || !range) return;
  let rect = range.getBoundingClientRect();
  if (!rect.height) {
    // A caret on an empty line has no box of its own: its line's has.
    const node = range.startContainer;
    rect = (node.nodeType === 1 ? (node as Element) : node.parentElement)!.getBoundingClientRect();
  }
  const box = root.getBoundingClientRect();
  if (rect.bottom > box.bottom) root.scrollTop += rect.bottom - box.bottom + 6;
  else if (rect.top < box.top) root.scrollTop -= box.top - rect.top + 6;
}

function caretToEnd(root: HTMLElement) {
  const range = document.createRange();
  range.selectNodeContents(root);
  range.collapse(false);
  const sel = document.getSelection();
  sel?.removeAllRanges();
  sel?.addRange(range);
}

/** Finds the selection markers in the rewritten field, selects between them, and removes them. */
function restoreMarkers(root: HTMLElement) {
  const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
  const range = document.createRange();
  for (let node = walker.nextNode() as Text | null; node; node = walker.nextNode() as Text | null) {
    for (const [ch, start] of [
      [START, true],
      [END, false],
    ] as const) {
      const at = node.data.indexOf(ch);
      if (at < 0) continue;
      node.deleteData(at, 1);
      if (start) range.setStart(node, at);
      else range.setEnd(node, at);
    }
  }
  const sel = document.getSelection();
  sel?.removeAllRanges();
  sel?.addRange(range);
}

function LinkDialog({ href, onDone }: { href: string; onDone: (href: string | null) => void }) {
  const [url, setUrl] = useState(href);
  return (
    <Dialog
      title="Link"
      onClose={() => onDone(null)}
      footer={
        <>
          {href && <Button onClick={() => onDone("")}>Remove link</Button>}
          <Button onClick={() => onDone(null)}>Cancel</Button>
          <Button variant="primary" onClick={() => onDone(url)} disabled={!url.trim()}>
            Done
          </Button>
        </>
      }
    >
      <label className="field">
        <span className="field__label">Address</span>
        <input
          autoFocus
          type="url"
          value={url}
          placeholder="https://"
          aria-label="Link address"
          onChange={(e) => setUrl(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter" && !e.nativeEvent.isComposing && url.trim()) {
              e.preventDefault();
              onDone(url);
            }
          }}
        />
      </label>
    </Dialog>
  );
}

const FORMATS: { format: Format; label: string; keys?: string; icon: React.ReactNode }[] = [
  { format: "b", label: "Bold", keys: `${mod}+B`, icon: <Bold size={16} /> },
  { format: "i", label: "Italic", keys: `${mod}+I`, icon: <Italic size={16} /> },
  { format: "s", label: "Strikethrough", keys: `${mod}+Shift+X`, icon: <Strikethrough size={16} /> },
  { format: "code", label: "Code", keys: `${mod}+E`, icon: <Code size={16} /> },
  { format: "link", label: "Link", keys: `${mod}+K`, icon: <Link2 size={16} /> },
  { format: "quote", label: "Quote", icon: <Quote size={16} /> },
  { format: "bullet", label: "Bulleted list", icon: <List size={16} /> },
  { format: "codeblock", label: "Code block", icon: <SquareCode size={16} /> },
];

/** Formatting for a rich field: pressed buttons show what the selection is in. */
export function FormatBar({ field, className }: { field: React.RefObject<RichFieldHandle | null>; className?: string }) {
  const [on, setOn] = useState<Set<Format>>(new Set());
  useEffect(() => {
    const update = () => setOn(field.current?.active() ?? new Set());
    document.addEventListener("selectionchange", update);
    return () => document.removeEventListener("selectionchange", update);
  }, [field]);
  return (
    <div className={cx("format-bar", className)} role="toolbar" aria-label="Formatting">
      {FORMATS.map((f) => (
        <button
          key={f.format}
          type="button"
          className={cx("format-bar__button", on.has(f.format) && "is-on")}
          aria-label={f.label}
          aria-pressed={on.has(f.format)}
          title={f.keys ? `${f.label} (${f.keys})` : f.label}
          // The field keeps its selection and focus.
          onPointerDown={(e) => e.preventDefault()}
          onMouseDown={(e) => e.preventDefault()}
          onClick={() => {
            field.current?.format(f.format);
            setOn(field.current?.active() ?? new Set());
          }}
        >
          {f.icon}
        </button>
      ))}
    </div>
  );
}
