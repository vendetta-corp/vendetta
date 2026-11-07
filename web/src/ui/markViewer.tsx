// Marks in the media viewer: a Mark button opening the editor over it, each
// mark as a tick or range on a video's filmstrip, and the marks drawn on a
// photo or on the paused frame they mark. A sent reply's marks come as the
// opener's context; otherwise the reply's draft shows.
import { useLayoutEffect, useRef } from "react";
import { type DraftMark, frameMs, isVideo } from "../kit/marks";
import { framesPerSecond } from "../kit/media";
import { type ViewerApi, registerViewerExtension } from "../model/viewer";
import { store, useApp } from "../model/store";
import { drawMarks } from "./markDrawing";
import { MarkButton, markableItems } from "./MarkEditor";
import type { MarkedContext } from "./MarkedReply";
import { markers } from "./MarkTimeline";

function sentMarks(api: ViewerApi): DraftMark[] | undefined {
  const context = api.context as Partial<MarkedContext> | undefined;
  return Array.isArray(context?.marks) ? context.marks : undefined;
}

/** The open chat, which a viewer item without a topic belongs to. */
function topicOf(api: ViewerApi): string | undefined {
  if (api.item.topic) return api.item.topic;
  const route = store.route;
  return route.kind === "topic" ? route.topic : undefined;
}

/** The marks on the item shown: the sent reply's, else its reply's draft. */
function marksOf(api: ViewerApi): DraftMark[] {
  const sent = sentMarks(api);
  if (sent) return sent.filter((m) => m.blob === api.item.id);
  const group = markableItems(topicOf(api), api.item.id)?.[0].group;
  return group ? (store.marks.draft(group)?.marks ?? []).filter((m) => m.blob === api.item.id) : [];
}

/** "Mark", or "Marks (n)": the editor opens over the viewer, which waits paused where it is. */
function MarkToolbar({ api }: { api: ViewerApi }) {
  // A sent reply's media are what was marked: nothing to mark again from there.
  if (sentMarks(api)) return null;
  // Paused first: the editor opens on the frame the viewer then stands on.
  return <MarkButton blob={api.item.id} topic={topicOf(api)} time={() => (isVideo(api.item.blob) ? (api.stream?.element.currentTime ?? api.time) : undefined)} onOpen={() => api.pause()} />;
}

/** The marks over the picture: all of a photo's, or those of the paused frame shown. */
function MarkOverlay({ api }: { api: ViewerApi }) {
  // Drafts change while the editor is over the viewer.
  useApp((s) => s.marks.drafts);
  const canvas = useRef<HTMLCanvasElement>(null);
  const video = isVideo(api.item.blob);
  const fps = framesPerSecond(api.fps || api.item.blob.frameRate);
  const ms = Math.round(api.time * 1000);
  const shown = marksOf(api).filter((mark) => {
    if (mark.cue) return false;
    if (!video) return !!mark.region;
    // Drawn only on the exact frame, and never on the moving picture.
    return !api.playing && !!mark.time && Math.abs(frameMs(mark.time) - ms) <= Math.floor(1000 / fps / 2) + 1;
  });
  useLayoutEffect(() => {
    const el = canvas.current;
    if (!el) return;
    const draw = () => {
      const scale = window.devicePixelRatio || 1;
      const [w, h] = [el.clientWidth, el.clientHeight];
      el.width = Math.max(1, Math.round(w * scale));
      el.height = Math.max(1, Math.round(h * scale));
      const ctx = el.getContext("2d")!;
      ctx.setTransform(scale, 0, 0, scale, 0, 0);
      ctx.clearRect(0, 0, w, h);
      drawMarks(ctx, shown, { x: 0, y: 0, w, h });
    };
    draw();
    const observer = new ResizeObserver(draw);
    observer.observe(el);
    return () => observer.disconnect();
  });
  if (!shown.length) return null;
  return <canvas ref={canvas} className="viewer-marks" data-testid="viewer-marks" data-count={shown.length} aria-label={`${shown.length === 1 ? "1 mark" : `${shown.length} marks`} shown`} role="img" />;
}

registerViewerExtension({
  key: "marks",
  Toolbar: MarkToolbar,
  Overlay: MarkOverlay,
  markers: (api) => (isVideo(api.item.blob) ? markers(marksOf(api)) : []),
});
