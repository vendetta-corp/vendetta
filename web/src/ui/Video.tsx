// Videos in chats: a tile with its poster, length, and play glyph that plays in place.
import { AlertTriangle, Download, Maximize2, Play, Volume2, VolumeX, VideoOff } from "lucide-react";
import { useEffect, useLayoutEffect, useReducer, useRef, useState } from "react";
import { NO_LONGER_KEPT, duration, isGone } from "../kit/media";
import type { Blob } from "../kit/models";
import { type StreamSources, Stream, poster, posterHeld, saveMedia } from "../model/media";
import { store } from "../model/store";
import { claimSound } from "./Media";
import { Spinner, cx } from "./common";

/** Where every player and poster reads from. */
export const mediaSources: StreamSources = { grants: store.media };

/** Re-renders on the element's own events, which say where it is and whether it plays. */
function useElement(stream: Stream | undefined) {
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
export function VideoTile({ blob, inline, onOpen }: { blob: Blob; inline: boolean; onOpen?: (id: string) => void }) {
  const picture = usePoster(blob);
  const [stream, setStream] = useState<Stream>();
  useElement(stream);
  useEffect(() => () => stream?.stop(), [stream]);
  const gone = isGone(blob) || stream?.gone || store.media.held(blob.id)?.kind === "gone";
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
    if (!inline && onOpen) {
      onOpen(blob.id);
      return;
    }
    const made = new Stream(blob, mediaSources, "video");
    made.element.addEventListener("play", () => !made.element.muted && claimSound(made.element));
    made.element.addEventListener("volumechange", () => !made.element.muted && !made.element.paused && claimSound(made.element));
    setStream(made);
    void made.start(true);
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
          {inline && (onOpen || stream) && (
            <button
              type="button"
              className="video-tile__button video-tile__button--expand"
              aria-label="Full screen"
              title="Full screen"
              onClick={() => {
                if (onOpen) onOpen(blob.id);
                else (stream?.element as HTMLVideoElement | undefined)?.requestFullscreen?.().catch(() => {});
              }}
            >
              <Maximize2 size={16} />
            </button>
          )}
        </>
      )}
    </div>
  );
}
