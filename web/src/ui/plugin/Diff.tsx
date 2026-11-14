// Plugin page elements for code changes (docs/dev/plugin-ui.md, "Diffs"): a file
// tree, files with sticky headers, hunks drawn unified or side by side, and
// threads under their lines. Nodes with `mark` can be marked by the owner, as
// photos and videos are: drafts stay on this device per page until sent to the
// page's chat as `page_marks`.
import { ChevronDown, ChevronRight, FileText, Folder, MessageSquarePlus, Send, Trash2 } from "lucide-react";
import { createContext, useCallback, useContext, useEffect, useMemo, useRef, useState } from "react";
import {
  type DiffLine,
  type HunkStart,
  type PageMarkDraft,
  type UiMark,
  type UiNode,
  type UiPage,
  PAGE_NOTE_MAX,
  chatOf,
  childrenOf,
  hunkLines,
  keptPageMarks,
  knownOn,
  markOf,
  markRange,
  markWhere,
  marksKey,
  pageMarksOf,
  pageMarksProblem,
  splitRows,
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

interface Marks {
  enabled: boolean;
  drafts: PageMarkDraft[];
  /** The place whose note is being written: a new one, or a draft's (`id`). */
  editing?: Place & { id?: string };
  /** Lines picked by dragging, while the pointer is down. */
  pick: (node: string, line: number, extend: boolean) => void;
  dragTo: (node: string, line: number) => void;
  markNode: (node: string) => void;
  edit: (id: string) => void;
  save: (note: string) => void;
  cancel: () => void;
  remove: (id: string) => void;
  numberOf: (id: string) => number;
}

const NO_MARKS: Marks = { enabled: false, drafts: [], pick: () => {}, dragTo: () => {}, markNode: () => {}, edit: () => {}, save: () => {}, cancel: () => {}, remove: () => {}, numberOf: () => 0 };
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
    };
  }, [enabled, page, kept.marks, editing]);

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

// MARK: File tree

const STATUS: Record<string, { letter: string; tone: string; word: string }> = {
  added: { letter: "A", tone: "is-add", word: "added" },
  deleted: { letter: "D", tone: "is-del", word: "deleted" },
  renamed: { letter: "R", tone: "is-moved", word: "renamed" },
  binary: { letter: "B", tone: "is-other", word: "binary" },
  modified: { letter: "M", tone: "is-other", word: "modified" },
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

export function FileTreeNode({ node }: { node: UiNode }) {
  const host = useHost();
  const opened = useContext(OpenFiles);
  const rows = useMemo(() => treeRows(treeFiles(node.entries)), [node.entries]);
  const go = (key: string) => {
    const file = host.page.nodes[key];
    if (file?.kind === "diff_file") opened.set(key, true);
    // After it opens, so the scroll lands where it draws.
    requestAnimationFrame(() => {
      const el = document.getElementById(domId(key));
      el?.scrollIntoView({ block: "start", behavior: "smooth" });
      el?.querySelector<HTMLElement>(".ui-file__toggle")?.focus({ preventScroll: true });
    });
  };
  return (
    <nav className="ui-tree" aria-label={text(node.label) || "Files"}>
      <ul>
        {rows.map((row) =>
          row.kind === "folder" ? (
            <li key={row.key} className="ui-tree__folder" style={{ paddingLeft: `${row.depth * 16}px` }}>
              <Folder size={14} aria-hidden />
              <span className="ui-tree__name">{row.name}</span>
            </li>
          ) : (
            <li key={row.key} style={{ paddingLeft: `${row.depth * 16}px` }}>
              <button type="button" className="ui-tree__file" onClick={() => row.file.node && go(row.file.node)} disabled={!row.file.node} title={row.file.path}>
                <span className={cx("ui-status", statusOf(row.file.status).tone)} aria-label={statusOf(row.file.status).word}>
                  {statusOf(row.file.status).letter}
                </span>
                <span className="ui-tree__name">{row.name}</span>
                <Stats add={row.file.add} del={row.file.del} />
              </button>
            </li>
          ),
        )}
      </ul>
    </nav>
  );
}

// MARK: Files

const REASON: Record<string, string> = { lockfile: "Lockfile", generated: "Generated", large: "Large", binary: "Binary" };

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
  // Threads under their lines, by hunk and line; the rest under the file's header.
  const placed = new Map<string, Map<number, string[]>>();
  const loose: string[] = [];
  for (const key of threads) {
    const anchor = host.page.nodes[key].anchor as { node?: unknown; line?: unknown } | undefined;
    const target = text(anchor?.node);
    if (hunks.includes(target) && typeof anchor?.line === "number") {
      const lines = placed.get(target) ?? new Map<number, string[]>();
      lines.set(anchor.line, [...(lines.get(anchor.line) ?? []), key]);
      placed.set(target, lines);
    } else loose.push(key);
  }
  const fileDrafts = marks.drafts.filter((d) => d.node === k);
  const composing = marks.editing && marks.editing.node === k && mark;
  // A headerless hunk continues the one before it: its numbers go on from there.
  let from: HunkStart | undefined;
  return (
    <section className={cx("ui-file", !open && "is-collapsed")} id={domId(k)} data-node={k} aria-label={path}>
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
            const read = hunkLines(hunk, from);
            from = read.next;
            return <Hunk key={key} k={key} node={hunk} lines={read.lines} continued={continued} threads={placed.get(key)} />;
          })}
          {!hunks.length && <p className="ui-file__none">{node.status === "binary" ? "Binary file: no lines to show." : "No lines to show here."}</p>}
          {on && (
            <div className="ui-file__more">
              <Button size="sm" variant="secondary" icon={<FileText size={14} />} onClick={() => host.open(k)}>
                Open the whole file
              </Button>
            </div>
          )}
        </div>
      )}
    </section>
  );
}

// MARK: Hunks

interface LineState {
  selected: boolean;
  /** The draft whose first line this is, numbered. */
  pin?: { id: string; number: number };
  marked: boolean;
}

function Hunk({ k, node, lines, continued, threads }: { k: string; node: UiNode; lines: DiffLine[]; continued: boolean; threads?: Map<number, string[]> }) {
  const host = useHost();
  const marks = useMarks();
  const mark = markOf(node);
  const markable = marks.enabled && !!mark;
  const editing = marks.editing?.node === k && marks.editing.line !== undefined ? marks.editing : undefined;
  const drafts = marks.drafts.filter((d) => d.node === k && d.line !== undefined);
  const lastOf = (p: { line?: number; endLine?: number }) => p.endLine ?? p.line!;
  const stateOf = (index: number): LineState => {
    const inside = (p: { line?: number; endLine?: number }) => p.line !== undefined && index >= p.line && index <= lastOf(p);
    const first = drafts.find((d) => d.line === index);
    return { selected: !!editing && inside(editing), marked: drafts.some(inside), ...(first ? { pin: { id: first.id, number: marks.numberOf(first.id) } } : {}) };
  };
  // What goes under a line: its threads, then the note being written when the selection ends there.
  const after = (index: number) => {
    const here = threads?.get(index) ?? [];
    const composing = editing && mark && lastOf(editing) === index;
    if (!here.length && !composing) return null;
    return (
      <div className="ui-hunk__after">
        {here.map((key) => (
          <ThreadNode key={key} node={host.page.nodes[key]} />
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
    if (!markable) return <span className="ui-line__nums">{numbers}</span>;
    const label = mark!.labels[line.index] ?? `line ${line.index + 1}`;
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
          if (state.pin && !e.shiftKey) return marks.edit(state.pin.id);
          marks.pick(k, line.index, e.shiftKey);
        }}
        onPointerEnter={(e) => e.buttons === 1 && marks.dragTo(k, line.index)}
        onKeyDown={(e) => {
          if (e.key !== "Enter" && e.key !== " ") return;
          e.preventDefault();
          if (state.pin && !e.shiftKey) return marks.edit(state.pin.id);
          marks.pick(k, line.index, e.shiftKey);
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
  const header = text(node.header);
  return (
    <div className={cx("ui-hunk", host.split ? "is-split" : "is-unified", continued && "is-continued")} role="group" aria-label={header || "Lines, continued"} data-node={k} id={domId(k)}>
      {header && <div className="ui-hunk__head num">{header}</div>}
      {host.split
        ? splitRows(lines).map((row, i) => {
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
          })
        : lines.map((line) => {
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
          })}
    </div>
  );
}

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
