// Suggesting changes to a video's narration and on-screen text, cue by cue:
// the track switch, the cue list, and the edit sheet with the length hint.
import { Captions as CaptionsIcon, Ellipsis, MessageSquareText, Minus, Pencil, Plus, ScanLine } from "lucide-react";
import { useEffect, useMemo, useRef, useState } from "react";
import { type CueEditKind, type CueEditing, type DraftMark, cueMarksProblem, cueTable, editHint, editText, editTitle, editedMark, hintText, markOnCue, markTime, withCue } from "../kit/cues";
import { type Blob, markLine } from "../kit/models";
import { type Cue, showing, trackTitle, tracks } from "../kit/vtt";
import type * as Wire from "../kit/wire";
import { store } from "../model/store";
import { useSubtitles } from "../model/subtitles";
import { CaptionMenu, VideoCaptions, useVideoClock } from "./Captions";
import { Button, Dialog, Menu, Segmented, Spinner, cx, useMenu } from "./common";

type Video = Wire.BlobRef;

/** A message's video as the wire names it. */
export function wireVideo(blob: Blob): Video {
  return { id: blob.id, mime: blob.mime, size: blob.size, width: blob.width, height: blob.height, file_name: blob.fileName, duration_ms: blob.durationMs, subtitles: blob.subtitles };
}

/**
 * A video's tracks and their cues: pick a track, tap a cue to go to it, and
 * change, remove, follow, or note each. `marks` are the draft's, all media's;
 * `onChange` gets them back, numbered over `blobs`.
 */
export function CuePanel({
  video,
  blobs,
  marks,
  onChange,
  ms,
  playing,
  onSeek,
}: {
  video: Video;
  blobs: string[];
  marks: DraftMark[];
  onChange: (marks: DraftMark[]) => void;
  ms: number;
  playing: boolean;
  onSeek: (ms: number) => void;
}) {
  const subtitles = useSubtitles(store.subtitles);
  const list = tracks(video);
  const [chosen, setChosen] = useState<string | undefined>(undefined);
  const track = list.find((t) => t.id === chosen) ?? list[0];
  const [editing, setEditing] = useState<CueEditing | undefined>(undefined);
  const scroller = useRef<HTMLDivElement>(null);
  // The video's tracks, each loaded once.
  useEffect(() => {
    for (const t of list) void subtitles.load(t);
  }, [subtitles, list.map((t) => t.id).join(" ")]);
  const cues = track ? subtitles.cues[track.id] : undefined;
  const now = useMemo(() => (playing && cues ? showing(cues, ms).map((cue) => cue.number) : []), [playing, cues, ms]);
  const first = now[0];
  useEffect(() => {
    if (first === undefined) return;
    scroller.current?.querySelector(`[data-cue="${first}"]`)?.scrollIntoView({ block: "nearest", behavior: "smooth" });
  }, [first]);
  if (!track) return null;
  const adds = marks.filter((entry) => entry.mark.blob === video.id && entry.mark.track === track.id && entry.mark.cue_edit === "add");
  const edit = (kind: CueEditKind, cue: Cue) =>
    setEditing({ video: video.id, durationMs: video.duration_ms, kind, track, cue, mark: kind === "add" ? undefined : markOnCue(marks, video.id, track.id, cue.number) });
  const addHere = () => setEditing({ video: video.id, durationMs: video.duration_ms, kind: "add", track, atMs: ms });
  const added = (entry: DraftMark) => (
    <button
      key={entry.id}
      type="button"
      className="cue cue--added"
      data-testid={`cue-add-${entry.mark.number}`}
      onClick={() => setEditing({ video: video.id, durationMs: video.duration_ms, kind: "add", track, atMs: entry.mark.at_ms, mark: entry })}
    >
      <span className="cue__badge">{entry.mark.number}</span>
      <span className="cue__body">
        <span className="cue__time num">New cue at {markTime(entry.mark.at_ms ?? 0)}</span>
        <span className="cue__suggest">{entry.mark.suggest}</span>
        {entry.mark.note ? <span className="cue__note">{entry.mark.note}</span> : null}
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
            {adds.filter((entry) => entry.mark.cue === 0).map(added)}
            {cues.map((cue) => (
              <div key={cue.number}>
                <CueRow cue={cue} mark={markOnCue(marks, video.id, track.id, cue.number)} playing={now.includes(cue.number)} go={() => onSeek(cue.startMs)} edit={(kind) => edit(kind, cue)} addHere={addHere} />
                {adds.filter((entry) => entry.mark.cue === cue.number).map(added)}
              </div>
            ))}
          </>
        )}
      </div>
      {editing && (
        <CueEditSheet
          editing={editing}
          cues={subtitles.cues[editing.track.id] ?? []}
          onDone={(mark) => {
            onChange(withCue(marks, blobs, mark, { editing: editing.mark?.id }).marks);
            setEditing(undefined);
          }}
          onCancel={() => setEditing(undefined)}
        />
      )}
    </section>
  );
}

/** One cue: its number, times, and words, with the suggestion on it, highlighted while it plays. */
function CueRow({ cue, mark, playing, go, edit, addHere }: { cue: Cue; mark?: DraftMark; playing: boolean; go: () => void; edit: (kind: CueEditKind) => void; addHere: () => void }) {
  const menu = useMenu();
  const button = useRef<HTMLButtonElement>(null);
  const suggestion = mark?.mark;
  return (
    <div className={cx("cue", playing && "is-playing", !!mark && "is-marked")} data-cue={cue.number} data-testid={`cue-${cue.number}`}>
      <button type="button" className="cue__go" onClick={go} aria-label={`Go to cue ${cue.number}, ${markTime(cue.startMs)}`}>
        <span className="cue__number num">{cue.number}</span>
        <span className="cue__body">
          <span className="cue__time num">
            {markTime(cue.startMs)}–{markTime(cue.endMs)}
          </span>
          {suggestion?.cue_edit === "change" ? (
            <>
              <s className="cue__was">{cue.text}</s>
              <span className="cue__suggest">{suggestion.suggest}</span>
            </>
          ) : suggestion?.cue_edit === "remove" ? (
            <>
              <s className="cue__text is-removed">{cue.text}</s>
              <span className="cue__flag">Remove</span>
            </>
          ) : (
            <span className="cue__text">{cue.text}</span>
          )}
          {suggestion?.note ? (
            <span className="cue__note">
              <MessageSquareText size={12} aria-hidden /> {suggestion.note}
            </span>
          ) : mark?.spoken ? (
            <span className="cue__note">Spoken note</span>
          ) : null}
        </span>
      </button>
      <button ref={button} type="button" className={cx("cue__menu", !!mark && "is-on")} aria-label={`Suggest a change to cue ${cue.number}`} aria-haspopup="menu" aria-expanded={menu.open} onClick={menu.fromButton}>
        {mark ? <Pencil size={16} aria-hidden /> : <Ellipsis size={16} aria-hidden />}
      </button>
      {menu.at && (
        <Menu
          at={menu.at}
          onClose={menu.close}
          within={button.current?.closest("dialog")}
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
 * a change, with a rough new length, and a typed note.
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
          <textarea className="cue-sheet__text" rows={Math.min(8, Math.max(2, text.split("\n").length))} value={text} placeholder="The words it should say" onChange={(e) => setText(e.target.value)} autoFocus data-testid="cue-text" />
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

/** Each video's suggestions until sent, kept while this page is open. */
const drafts = new Map<string, DraftMark[]>();

/**
 * A video's tracks on their own: the video with captions, and its cues to
 * suggest changes to, until the marks editor takes them in.
 */
export function SubtitlesEditor({ video, onClose }: { video: Video; onClose: () => void }) {
  const subtitles = useSubtitles(store.subtitles);
  const [element, setElement] = useState<HTMLVideoElement | null>(null);
  const ms = useVideoClock(element);
  const [playing, setPlaying] = useState(false);
  const [url, setUrl] = useState<string | undefined>(undefined);
  const [gone, setGone] = useState(false);
  const [marks, setMarks] = useState<DraftMark[]>(() => drafts.get(video.id) ?? []);
  useEffect(() => {
    let alive = true;
    void store.media.grant(video.id).then((grant) => {
      if (!alive) return;
      if (grant.kind === "url") setUrl(grant.url);
      else setGone(true);
    });
    return () => {
      alive = false;
    };
  }, [video.id]);
  const change = (next: DraftMark[]) => {
    setMarks(next);
    if (next.length) drafts.set(video.id, next);
    else drafts.delete(video.id);
  };
  const seek = (to: number) => {
    if (element) element.currentTime = to / 1000;
  };
  const problem = marks.length ? cueMarksProblem(marks.map((entry) => entry.mark), [video], cueTable([video], subtitles.cues), marks.filter((entry) => entry.spoken).map((entry) => entry.mark.number)) : undefined;
  const ratio = video.width && video.height ? video.width / video.height : 16 / 9;
  return (
    <Dialog title={video.file_name ?? "Video"} onClose={onClose} wide className="subs-editor" actions={<CaptionMenu video={video} />}>
      <div className="subs-editor__stage" style={{ aspectRatio: String(ratio) }}>
        {url ? (
          <video ref={setElement} src={url} controls playsInline preload="metadata" onPlay={() => setPlaying(true)} onPause={() => setPlaying(false)} onEnded={() => setPlaying(false)} data-testid="subs-video" />
        ) : gone ? (
          <span className="muted">This video is no longer kept</span>
        ) : (
          <Spinner label="Loading video" />
        )}
        <VideoCaptions video={video} element={element} lift={48} />
      </div>
      <CuePanel video={video} blobs={[video.id]} marks={marks} onChange={change} ms={ms} playing={playing} onSeek={seek} />
      <p className={cx("subs-editor__status", problem && "is-error")} role="status" data-testid="subs-status">
        {problem && marks.length ? problem : marks.length ? `${marks.length} ${marks.length === 1 ? "suggestion" : "suggestions"}` : "Suggest a change from a cue's menu."}
      </p>
    </Dialog>
  );
}

/** Under a video with tracks: what they are, and a way in to captions and cue suggestions. */
export function VideoSubtitles({ blob }: { blob: Blob }) {
  const [open, setOpen] = useState(false);
  const video = useMemo(() => wireVideo(blob), [blob]);
  const list = tracks(video);
  if (!list.length) return null;
  const count = drafts.get(video.id)?.length ?? 0;
  return (
    <div className="video-subs" role="group" aria-label={`Subtitles of ${blob.fileName ?? "the video"}`}>
      <CaptionsIcon size={16} aria-hidden />
      <span className="video-subs__tracks">{list.map(trackTitle).join(", ")}</span>
      <Button size="sm" variant="ghost" onClick={() => setOpen(true)}>
        {count ? `Suggestions (${count})` : "Suggest changes"}
      </Button>
      {open && <SubtitlesEditor video={video} onClose={() => setOpen(false)} />}
    </div>
  );
}

/** The owner's marks under their message, as plain lines; a cue mark's current words once its track loads. */
export function MarkLines({ marks, marked, spoken }: { marks: Wire.Mark[]; marked: Wire.BlobRef[]; spoken?: Wire.Spoken[] }) {
  const subtitles = useSubtitles(store.subtitles);
  const named = marks.flatMap((mark) => (mark.track && mark.cue_edit !== "add" ? [mark.track] : []));
  useEffect(() => {
    for (const id of new Set(named)) {
      const kept = marked.some((blob) => blob.subtitles?.some((track) => track.id === id && track.cues > 0));
      if (kept) void subtitles.load({ id });
    }
  }, [subtitles, named.join(" "), marked]);
  return (
    <ol className="marks-list">
      {marks.map((mark) => (
        <li key={mark.number} data-testid={mark.track ? `cue-mark-${mark.number}` : undefined}>
          {markLine(mark, marked, spoken, subtitles.cues)}
        </li>
      ))}
    </ol>
  );
}
