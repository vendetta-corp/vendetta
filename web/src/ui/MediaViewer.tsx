// The media viewer: every photo and video in a chat, full screen. Photos zoom
// and pan; videos play with a filmstrip scrubber, frame steps, and speeds.
// Other features draw into it through `registerViewerExtension` (model/viewer.ts).
import { AlertTriangle, ChevronLeft, ChevronRight, Download, Pause, PictureInPicture2, Play, Share2, SkipBack, SkipForward, Volume2, VolumeX, VideoOff, X, ZoomIn, ZoomOut } from "lucide-react";
import { type CSSProperties, type ReactNode, useCallback, useEffect, useLayoutEffect, useMemo, useReducer, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { NO_LONGER_KEPT, SPEEDS, framesPerSecond, isGone, isVideo, speedLabel, timeLabel } from "../kit/media";
import { type Stream, filmstrip, saveMedia, seekExact, stepFrames } from "../model/media";
import { type ScrubberMarker, type ViewerApi, type ViewerExtension, type ViewerItem, type ViewerRequest, closeMedia, lendStream, returnStream, useViewerExtensions, useViewerRequest } from "../model/viewer";
import { store } from "../model/store";
import { Button, Spinner, cx, useBlobUrl } from "./common";
import { Surface, mediaSources, useElement, videoStream } from "./Video";

/** Mounted once: the viewer whenever something opened it. */
export function MediaViewerHost() {
  const request = useViewerRequest();
  return request ? <MediaViewer request={request} /> : null;
}

const MAX_ZOOM = 6;

/** The pages kept around the one shown, so a swipe finds its neighbour ready. */
function near(items: ViewerItem[], index: number): ViewerItem[] {
  return items.slice(Math.max(0, index - 1), index + 2);
}

/** A drag in progress on the stage: paging, closing, panning, or pinching. */
type Gesture =
  | { kind: "pending"; x: number; y: number; t: number }
  | { kind: "page"; x: number; t: number }
  | { kind: "close"; y: number; t: number }
  | { kind: "pan"; x: number; y: number; ox: number; oy: number }
  | { kind: "pinch"; distance: number; zoom: number; mx: number; my: number; ox: number; oy: number };

function MediaViewer({ request }: { request: ViewerRequest }) {
  const items = useMemo(() => request.items.filter((i) => i.blob.mime.startsWith("image/") || isVideo(i.blob)), [request.items]);
  const [current, setCurrent] = useState(request.start);
  const index = Math.max(0, items.findIndex((i) => i.id === current));
  const item = items[index];
  const [controls, setControls] = useState(true);
  const [zoom, setZoom] = useState(1);
  const [offset, setOffset] = useState({ x: 0, y: 0 });
  // Where a page opens: the start at the opener's time; one paged to by `show` at its time.
  const [opening, setOpening] = useState<{ id: string; time: number; play: boolean }>({ id: request.start, time: request.time ?? 0, play: !!request.autoplay });
  const [drag, setDrag] = useState<{ dx: number; dy: number; animate: boolean }>({ dx: 0, dy: 0, animate: false });
  const gesture = useRef<Gesture | undefined>(undefined);
  const pointers = useRef(new Map<number, { x: number; y: number }>());
  const stage = useRef<HTMLDivElement>(null);
  const [, redraw] = useReducer((n: number) => n + 1, 0);
  const { extensions } = useViewerExtensions();

  // MARK: Players: the page shown and its neighbours have one; the tile's is adopted as it is.
  const streams = useRef(new Map<string, Stream>());
  const adopted = useRef(request.stream?.blob.id === request.start ? request.stream : undefined);
  const wanted = near(items, index).filter((i) => isVideo(i.blob) && !isGone(i.blob));
  const keep = wanted.map((i) => i.id).join(" ");
  useLayoutEffect(() => {
    const ids = keep ? keep.split(" ") : [];
    let changed = false;
    for (const [id, stream] of streams.current) {
      if (ids.includes(id)) continue;
      streams.current.delete(id);
      if (stream === adopted.current) returnStream(stream);
      stream.release();
      changed = true;
    }
    for (const id of ids) {
      if (streams.current.has(id)) continue;
      const blob = items.find((i) => i.id === id)!.blob;
      const stream = adopted.current?.blob.id === id ? adopted.current : videoStream(blob);
      stream.hold();
      if (stream === adopted.current) lendStream(stream);
      streams.current.set(id, stream);
      changed = true;
    }
    if (changed) redraw();
  }, [keep, items]);
  useLayoutEffect(
    () => () => {
      for (const stream of streams.current.values()) {
        if (stream === adopted.current) returnStream(stream);
        stream.release();
      }
      streams.current.clear();
    },
    [],
  );
  const stream = item && streams.current.get(item.id);
  useElement(stream);
  const video = stream?.element as HTMLVideoElement | undefined;

  const show = useCallback(
    (id: string, time = 0) => {
      if (!items.some((i) => i.id === id)) return;
      for (const [other, s] of streams.current) if (other !== id) s.element.pause();
      setOpening({ id, time, play: false });
      setCurrent(id);
      setZoom(1);
      setOffset({ x: 0, y: 0 });
    },
    [items],
  );
  const move = useCallback(
    (step: number) => {
      const next = items[index + step];
      if (next) show(next.id);
    },
    [items, index, show],
  );

  const fps = framesPerSecond(item?.blob.frameRate);
  const api: ViewerApi | undefined = item && {
    item,
    time: video?.currentTime ?? 0,
    duration: video && Number.isFinite(video.duration) ? video.duration : (item.blob.durationMs ?? 0) / 1000,
    playing: !!video && !video.paused && !video.ended,
    fps,
    stream,
    context: request.context,
    seek: (seconds, exact = true) => {
      if (!video) return;
      if (exact) void seekExact(video, seconds);
      else if (typeof video.fastSeek === "function") video.fastSeek(seconds);
      else video.currentTime = seconds;
    },
    play: () => {
      if (!stream || !video) return;
      if (video.ended) video.currentTime = 0;
      void stream.start(true);
    },
    pause: () => video?.pause(),
    step: (frames) => {
      if (stream) void stepFrames(stream, frames, fps);
    },
    show,
    close: closeMedia,
  };

  // MARK: Keys
  useEffect(() => {
    const key = (event: KeyboardEvent) => {
      if (event.defaultPrevented) return;
      const typing = (event.target as HTMLElement | null)?.closest("input, textarea, select, [contenteditable]");
      if (typing) return;
      if (event.key === "Escape") closeMedia();
      else if (event.key === "ArrowRight") move(1);
      else if (event.key === "ArrowLeft") move(-1);
      else if (video && event.key === " ") {
        event.preventDefault();
        if (video.paused) api?.play();
        else video.pause();
      } else if (video && event.key === ",") api?.step(-1);
      else if (video && event.key === ".") api?.step(1);
      else if (!video && (event.key === "+" || event.key === "=")) setZoom((z) => Math.min(MAX_ZOOM, z * 1.5));
      else if (!video && event.key === "-") setZoom((z) => Math.max(1, z / 1.5));
      else if (!video && event.key === "0") {
        setZoom(1);
        setOffset({ x: 0, y: 0 });
      }
    };
    window.addEventListener("keydown", key);
    return () => window.removeEventListener("keydown", key);
  });
  useEffect(() => {
    if (zoom === 1) setOffset({ x: 0, y: 0 });
  }, [zoom]);

  // MARK: Touch: pinch a photo at the fingers, swipe between items, swipe down to close.
  const photo = !!item && !isVideo(item.blob);
  const center = () => {
    const rect = stage.current!.getBoundingClientRect();
    return { x: rect.left + rect.width / 2, y: rect.top + rect.height / 2, width: rect.width };
  };
  const onPointerDown = (event: React.PointerEvent) => {
    if ((event.target as HTMLElement).closest("button, a, select, input, .scrubber, .viewer__controls")) return;
    if (event.pointerType === "mouse" && event.button !== 0) return;
    pointers.current.set(event.pointerId, { x: event.clientX, y: event.clientY });
    event.currentTarget.setPointerCapture(event.pointerId);
    if (pointers.current.size === 2 && photo) {
      const [a, b] = [...pointers.current.values()];
      const c = center();
      gesture.current = { kind: "pinch", distance: Math.hypot(a.x - b.x, a.y - b.y), zoom, mx: (a.x + b.x) / 2 - c.x, my: (a.y + b.y) / 2 - c.y, ox: offset.x, oy: offset.y };
      setDrag({ dx: 0, dy: 0, animate: true });
    } else if (pointers.current.size === 1) {
      gesture.current = zoom > 1 && photo ? { kind: "pan", x: event.clientX, y: event.clientY, ox: offset.x, oy: offset.y } : { kind: "pending", x: event.clientX, y: event.clientY, t: performance.now() };
    }
  };
  const onPointerMove = (event: React.PointerEvent) => {
    if (!pointers.current.has(event.pointerId)) return;
    pointers.current.set(event.pointerId, { x: event.clientX, y: event.clientY });
    const g = gesture.current;
    if (!g) return;
    if (g.kind === "pinch") {
      const [a, b] = [...pointers.current.values()];
      if (!a || !b) return;
      const c = center();
      const next = Math.min(MAX_ZOOM, Math.max(1, (g.zoom * Math.hypot(a.x - b.x, a.y - b.y)) / g.distance));
      const mx = (a.x + b.x) / 2 - c.x;
      const my = (a.y + b.y) / 2 - c.y;
      // The point under the fingers stays under them, and follows them as they move.
      setZoom(next);
      setOffset({ x: mx - ((g.mx - g.ox) * next) / g.zoom, y: my - ((g.my - g.oy) * next) / g.zoom });
    } else if (g.kind === "pan") {
      setOffset({ x: g.ox + event.clientX - g.x, y: g.oy + event.clientY - g.y });
    } else if (g.kind === "pending") {
      const dx = event.clientX - g.x;
      const dy = event.clientY - g.y;
      if (Math.hypot(dx, dy) < 8) return;
      gesture.current = Math.abs(dx) > Math.abs(dy) ? { kind: "page", x: g.x, t: g.t } : dy > 0 ? { kind: "close", y: g.y, t: g.t } : undefined;
    } else if (g.kind === "page") {
      let dx = event.clientX - g.x;
      // Past the first or last item it gives a little, then stops.
      if ((dx > 0 && index === 0) || (dx < 0 && index === items.length - 1)) dx /= 3;
      setDrag({ dx, dy: 0, animate: false });
    } else if (g.kind === "close") {
      setDrag({ dx: 0, dy: Math.max(0, event.clientY - g.y), animate: false });
    }
  };
  const onPointerUp = (event: React.PointerEvent) => {
    if (!pointers.current.delete(event.pointerId)) return;
    const g = gesture.current;
    if (g?.kind === "pinch") {
      // One finger left: it pans from here.
      const [rest] = [...pointers.current.values()];
      gesture.current = rest && zoom > 1 ? { kind: "pan", x: rest.x, y: rest.y, ox: offset.x, oy: offset.y } : undefined;
      return;
    }
    if (pointers.current.size) return;
    gesture.current = undefined;
    const elapsed = g && "t" in g ? Math.max(1, performance.now() - g.t) : 1;
    if (g?.kind === "page") {
      const dx = event.clientX - g.x;
      const width = center().width;
      const step = Math.abs(dx) > width * 0.2 || Math.abs(dx) / elapsed > 0.5 ? (dx < 0 ? 1 : -1) : 0;
      const next = items[index + step];
      if (step && next) {
        // Lands on the next page from where the finger left it.
        show(next.id);
        setDrag({ dx: dx + step * width, dy: 0, animate: false });
        requestAnimationFrame(() => requestAnimationFrame(() => setDrag({ dx: 0, dy: 0, animate: true })));
      } else setDrag({ dx: 0, dy: 0, animate: true });
    } else if (g?.kind === "close") {
      const dy = event.clientY - g.y;
      if (dy > 120 || dy / elapsed > 0.6) closeMedia();
      else setDrag({ dx: 0, dy: 0, animate: true });
    } else if (g?.kind === "pending") {
      // A tap: a video shows or hides its controls; a photo's empty edges close it.
      if (!photo) setControls((c) => !c);
      else if (!(event.target as HTMLElement).closest(".viewer__picture") && zoom === 1) closeMedia();
    }
  };

  if (!item || !api) return null;
  const gone = isGone(item.blob) || stream?.gone;
  const total = items.length;
  const bars = controls || photo;
  const shade = drag.dy ? Math.max(0.3, 1 - drag.dy / 400) : 1;

  return createPortal(
    <div className="viewer" role="dialog" aria-modal="true" aria-label="Photos and videos" style={{ "--viewer-shade": shade } as CSSProperties}>
      <header className={cx("viewer__bar", !bars && "is-hidden")}>
        <Button variant="ghost" label="Close" icon={<X size={20} />} onClick={closeMedia} />
        <span className="viewer__count num">{total > 1 ? `${index + 1} of ${total}` : isVideo(item.blob) ? "Video" : "Photo"}</span>
        <div className="viewer__actions">
          {!gone && extensions.map((e) => e.Toolbar && <e.Toolbar key={e.key} api={api} />)}
          {photo && (
            <>
              <Button variant="ghost" label="Zoom out" icon={<ZoomOut size={18} />} onClick={() => setZoom((z) => Math.max(1, z / 1.5))} disabled={zoom <= 1} />
              <Button variant="ghost" label="Zoom in" icon={<ZoomIn size={18} />} onClick={() => setZoom((z) => Math.min(MAX_ZOOM, z * 1.5))} />
            </>
          )}
          {!gone && <ShareButton item={item} />}
          {!gone && <SaveButton item={item} />}
        </div>
      </header>
      <div
        ref={stage}
        className="viewer__stage"
        onPointerDown={onPointerDown}
        onPointerMove={onPointerMove}
        onPointerUp={onPointerUp}
        onPointerCancel={onPointerUp}
        onWheel={(event) => {
          if (!photo || (!event.ctrlKey && !event.metaKey && zoom === 1)) return;
          setZoom((z) => Math.min(MAX_ZOOM, Math.max(1, z * (event.deltaY < 0 ? 1.15 : 1 / 1.15))));
        }}
        onDoubleClick={(event) => {
          if (!photo) return;
          if (zoom > 1) {
            setZoom(1);
            return;
          }
          const c = center();
          setZoom(3);
          setOffset({ x: (c.x - event.clientX) * 2, y: (c.y - event.clientY) * 2 });
        }}
      >
        <div className={cx("viewer__track", drag.animate && "is-settling")} style={{ transform: `translate(${drag.dx}px, ${drag.dy}px)` }} onTransitionEnd={() => drag.animate && setDrag((d) => ({ ...d, animate: false }))}>
          {near(items, index).map((page) => {
            const at = items.indexOf(page) - index;
            const active = at === 0;
            return (
              <div key={page.id} className="viewer__page" style={{ left: `calc(${at} * (100% + 16px))` }} aria-hidden={!active} data-blob={page.id}>
                {isVideo(page.blob) ? (
                  <VideoPage
                    item={page}
                    stream={streams.current.get(page.id)}
                    active={active}
                    opening={opening.id === page.id ? opening : undefined}
                    controls={controls}
                    api={active ? api : undefined}
                    extensions={extensions}
                    redraw={redraw}
                  />
                ) : (
                  <PhotoPage item={page} zoom={active ? zoom : 1} offset={active ? offset : { x: 0, y: 0 }} api={active ? api : undefined} extensions={extensions} animate={!gesture.current} />
                )}
              </div>
            );
          })}
        </div>
      </div>
      {total > 1 && bars && (
        <>
          {index > 0 && <Button className="viewer__nav viewer__nav--prev" variant="ghost" label="Previous" icon={<ChevronLeft size={28} />} onClick={() => move(-1)} />}
          {index < total - 1 && <Button className="viewer__nav viewer__nav--next" variant="ghost" label="Next" icon={<ChevronRight size={28} />} onClick={() => move(1)} />}
        </>
      )}
    </div>,
    document.body,
  );
}

// MARK: Pictures

/** The picture's box: fitted in the page, the aspect it draws at, so overlays land on it exactly. */
function Fitted({ aspect, transform, animate, children }: { aspect: number; transform?: string; animate?: boolean; children: ReactNode }) {
  const host = useRef<HTMLDivElement>(null);
  const [size, setSize] = useState<{ w: number; h: number }>();
  useLayoutEffect(() => {
    const el = host.current;
    if (!el) return;
    const measure = () => setSize({ w: el.clientWidth, h: el.clientHeight });
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(el);
    return () => observer.disconnect();
  }, []);
  let box: CSSProperties = { visibility: "hidden" };
  if (size && size.w && size.h) {
    const w = Math.min(size.w, size.h * aspect);
    const h = w / aspect;
    box = { width: w, height: h, left: (size.w - w) / 2, top: (size.h - h) / 2, transform };
  }
  return (
    <div ref={host} className="viewer__fit">
      <div className={cx("viewer__picture", animate && "is-animated")} style={box}>
        {children}
      </div>
    </div>
  );
}

function Overlays({ api, extensions }: { api?: ViewerApi; extensions: ViewerExtension[] }) {
  if (!api) return null;
  return (
    <div className="viewer__overlay">
      {extensions.map((e) => e.Overlay && <e.Overlay key={e.key} api={api} />)}
    </div>
  );
}

function PhotoPage({ item, zoom, offset, api, extensions, animate }: { item: ViewerItem; zoom: number; offset: { x: number; y: number }; api?: ViewerApi; extensions: ViewerExtension[]; animate: boolean }) {
  const { url, done } = useBlobUrl(item.id);
  const [natural, setNatural] = useState<number>();
  const aspect = natural ?? (item.blob.width && item.blob.height ? item.blob.width / item.blob.height : 4 / 3);
  if (!url) return done ? <p className="viewer__note">This photo is no longer available.</p> : <Spinner size={24} className="viewer__spinner" />;
  return (
    <Fitted aspect={aspect} transform={`translate(${offset.x}px, ${offset.y}px) scale(${zoom})`} animate={animate}>
      <img src={url} alt="" draggable={false} onLoad={(e) => setNatural(e.currentTarget.naturalWidth / e.currentTarget.naturalHeight)} />
      <Overlays api={api} extensions={extensions} />
    </Fitted>
  );
}

// MARK: Videos

function VideoPage({
  item,
  stream,
  active,
  opening,
  controls,
  api,
  extensions,
  redraw,
}: {
  item: ViewerItem;
  stream?: Stream;
  active: boolean;
  opening?: { time: number; play: boolean };
  controls: boolean;
  api?: ViewerApi;
  extensions: ViewerExtension[];
  redraw: () => void;
}) {
  useElement(stream);
  const video = stream?.element as HTMLVideoElement | undefined;
  // Loaded once shown: at the opener's time, playing if asked; a player handed over goes on as it was.
  const started = useRef(false);
  useEffect(() => {
    if (!stream || !active || started.current) return;
    started.current = true;
    const ready = stream.state.phase === "ready";
    if (ready) {
      if (opening && !opening.play && opening.time) {
        stream.element.pause();
        void seekExact(stream.element as HTMLVideoElement, opening.time);
      }
      return;
    }
    void stream.start(!!opening?.play, opening?.time || undefined).then(() => {
      if (opening?.time && !opening.play) void seekExact(stream.element as HTMLVideoElement, opening.time);
    });
  }, [stream, active, opening]);
  useEffect(() => {
    if (!active) stream?.element.pause();
  }, [active, stream]);
  const [frames, setFrames] = useState<string[]>([]);
  useEffect(() => {
    if (!active || isGone(item.blob)) return;
    let alive = true;
    void filmstrip(item.blob, mediaSources).then((made) => alive && setFrames(made));
    return () => {
      alive = false;
    };
  }, [active, item.blob]);
  if (!stream || isGone(item.blob) || stream.gone)
    return (
      <p className="viewer__note">
        <VideoOff size={28} aria-hidden />
        {NO_LONGER_KEPT}
      </p>
    );
  const phase = stream.state.phase;
  const aspect = video?.videoWidth && video.videoHeight ? video.videoWidth / video.videoHeight : item.blob.width && item.blob.height ? item.blob.width / item.blob.height : 16 / 9;
  const markers = api ? extensions.flatMap((e) => e.markers?.(api) ?? []) : [];
  return (
    <>
      <Fitted aspect={aspect}>
        <Surface stream={stream} className="video-surface--fit" />
        <Overlays api={api} extensions={extensions} />
      </Fitted>
      {phase === "unplayable" || phase === "failed" ? (
        <div className="viewer__note">
          <AlertTriangle size={24} aria-hidden />
          <span>{stream.state.message}</span>
          {phase === "unplayable" ? (
            <button type="button" className="btn btn--secondary btn--sm" onClick={() => void saveMedia(item.blob, mediaSources)}>
              <Download size={14} aria-hidden /> Save
            </button>
          ) : (
            <button type="button" className="btn btn--secondary btn--sm" onClick={() => stream.retry()}>
              Try again
            </button>
          )}
        </div>
      ) : (
        (phase === "loading" || phase === "idle") && <Spinner size={28} className="viewer__spinner" />
      )}
      {api && (
        <div className={cx("viewer__bottom", !controls && "is-hidden")}>
          <div className="viewer__caption">{extensions.map((e) => e.Caption && <e.Caption key={e.key} api={api} />)}</div>
          {controls && video && phase !== "unplayable" && (
            <Controls api={api} video={video} frames={frames} markers={markers} extensions={extensions} redraw={redraw} />
          )}
        </div>
      )}
    </>
  );
}

function Controls({ api, video, frames, markers, extensions, redraw }: { api: ViewerApi; video: HTMLVideoElement; frames: string[]; markers: ScrubberMarker[]; extensions: ViewerExtension[]; redraw: () => void }) {
  const resume = useRef(false);
  const pip = typeof document !== "undefined" && document.pictureInPictureEnabled && !video.disablePictureInPicture;
  const ms = Math.round(api.time * 1000);
  const total = Math.round(api.duration * 1000);
  return (
    <div className="viewer__controls">
      <div className="viewer__times num">
        <span data-testid="video-time">{timeLabel(ms)}</span>
        <span>-{timeLabel(Math.max(0, total - ms))}</span>
      </div>
      <Scrubber
        duration={api.duration}
        time={api.time}
        frames={frames}
        markers={markers}
        onBegin={() => {
          resume.current = api.playing;
          api.pause();
        }}
        onMove={(t) => api.seek(t, false)}
        onEnd={(t) => {
          api.seek(t, true);
          if (resume.current) api.play();
          redraw();
        }}
        onMarker={(marker) => {
          const owner = extensions.find((e) => e.markers?.(api).some((m) => m.id === marker.id));
          if (owner?.onMarker) owner.onMarker(marker, api);
          else {
            api.pause();
            api.seek(marker.start, true);
          }
        }}
      />
      <div className="viewer__buttons">
        <label className="viewer__speed" title="Speed">
          <select aria-label="Speed" value={String(video.playbackRate)} onChange={(e) => (video.playbackRate = Number(e.target.value))}>
            {SPEEDS.map((rate) => (
              <option key={rate} value={String(rate)}>
                {speedLabel(rate)}
              </option>
            ))}
          </select>
        </label>
        <RepeatButton label="Previous frame" onStep={() => api.step(-1)}>
          <SkipBack size={20} />
        </RepeatButton>
        <button type="button" className="viewer__play" aria-label={api.playing ? "Pause" : "Play"} onClick={() => (api.playing ? api.pause() : api.play())}>
          {api.playing ? <Pause size={28} /> : <Play size={28} />}
        </button>
        <RepeatButton label="Next frame" onStep={() => api.step(1)}>
          <SkipForward size={20} />
        </RepeatButton>
        <button type="button" className="viewer__icon" aria-label={video.muted ? "Unmute" : "Mute"} title={video.muted ? "Unmute" : "Mute"} onClick={() => (video.muted = !video.muted)}>
          {video.muted ? <VolumeX size={20} /> : <Volume2 size={20} />}
        </button>
        {pip && (
          <button
            type="button"
            className="viewer__icon"
            aria-label="Picture in Picture"
            title="Picture in Picture"
            onClick={() => {
              if (document.pictureInPictureElement === video) void document.exitPictureInPicture();
              else void video.requestPictureInPicture().catch(() => {});
            }}
          >
            <PictureInPicture2 size={20} />
          </button>
        )}
      </div>
    </div>
  );
}

/** Acts once on a tap; held, it repeats after 0.4 s, every 0.1 s, until let go. */
function RepeatButton({ label, onStep, children }: { label: string; onStep: () => void; children: ReactNode }) {
  const timer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  const repeated = useRef(false);
  const step = useRef(onStep);
  step.current = onStep;
  const stop = () => {
    clearTimeout(timer.current);
    clearInterval(timer.current);
    timer.current = undefined;
  };
  useEffect(() => stop, []);
  return (
    <button
      type="button"
      className="viewer__icon"
      aria-label={label}
      title={label}
      onPointerDown={(event) => {
        if (event.pointerType === "mouse" && event.button !== 0) return;
        repeated.current = false;
        stop();
        timer.current = setTimeout(() => {
          repeated.current = true;
          step.current();
          timer.current = setInterval(() => step.current(), 100);
        }, 400);
      }}
      onPointerUp={stop}
      onPointerLeave={stop}
      onPointerCancel={stop}
      onContextMenu={(event) => event.preventDefault()}
      onClick={() => {
        // A hold already stepped; a tap, or the keyboard, steps once.
        if (!repeated.current) step.current();
        repeated.current = false;
      }}
    >
      {children}
    </button>
  );
}

/** The filmstrip: drag along it to scrub, tap a marker to land on it. Its drags never page the viewer. */
function Scrubber({
  duration,
  time,
  frames,
  markers,
  onBegin,
  onMove,
  onEnd,
  onMarker,
}: {
  duration: number;
  time: number;
  frames: string[];
  markers: ScrubberMarker[];
  onBegin: () => void;
  onMove: (seconds: number) => void;
  onEnd: (seconds: number) => void;
  onMarker: (marker: ScrubberMarker) => void;
}) {
  const strip = useRef<HTMLDivElement>(null);
  const press = useRef<{ x: number; moving: boolean } | undefined>(undefined);
  const [dragged, setDragged] = useState<number>();
  const shown = dragged ?? time;
  const fraction = (seconds: number) => (duration > 0 ? Math.min(1, Math.max(0, seconds / duration)) : 0);
  const at = (clientX: number) => {
    const rect = strip.current!.getBoundingClientRect();
    return rect.width > 0 ? Math.min(1, Math.max(0, (clientX - rect.left) / rect.width)) * duration : 0;
  };
  const x = (seconds: number) => fraction(seconds) * (strip.current?.getBoundingClientRect().width ?? 0);
  return (
    <div
      className="scrubber"
      role="slider"
      tabIndex={0}
      aria-label="Position"
      aria-valuemin={0}
      aria-valuemax={Math.round(duration * 1000)}
      aria-valuenow={Math.round(shown * 1000)}
      aria-valuetext={timeLabel(shown * 1000)}
      onKeyDown={(event) => {
        if (event.key !== "ArrowLeft" && event.key !== "ArrowRight") return;
        event.preventDefault();
        event.stopPropagation();
        onEnd(Math.min(duration, Math.max(0, time + ((event.key === "ArrowRight" ? 1 : -1) * duration) / 20)));
      }}
      onPointerDown={(event) => {
        event.currentTarget.setPointerCapture(event.pointerId);
        press.current = { x: event.clientX, moving: false };
        onBegin();
      }}
      onPointerMove={(event) => {
        const p = press.current;
        if (!p) return;
        if (!p.moving && Math.abs(event.clientX - p.x) < 6) return;
        p.moving = true;
        const seconds = at(event.clientX);
        setDragged(seconds);
        onMove(seconds);
      }}
      onPointerUp={(event) => {
        const p = press.current;
        press.current = undefined;
        setDragged(undefined);
        if (!p) return;
        const rect = strip.current!.getBoundingClientRect();
        if (!p.moving) {
          const nearest = markers.reduce<ScrubberMarker | undefined>((best, m) => (!best || Math.abs(x(m.start) + rect.left - event.clientX) < Math.abs(x(best.start) + rect.left - event.clientX) ? m : best), undefined);
          if (nearest && Math.abs(x(nearest.start) + rect.left - event.clientX) < 14) {
            onMarker(nearest);
            return;
          }
        }
        onEnd(at(event.clientX));
      }}
      onPointerCancel={() => {
        press.current = undefined;
        setDragged(undefined);
        onEnd(time);
      }}
    >
      <div className="scrubber__badges">
        {markers.map((m) => (
          <span key={m.id} className={cx("scrubber__badge", m.selected && "is-selected")} style={{ left: `${fraction(m.start) * 100}%` }}>
            {m.number}
          </span>
        ))}
      </div>
      <div ref={strip} className="scrubber__strip">
        {frames.map((src, i) => (
          <img key={i} src={src} alt="" draggable={false} />
        ))}
        {markers.map((m) =>
          m.end !== undefined ? (
            <span key={m.id} className="scrubber__range" style={{ left: `${fraction(m.start) * 100}%`, width: `max(4px, ${(fraction(m.end) - fraction(m.start)) * 100}%)` }} />
          ) : (
            <span key={m.id} className="scrubber__tick" style={{ left: `${fraction(m.start) * 100}%` }} />
          ),
        )}
        <span className="scrubber__head" style={{ left: `${fraction(shown) * 100}%` }} />
      </div>
    </div>
  );
}

// MARK: Share and Save

/** The item's bytes as a file: a photo from its cached blob, a video from its kept copy or stream. */
async function itemFile(item: ViewerItem): Promise<File | undefined> {
  let url: string | undefined;
  if (isVideo(item.blob)) {
    url = (await mediaSources.kept?.(item.blob)) ?? undefined;
    if (!url) {
      const grant = await store.media.grant(item.id);
      url = grant.kind === "url" ? grant.url : undefined;
    }
  } else url = store.blobs.url(item.id) ?? (await store.blobUrl(item.id));
  if (!url) return undefined;
  try {
    const response = await fetch(url);
    if (!response.ok) return undefined;
    const bytes = await response.blob();
    const name = item.blob.fileName ?? `${isVideo(item.blob) ? "video" : "photo"}-${item.id}`;
    return new File([bytes], name, { type: item.blob.mime });
  } catch {
    return undefined;
  }
}

function ShareButton({ item }: { item: ViewerItem }) {
  const [busy, setBusy] = useState(false);
  if (typeof navigator.share !== "function") return null;
  return (
    <Button
      variant="ghost"
      label="Share"
      icon={<Share2 size={18} />}
      busy={busy}
      onClick={async () => {
        setBusy(true);
        const file = await itemFile(item);
        setBusy(false);
        if (!file || (navigator.canShare && !navigator.canShare({ files: [file] }))) {
          store.showToast("That can't be shared right now.", true);
          return;
        }
        await navigator.share({ files: [file] }).catch(() => {});
      }}
    />
  );
}

function SaveButton({ item }: { item: ViewerItem }) {
  const { url } = useBlobUrl(isVideo(item.blob) ? undefined : item.id);
  if (!isVideo(item.blob))
    return url ? (
      <a className="btn btn--ghost btn--md btn--icon" href={url} download={item.blob.fileName ?? `photo-${item.id}`} aria-label="Save" title="Save">
        <Download size={18} />
      </a>
    ) : null;
  return (
    <Button
      variant="ghost"
      label="Save"
      icon={<Download size={18} />}
      onClick={async () => {
        if (!(await saveMedia(item.blob, mediaSources))) store.showToast("That can't be saved right now.", true);
      }}
    />
  );
}
