// The owner's marks as their reply shows them: each marked photo or frame
// with its highlights and numbers, then the numbered notes. A click opens the
// media there.
import { RotateCw, VideoOff } from "lucide-react";
import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { type DraftMark, fromWireMark, isAudioFile, isVideo, markPictures, markSummary, markTime, numberedDraft } from "../kit/marks";
import type { Blob, Message } from "../kit/models";
import type * as Wire from "../kit/wire";
import { store, useApp } from "../model/store";
import { Spinner, cx } from "./common";
import { drawMarks, sizeOf } from "./markDrawing";
import { cachedPicture, markedPicture } from "./markFrames";
import { AudioBubble, AudioFile } from "./Media";
import { openMedia } from "../model/viewer";

/** A blob as the server lists it, as the app reads it. */
export function blobOf(ref: Wire.BlobRef): Blob {
  return { id: ref.id, mime: ref.mime, size: ref.size, width: ref.width, height: ref.height, fileName: ref.file_name, duration: ref.duration, durationMs: ref.duration_ms, ...(ref.frame_rate ? { frameRate: ref.frame_rate } : {}) };
}

/** Where the viewer opens: a blob, at a time. */
export interface ViewerStart {
  blob: string;
  timeMs?: number;
}

/** What a sent reply hands the viewer: its marks, drawn there and on its filmstrip. */
export interface MarkedContext {
  marks: DraftMark[];
}

/** Opens the viewer on a marked reply's photos and videos, paused at a mark with the marks drawn. */
function openMarkedMedia(message: Message, media: Blob[], start: ViewerStart, marks: DraftMark[]) {
  const items = media.filter((b) => (b.mime.startsWith("image/") || isVideo(b)) && b.size > 0).map((blob) => ({ id: blob.id, blob, topic: message.topic }));
  if (!items.some((i) => i.id === start.blob)) return;
  const context: MarkedContext = { marks };
  openMedia({ items, start: start.blob, ...(start.timeMs !== undefined ? { time: start.timeMs / 1000 } : {}), context });
}

/** A recording: from this browser while its send is pending, else as Muxscope serves it. */
function Clip({ blob }: { blob: Wire.BlobRef }) {
  const local = blob.id.startsWith("local-");
  const [url, setUrl] = useState<string>();
  useEffect(() => {
    if (local) void store.marks.url(blob.id).then(setUrl);
  }, [blob.id, local]);
  return <AudioBubble blob={blobOf(blob)} owner url={local ? (url ?? null) : undefined} />;
}

/** What was said for a mark, or for the reply itself: its clip while Muxscope keeps it, and its words once heard. */
function Said({ spoken, message }: { spoken: Wire.Spoken; message: Message }) {
  return (
    <>
      {spoken.blob && !message.history && <Clip blob={spoken.blob} />}
      {spoken.transcript ? (
        <p className="marked__said">{spoken.transcript}</p>
      ) : message.delivery !== "failed" && message.delivery !== "rejected" ? (
        <p className="marked__pending">Transcribing…</p>
      ) : null}
    </>
  );
}

/** A cue mark as the owner sent it: what it does, on which track and cue, and the suggested words. */
function CueMarkText({ mark, video }: { mark: DraftMark; video?: Wire.BlobRef }) {
  const cue = mark.cue!;
  const track = video?.subtitles?.find((t) => t.id === cue.track);
  const role = track ? { narration: "narration", onscreen: "on-screen text", subtitles: "subtitle" }[track.role] : "subtitle";
  const at = mark.time && "at" in mark.time ? `, at ${markTime(mark.time.at)}` : "";
  const heading =
    cue.edit === "change"
      ? `Change ${role} cue ${cue.cue}`
      : cue.edit === "remove"
        ? `Remove ${role} cue ${cue.cue}`
        : cue.edit === "add"
          ? cue.cue === 0
            ? `New ${role} cue first${at}`
            : `New ${role} cue after ${cue.cue}${at}`
          : `Note on ${role} cue ${cue.cue}`;
  return (
    <>
      <span className="marked__where">
        {heading}
        {track ? ` · ${track.language ? `${track.label} · ${track.language.toUpperCase()}` : track.label}` : ""}
      </span>
      {cue.suggest !== undefined && <span className="marked__words">“{cue.suggest}”</span>}
    </>
  );
}

export function MarkedReply({ message }: { message: Message }) {
  const media = useMemo(() => (message.marked ?? []).map(blobOf), [message.marked]);
  const marks = useMemo(() => (message.marks ?? []).map(fromWireMark), [message.marks]);
  const plan = useMemo(() => markPictures(numberedDraft(marks, media.filter(isAudioFile).map((b) => b.id))), [marks, media]);
  const spoken = (mark?: number) => message.spoken?.find((s) => s.mark === mark);
  const reply = spoken(undefined);
  const open = (start: ViewerStart) => openMarkedMedia(message, media, start, marks);
  return (
    <div className="marked" role="group" aria-label="Marks">
      {reply && (
        <div className="marked__reply" data-testid="marked-spoken-reply">
          <Said spoken={reply} message={message} />
        </div>
      )}
      {plan.map((picture) => {
        const blob = media.find((b) => b.id === picture.blob);
        if (!blob) return null;
        return (
          <MarkedPicture
            key={`${picture.blob}@${picture.timeMs ?? -1}`}
            blob={blob}
            timeMs={picture.timeMs}
            marks={marks.filter((m) => picture.numbers.includes(m.number))}
            times={plan.filter((p) => p.blob === blob.id).flatMap((p) => (p.timeMs !== undefined ? [p.timeMs] : []))}
            onOpen={() => open({ blob: blob.id, timeMs: picture.timeMs })}
          />
        );
      })}
      {/* Media with marks but no picture: a video's segments, or a sound, which plays here. */}
      {media
        .filter((blob) => !plan.some((p) => p.blob === blob.id))
        .map((blob) =>
          isAudioFile(blob) ? (
            <AudioFile key={blob.id} blob={blob} />
          ) : (
            <button key={blob.id} type="button" className="marked__media" disabled={blob.size === 0} onClick={() => open({ blob: blob.id })}>
              {blob.size === 0 ? "Video no longer kept" : `Video ${blob.fileName ?? ""}`.trim()}
            </button>
          ),
        )}
      <ol className="marked__notes">
        {marks.map((mark) => {
          const said = spoken(mark.number);
          return (
            <li key={mark.number} className="marked__note" data-testid={`marked-note-${mark.number}`}>
              <span className="mark-badge" aria-label={`Mark ${mark.number}`}>
                {mark.number}
              </span>
              <div className="marked__body">
                {mark.cue ? (
                  <CueMarkText mark={mark} video={message.marked?.find((b) => b.id === mark.blob)} />
                ) : (
                  mark.time && markSummary(mark) && <span className="marked__where">{markSummary(mark)}</span>
                )}
                {/* A cue suggestion says it all; a note is extra. */}
                {(mark.note || (!said && !mark.cue)) && <p className={cx("marked__text", !mark.note && "is-empty")}>{mark.note || "No note"}</p>}
                {said && <Said spoken={said} message={message} />}
              </div>
            </li>
          );
        })}
      </ol>
    </div>
  );
}

/** What shows until the picture does. */
type Placeholder = "loading" | "gone" | "retry";

const WIDTH = 240;
const MAX_HEIGHT = 300;

/** One marked photo or video frame, with its marks drawn over it. */
export function MarkedPicture({ blob, timeMs, marks, times = [], onOpen }: { blob: Blob; timeMs?: number; marks: DraftMark[]; times?: number[]; onOpen?: () => void }) {
  const online = useApp((s) => s.isOnline);
  const [image, setImage] = useState<CanvasImageSource | undefined>(() => cachedPicture(blob, timeMs));
  const [placeholder, setPlaceholder] = useState<Placeholder>(blob.size === 0 ? "gone" : "loading");
  const [attempt, setAttempt] = useState(0);
  const canvas = useRef<HTMLCanvasElement>(null);
  // Again on Retry, and when the app comes back online.
  useEffect(() => {
    if (image || blob.size === 0 || !online) return;
    let alive = true;
    setPlaceholder("loading");
    void markedPicture(blob, timeMs, times).then((outcome) => {
      if (!alive) return;
      if ("image" in outcome) setImage(outcome.image);
      else setPlaceholder("gone" in outcome ? "gone" : "retry");
    });
    return () => {
      alive = false;
    };
    // `times` is the message's, read in one pass; its identity changes each render.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [blob.id, blob.size, timeMs, online, attempt, image]);
  const size = image ? sizeOf(image) : undefined;
  const measured = size && size.height ? size.width / size.height : blob.width && blob.height ? blob.width / blob.height : 4 / 3;
  const aspect = Number.isFinite(measured) && measured > 0.05 ? Math.min(measured, 20) : 4 / 3;
  const width = Math.min(WIDTH, MAX_HEIGHT * aspect);
  const height = width / aspect;
  useLayoutEffect(() => {
    const el = canvas.current;
    if (!el || !image) return;
    const scale = Math.min(window.devicePixelRatio || 1, 3);
    el.width = Math.round(width * scale);
    el.height = Math.round(height * scale);
    const ctx = el.getContext("2d")!;
    ctx.drawImage(image, 0, 0, el.width, el.height);
    drawMarks(ctx, marks, { x: 0, y: 0, w: el.width, h: el.height });
  }, [image, marks, width, height]);
  const video = isVideo(blob);
  return (
    <div
      className={cx("marked__picture", onOpen && image && "is-button")}
      style={{ width, height }}
      role={image && onOpen ? "button" : "img"}
      tabIndex={image && onOpen ? 0 : undefined}
      aria-label={video ? "Marked frame" : "Marked photo"}
      data-testid={`marked-${blob.id}-${timeMs ?? 0}`}
      onClick={() => image && onOpen?.()}
      onKeyDown={(event) => {
        if (image && onOpen && (event.key === "Enter" || event.key === " ")) {
          event.preventDefault();
          onOpen();
        }
      }}
    >
      {image ? (
        <canvas ref={canvas} />
      ) : placeholder === "gone" ? (
        <span className="marked__placeholder">
          <VideoOff size={14} aria-hidden /> No longer available
        </span>
      ) : placeholder === "retry" ? (
        <button
          type="button"
          className="marked__retry"
          data-testid="marked-retry"
          onClick={(event) => {
            event.stopPropagation();
            setAttempt((a) => a + 1);
          }}
        >
          <RotateCw size={14} aria-hidden /> Couldn't load. Retry
        </button>
      ) : (
        <Spinner />
      )}
      {video && timeMs !== undefined && <span className="marked__time num">{markTime(timeMs)}</span>}
    </div>
  );
}
