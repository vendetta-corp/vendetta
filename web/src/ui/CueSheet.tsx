// Suggesting changes to a video's narration and on-screen text, cue by cue,
// inside the marks editor: the track switch, the cue list with a frame at each
// cue's start, and the edit sheet with the length hint.
import { Ellipsis, MessageSquareText, Mic, Minus, Pencil, Plus, ScanLine } from "lucide-react";
import { useEffect, useMemo, useRef, useState, useSyncExternalStore } from "react";
import { type CueEditKind, type CueEditing, type DraftMark as CueDraftMark, editHint, editText, editTitle, editedMark, hintText, markTime } from "../kit/cues";
import { type DraftMark, cueMark, fromWireMark, setCue, wireMark } from "../kit/marks";
import type { Blob } from "../kit/models";
import { type Cue, showing, trackTitle, tracks } from "../kit/vtt";
import type * as Wire from "../kit/wire";
import { store } from "../model/store";
import { useSubtitles } from "../model/subtitles";
import { Button, Dialog, Menu, Segmented, Spinner, cx, useMenu } from "./common";
import { useMarkEditor } from "./MarkEditor";
import { grabFrames, videoSource } from "./markFrames";

/** A message's video as the wire names it. */
export function wireVideo(blob: Blob): Wire.BlobRef {
  return { id: blob.id, mime: blob.mime, size: blob.size, width: blob.width, height: blob.height, file_name: blob.fileName, duration_ms: blob.durationMs, subtitles: blob.subtitles };
}

/** The editor's mark as the cue kit takes it. */
function asCueDraft(mark: DraftMark): CueDraftMark {
  return { id: mark.id, seq: mark.seq, mark: wireMark(mark), spoken: !!mark.voice };
}

/** A cue mark the kit made, as the editor holds marks. */
function asEditorMark(mark: Wire.Mark): Omit<DraftMark, "id" | "number" | "seq"> {
  const { id: _id, number: _number, seq: _seq, ...rest } = fromWireMark(mark);
  return rest;
}

// MARK: Shown or not

/** Whether the cue list shows in the editor: on until the owner hides it, for this page. */
let cuesShown = true;
const shownListeners = new Set<() => void>();
function setCuesShown(shown: boolean) {
  cuesShown = shown;
  shownListeners.forEach((l) => l());
}
function useCuesShown(): boolean {
  return useSyncExternalStore(
    (l) => (shownListeners.add(l), () => void shownListeners.delete(l)),
    () => cuesShown,
  );
}

/** Among the editor's tools for a video with tracks: shows or hides its cues. */
export function CueToggle() {
  const editor = useMarkEditor();
  const shown = useCuesShown();
  if (!editor || !tracks(editor.item.blob).length) return null;
  return (
    <button type="button" className={cx("btn btn--sm", shown ? "btn--secondary is-on" : "btn--ghost")} aria-pressed={shown} onClick={() => setCuesShown(!shown)} data-testid="marks-cues-toggle">
      Cues
    </button>
  );
}

// MARK: Frames at the cues

/** Each track's cue frames, by video and track, made once a page. */
const thumbs = new Map<string, Promise<(string | undefined)[]>>();

/** A small frame at each cue's start, from the kept copy or the granted URL. */
function useCueFrames(video: Blob | undefined, track: string | undefined, cues: Cue[] | undefined): (string | undefined)[] {
  const [frames, setFrames] = useState<(string | undefined)[]>([]);
  useEffect(() => {
    if (!video || !track || !cues?.length) return;
    let alive = true;
    const key = `${video.id} ${track}`;
    let made = thumbs.get(key);
    if (!made) {
      made = (async () => {
        const source = await videoSource(video);
        if (typeof source !== "string") return [];
        const canvases = await grabFrames(
          source,
          cues.map((cue) => cue.startMs),
          120,
        );
        return canvases.map((c) => c?.toDataURL("image/jpeg", 0.7));
      })().catch(() => []);
      thumbs.set(key, made);
    }
    void made.then((list) => alive && setFrames(list));
    return () => {
      alive = false;
    };
  }, [video, track, cues]);
  return frames;
}

// MARK: The panel

/**
 * The shown video's tracks and their cues: pick a track, tap a cue to go to
 * it, and change, remove, follow, or note each. Saved marks are selected, so
 * the editor's note field takes a spoken note for them.
 */
export function CuePanel() {
  const editor = useMarkEditor();
  const shown = useCuesShown();
  const subtitles = useSubtitles(store.subtitles);
  const video = editor?.item.blob;
  const list = useMemo(() => (video ? tracks(video) : []), [video]);
  const [chosen, setChosen] = useState<string | undefined>(undefined);
  const track = list.find((t) => t.id === chosen) ?? list[0];
  const [editing, setEditing] = useState<CueEditing | undefined>(undefined);
  const scroller = useRef<HTMLDivElement>(null);
  // The video's tracks, each loaded once.
  useEffect(() => {
    for (const t of list) void subtitles.load(t);
  }, [subtitles, list]);
  const cues = track ? subtitles.cues[track.id] : undefined;
  const frames = useCueFrames(video, track?.id, cues);
  const playing = !!editor?.playing;
  const ms = editor?.timeMs ?? 0;
  const now = useMemo(() => (playing && cues ? showing(cues, ms).map((cue) => cue.number) : []), [playing, cues, ms]);
  const first = now[0];
  useEffect(() => {
    if (first === undefined) return;
    scroller.current?.querySelector(`[data-cue="${first}"]`)?.scrollIntoView({ block: "nearest", behavior: "smooth" });
  }, [first]);
  if (!editor || !video || !track || !shown) return null;
  const { draft } = editor;
  const adds = draft.marks.filter((m) => m.blob === video.id && m.cue?.track === track.id && m.cue.edit === "add");
  const base = { video: video.id, durationMs: video.durationMs, track };
  const edit = (kind: CueEditKind, cue: Cue) => {
    editor.stop();
    const existing = kind === "add" ? undefined : cueMark(draft, video.id, track.id, cue.number);
    setEditing({ ...base, kind, cue, mark: existing && asCueDraft(existing) });
  };
  const addHere = () => {
    editor.stop();
    setEditing({ ...base, kind: "add", atMs: editor.timeMs });
  };
  const added = (mark: DraftMark) => (
    <button
      key={mark.id}
      type="button"
      className={cx("cue cue--added", editor.selected === mark.id && "is-selected")}
      data-testid={`cue-add-${mark.number}`}
      onClick={() => setEditing({ ...base, kind: "add", atMs: mark.time && "at" in mark.time ? mark.time.at : undefined, mark: asCueDraft(mark) })}
    >
      <span className="cue__badge">{mark.number}</span>
      <span className="cue__body">
        <span className="cue__time num">New cue at {markTime(mark.time && "at" in mark.time ? mark.time.at : 0)}</span>
        <span className="cue__suggest">{mark.cue?.suggest}</span>
        <CueNote mark={mark} />
      </span>
    </button>
  );
  return (
    <section className="cue-panel" aria-label="Cues">
      {list.length > 1 ? (
        <Segmented size="sm" label="Track" value={track.id} options={list.map((t) => ({ value: t.id, label: trackTitle(t) }))} onChange={setChosen} />
      ) : (
        <span className="cue-panel__track">{trackTitle(track)}</span>
      )}
      <div className="cue-panel__list" ref={scroller}>
        {!cues ? (
          <div className="cue-panel__loading">
            <Spinner label="Loading cues" />
          </div>
        ) : (
          <>
            {adds.filter((m) => m.cue?.cue === 0).map(added)}
            {cues.map((cue, index) => {
              const mark = cueMark(draft, video.id, track.id, cue.number);
              return (
                <div key={cue.number}>
                  <CueRow
                    cue={cue}
                    mark={mark}
                    frame={frames[index]}
                    playing={now.includes(cue.number)}
                    selected={!!mark && mark.id === editor.selected}
                    go={() => editor.onFrame(() => editor.seek(cue.startMs / 1000))}
                    edit={(kind) => edit(kind, cue)}
                    addHere={addHere}
                  />
                  {adds.filter((m) => m.cue?.cue === cue.number).map(added)}
                </div>
              );
            })}
          </>
        )}
      </div>
      {editing && (
        <CueEditSheet
          editing={editing}
          cues={subtitles.cues[editing.track.id] ?? []}
          onDone={(mark) => {
            const [next, kept] = setCue(editor.draft, mark && asEditorMark(mark), editing.mark?.id);
            editor.update(next);
            editor.select(kept?.id);
            setEditing(undefined);
          }}
          onCancel={() => setEditing(undefined)}
        />
      )}
    </section>
  );
}

function CueNote({ mark }: { mark?: DraftMark }) {
  if (mark?.note)
    return (
      <span className="cue__note">
        <MessageSquareText size={12} aria-hidden /> {mark.note}
      </span>
    );
  if (mark?.voice)
    return (
      <span className="cue__note">
        <Mic size={12} aria-hidden /> Spoken note
      </span>
    );
  return null;
}

/** One cue: its number, a frame at its start, its times and words, with the suggestion on it, highlighted while it plays. */
function CueRow({ cue, mark, frame, playing, selected, go, edit, addHere }: { cue: Cue; mark?: DraftMark; frame?: string; playing: boolean; selected: boolean; go: () => void; edit: (kind: CueEditKind) => void; addHere: () => void }) {
  const menu = useMenu();
  const button = useRef<HTMLButtonElement>(null);
  const suggestion = mark?.cue;
  return (
    <div className={cx("cue", playing && "is-playing", !!mark && "is-marked", selected && "is-selected")} data-cue={cue.number} data-testid={`cue-${cue.number}`}>
      <button type="button" className="cue__go" onClick={go} aria-label={`Go to cue ${cue.number}, ${markTime(cue.startMs)}`}>
        <span className="cue__number num">{cue.number}</span>
        <span className="cue__frame">{frame && <img src={frame} alt="" draggable={false} />}</span>
        <span className="cue__body">
          <span className="cue__time num">
            {markTime(cue.startMs)}–{markTime(cue.endMs)}
          </span>
          {suggestion?.edit === "change" ? (
            <>
              <s className="cue__was">{cue.text}</s>
              <span className="cue__suggest">{suggestion.suggest}</span>
            </>
          ) : suggestion?.edit === "remove" ? (
            <>
              <s className="cue__text is-removed">{cue.text}</s>
              <span className="cue__flag">Remove</span>
            </>
          ) : (
            <span className="cue__text">{cue.text}</span>
          )}
          <CueNote mark={mark} />
        </span>
      </button>
      <button ref={button} type="button" className={cx("cue__menu", !!mark && "is-on")} aria-label={`Suggest a change to cue ${cue.number}`} aria-haspopup="menu" aria-expanded={menu.open} onClick={menu.fromButton}>
        {mark ? <Pencil size={16} aria-hidden /> : <Ellipsis size={16} aria-hidden />}
      </button>
      {menu.at && (
        <Menu
          at={menu.at}
          onClose={menu.close}
          within={button.current?.closest("dialog, .viewer, .mark-editor")}
          items={[
            { label: "Change", icon: <Pencil size={14} />, onSelect: () => edit("change") },
            { label: "Remove", icon: <Minus size={14} />, danger: true, onSelect: () => edit("remove") },
            { label: "Add after", icon: <Plus size={14} />, onSelect: () => edit("add") },
            { label: "Add at play head", icon: <ScanLine size={14} />, onSelect: addHere },
            { label: "Note", icon: <MessageSquareText size={14} />, onSelect: () => edit("note") },
          ]}
        />
      )}
    </div>
  );
}

/**
 * Change, remove, add, or note one cue: the suggested words, pre-filled for
 * a change, with a rough new length, and a typed note. A spoken note goes on
 * from the mark's note once saved.
 */
export function CueEditSheet({ editing, cues, onDone, onCancel }: { editing: CueEditing; cues: Cue[]; onDone: (mark: Wire.Mark | undefined) => void; onCancel: () => void }) {
  const [text, setText] = useState(() => editText(editing));
  const [note, setNote] = useState(() => editing.mark?.mark.note ?? "");
  const hint = text ? editHint(editing, text, cues) : undefined;
  const words = editing.kind === "change" || editing.kind === "add";
  const done = () => onDone(editedMark(editing, text, note, cues));
  return (
    <Dialog
      title={editTitle(editing)}
      onClose={onCancel}
      className="cue-sheet"
      closeLabel="Cancel"
      footer={
        <>
          {editing.mark && (
            <Button variant="danger" className="cue-sheet__drop" onClick={() => onDone(undefined)}>
              Remove suggestion
            </Button>
          )}
          <Button onClick={onCancel}>Cancel</Button>
          <Button variant="primary" onClick={done}>
            Done
          </Button>
        </>
      }
    >
      {editing.cue && editing.kind !== "add" && (
        <div className="field">
          <span className="field__label num">
            {trackTitle(editing.track)} · {markTime(editing.cue.startMs)}–{markTime(editing.cue.endMs)}
          </span>
          <p className={cx("cue-sheet__current", editing.kind === "remove" && "is-removed")} data-testid="cue-current">
            {editing.cue.text}
          </p>
        </div>
      )}
      {words && (
        <label className="field">
          <span className="field__label">Suggested</span>
          <textarea className="cue-sheet__text" rows={Math.min(8, Math.max(3, text.split("\n").length))} value={text} placeholder="The words it should say" onChange={(e) => setText(e.target.value)} autoFocus data-testid="cue-text" />
          <span className={cx("field__help num", hint?.long && "is-long")} data-testid="cue-length">
            {hint ? hintText(hint) + (hint.long ? " · longer than the cue" : "") : ""}
          </span>
        </label>
      )}
      <label className="field">
        <span className="field__label">Note</span>
        <textarea className="cue-sheet__note" rows={2} value={note} placeholder={editing.kind === "note" ? "What should change here?" : "Optional"} onChange={(e) => setNote(e.target.value)} autoFocus={!words} data-testid="cue-note" />
      </label>
    </Dialog>
  );
}
