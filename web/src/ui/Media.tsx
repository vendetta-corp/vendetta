// Attachments: image collages and the gallery, voice and audio, documents, and pages.
import { ChevronLeft, ChevronRight, Download, ExternalLink, FileText, ImageOff, Maximize2, Pause, Play, X, ZoomIn, ZoomOut } from "lucide-react";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { type Blob, aspectRatio } from "../kit/models";
import { fnv } from "../kit/support";
import { clock } from "../kit/time";
import { store, useApp } from "../model/store";
import { Button, Dialog, Spinner, cx, useBlobUrl } from "./common";

// MARK: Images

function Tile({ blob, onOpen, overlay }: { blob: Blob; onOpen: (id: string) => void; overlay?: string }) {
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

/** One image keeps its shape; more share one box, so a long run never takes more room than a few. */
export function ImageGrid({ blobs, gallery }: { blobs: Blob[]; gallery: Blob[] }) {
  const images = blobs.filter((b) => b.mime.startsWith("image/"));
  const [viewing, setViewing] = useState<string | null>(null);
  const open = useCallback((id: string) => setViewing(id), []);
  const list = gallery.some((b) => b.id === viewing) ? gallery : images;
  if (!images.length) return null;
  let content;
  if (images.length === 1) {
    const ratio = aspectRatio(images[0]) ?? 4 / 3;
    content = (
      <div className="images images--single" style={{ aspectRatio: String(ratio) }}>
        <Tile blob={images[0]} onOpen={open} />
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
    <Dialog title="photos" onClose={onClose} wide>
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

// MARK: Pages

const PAGE_POLICY = "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data: blob:; font-src data:; media-src data: blob:";

/**
 * A page runs sandboxed with no network: an opaque origin, inline code only.
 * The shim offers the `muxscope` handler the skill uses, and reports the height.
 */
function pageDocument(html: string, token: string): string {
  const head = `<meta http-equiv="Content-Security-Policy" content="${PAGE_POLICY}"><script>(function(){var t=${JSON.stringify(token)};function post(m){parent.postMessage({muxscopePage:t,payload:m},"*")}window.webkit=window.webkit||{};window.webkit.messageHandlers=window.webkit.messageHandlers||{};window.webkit.messageHandlers.muxscope={postMessage:function(m){post({kind:"message",message:m})}};function size(){post({kind:"height",height:Math.ceil(document.documentElement.getBoundingClientRect().height)})}document.addEventListener("click",function(e){var a=e.target&&e.target.closest&&e.target.closest("a[href]");if(a&&a.getAttribute("href").charAt(0)!=="#")e.preventDefault()},true);document.addEventListener("submit",function(e){e.preventDefault()},true);addEventListener("load",function(){size();new ResizeObserver(size).observe(document.documentElement)})})();</script>`;
  if (/<head[^>]*>/i.test(html)) return html.replace(/<head[^>]*>/i, (m) => m + head);
  if (/<html[^>]*>/i.test(html)) return html.replace(/<html[^>]*>/i, (m) => `${m}<head>${head}</head>`);
  return `<!doctype html><html><head>${head}</head><body>${html}</body></html>`;
}

function pageTitle(html: string, fallback: string): string {
  const match = /<title[^>]*>([^<]*)<\/title>/i.exec(html);
  const title = match?.[1]?.trim();
  return title || fallback.replace(/\.html?$/i, "").replace(/^\d{4}-\d{2}-\d{2}-/, "").replace(/-/g, " ");
}

function PageFrame({ html, topic, full, mode, onReply }: { html: string; topic?: string; full?: boolean; mode: "light" | "dark"; onReply?: () => void }) {
  const ref = useRef<HTMLIFrameElement>(null);
  const token = useMemo(() => crypto.randomUUID(), []);
  // Hidden until the page says how tall it is, so it never jumps once shown.
  const [height, setHeight] = useState<number>();
  const srcDoc = useMemo(() => pageDocument(html, token), [html, token]);
  useEffect(() => {
    const fallback = setTimeout(() => setHeight((known) => known ?? 360), 1500);
    return () => clearTimeout(fallback);
  }, []);
  useEffect(() => {
    const listen = (event: MessageEvent) => {
      if (event.source !== ref.current?.contentWindow || event.data?.muxscopePage !== token) return;
      const payload = event.data.payload;
      if (payload?.kind === "height" && Number(payload.height) > 0) setHeight(Math.max(120, Math.min(Number(payload.height), 20_000)));
      else if (payload?.kind === "message" && typeof payload.message?.reply === "string") {
        // The page's answer goes into the message box; the owner still sends it.
        store.insertIntoComposer(topic, payload.message.reply);
        store.showToast("The page’s reply is in the message box");
        onReply?.();
      }
    };
    window.addEventListener("message", listen);
    return () => window.removeEventListener("message", listen);
  }, [token, topic, onReply]);
  return (
    <>
      <iframe
        ref={ref}
        className={cx("page-frame", full && "page-frame--full")}
        title="Interactive page"
        sandbox="allow-scripts allow-modals"
        referrerPolicy="no-referrer"
        srcDoc={srcDoc}
        style={{ height: full ? undefined : Math.min(height ?? 360, 520), visibility: height === undefined ? "hidden" : undefined, colorScheme: mode }}
      />
      {height === undefined && (
        <div className="page-frame__loading">
          <Spinner label="Opening the page" />
        </div>
      )}
    </>
  );
}

export function useMode(): "light" | "dark" {
  const appearance = useApp((s) => s.appearance);
  const [system, setSystem] = useState(() => matchMedia("(prefers-color-scheme: dark)").matches);
  useEffect(() => {
    const query = matchMedia("(prefers-color-scheme: dark)");
    const change = () => setSystem(query.matches);
    query.addEventListener("change", change);
    return () => query.removeEventListener("change", change);
  }, []);
  return appearance === "system" ? (system ? "dark" : "light") : appearance;
}

/** An agent's interactive HTML page, shown in the chat and openable full size. */
export function PageCard({ blob, topic }: { blob: Blob; topic?: string }) {
  const { url, done } = useBlobUrl(blob.id);
  const [html, setHtml] = useState<string>();
  const [full, setFull] = useState(false);
  const mode = useMode();
  useEffect(() => {
    // A link to this page in the reply opens it full size.
    const open = (event: Event) => (event as CustomEvent<string>).detail === blob.id && setFull(true);
    window.addEventListener("muxscope-open-page", open);
    return () => window.removeEventListener("muxscope-open-page", open);
  }, [blob.id]);
  useEffect(() => {
    if (!url) return;
    let alive = true;
    fetch(url)
      .then((r) => r.text())
      .then((text) => alive && setHtml(text))
      .catch(() => {});
    return () => {
      alive = false;
    };
  }, [url]);
  const title = html ? pageTitle(html, blob.fileName ?? "Page") : pageTitle("", blob.fileName ?? "Page");
  return (
    <div className="page-card">
      <div className="page-card__bar">
        <span className="page-card__title">{title}</span>
        <Button variant="ghost" size="sm" label="Open full size" icon={<Maximize2 size={15} />} onClick={() => setFull(true)} disabled={!html} />
        {url && (
          <a className="btn btn--ghost btn--sm btn--icon" href={url} download={blob.fileName ?? "page.html"} aria-label="Download page" title="Download page">
            <Download size={15} />
          </a>
        )}
      </div>
      {html ? <PageFrame html={html} topic={topic} mode={mode} /> : done && !url ? <p className="muted page-card__missing">This page is no longer available.</p> : <div className="page-card__loading"><Spinner /></div>}
      {full && html && (
        <Dialog title={title} onClose={() => setFull(false)} wide="full" className="dialog--page">
          <PageFrame html={html} topic={topic} full mode={mode} onReply={() => setFull(false)} />
        </Dialog>
      )}
    </div>
  );
}
