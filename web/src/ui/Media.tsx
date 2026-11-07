// Attachments: image collages and the gallery, voice and audio, and documents.
import { ChevronLeft, ChevronRight, Download, ExternalLink, FileText, ImageOff, Music, Pause, Play, X, ZoomIn, ZoomOut } from "lucide-react";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { isVideo, isVisual } from "../kit/media";
import { type Blob, aspectRatio } from "../kit/models";
import { fnv } from "../kit/support";
import { clock } from "../kit/time";
import { store } from "../model/store";
import { Button, Dialog, Spinner, cx, useBlobUrl } from "./common";
import { VideoTile } from "./Video";

// MARK: Images

function Tile({ blob, onOpen, overlay, inline = false }: { blob: Blob; onOpen: (id: string) => void; overlay?: string; inline?: boolean }) {
  if (isVideo(blob)) return <VideoTile blob={blob} inline={inline} />;
  return <PhotoTile blob={blob} onOpen={onOpen} overlay={overlay} />;
}

function PhotoTile({ blob, onOpen, overlay }: { blob: Blob; onOpen: (id: string) => void; overlay?: string }) {
  const { url, done } = useBlobUrl(blob.id);
  return (
    <button type="button" className="tile" onClick={() => url && onOpen(blob.id)} disabled={!url} aria-label={overlay ? `${overlay} more photos` : "Open photo"}>
      {url ? <img src={url} alt="" loading="lazy" decoding="async" /> : done ? <ImageOff size={18} aria-label="Unavailable" /> : <Spinner />}
      {overlay && <span className="tile__more">{overlay}</span>}
    </button>
  );
}

/** Image indexes per row: two per row up to four, then rows of up to three, fuller rows last. */
export function collageRows(count: number, shown = 9): number[][] {
  const n = Math.min(count, shown);
  if (n <= 4) return Array.from({ length: Math.ceil(n / 2) }, (_, r) => Array.from({ length: Math.min(2, n - r * 2) }, (_, i) => r * 2 + i));
  const rows = Math.ceil(n / 3);
  const result: number[][] = [];
  let next = 0;
  for (let row = 0; row < rows; row++) {
    const size = Math.floor((n - next) / (rows - row));
    result.push(Array.from({ length: size }, (_, i) => next + i));
    next += size;
  }
  return result;
}

/** One photo or video keeps its shape; more share one box, so a long run never takes more room than a few. */
export function ImageGrid({ blobs, gallery }: { blobs: Blob[]; gallery: Blob[] }) {
  const images = blobs.filter(isVisual);
  const [viewing, setViewing] = useState<string | null>(null);
  const open = useCallback((id: string) => setViewing(id), []);
  const list = gallery.some((b) => b.id === viewing) ? gallery : images.filter((b) => !isVideo(b));
  if (!images.length) return null;
  let content;
  if (images.length === 1) {
    const ratio = aspectRatio(images[0]) ?? 4 / 3;
    content = (
      <div className="images images--single" style={{ aspectRatio: String(ratio) }}>
        <Tile blob={images[0]} onOpen={open} inline />
      </div>
    );
  } else if (images.length === 3) {
    content = (
      <div className="images images--three">
        <Tile blob={images[0]} onOpen={open} />
        <div className="images__col">
          <Tile blob={images[1]} onOpen={open} />
          <Tile blob={images[2]} onOpen={open} />
        </div>
      </div>
    );
  } else {
    const hidden = images.length - 9;
    content = (
      <div className={cx("images", images.length <= 4 ? "images--few" : "images--many")}>
        {collageRows(images.length).map((row, r) => (
          <div className="images__row" key={r}>
            {row.map((index) => (
              <Tile key={images[index].id} blob={images[index]} onOpen={open} overlay={index === 8 && hidden > 0 ? `+${hidden + 1}` : undefined} />
            ))}
          </div>
        ))}
      </div>
    );
  }
  return (
    <>
      {content}
      {viewing && <Gallery images={list} start={viewing} onClose={() => setViewing(null)} />}
    </>
  );
}

/** Steps through a chat's images; each fits the screen and zooms where pointed. */
export function Gallery({ images, start, onClose }: { images: Blob[]; start: string; onClose: () => void }) {
  const [current, setCurrent] = useState(start);
  const index = Math.max(0, images.findIndex((b) => b.id === current));
  const blob = images[index];
  const { url, done } = useBlobUrl(blob?.id);
  const [zoom, setZoom] = useState(1);
  const [offset, setOffset] = useState({ x: 0, y: 0 });
  const drag = useRef<{ x: number; y: number; ox: number; oy: number } | null>(null);
  const move = useCallback(
    (step: number) => {
      if (images.length < 2) return;
      setCurrent(images[(index + step + images.length) % images.length].id);
      setZoom(1);
      setOffset({ x: 0, y: 0 });
    },
    [images, index],
  );
  useEffect(() => {
    const key = (event: KeyboardEvent) => {
      if (event.key === "Escape") onClose();
      else if (event.key === "ArrowRight") move(1);
      else if (event.key === "ArrowLeft") move(-1);
      else if (event.key === "+" || event.key === "=") setZoom((z) => Math.min(6, z * 1.5));
      else if (event.key === "-") setZoom((z) => Math.max(1, z / 1.5));
      else if (event.key === "0") {
        setZoom(1);
        setOffset({ x: 0, y: 0 });
      }
    };
    window.addEventListener("keydown", key);
    return () => window.removeEventListener("keydown", key);
  }, [move, onClose]);
  useEffect(() => {
    if (zoom === 1) setOffset({ x: 0, y: 0 });
  }, [zoom]);
  return createPortal(
    <div className="gallery" role="dialog" aria-modal="true" aria-label="Photos">
      <header className="gallery__bar">
        <span className="gallery__count">{images.length > 1 ? `${index + 1} of ${images.length}` : "Photo"}</span>
        <div className="gallery__actions">
          <Button variant="ghost" label="Zoom out" icon={<ZoomOut size={18} />} onClick={() => setZoom((z) => Math.max(1, z / 1.5))} disabled={zoom <= 1} />
          <Button variant="ghost" label="Zoom in" icon={<ZoomIn size={18} />} onClick={() => setZoom((z) => Math.min(6, z * 1.5))} />
          {url && (
            <a className="btn btn--ghost btn--md btn--icon" href={url} download={blob.fileName ?? `photo-${blob.id}`} aria-label="Download" title="Download">
              <Download size={18} />
            </a>
          )}
          <Button variant="ghost" label="Close" icon={<X size={20} />} onClick={onClose} />
        </div>
      </header>
      <div
        className={cx("gallery__stage", zoom > 1 && "is-zoomed")}
        onWheel={(event) => {
          if (!event.ctrlKey && !event.metaKey && zoom === 1) return;
          setZoom((z) => Math.min(6, Math.max(1, z * (event.deltaY < 0 ? 1.15 : 1 / 1.15))));
        }}
        onDoubleClick={(event) => {
          if (zoom > 1) {
            setZoom(1);
            return;
          }
          const rect = event.currentTarget.getBoundingClientRect();
          setZoom(3);
          setOffset({ x: (rect.width / 2 - (event.clientX - rect.left)) * 2, y: (rect.height / 2 - (event.clientY - rect.top)) * 2 });
        }}
        onPointerDown={(event) => {
          if (zoom === 1) return;
          event.currentTarget.setPointerCapture(event.pointerId);
          drag.current = { x: event.clientX, y: event.clientY, ox: offset.x, oy: offset.y };
        }}
        onPointerMove={(event) => {
          const d = drag.current;
          if (d) setOffset({ x: d.ox + event.clientX - d.x, y: d.oy + event.clientY - d.y });
        }}
        onPointerUp={() => (drag.current = null)}
        onClick={(event) => {
          if (event.target === event.currentTarget && zoom === 1) onClose();
        }}
      >
        {url ? (
          <img src={url} alt="" draggable={false} style={{ transform: `translate(${offset.x}px, ${offset.y}px) scale(${zoom})` }} />
        ) : done ? (
          <p className="muted">This photo is no longer available.</p>
        ) : (
          <Spinner size={24} />
        )}
      </div>
      {images.length > 1 && (
        <>
          <Button className="gallery__nav gallery__nav--prev" variant="ghost" label="Previous photo" icon={<ChevronLeft size={28} />} onClick={() => move(-1)} />
          <Button className="gallery__nav gallery__nav--next" variant="ghost" label="Next photo" icon={<ChevronRight size={28} />} onClick={() => move(1)} />
        </>
      )}
    </div>,
    document.body,
  );
}

/** Every image in a chat, newest first; a click opens the gallery there. */
export function ChatPhotos({ images, onClose }: { images: Blob[]; onClose: () => void }) {
  const [viewing, setViewing] = useState<string | null>(null);
  const newest = useMemo(() => images.slice().reverse(), [images]);
  return (
    <Dialog title="Photos" onClose={onClose} wide>
      {images.length ? (
        <div className="photo-grid">
          {newest.map((blob) => (
            <Tile key={blob.id} blob={blob} onOpen={setViewing} />
          ))}
        </div>
      ) : (
        <p className="muted">Images sent in this chat appear here.</p>
      )}
      {viewing && <Gallery images={images} start={viewing} onClose={() => setViewing(null)} />}
    </Dialog>
  );
}

// MARK: Audio

/** The audio file or video playing with sound, if any: one sound plays at a time across the app. */
let fileAudio: HTMLMediaElement | undefined;

/** A video or audio file starts with sound: every other sound stops. */
export function claimSound(element: HTMLMediaElement) {
  if (fileAudio && fileAudio !== element) fileAudio.pause();
  fileAudio = element;
  playback.stop();
  store.speaker.stop();
}

/** One note plays at a time across the app. */
class Playback {
  playing?: string;
  progress = 0;
  private audio?: HTMLAudioElement;
  private listeners = new Set<() => void>();
  subscribe = (listener: () => void) => {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  };
  private changed() {
    this.listeners.forEach((l) => l());
  }
  toggle(id: string, url: string) {
    if (this.playing === id && this.audio) {
      if (this.audio.paused) this.audio.play().catch(() => {});
      else this.audio.pause();
      this.changed();
      return;
    }
    this.stop();
    store.speaker.stop();
    fileAudio?.pause();
    const audio = new Audio(url);
    this.audio = audio;
    this.playing = id;
    audio.ontimeupdate = () => {
      this.progress = audio.duration ? audio.currentTime / audio.duration : 0;
      this.changed();
    };
    audio.onended = () => this.stop();
    audio.onpause = () => this.changed();
    audio.play().catch(() => this.stop());
    this.changed();
  }
  paused(id: string) {
    return this.playing !== id || !this.audio || this.audio.paused;
  }
  stop() {
    this.audio?.pause();
    this.audio = undefined;
    this.playing = undefined;
    this.progress = 0;
    this.changed();
  }
}

export const playback = new Playback();

function usePlayback() {
  const [, setTick] = useState(0);
  useEffect(() => playback.subscribe(() => setTick((t) => t + 1)), []);
  return playback;
}

/** Bars that fill as the note plays; a stable pattern per note rather than its loudness. */
function Waveform({ seed, progress, count = 36 }: { seed: string; progress: number; count?: number }) {
  const heights = useMemo(() => {
    let value = fnv(seed) || 1;
    return Array.from({ length: count }, (_, i) => {
      value = (Math.imul(value, 1103515245) + 12345) >>> 0;
      const noise = (value % 1000) / 1000;
      const envelope = 0.45 + 0.55 * Math.sin((i / count) * Math.PI);
      return Math.max(0.15, noise * envelope);
    });
  }, [seed, count]);
  return (
    <span className="waveform" aria-hidden>
      {heights.map((h, i) => (
        <span key={i} className={cx(i / count < progress && "is-played")} style={{ height: `${Math.round(h * 100)}%` }} />
      ))}
    </span>
  );
}

export function AudioBubble({ blob, owner }: { blob: Blob; owner: boolean }) {
  const { url, done } = useBlobUrl(blob.id);
  const player = usePlayback();
  const [duration, setDuration] = useState<number | undefined>(blob.duration);
  useEffect(() => {
    if (!url || blob.duration) return;
    const probe = new Audio(url);
    probe.onloadedmetadata = () => Number.isFinite(probe.duration) && setDuration(Math.round(probe.duration));
  }, [url, blob.duration]);
  const playing = player.playing === blob.id && !player.paused(blob.id);
  return (
    <div className={cx("audio", owner && "audio--owner")}>
      <button type="button" className="audio__play" disabled={!url} onClick={() => url && player.toggle(blob.id, url)} aria-label={playing ? "Pause" : "Play"}>
        {!url && !done ? <Spinner size={16} /> : playing ? <Pause size={16} /> : <Play size={16} />}
      </button>
      <div className="audio__body">
        <Waveform seed={blob.id} progress={player.playing === blob.id ? player.progress : 0} />
        <span className="audio__time num">{!url && done ? "Unavailable" : duration !== undefined ? clock(duration) : owner ? "Voice message" : "Spoken reply"}</span>
      </div>
    </div>
  );
}

/**
 * An audio file an agent sent: its name and length, and a player on the URL
 * `media` grants, asked for on the first play and again once it fails or
 * nears its end. Never fetched whole.
 */
export function AudioFile({ blob }: { blob: Blob }) {
  const [grant, setGrant] = useState<{ url?: string; expires?: number; loading?: boolean; failed?: boolean; gone?: boolean; unplayable?: boolean }>({});
  // A failing player asks for a new URL once; only playing again earns another.
  const retried = useRef(false);
  const element = useRef<HTMLAudioElement>(null);
  // Where to carry on from, and whether to play, once a new URL loads.
  const resume = useRef<{ at: number; play: boolean } | undefined>(undefined);
  const name = blob.fileName ?? "Audio";
  const gone = blob.size === 0 || grant.gone;
  const load = useCallback(
    async (play: boolean, fresh = false) => {
      const audio = element.current;
      resume.current = { at: audio?.currentTime ?? 0, play: play || (!!audio && !audio.paused) };
      setGrant((was) => ({ ...was, loading: true, failed: false }));
      const granted = await store.mediaUrl(blob.id, fresh);
      if (!granted) setGrant((was) => ({ ...was, loading: false, failed: true }));
      else if ("gone" in granted) setGrant({ gone: true });
      else setGrant({ url: granted.url, expires: granted.expires });
    },
    [blob.id],
  );
  // Asked again five minutes before it expires, keeping the place.
  useEffect(() => {
    if (!grant.expires) return;
    // Never sooner than a minute: a clock ahead of the server's would ask again at once, forever.
    const timer = setTimeout(() => void load(false, true), Math.max(60_000, grant.expires - 5 * 60_000 - Date.now()));
    return () => clearTimeout(timer);
  }, [grant.expires, load]);
  useEffect(
    () => () => {
      if (fileAudio === element.current) fileAudio = undefined;
    },
    [],
  );
  const started = () => {
    if (element.current) claimSound(element.current);
  };
  const failed = () => {
    if (retried.current) {
      setGrant({ unplayable: true });
      return;
    }
    retried.current = true;
    void load(false, true);
  };
  const loaded = () => {
    const audio = element.current;
    const carry = resume.current;
    resume.current = undefined;
    if (!audio || !carry) return;
    if (carry.at) audio.currentTime = carry.at;
    if (carry.play) audio.play().catch(() => {});
  };
  const seconds = blob.durationMs !== undefined ? Math.round(blob.durationMs / 1000) : undefined;
  return (
    <div className="audio-file" role="group" aria-label={`Audio ${name}`}>
      <div className="audio-file__head">
        <Music size={16} aria-hidden />
        <span className="audio-file__name">{name}</span>
        {seconds !== undefined && <span className="audio-file__meta num">{clock(seconds)}</span>}
      </div>
      {gone ? (
        <span className="audio-file__note">No longer kept</span>
      ) : grant.unplayable ? (
        <span className="audio-file__note">This audio cannot be played</span>
      ) : grant.url ? (
        <audio
          ref={element}
          className="audio-file__player"
          controls
          preload="metadata"
          src={grant.url}
          onPlay={started}
          onPlaying={() => (retried.current = false)}
          onLoadedMetadata={loaded}
          onError={failed}
        />
      ) : (
        <button type="button" className="btn btn--ghost btn--sm audio-file__play" onClick={() => void load(true)} disabled={grant.loading}>
          {grant.loading ? <Spinner size={14} /> : <Play size={14} aria-hidden />}
          <span>{grant.failed ? "Try again" : "Play"}</span>
        </button>
      )}
    </div>
  );
}

function size(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / 1024 / 1024).toFixed(1)} MB`;
}

export function DocumentBubble({ blob }: { blob: Blob }) {
  const { url, done } = useBlobUrl(blob.id);
  const name = blob.fileName ?? "Document";
  return (
    <div className="document">
      <FileText size={22} aria-hidden />
      <div className="document__body">
        <span className="document__name">{name}</span>
        <span className="document__meta num">{size(blob.size)}</span>
      </div>
      {url ? (
        <>
          <a className="btn btn--ghost btn--sm btn--icon" href={url} target="_blank" rel="noopener" aria-label={`Open ${name}`} title="Open">
            <ExternalLink size={16} />
          </a>
          <a className="btn btn--ghost btn--sm btn--icon" href={url} download={name} aria-label={`Download ${name}`} title="Download">
            <Download size={16} />
          </a>
        </>
      ) : done ? (
        <span className="muted small">Unavailable</span>
      ) : (
        <Spinner />
      )}
    </div>
  );
}
