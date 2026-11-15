// Plugin page elements for code changes (docs/dev/plugin-ui-diffs.md): a file
// tree (sent in parts when long), files with sticky headers, hunks drawn unified
// or side by side, and threads under their lines. A lazy file's hunks are asked
// for when it opens; a hunk's lines draw once it nears the screen, so a long diff
// scrolls without drawing what is far away. Nodes with `mark` can be marked by
// the owner, as photos and videos are: drafts stay on this device per page until
// sent to the page's chat as `page_marks`.
import { ChevronDown, ChevronRight, FileText, Folder, MessageSquarePlus, Send, Trash2 } from "lucide-react";
import { createContext, memo, useCallback, useContext, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { flushSync } from "react-dom";
import {
  type DiffLine,
  type HunkStart,
  type PageMarkDraft,
  type TreeRow,
  type UiMark,
  type UiNode,
  type UiPage,
  PAGE_NOTE_MAX,
  chatOf,
  childrenOf,
  hunkLines,
  isLazy,
  keptPageMarks,
  knownOn,
  markOf,
  markRange,
  markWhere,
  marksKey,
  nodeActions,
  pageMarksOf,
  pageMarksProblem,
  splitRows,
  treeEntries,
  treeFiles,
  treeRows,
} from "../../kit/ui";
import { readLocal, writeLocal } from "../../model/storage";
import { store } from "../../model/store";
import { Button, cx } from "../common";
import { Age } from "./motion";

const text = (v: unknown) => (typeof v === "string" ? v : "");
const num = (v: unknown) => (typeof v === "number" && Number.isFinite(v) ? v : 0);

/** What the diff elements need of the page they are on. */
export interface DiffHost {
  plugin: string;
  pageId: string;
  page: UiPage;
  /** Side by side: the page is wide enough. */
  split: boolean;
  /** Whether a node draws (kind, width, filter). */
  shows: (key: string) => UiNode | undefined;
  open: (key: string) => void;
  /** Calls a node's action by its index; whether the plugin took it. */
  act: (key: string, item: number) => Promise<boolean>;
  /** Few lines on the page: every hunk draws at once, rather than as it nears the screen. */
  eager: boolean;
}

const Host = createContext<DiffHost | null>(null);
export const DiffHostProvider = Host.Provider;
const useHost = () => useContext(Host)!;

/** A node's element on the page, to scroll to. */
const domId = (key: string) => `ui-node-${key.replace(/[^\w-]/g, (c) => `_${c.charCodeAt(0).toString(16)}`)}`;

// MARK: Files open on this device

interface Opened {
  isOpen: (key: string, node: UiNode) => boolean;
  set: (key: string, open: boolean) => void;
}
const OpenFiles = createContext<Opened>({ isOpen: () => true, set: () => {} });

/** Which files are expanded here: each starts as its `collapsed` says, and the owner's toggles stay on this device for the page. */
export function OpenFilesProvider({ children }: { children: React.ReactNode }) {
  const [toggled, setToggled] = useState<ReadonlyMap<string, boolean>>(new Map());
  const value = useMemo<Opened>(
    () => ({
      isOpen: (key, node) => toggled.get(key) ?? node.collapsed !== true,
      set: (key, open) => setToggled((held) => new Map(held).set(key, open)),
    }),
    [toggled],
  );
  return <OpenFiles.Provider value={value}>{children}</OpenFiles.Provider>;
}

// MARK: Marks

/** A place being marked: a node, and a line or range of its lines. */
interface Place {
  node: string;
  line?: number;
  endLine?: number;
}

/** What marking does: the same functions for the page's life, so hunks drawn once need not draw again for them. */
interface MarkActions {
  /** Lines picked by dragging, while the pointer is down. */
  pick: (node: string, line: number, extend: boolean) => void;
  dragTo: (node: string, line: number) => void;
  markNode: (node: string) => void;
  edit: (id: string) => void;
  save: (note: string) => void;
  cancel: () => void;
  remove: (id: string) => void;
}

interface Marks extends MarkActions {
  enabled: boolean;
  drafts: PageMarkDraft[];
  /** The place whose note is being written: a new one, or a draft's (`id`). */
  editing?: Place & { id?: string };
  numberOf: (id: string) => number;
  /** The functions above, kept the same. */
  actions: MarkActions;
}

const NO_ACTIONS: MarkActions = { pick: () => {}, dragTo: () => {}, markNode: () => {}, edit: () => {}, save: () => {}, cancel: () => {}, remove: () => {} };
const NO_MARKS: Marks = { enabled: false, drafts: [], numberOf: () => 0, ...NO_ACTIONS, actions: NO_ACTIONS };
const MarksContext = createContext<Marks>(NO_MARKS);
const useMarks = () => useContext(MarksContext);

/** Whether a page takes marks: it names its chat and has a node with `mark`. */
export const takesMarks = (page: UiPage) => !!chatOf(page) && Object.values(page.nodes).some((n) => !!markOf(n));

interface Kept {
  marks: PageMarkDraft[];
  text: string;
}

const readKept = (key: string): Kept => {
  const raw = readLocal<{ marks?: unknown; text?: unknown } | null>(key, null);
  return { marks: keptPageMarks(raw?.marks), text: typeof raw?.text === "string" ? raw.text : "" };
};

/** The file a node is in: a `diff_file`, or the one whose children name it. */
function fileOf(page: UiPage, key: string): UiNode | undefined {
  const node = page.nodes[key];
  if (node?.kind === "diff_file") return node;
  return Object.values(page.nodes).find((n) => n.kind === "diff_file" && Array.isArray(n.children) && n.children.includes(key));
}

/** A draft's place in words: its file and lines. */
function placeOf(page: UiPage, draft: Place): string {
  const mark = markOf(page.nodes[draft.node]);
  const file = fileOf(page, draft.node);
  const where = mark ? markWhere(mark, draft.line, draft.endLine) : undefined;
  return [text(file?.path) || mark?.item || draft.node, where ?? "Whole file"].join(" · ");
}

/** Holds a page's mark drafts and draws its tray; a page without marks gets its children alone. */
export function PageMarks({ plugin, pageId, page, children }: { plugin: string; pageId: string; page: UiPage; children: React.ReactNode }) {
  const enabled = takesMarks(page);
  const key = marksKey(plugin, pageId);
  const [kept, setKept] = useState<Kept>(() => readKept(key));
  const [editing, setEditing] = useState<Marks["editing"]>();
  const drag = useRef<{ node: string; from: number } | undefined>(undefined);
  const mounted = useRef(true);
  useEffect(() => () => void (mounted.current = false), []);
  useEffect(() => writeLocal(key, kept.marks.length || kept.text.trim() ? kept : null), [key, kept]);
  useEffect(() => {
    const up = () => (drag.current = undefined);
    window.addEventListener("pointerup", up);
    return () => window.removeEventListener("pointerup", up);
  }, []);

  // Drafts whose node left the page can't be sent: they go, with a word.
  const placed = useMemo(() => kept.marks.filter((d) => !!markOf(page.nodes[d.node])), [kept.marks, page]);
  useEffect(() => {
    if (placed.length === kept.marks.length) return;
    setKept((k) => ({ ...k, marks: placed }));
    store.showToast(kept.marks.length - placed.length === 1 ? "A mark's place left the page." : "Some marks' places left the page.");
  }, [placed, kept.marks.length]);

  // Stable functions that call the newest marks.
  const latest = useRef<Marks>(NO_MARKS);
  const actions = useMemo<MarkActions>(
    () => ({
      pick: (node, line, extend) => latest.current.pick(node, line, extend),
      dragTo: (node, line) => latest.current.dragTo(node, line),
      markNode: (node) => latest.current.markNode(node),
      edit: (id) => latest.current.edit(id),
      save: (note) => latest.current.save(note),
      cancel: () => latest.current.cancel(),
      remove: (id) => latest.current.remove(id),
    }),
    [],
  );
  const marks = useMemo<Marks>(() => {
    if (!enabled) return NO_MARKS;
    const lineMark = (node: string) => markOf(page.nodes[node]);
    return {
      enabled,
      drafts: kept.marks,
      editing,
      pick: (node, line, extend) => {
        if (!lineMark(node)) return;
        if (extend && editing && !editing.id && editing.node === node && editing.line !== undefined) {
          setEditing({ node, ...markRange(editing.line, line) });
          return;
        }
        drag.current = { node, from: line };
        setEditing({ node, line });
      },
      dragTo: (node, line) => {
        const d = drag.current;
        if (!d || d.node !== node) return;
        setEditing({ node, ...markRange(d.from, line) });
      },
      markNode: (node) => lineMark(node) && setEditing({ node }),
      edit: (id) => {
        const d = kept.marks.find((m) => m.id === id);
        if (d) setEditing({ id, node: d.node, line: d.line, endLine: d.endLine });
      },
      save: (note) => {
        if (!editing) return;
        const place = { node: editing.node, ...(editing.line !== undefined ? { line: editing.line } : {}), ...(editing.endLine !== undefined ? { endLine: editing.endLine } : {}) };
        setKept((k) => ({
          ...k,
          marks: editing.id ? k.marks.map((m) => (m.id === editing.id ? { ...m, note } : m)) : [...k.marks, { id: crypto.randomUUID(), ...place, note }],
        }));
        setEditing(undefined);
      },
      cancel: () => setEditing(undefined),
      remove: (id) => {
        setKept((k) => ({ ...k, marks: k.marks.filter((m) => m.id !== id) }));
        if (editing?.id === id) setEditing(undefined);
      },
      numberOf: (id) => kept.marks.findIndex((m) => m.id === id) + 1,
      actions,
    };
  }, [enabled, page, kept.marks, editing, actions]);
  latest.current = marks;

  const send = useCallback(() => {
    const topic = chatOf(page);
    if (!topic || pageMarksProblem(kept.marks)) return;
    const wire = pageMarksOf(plugin, pageId, kept.marks);
    const shown = wire.map((m) => {
      const mark = markOf(page.nodes[m.node])!;
      const where = markWhere(mark, m.line, m.end_line);
      return { number: m.number, plugin, page: pageId, item: mark.item, ...(where ? { where } : {}), note: m.note };
    });
    void store.sendPageMarks(topic, kept.text, wire, shown).then((outcome) => {
      // Sent: the drafts go. Refused or failed: they stay here to send again.
      if (outcome.kind !== "done") return;
      writeLocal(key, null);
      if (mounted.current) setKept({ marks: [], text: "" });
    });
    store.show({ kind: "topic", topic });
  }, [page, plugin, pageId, kept, key]);

  return (
    <MarksContext.Provider value={marks}>
      {children}
      {enabled && kept.marks.length > 0 && <MarksTray page={page} kept={kept} onText={(t) => setKept((k) => ({ ...k, text: t }))} onSend={send} />}
    </MarksContext.Provider>
  );
}

/** The drafted marks, numbered, with the message to send them with. */
function MarksTray({ page, kept, onText, onSend }: { page: UiPage; kept: Kept; onText: (t: string) => void; onSend: () => void }) {
  const marks = useMarks();
  const [folded, setFolded] = useState(false);
  const problem = pageMarksProblem(kept.marks);
  const count = kept.marks.length;
  return (
    <section className={cx("ui-marks", folded && "is-folded")} aria-label="Marks to send">
      <header className="ui-marks__head">
        <button type="button" className="ui-marks__toggle" aria-expanded={!folded} onClick={() => setFolded((f) => !f)}>
          {folded ? <ChevronRight size={15} aria-hidden /> : <ChevronDown size={15} aria-hidden />}
          <span>Marks</span>
          <span className="mark-badge">{count}</span>
        </button>
        {folded && (
          <Button size="sm" variant="primary" icon={<Send size={14} />} onClick={onSend} disabled={!!problem} title={problem}>
            Send
          </Button>
        )}
      </header>
      {!folded && (
        <>
          <ol className="mark-list ui-marks__list" aria-label="Marks">
            {kept.marks.map((d, i) => (
              <li key={d.id} className={cx("mark-row", marks.editing?.id === d.id && "is-selected")} data-testid={`page-mark-${i + 1}`}>
                <button
                  type="button"
                  className="mark-row__main"
                  onClick={() => {
                    marks.edit(d.id);
                    document.getElementById(domId(d.node))?.scrollIntoView({ block: "center", behavior: "smooth" });
                  }}
                >
                  <span className="mark-badge">{i + 1}</span>
                  <span className="mark-row__text">
                    <span className="mark-row__details">{placeOf(page, d)}</span>
                    <span className={cx("mark-row__note", !d.note.trim() && "is-empty")}>{d.note.trim() || "No note"}</span>
                  </span>
                </button>
                <button type="button" className="icon-button mark-row__delete" onClick={() => marks.remove(d.id)} aria-label={`Delete mark ${i + 1}`} title="Delete">
                  <Trash2 size={14} />
                </button>
              </li>
            ))}
          </ol>
          <div className="ui-marks__send">
            <textarea className="send-panel__text" placeholder="Message (optional)" aria-label="Message with the marks" value={kept.text} maxLength={4000} onChange={(e) => onText(e.target.value)} />
            <Button variant="primary" icon={<Send size={15} />} onClick={onSend} disabled={!!problem} title={problem}>
              {count === 1 ? "Send 1 mark" : `Send ${count} marks`}
            </Button>
          </div>
          {problem && <p className="ui-marks__problem">{problem}</p>}
        </>
      )}
    </section>
  );
}

/** Where a note is written: under the lines or the file it marks. */
function NoteComposer({ mark, place }: { mark: UiMark; place: Place & { id?: string } }) {
  const marks = useMarks();
  const draft = place.id ? marks.drafts.find((d) => d.id === place.id) : undefined;
  const [note, setNote] = useState(draft?.note ?? "");
  const field = useRef<HTMLTextAreaElement>(null);
  useEffect(() => field.current?.focus({ preventScroll: true }), []);
  const number = place.id ? marks.numberOf(place.id) : marks.drafts.length + 1;
  const where = markWhere(mark, place.line, place.endLine);
  const ok = !!note.trim();
  return (
    <div className="ui-note" role="group" aria-label={`Mark ${number}`} onPointerDown={(e) => e.stopPropagation()}>
      <span className="mark-badge is-selected">{number}</span>
      <div className="ui-note__body">
        <span className="ui-note__where">{where ?? "The whole file"}</span>
        <textarea
          ref={field}
          className="note-field__text"
          placeholder="Note for the agent"
          aria-label="Note"
          value={note}
          maxLength={PAGE_NOTE_MAX}
          onChange={(e) => setNote(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Escape") {
              e.preventDefault();
              marks.cancel();
            } else if (e.key === "Enter" && (e.metaKey || e.ctrlKey) && ok) {
              e.preventDefault();
              marks.save(note.trim());
            }
          }}
        />
        <div className="ui-note__actions">
          {place.id && (
            <Button size="sm" variant="ghost" icon={<Trash2 size={14} />} onClick={() => marks.remove(place.id!)}>
              Delete
            </Button>
          )}
          <span className="ui-note__spacer" />
          <Button size="sm" variant="ghost" onClick={marks.cancel}>
            Cancel
          </Button>
          <Button size="sm" variant="primary" disabled={!ok} onClick={() => marks.save(note.trim())}>
            {place.id ? "Save" : "Add mark"}
          </Button>
        </div>
      </div>
    </div>
  );
}

// MARK: Near the screen

/** How far past the scrolled view a hunk starts to draw, and a lazy file to load. */
const NEAR_MARGIN = "2400px 0px";

/** One observer per scrolling element, for every hunk and file in it. */
const watchers = new WeakMap<Element | Document, { observer: IntersectionObserver; seen: Map<Element, () => void> }>();

/**
 * What came near and waits to draw. Each frame draws the nearest to the middle of
 * the screen first, for at most DRAW_BUDGET ms, so a jump that brings many near at
 * once draws over a few frames rather than in one long task.
 */
const waiting = new Map<Element, () => void>();
let draining = false;
const DRAW_BUDGET = 12;

function drain() {
  draining = false;
  const started = performance.now();
  const middle = window.innerHeight / 2;
  const order = [...waiting].map(([el, near]) => ({ el, near, away: Math.abs(el.getBoundingClientRect().top - middle) })).sort((a, b) => a.away - b.away);
  for (const { el, near } of order) {
    waiting.delete(el);
    flushSync(near);
    if (performance.now() - started > DRAW_BUDGET) break;
  }
  if (waiting.size && !draining) {
    draining = true;
    requestAnimationFrame(drain);
  }
}

function watchNear(el: Element, near: () => void): () => void {
  const root = el.closest(".ui-scroll") ?? document;
  let watcher = watchers.get(root);
  if (!watcher) {
    const seen = new Map<Element, () => void>();
    const observer = new IntersectionObserver(
      (entries) => {
        for (const entry of entries) {
          const call = entry.isIntersecting ? seen.get(entry.target) : undefined;
          if (call) waiting.set(entry.target, call);
        }
        if (waiting.size && !draining) {
          draining = true;
          requestAnimationFrame(drain);
        }
      },
      { root: root === document ? null : root, rootMargin: NEAR_MARGIN },
    );
    watchers.set(root, (watcher = { observer, seen }));
  }
  const { observer, seen } = watcher;
  seen.set(el, near);
  observer.observe(el);
  return () => {
    seen.delete(el);
    waiting.delete(el);
    observer.unobserve(el);
  };
}

/** Whether an element has come near the screen; once it has, it stays so. */
function useNear(ref: React.RefObject<Element | null>, active = true): boolean {
  const [near, setNear] = useState(false);
  useEffect(() => {
    const el = ref.current;
    if (near || !active || !el) return;
    return watchNear(el, () => setNear(true));
  }, [ref, near, active]);
  return near;
}

// MARK: File tree

const STATUS: Record<string, { letter: string; tone: string; word: string }> = {
  added: { letter: "A", tone: "is-add", word: "added" },
  deleted: { letter: "D", tone: "is-del", word: "deleted" },
  renamed: { letter: "R", tone: "is-moved", word: "renamed" },
  binary: { letter: "B", tone: "is-other", word: "binary" },
  modified: { letter: "M", tone: "is-other", word: "modified" },
  staged: { letter: "S", tone: "is-add", word: "staged" },
  unstaged: { letter: "U", tone: "is-other", word: "unstaged" },
  untracked: { letter: "?", tone: "is-moved", word: "untracked" },
};
const statusOf = (s: unknown) => STATUS[text(s)] ?? STATUS.modified;

function Stats({ add, del }: { add: number; del: number }) {
  return (
    <span className="ui-stats num" aria-label={`${add} added, ${del} removed`}>
      <span className="is-add">+{add}</span>
      <span className="is-del">−{del}</span>
    </span>
  );
}

/** A tree this long scrolls in a box of its own, so the diffs stay near. */
const LONG_TREE = 40;

export function FileTreeNode({ node }: { node: UiNode }) {
  const host = useHost();
  const opened = useContext(OpenFiles);
  // Its parts are drawn through it, as one tree; it reads them again only when one changes.
  const parts = (Array.isArray(node.parts) ? node.parts : []).map((key) => host.page.nodes[String(key)]);
  const held = useRef<{ node: UiNode; parts: (UiNode | undefined)[]; rows: TreeRow[] } | undefined>(undefined);
  const same = held.current && held.current.node === node && held.current.parts.length === parts.length && held.current.parts.every((p, i) => p === parts[i]);
  if (!same) held.current = { node, parts, rows: treeRows(treeFiles(treeEntries(host.page, node))) };
  const rows = held.current!.rows;
  const now = useRef({ page: host.page, opened });
  now.current = { page: host.page, opened };
  const go = useCallback((key: string) => {
    const file = now.current.page.nodes[key];
    if (file?.kind === "diff_file") now.current.opened.set(key, true);
    // After it opens, so the scroll lands where it draws.
    requestAnimationFrame(() => {
      const el = document.getElementById(domId(key));
      el?.scrollIntoView({ block: "start", behavior: "smooth" });
      el?.querySelector<HTMLElement>(".ui-file__toggle")?.focus({ preventScroll: true });
    });
  }, []);
  return (
    <nav className={cx("ui-tree", rows.length > LONG_TREE && "is-long")} aria-label={text(node.label) || "Files"}>
      <TreeRows rows={rows} go={go} long={rows.length > LONG_TREE} />
    </nav>
  );
}

/** A long tree's rows, each this tall, drawn only around what its box shows. */
const TREE_ROW_PX = 28;
const TREE_OVERSCAN = 30;

const TreeRows = memo(function TreeRows({ rows, go, long }: { rows: TreeRow[]; go: (key: string) => void; long: boolean }) {
  const box = useRef<HTMLUListElement>(null);
  const [first, setFirst] = useState(0);
  const [shown, setShown] = useState(80);
  const measure = useCallback(() => {
    const el = box.current;
    if (!el || !long) return;
    setFirst(Math.max(0, Math.floor(el.scrollTop / TREE_ROW_PX) - TREE_OVERSCAN));
    setShown(Math.ceil(el.clientHeight / TREE_ROW_PX) + 2 * TREE_OVERSCAN);
  }, [long]);
  useLayoutEffect(measure, [measure, rows.length]);
  const row = (row: TreeRow, index: number) =>
    row.kind === "folder" ? (
      <li key={row.key} className="ui-tree__folder" style={{ paddingLeft: `${row.depth * 16}px` }} aria-setsize={long ? rows.length : undefined} aria-posinset={long ? index + 1 : undefined}>
        <Folder size={14} aria-hidden />
        <span className="ui-tree__name">{row.name}</span>
      </li>
    ) : (
      <li key={row.key} style={{ paddingLeft: `${row.depth * 16}px` }} aria-setsize={long ? rows.length : undefined} aria-posinset={long ? index + 1 : undefined}>
        <button type="button" className="ui-tree__file" onClick={() => row.file.node && go(row.file.node)} disabled={!row.file.node} title={row.file.path}>
          <span className={cx("ui-status", statusOf(row.file.status).tone)} aria-label={statusOf(row.file.status).word} title={statusOf(row.file.status).word}>
            {statusOf(row.file.status).letter}
          </span>
          <span className="ui-tree__name">{row.name}</span>
          <Stats add={row.file.add} del={row.file.del} />
        </button>
      </li>
    );
  if (!long) return <ul>{rows.map(row)}</ul>;
  const last = Math.min(rows.length, first + shown);
  return (
    <ul ref={box} onScroll={measure}>
      {first > 0 && <li className="ui-tree__gap" aria-hidden style={{ height: first * TREE_ROW_PX }} />}
      {rows.slice(first, last).map((r, i) => row(r, first + i))}
      {last < rows.length && <li className="ui-tree__gap" aria-hidden style={{ height: (rows.length - last) * TREE_ROW_PX }} />}
    </ul>
  );
});

// MARK: Files

const REASON: Record<string, string> = { lockfile: "Lockfile", generated: "Generated", large: "Large", binary: "Binary" };
const NO_PINS: Pin[] = [];
const NO_THREADS: ThreadAt[] = [];

export function DiffFileNode({ k, node }: { k: string; node: UiNode }) {
  const host = useHost();
  const marks = useMarks();
  const opened = useContext(OpenFiles);
  const open = opened.isOpen(k, node);
  const mark = markOf(node);
  const on = knownOn(node.on);
  const path = text(node.path);
  const status = statusOf(node.status);
  const reason = REASON[text(node.reason)];
  const kids = childrenOf(host.page, node).filter((key) => !!host.shows(key));
  const hunks = kids.filter((key) => host.page.nodes[key].kind === "diff_hunk");
  const threads = kids.filter((key) => host.page.nodes[key].kind === "thread");
  const actions = nodeActions(node);
  // A lazy file's hunks are asked for when it opens near the screen, and come by patch.
  const lazy = isLazy(node) && !hunks.length;
  const [load, setLoad] = useState<"idle" | "loading" | "failed">("idle");
  const section = useRef<HTMLElement>(null);
  // On a long page, a file far from the screen holds its room until it nears it.
  const near = useNear(section, !host.eager || (lazy && open));
  const drawn = host.eager || near;
  // Its first action loads it; the rest are the plugin's own buttons.
  const loadOn = isLazy(node) ? actions.find((a) => a.item === 0) : undefined;
  const extra = actions.filter((a) => a !== loadOn);
  useEffect(() => {
    if (!lazy) {
      setLoad("idle");
      return;
    }
    if (!open || !near || load !== "idle" || !loadOn) return;
    setLoad("loading");
    void host.act(k, loadOn.item).then((ok) => !ok && setLoad("failed"));
  }, [lazy, open, near, load, loadOn, host, k]);
  // Threads under their lines, by hunk and line; the rest under the file's header.
  const placed = new Map<string, ThreadAt[]>();
  const loose: string[] = [];
  for (const key of threads) {
    const thread = host.page.nodes[key];
    const anchor = thread.anchor as { node?: unknown; line?: unknown } | undefined;
    const target = text(anchor?.node);
    if (hunks.includes(target) && typeof anchor?.line === "number") placed.set(target, [...(placed.get(target) ?? []), { key, line: anchor.line, node: thread }]);
    else loose.push(key);
  }
  const fileDrafts = marks.drafts.filter((d) => d.node === k);
  const composing = marks.editing && marks.editing.node === k && mark;
  const pinsOf = (key: string): Pin[] => {
    const mine = marks.drafts.filter((d) => d.node === key && d.line !== undefined);
    return mine.length ? mine.map((d) => ({ id: d.id, number: marks.numberOf(d.id), line: d.line!, endLine: d.endLine })) : NO_PINS;
  };
  const editingOf = (key: string) => (marks.editing?.node === key && marks.editing.line !== undefined ? marks.editing : undefined);
  if (!drawn)
    return <section ref={section} className={cx("ui-file is-far", !open && "is-collapsed")} id={domId(k)} data-node={k} aria-label={path} style={{ height: fileHeight(host.page, node, open) }} />;
  // A headerless hunk continues the one before it: its numbers go on from there.
  let from: HunkStart | undefined;
  return (
    <section ref={section} className={cx("ui-file", !open && "is-collapsed")} id={domId(k)} data-node={k} aria-label={path}>
      <header className="ui-file__head">
        <button type="button" className="ui-file__toggle" aria-expanded={open} onClick={() => opened.set(k, !open)} aria-label={`${open ? "Collapse" : "Expand"} ${path}`}>
          {open ? <ChevronDown size={15} aria-hidden /> : <ChevronRight size={15} aria-hidden />}
          <span className={cx("ui-status", status.tone)} aria-hidden>
            {status.letter}
          </span>
          {/* Cut from its start, so a long path keeps its file's name. */}
          <span className="ui-file__path" title={text(node.old_path) ? `${text(node.old_path)} → ${path}` : path}>
            <bdi className="ui-file__path-text">
              {text(node.old_path) && (
                <>
                  <span className="ui-file__old">{text(node.old_path)}</span>
                  <span className="ui-file__arrow" aria-label="renamed to">
                    {" → "}
                  </span>
                </>
              )}
              {path}
            </bdi>
          </span>
        </button>
        {fileDrafts.map((d) => (
          <button key={d.id} type="button" className="mark-badge ui-pin" onClick={() => marks.edit(d.id)} aria-label={`Mark ${marks.numberOf(d.id)}`}>
            {marks.numberOf(d.id)}
          </button>
        ))}
        {reason && <span className="ui-reason">{reason}</span>}
        <Stats add={num(node.add)} del={num(node.del)} />
        {marks.enabled && mark && (
          <button type="button" className="icon-button ui-file__comment" onClick={() => marks.markNode(k)} aria-label={`Comment on ${path}`} title="Comment on the file">
            <MessageSquarePlus size={15} />
          </button>
        )}
      </header>
      {composing && marks.editing!.line === undefined && <NoteComposer key={marks.editing!.id ?? "new"} mark={mark} place={marks.editing!} />}
      {loose.map((key) => (
        <ThreadNode key={key} node={host.page.nodes[key]} />
      ))}
      {open && (
        <div className="ui-file__body">
          {hunks.map((key) => {
            const hunk = host.page.nodes[key];
            const continued = !text(hunk.header) && from !== undefined;
            const start = from;
            from = nextStart(hunk, from);
            return (
              <Hunk
                key={key}
                k={key}
                node={hunk}
                fromOld={start?.old}
                fromNew={start?.new}
                continued={continued}
                split={host.split}
                eager={host.eager}
                markable={marks.enabled && !!markOf(hunk)}
                editing={editingOf(key)}
                pins={pinsOf(key)}
                threads={placed.get(key) ?? NO_THREADS}
                actions={marks.actions}
              />
            );
          })}
          {lazy && load !== "failed" && loadOn && (
            <p className="ui-file__loading" role="status" aria-busy="true">
              Loading the diff…
            </p>
          )}
          {lazy && load === "failed" && loadOn && (
            <div className="ui-file__more">
              <Button size="sm" variant="secondary" onClick={() => setLoad("idle")}>
                {loadOn.label}
              </Button>
            </div>
          )}
          {!hunks.length && !(lazy && loadOn) && <p className="ui-file__none">{node.status === "binary" ? "Binary file: no lines to show." : "No lines to show here."}</p>}
          {(on || extra.length > 0) && (
            <div className="ui-file__more">
              {on && (
                <Button size="sm" variant="secondary" icon={<FileText size={14} />} onClick={() => host.open(k)}>
                  Open the whole file
                </Button>
              )}
              {extra.map((a) => (
                <FileAction key={a.item} k={k} label={a.label} item={a.item} />
              ))}
            </div>
          )}
        </div>
      )}
    </section>
  );
}

/** The room a file not drawn yet holds: its header, and its lines when open. */
function fileHeight(page: UiPage, node: UiNode, open: boolean): number {
  if (!open) return FILE_HEAD_PX;
  const hunks = childrenOf(page, node).filter((key) => page.nodes[key].kind === "diff_hunk");
  if (!hunks.length) return FILE_HEAD_PX + 44;
  return FILE_HEAD_PX + hunks.reduce((n, key) => n + HUNK_HEAD_PX + (Array.isArray(page.nodes[key].lines) ? page.nodes[key].lines.length : 0) * LINE_PX, 0);
}

function FileAction({ k, label, item }: { k: string; label: string; item: number }) {
  const host = useHost();
  return (
    <Button size="sm" variant="ghost" onClick={() => void host.act(k, item)}>
      {label}
    </Button>
  );
}

/** Where the hunk after this one starts, should it continue it. */
function nextStart(node: UiNode, from: HunkStart | undefined): HunkStart {
  let old = typeof node.old_start === "number" ? node.old_start : (from?.old ?? 1);
  let now = typeof node.new_start === "number" ? node.new_start : (from?.new ?? 1);
  for (const entry of Array.isArray(node.lines) ? node.lines : []) {
    if (!Array.isArray(entry)) continue;
    if (entry[0] === " " || entry[0] === "-") old++;
    if (entry[0] === " " || entry[0] === "+") now++;
  }
  return { old, new: now };
}

// MARK: Hunks

/** A draft's place on a hunk, numbered. */
interface Pin {
  id: string;
  number: number;
  line: number;
  endLine?: number;
}

/** A thread under one of a hunk's lines. */
interface ThreadAt {
  key: string;
  line: number;
  node: UiNode;
}

interface HunkProps {
  k: string;
  node: UiNode;
  /** Where a part that continues a hunk starts numbering. */
  fromOld?: number;
  fromNew?: number;
  continued: boolean;
  split: boolean;
  /** Draw at once rather than when near the screen. */
  eager: boolean;
  markable: boolean;
  editing?: Place & { id?: string };
  pins: Pin[];
  threads: ThreadAt[];
  actions: MarkActions;
}

const samePins = (a: Pin[], b: Pin[]) => a === b || (a.length === b.length && a.every((p, i) => p.id === b[i].id && p.number === b[i].number && p.line === b[i].line && p.endLine === b[i].endLine));
const sameThreads = (a: ThreadAt[], b: ThreadAt[]) => a === b || (a.length === b.length && a.every((t, i) => t.key === b[i].key && t.line === b[i].line && t.node === b[i].node));
const samePlace = (a: HunkProps["editing"], b: HunkProps["editing"]) => a === b || (!!a && !!b && a.node === b.node && a.line === b.line && a.endLine === b.endLine && a.id === b.id);

/** A hunk draws again only when what it shows changed: its node, its marks, its threads, or the layout. */
const hunkEqual = (a: HunkProps, b: HunkProps) =>
  a.k === b.k &&
  a.node === b.node &&
  a.fromOld === b.fromOld &&
  a.fromNew === b.fromNew &&
  a.continued === b.continued &&
  a.split === b.split &&
  a.eager === b.eager &&
  a.markable === b.markable &&
  a.actions === b.actions &&
  samePlace(a.editing, b.editing) &&
  samePins(a.pins, b.pins) &&
  sameThreads(a.threads, b.threads);

interface LineState {
  selected: boolean;
  /** The draft whose first line this is, numbered. */
  pin?: { id: string; number: number };
  marked: boolean;
}

/** A line's height in a hunk, for the room a hunk not drawn yet holds. */
const LINE_PX = 19;
const HUNK_HEAD_PX = 26;
const FILE_HEAD_PX = 42;
const THREAD_PX = 96;

const Hunk = memo(function Hunk({ k, node, fromOld, fromNew, continued, split, eager, markable, editing, pins, threads, actions }: HunkProps) {
  const box = useRef<HTMLDivElement>(null);
  const near = useNear(box, !eager);
  const drawn = eager || near;
  const lines = useMemo(() => hunkLines(node, fromOld !== undefined && fromNew !== undefined ? { old: fromOld, new: fromNew } : undefined).lines, [node, fromOld, fromNew]);
  const rows = useMemo(() => (split ? splitRows(lines) : undefined), [split, lines]);
  const header = text(node.header);
  const height = (rows?.length ?? lines.length) * LINE_PX + threads.length * THREAD_PX;
  const mark = markOf(node);
  const byLine = useMemo(() => {
    const at = new Map<number, ThreadAt[]>();
    for (const t of threads) at.set(t.line, [...(at.get(t.line) ?? []), t]);
    return at;
  }, [threads]);
  const lastOf = (p: { line?: number; endLine?: number }) => p.endLine ?? p.line!;
  const stateOf = (index: number): LineState => {
    const inside = (p: { line?: number; endLine?: number }) => p.line !== undefined && index >= p.line && index <= lastOf(p);
    const first = pins.find((d) => d.line === index);
    return { selected: !!editing && inside(editing), marked: pins.some(inside), ...(first ? { pin: { id: first.id, number: first.number } } : {}) };
  };
  // What goes under a line: its threads, then the note being written when the selection ends there.
  const after = (index: number) => {
    const here = byLine.get(index) ?? [];
    const composing = editing && mark && lastOf(editing) === index;
    if (!here.length && !composing) return null;
    return (
      <div className="ui-hunk__after">
        {here.map((thread) => (
          <ThreadNode key={thread.key} node={thread.node} />
        ))}
        {composing && <NoteComposer key={editing.id ?? "new"} mark={mark} place={editing} />}
      </div>
    );
  };
  const gutter = (line: DiffLine, side: "old" | "new" | "both") => {
    const numbers =
      side === "both" ? (
        <>
          <span className="ui-line__n">{line.old ?? ""}</span>
          <span className="ui-line__n">{line.new ?? ""}</span>
        </>
      ) : (
        <span className="ui-line__n">{(side === "old" ? line.old : line.new) ?? ""}</span>
      );
    const state = stateOf(line.index);
    const pin = state.pin && (
      <span className="mark-badge ui-pin" aria-hidden>
        {state.pin.number}
      </span>
    );
    if (!markable || !mark) return <span className="ui-line__nums">{numbers}</span>;
    const label = mark.labels[line.index] ?? `line ${line.index + 1}`;
    return (
      <button
        type="button"
        className="ui-line__nums"
        aria-label={`Mark ${label}${state.pin ? `, mark ${state.pin.number}` : ""}`}
        aria-pressed={state.selected}
        data-line={line.index}
        onPointerDown={(e) => {
          if (e.button !== 0) return;
          e.preventDefault();
          if (state.pin && !e.shiftKey) return actions.edit(state.pin.id);
          actions.pick(k, line.index, e.shiftKey);
        }}
        onPointerEnter={(e) => e.buttons === 1 && actions.dragTo(k, line.index)}
        onKeyDown={(e) => {
          if (e.key !== "Enter" && e.key !== " ") return;
          e.preventDefault();
          if (state.pin && !e.shiftKey) return actions.edit(state.pin.id);
          actions.pick(k, line.index, e.shiftKey);
        }}
      >
        {pin}
        {numbers}
      </button>
    );
  };
  const cell = (line: DiffLine | undefined) =>
    line ? (
      <span className="ui-line__code">
        <span className="ui-line__sign" aria-hidden>
          {line.op === " " ? " " : line.op === "-" ? "−" : "+"}
        </span>
        {line.text}
      </span>
    ) : (
      <span className="ui-line__code is-empty" />
    );
  const tone = (line: DiffLine | undefined) => (line?.op === "+" ? "is-add" : line?.op === "-" ? "is-del" : line ? "is-ctx" : "is-none");
  let body: React.ReactNode;
  if (!drawn) body = <div className="ui-hunk__skip" style={{ height }} aria-hidden />;
  else if (rows)
    body = rows.map((row, i) => {
      const shown = [row.left?.index, row.right?.index].filter((x): x is number => x !== undefined);
      const states = shown.map(stateOf);
      return (
        <div key={i}>
          <div className={cx("ui-line is-pair", states.some((s) => s.selected) && "is-selected", states.some((s) => s.marked) && "is-marked")}>
            <div className={cx("ui-side", tone(row.left), row.left && stateOf(row.left.index).selected && "is-selected")}>
              {row.left ? gutter(row.left, "old") : <span className="ui-line__nums" />}
              {cell(row.left)}
            </div>
            <div className={cx("ui-side", tone(row.right), row.right && stateOf(row.right.index).selected && "is-selected")}>
              {row.right && row.right !== row.left ? gutter(row.right, "new") : row.right ? <span className="ui-line__nums">{row.right.new}</span> : <span className="ui-line__nums" />}
              {cell(row.right)}
            </div>
          </div>
          {[...new Set(shown)].map((index) => (
            <div key={index}>{after(index)}</div>
          ))}
        </div>
      );
    });
  else
    body = lines.map((line) => {
      const state = stateOf(line.index);
      return (
        <div key={line.index}>
          <div className={cx("ui-line", tone(line), state.selected && "is-selected", state.marked && "is-marked")}>
            {gutter(line, "both")}
            {cell(line)}
          </div>
          {after(line.index)}
        </div>
      );
    });
  return (
    <div className={cx("ui-hunk", split ? "is-split" : "is-unified", continued && "is-continued")} role="group" aria-label={header || "Lines, continued"} data-node={k} id={domId(k)}>
      {header && <div className="ui-hunk__head num">{header}</div>}
      {/* Drawn, it is still skipped while off the screen; the room it holds is what it last took. */}
      <div ref={box} className={cx("ui-hunk__lines", drawn && !eager && "is-watched")} style={drawn && !eager ? { containIntrinsicSize: `auto ${height}px` } : undefined}>
        {body}
      </div>
    </div>
  );
}, hunkEqual);

// MARK: Threads

const WHO = { owner: "You", agent: "Agent" } as const;
const STATE_WORD: Record<string, string> = { addressed: "Addressed", outdated: "Outdated" };

export function ThreadNode({ node }: { node: UiNode }) {
  const state = text(node.state) || "open";
  const items = (Array.isArray(node.items) ? node.items : []).filter((i): i is Record<string, unknown> => !!i && typeof i === "object" && typeof (i as Record<string, unknown>).text === "string");
  const number = typeof node.number === "number" ? node.number : undefined;
  return (
    <div
      className={cx("ui-thread", `is-${state}`)}
      role="group"
      aria-label={`${number ? `Comment ${number}` : "Comment"}${STATE_WORD[state] ? `, ${STATE_WORD[state].toLowerCase()}` : ""}`}
      data-state={state}
    >
      {(number || text(node.kicker) || STATE_WORD[state]) && (
        <div className="ui-thread__head">
          {number && <span className="mark-badge">{number}</span>}
          {STATE_WORD[state] && <span className="ui-thread__state">{STATE_WORD[state]}</span>}
          {text(node.kicker) && <span className="ui-thread__kicker">{text(node.kicker)}</span>}
        </div>
      )}
      {items.map((item, i) => (
        <div key={i} className={cx("ui-thread__item", item.who === "agent" ? "is-agent" : "is-owner")}>
          <div className="ui-thread__who">
            <span>{WHO[item.who === "agent" ? "agent" : "owner"]}</span>
            {typeof item.time === "number" && <Age ms={item.time} className="ui-thread__time" />}
          </div>
          <p className="ui-thread__text">{text(item.text)}</p>
        </div>
      ))}
    </div>
  );
}
