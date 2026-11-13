// Videos in chats: a tile with its poster, length, and play glyph that plays in place.
import { AlertTriangle, Download, Maximize2, Play, Volume2, VolumeX, VideoOff } from "lucide-react";
import { useEffect, useLayoutEffect, useReducer, useRef, useState } from "react";
import { NO_LONGER_KEPT, duration, isGone } from "../kit/media";
import type { Blob } from "../kit/models";
import { type StreamSources, Stream, poster, posterHeld, saveMedia } from "../model/media";
import { store } from "../model/store";
import { keptMedia } from "../model/kept";
import { useLent } from "../model/viewer";
import { claimSound } from "./Media";
import { Spinner, cx } from "./common";
import { CaptionMenu, VideoCaptions } from "./Captions";
import "./ViewerCaptions";

/** Where every player, poster, and frame reads from: a kept copy first, else a stream, kept once played. */
export const mediaSources: StreamSources = {
  grants: store.media,
  kept: (blob) => keptMedia.url(blob),
  played: (blob, url) => void keptMedia.keep(blob, url, () => freshUrl(blob.id)),
  starving: (blob, waiting) => keptMedia.hold(blob.id, waiting),
  spoiled: (blob) => void keptMedia.drop(blob.id),
  opened: (blob) => keptMedia.opened(blob.id),
  closed: (blob) => keptMedia.closed(blob.id),
};

/** A new URL for a download that failed a try. */
async function freshUrl(id: string): Promise<string | undefined> {
  const grant = await store.media.grant(id, true);
  return grant.kind === "url" ? grant.url : undefined;
}

/** A video's player, which stops every other sound when it plays with sound. */
export function videoStream(blob: Blob): Stream {
  const made = new Stream(blob, mediaSources, "video");
  const claim = () => !made.element.muted && !made.element.paused && claimSound(made.element);
  made.element.addEventListener("play", claim);
  made.element.addEventListener("volumechange", claim);
  return made;
}

/** Re-renders on the element's own events, which say where it is and whether it plays. */
export function useElement(stream: Stream | undefined) {
  const [, tick] = useReducer((n: number) => n + 1, 0);
  useEffect(() => {
    if (!stream) return;
    const events = ["timeupdate", "play", "pause", "playing", "waiting", "volumechange", "loadedmetadata", "ended", "seeked"];
    events.forEach((e) => stream.element.addEventListener(e, tick));
    const unsubscribe = stream.subscribe(tick);
    return () => {
      events.forEach((e) => stream.element.removeEventListener(e, tick));
      unsubscribe();
    };
  }, [stream]);
}

/** Holds a stream's element in place while this is mounted. */
export function Surface({ stream, className }: { stream: Stream; className?: string }) {
  const host = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    const el = host.current;
    if (!el) return;
    el.append(stream.element);
    return () => {
      if (stream.element.parentElement === el) stream.element.remove();
    };
  }, [stream]);
  return <div ref={host} className={cx("video-surface", className)} />;
}

/** A video's poster: its first frame, made once per page, asked for when it shows. */
function usePoster(blob: Blob): string | undefined {
  const [picture, setPicture] = useState(() => posterHeld(blob.id));
  const online = store.isOnline;
  useEffect(() => {
    if (picture || isGone(blob)) return;
    let alive = true;
    void poster(blob, mediaSources).then((made) => alive && made && setPicture(made));
    return () => {
      alive = false;
    };
  }, [blob, picture, online]);
  return picture;
}

/**
 * A video in a message: the poster, its length, and a play glyph. Alone in
 * its message (`inline`) it plays in place, muted or not, with a progress line;
 * otherwise `onOpen` opens it.
 */
export function VideoTile({ blob, inline, onOpen }: { blob: Blob; inline: boolean; onOpen?: (id: string, from?: { time: number; play: boolean; stream?: Stream }) => void }) {
  const picture = usePoster(blob);
  const [own, setStream] = useState<Stream>();
  // Full screen, its player is the viewer's until it closes: the poster shows here meanwhile.
  const lent = useLent(own);
  const stream = lent ? undefined : own;
  useElement(stream);
  useEffect(
    () => () => {
      own?.release();
    },
    [own],
  );
  const gone = isGone(blob) || own?.gone || store.media.held(blob.id)?.kind === "gone";
  const element = stream?.element;
  const playing = !!element && !element.paused && !element.ended;
  const phase = stream?.state.phase;
  const length = blob.durationMs ?? (element && Number.isFinite(element.duration) ? element.duration * 1000 : 0);
  const at = element ? element.currentTime * 1000 : 0;

  const tap = () => {
    if (gone) return;
    if (stream) {
      if (stream.state.phase === "failed") stream.retry();
      else if (element!.paused || element!.ended) element!.play().catch(() => {});
      else element!.pause();
      return;
    }
    if ((!inline || lent) && onOpen) {
      onOpen(blob.id, lent && own ? { time: own.element.currentTime, play: !own.element.paused, stream: own } : undefined);
      return;
    }
    const made = videoStream(blob);
    made.hold();
    setStream(made);
    void made.start(true);
  };
  /** Full screen as it is: same player, time, and sound. */
  const expand = () => {
    if (!onOpen) return;
    onOpen(blob.id, own ? { time: own.element.currentTime, play: !own.element.paused && !own.element.ended, stream: own } : { time: 0, play: false });
  };

  const label = `Video, ${duration(length)}`;
  return (
    <div className={cx("tile", "video-tile", gone && "is-gone", playing && "is-playing")} data-blob={blob.id}>
      <button type="button" className="video-tile__surface" onClick={tap} aria-label={label} title={gone ? NO_LONGER_KEPT : inline ? "Play here" : "Open the video"} disabled={gone}>
        {stream && phase !== "gone" && phase !== "unplayable" ? <Surface stream={stream} /> : picture && !gone ? <img src={picture} alt="" draggable={false} /> : null}
      </button>
      {gone ? (
        <span className="video-tile__note">
          <VideoOff size={16} aria-hidden /> {NO_LONGER_KEPT}
        </span>
      ) : phase === "unplayable" || phase === "failed" ? (
        <span className="video-tile__note">
          <AlertTriangle size={16} aria-hidden /> {stream!.state.message}
          {phase === "unplayable" && (
            <button type="button" className="btn btn--secondary btn--sm" onClick={() => void saveMedia(blob, mediaSources)}>
              <Download size={14} aria-hidden /> Save
            </button>
          )}
        </span>
      ) : (
        <>
          {!playing && (phase === "loading" ? <Spinner size={24} className="video-tile__glyph" /> : <span className="video-tile__glyph" aria-hidden><Play size={20} /></span>)}
          <span className="video-tile__pill num" aria-hidden>
            {duration(stream ? Math.max(0, length - at) : length)}
          </span>
          {stream && element && (
            <>
              <button type="button" className="video-tile__button video-tile__button--mute" onClick={() => (element.muted = !element.muted)} aria-label={element.muted ? "Unmute" : "Mute"} title={element.muted ? "Unmute" : "Mute"}>
                {element.muted ? <VolumeX size={16} /> : <Volume2 size={16} />}
              </button>
              <span className="video-tile__progress" aria-hidden style={{ transform: `scaleX(${length ? Math.min(1, at / length) : 0})` }} />
            </>
          )}
          {/* Captions from the track the owner turned on, and the CC menu: off until chosen. */}
          {element && <VideoCaptions video={blob} element={element} compact lift={44} />}
          {inline && <CaptionMenu video={blob} className="video-tile__button video-tile__button--cc" />}
          {inline && onOpen && (
            <button type="button" className="video-tile__button video-tile__button--expand" aria-label="Full screen" title="Full screen" onClick={expand}>
              <Maximize2 size={16} />
            </button>
          )}
        </>
      )}
    </div>
  );
}

/** A video's poster as a small button, with its length: the inspector's and the board's. */
export function VideoThumb({ blob, onOpen, className = "thumb" }: { blob: Blob; onOpen: () => void; className?: string }) {
  const picture = usePoster(blob);
  const gone = isGone(blob);
  return (
    <button type="button" className={cx(className, "video-thumb")} onClick={onOpen} aria-label={gone ? `Video, ${NO_LONGER_KEPT}` : `Video, ${duration(blob.durationMs ?? 0)}`}>
      {picture && !gone ? <img src={picture} alt="" draggable={false} /> : gone ? <VideoOff size={14} aria-hidden /> : <Spinner size={14} />}
      {!gone && (
        <span className="video-thumb__glyph" aria-hidden>
          <Play size={10} />
        </span>
      )}
    </button>
  );
}
