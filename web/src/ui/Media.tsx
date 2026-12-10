// Attachments: photo and video collages, voice and audio, and documents.
import { Download, ExternalLink, FileText, ImageOff, Music, Pause, Play, X } from "lucide-react";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { NO_LONGER_KEPT, isGone, isVideo, isVisual } from "../kit/media";
import { type Blob, type Message, aspectRatio } from "../kit/models";
import { keptMedia } from "../model/kept";
import { type Stream, openDocument, opensInBrowser, saveMedia } from "../model/media";
import { type ViewerItem, openMedia } from "../model/viewer";
import { fnv } from "../kit/support";
import { clock } from "../kit/time";
import { store, useApp } from "../model/store";
import { Dialog, Spinner, cx, useBlobUrl } from "./common";
import { VideoTile, mediaSources } from "./Video";
import { MarkButton } from "./MarkEditor";

// MARK: Images

function Tile({ blob, onOpen, overlay, inline = false }: { blob: Blob; onOpen: Opener; overlay?: string; inline?: boolean }) {
  // The owner's video before Vendetta has it: its first frame from this browser's copy.
  if (isVideo(blob) && blob.id.startsWith("local-")) return <LocalVideoTile blob={blob} />;
  if (isVideo(blob)) return <VideoTile blob={blob} inline={inline} onOpen={onOpen} />;
  return <PhotoTile blob={blob} onOpen={onOpen} overlay={overlay} />;
}

/** Opens the viewer at a blob; a video tile hands over where it is, and its player. */
type Opener = (id: string, from?: { time: number; play: boolean; stream?: Stream }) => void;

function PhotoTile({ blob, onOpen, overlay }: { blob: Blob; onOpen: Opener; overlay?: string }) {
  const { url, done } = useBlobUrl(blob.id);
  return (
    <button type="button" className="tile" onClick={() => url && onOpen(blob.id)} disabled={!url} aria-label={overlay ? `${overlay} more photos` : "Open photo"}>
      {url ? <img src={url} alt="" loading="lazy" decoding="async" /> : done ? <ImageOff size={18} aria-label="Unavailable" /> : <Spinner />}
      {overlay && <span className="tile__more">{overlay}</span>}
    </button>
  );
}

function LocalVideoTile({ blob }: { blob: Blob }) {
  const { url } = useBlobUrl(blob.id);
  return (
    <div className="tile video-tile video-tile--local" data-blob={blob.id} aria-label={`Video ${blob.fileName ?? ""}`.trim()}>
      {url && <video src={`${url}#t=0.1`} preload="metadata" muted playsInline />}
    </div>
  );
}

/** How much of the owner's videos and large files Vendetta holds while they upload, with Stop. */
export function UploadProgress({ message }: { message: Message }) {
  const fraction = useApp((s) => (message.clientId ? s.uploading.get(message.clientId) : undefined));
  if (fraction === undefined || !message.clientId) return null;
  const percent = Math.floor(fraction * 100);
  const clientId = message.clientId;
  return (
    <div className="upload-progress" role="group" aria-label="Upload">
      <div className="upload-progress__bar" role="progressbar" aria-label="Uploading" aria-valuemin={0} aria-valuemax={100} aria-valuenow={percent}>
        <span style={{ transform: `scaleX(${fraction})` }} />
      </div>
      <span className="upload-progress__label num">Uploading {percent}%</span>
      <button type="button" className="icon-button upload-progress__stop" onClick={() => store.stopUpload(clientId)} aria-label="Stop upload" title="Stop upload">
        <X size={14} />
      </button>
    </div>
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

/**
 * One photo or video keeps its shape; more share one box, so a long run never
 * takes more room than a few. A tap opens the viewer on the chat's photos and
 * videos (`gallery`), or on these when the chat's list lacks them.
 */
export function ImageGrid({ blobs, gallery, message }: { blobs: Blob[]; gallery: ViewerItem[]; message?: Message }) {
  const images = useMemo(() => blobs.filter(isVisual), [blobs]);
  const open = useCallback<Opener>(
    (id, from) => {
      const items = gallery.some((i) => i.id === id) ? gallery : images.map((blob) => ({ id: blob.id, blob, message: message?.id, topic: message?.topic }));
      openMedia({ items, start: id, time: from?.time, autoplay: from?.play, stream: from?.stream });
    },
    [gallery, images, message],
  );
  if (!images.length) return null;
  if (images.length === 1) {
    const ratio = aspectRatio(images[0]) ?? (isVideo(images[0]) ? 16 / 9 : 4 / 3);
    return (
      <div className="images images--single" style={{ aspectRatio: String(ratio) }}>
        <Tile blob={images[0]} onOpen={open} inline />
      </div>
    );
  }
  if (images.length === 3) {
    return (
      <div className="images images--three">
        <Tile blob={images[0]} onOpen={open} />
        <div className="images__col">
          <Tile blob={images[1]} onOpen={open} />
          <Tile blob={images[2]} onOpen={open} />
        </div>
      </div>
    );
  }
  const hidden = images.length - 9;
  return (
    <div className={cx("images", images.length <= 4 ? "images--few" : "images--many")}>
      {collageRows(images.length).map((row, r) => (
        <div className="images__row" key={r}>
          {row.map((index) => (
            <Tile key={`${index}-${images[index].id}`} blob={images[index]} onOpen={open} overlay={index === 8 && hidden > 0 ? `+${hidden + 1}` : undefined} />
          ))}
        </div>
      ))}
    </div>
  );
}

/** Every photo and video in a chat, newest first; a click opens the viewer there. */
export function ChatPhotos({ items, onClose }: { items: ViewerItem[]; onClose: () => void }) {
  const newest = useMemo(() => items.slice().reverse(), [items]);
  const open = useCallback<Opener>((id) => openMedia({ items, start: id }), [items]);
  return (
    <Dialog title="Photos and Videos" onClose={onClose} wide>
      {items.length ? (
        <div className="photo-grid">
          {newest.map((item) => (
            <Tile key={item.id} blob={item.blob} onOpen={open} />
          ))}
        </div>
      ) : (
        <p className="muted">Photos and videos sent in this chat appear here.</p>
      )}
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

/** `url`, when given, is where it plays from (null while that is found), in place of a fetch. */
export function AudioBubble({ blob, owner, url: given }: { blob: Blob; owner: boolean; url?: string | null }) {
  const fetched = useBlobUrl(given === undefined ? blob.id : undefined);
  const { url, done } = given === undefined ? fetched : { url: given ?? undefined, done: given !== null };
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
/** `topic` is the chat it is in, which Marks opens on; none where it can't be marked. */
export function AudioFile({ blob, topic }: { blob: Blob; topic?: string }) {
  const [grant, setGrant] = useState<{ url?: string; expires?: number; kept?: boolean; loading?: boolean; failed?: boolean; gone?: boolean; unplayable?: boolean }>({});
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
      // Played before: its kept copy, with no request.
      const kept = !fresh && blob.size > 0 ? await keptMedia.url(blob) : undefined;
      if (kept) {
        keptMedia.opened(blob.id);
        setGrant({ url: kept, kept: true });
        return;
      }
      const granted = await store.mediaUrl(blob.id, fresh);
      if (!granted) setGrant((was) => ({ ...was, loading: false, failed: true }));
      else if ("gone" in granted) setGrant({ gone: true });
      else setGrant({ url: granted.url, expires: granted.expires });
    },
    [blob],
  );
  useEffect(() => {
    if (!grant.kept) return;
    return () => keptMedia.closed(blob.id);
  }, [grant.kept, blob.id]);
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
    // A kept copy that won't play goes; the stream takes over.
    if (grant.kept) {
      void keptMedia.drop(blob.id);
      void load(false, true);
      return;
    }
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
        {!gone && (
          <MarkButton
            blob={blob.id}
            topic={topic}
            compact
            onOpen={() => element.current?.pause()}
          />
        )}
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
          onPlaying={() => {
            retried.current = false;
            // Played from its stream: kept whole for next time.
            if (!grant.kept && grant.url)
                void keptMedia.keep(blob, grant.url, async () => {
                  const fresh = await store.mediaUrl(blob.id, true);
                  return fresh && "url" in fresh ? fresh.url : undefined;
                });
          }}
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
  // An uploaded file Vendetta keeps as media: saved from its URL, which always downloads.
  if (blob.id.startsWith("m-")) return <KeptDocument blob={blob} />;
  return <InlineDocument blob={blob} />;
}

function KeptDocument({ blob }: { blob: Blob }) {
  const name = blob.fileName ?? "Document";
  const [state, setState] = useState<"idle" | "saving" | "failed">("idle");
  const save = async () => {
    setState("saving");
    const saved = await saveMedia(blob, mediaSources).catch(() => false);
    setState(saved ? "idle" : "failed");
  };
  const open = async () => {
    setState("saving");
    const opened = await openDocument(blob, mediaSources).catch(() => false);
    setState(opened ? "idle" : "failed");
  };
  return (
    <div className="document">
      <FileText size={22} aria-hidden />
      <div className="document__body">
        <span className="document__name">{name}</span>
        <span className="document__meta num">{isGone(blob) ? NO_LONGER_KEPT : state === "failed" ? "Unavailable" : size(blob.size)}</span>
      </div>
      {!isGone(blob) &&
        (state === "saving" ? (
          <Spinner />
        ) : (
          <>
            {opensInBrowser(blob) && (
              <button type="button" className="btn btn--ghost btn--sm btn--icon" onClick={() => void open()} aria-label={`Open ${name}`} title="Open">
                <ExternalLink size={16} />
              </button>
            )}
            <button type="button" className="btn btn--ghost btn--sm btn--icon" onClick={() => void save()} aria-label={`Download ${name}`} title="Download">
              <Download size={16} />
            </button>
          </>
        ))}
    </div>
  );
}

function InlineDocument({ blob }: { blob: Blob }) {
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
