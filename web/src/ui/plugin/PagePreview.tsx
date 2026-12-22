// A `page_preview` node: a pages-folder page drawn small and inert, as it looks
// (docs/dev/plugin-ui.md). Laid out at a phone's width, scaled to its box, cut at
// its height, light or dark as the app is; it neither sends nor saves, and takes
// no pointer, key, or scroll. Opened only once it nears the screen and let go once
// far from it, so a gallery of many stays light.
import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { pageDocument, parseOpened } from "../../kit/pages";
import type { PreviewNode } from "../../kit/ui";
import { store, useApp } from "../../model/store";
import { cx } from "../common";
import { useMode, usePage } from "../Pages";
import { scroller, usePageStays } from "../pageStays";

/** The phone a preview's page is laid out on, the kit's width: a box wider than the
 * phone's shows the top of the screen, so a page's fixed footer stays out of it. */
const WIDTH = 390;
const HEIGHT = 844;
/** How near the screen a preview opens, and how far it may go before it is let go. */
const NEAR = "300px 0px";
const FAR = "1000px 0px";

/** Near the screen: true once within `NEAR`, false again once past `FAR`. */
function useNear(ref: React.RefObject<HTMLElement | null>): boolean {
  const [near, setNear] = useState(false);
  useEffect(() => {
    const element = ref.current;
    if (!element || typeof IntersectionObserver === "undefined") {
      setNear(true);
      return;
    }
    // Margins count against the box that scrolls the preview, not the window it sits in.
    const root = scroller(element);
    const comes = new IntersectionObserver((entries) => entries.some((e) => e.isIntersecting) && setNear(true), { root, rootMargin: NEAR });
    const goes = new IntersectionObserver((entries) => entries.every((e) => !e.isIntersecting) && setNear(false), { root, rootMargin: FAR });
    comes.observe(element);
    goes.observe(element);
    return () => {
      comes.disconnect();
      goes.disconnect();
    };
  }, [ref]);
  return near;
}

/** Frames waiting to be built: one at a time, when the page is idle, so a fast scroll never builds many at once. */
const waiting: (() => void)[] = [];
let building = false;
function nextFrame() {
  const run = waiting.shift();
  if (!run) {
    building = false;
    return;
  }
  building = true;
  run();
  const idle = (globalThis as { requestIdleCallback?: (f: () => void, o: { timeout: number }) => number }).requestIdleCallback;
  if (idle) idle(nextFrame, { timeout: 300 });
  else setTimeout(nextFrame, 30);
}
function whenIdle(run: () => void): () => void {
  waiting.push(run);
  if (!building) nextFrame();
  return () => {
    const at = waiting.indexOf(run);
    if (at >= 0) waiting.splice(at, 1);
  };
}

/** True once its turn to be built came while it stayed wanted. */
function useTurn(wanted: boolean): boolean {
  const [turn, setTurn] = useState(false);
  useEffect(() => {
    if (!wanted) {
      setTurn(false);
      return;
    }
    return whenIdle(() => setTurn(true));
  }, [wanted]);
  return turn;
}

/** The box's width, for the scale. */
function useWidth(ref: React.RefObject<HTMLElement | null>): number {
  const [width, setWidth] = useState(0);
  useLayoutEffect(() => {
    const element = ref.current;
    if (!element) return;
    setWidth(element.clientWidth);
    if (typeof ResizeObserver === "undefined") return;
    const watch = new ResizeObserver(() => setWidth(element.clientWidth));
    watch.observe(element);
    return () => watch.disconnect();
  }, [ref]);
  return width;
}

type Opening = { kind: "loading" } | { kind: "open"; blob: string } | { kind: "failed" };

/** The page's blob by name, through `page` `open`, asked when it comes near and the link is up. */
function useOpenedBlob(name: string, near: boolean): Opening {
  const online = useApp((s) => s.link.kind === "online");
  const [opening, setOpening] = useState<Opening>({ kind: "loading" });
  const opened = opening.kind !== "loading";
  useEffect(() => {
    if (!near || !online || opened) return;
    let alive = true;
    void store.call("page", "open", { page: name }, 20).then((outcome) => {
      if (!alive || outcome.kind === "uncertain") return;
      const page = outcome.kind === "done" ? parseOpened(name, outcome.value) : undefined;
      setOpening(page ? { kind: "open", blob: page.blob } : { kind: "failed" });
    });
    return () => {
      alive = false;
    };
  }, [name, near, online, opened]);
  return opening;
}

/** `fallback`: what shows when the page cannot be had, such as the app's icon. */
export function PagePreview({ node, label, fallback, className }: { node: PreviewNode; label?: string; fallback?: React.ReactNode; className?: string }) {
  const box = useRef<HTMLDivElement>(null);
  const near = useNear(box);
  const width = useWidth(box);
  const opening = useOpenedBlob(node.page, near);
  return (
    <div ref={box} className={cx("page-preview", className)} style={{ aspectRatio: String(node.aspect) }} role="img" aria-label={label || "Preview"}>
      {near && opening.kind === "open" ? (
        <Drawn blob={opening.blob} aspect={node.aspect} width={width} fallback={fallback} />
      ) : opening.kind === "failed" ? (
        <div className="page-preview__fallback">{fallback}</div>
      ) : (
        <div className="page-preview__skeleton" aria-hidden />
      )}
    </div>
  );
}

function Drawn({ blob, aspect, width, fallback }: { blob: string; aspect: number; width: number; fallback?: React.ReactNode }) {
  const { html, missing } = usePage(blob);
  const mode = useMode();
  const [shown, setShown] = useState(false);
  const turn = useTurn(!!html && !!width);
  if (missing) return <div className="page-preview__fallback">{fallback}</div>;
  if (!html || !width || !turn) return <div className="page-preview__skeleton" aria-hidden />;
  return (
    <>
      {!shown && <div className="page-preview__skeleton" aria-hidden />}
      <Frame html={html} blob={blob} mode={mode} scale={width / WIDTH} height={Math.max(HEIGHT, WIDTH / aspect)} onShown={() => setShown(true)} />
    </>
  );
}

/**
 * Holds the page still, and what is around it: what a page brings into view or focuses would scroll the gallery it is
 * drawn in and take the focus from it. A dialog opens as a picture of itself, a popover without its autofocus.
 */
const STILL =
  "<style>html,body{overflow:hidden!important;scrollbar-width:none}*{animation-play-state:paused!important;caret-color:transparent}</style>" +
  "<script>(function(E,D){E.scrollIntoView=E.scrollIntoViewIfNeeded=HTMLElement.prototype.focus=SVGElement.prototype.focus=function(){};" +
  "D.show=D.showModal=function(){this.setAttribute('open','')}" +
  "})(Element.prototype,HTMLDialogElement.prototype);" +
  "addEventListener('beforetoggle',function(e){[e.target].concat([].slice.call(e.target.querySelectorAll('[autofocus]'))).forEach(function(n){n.removeAttribute('autofocus')})},true)</script>";

/** The page in a sandboxed frame that only reads its starting state. */
function Frame({ html, blob, mode, scale, height, onShown }: { html: string; blob: string; mode: "light" | "dark"; scale: number; height: number; onShown: () => void }) {
  const ref = useRef<HTMLIFrameElement>(null);
  const token = useMemo(() => crypto.randomUUID(), []);
  const pageStays = usePageStays(ref);
  const srcDoc = useMemo(() => pageDocument(html, token, STILL), [html, token]);
  useLayoutEffect(() => {
    let port: MessagePort | undefined;
    const listen = (event: MessageEvent) => {
      if (event.source !== ref.current?.contentWindow || event.data?.vendettaPage !== token || event.data.kind !== "hello" || !event.ports[0]) return;
      port?.close();
      const opened = event.ports[0];
      port = opened;
      opened.onmessage = async (message) => {
        const data = (message.data ?? {}) as Record<string, unknown>;
        const reply = (value: Record<string, unknown>) => opened.postMessage({ id: data.id, ...value });
        if (data.method === "load") {
          const outcome = await store.loadPageState(blob);
          reply(outcome.kind === "done" ? { ok: true, value: outcome.value ?? null } : { ok: false, message: outcome.message });
        } else if (data.method === "moves" || data.method === "held" || data.method === "swiped" || data.method === "pressed" || data.method === "opens") {
          pageStays(data.method);
        } else if (data.method === "send" || data.method === "save") {
          reply({ ok: false, message: "This is a preview" });
        }
      };
    };
    window.addEventListener("message", listen);
    return () => {
      window.removeEventListener("message", listen);
      port?.close();
    };
  }, [token, blob, pageStays]);
  return (
    <iframe
      ref={ref}
      className={cx("page-preview__frame")}
      title="Preview"
      tabIndex={-1}
      aria-hidden
      // Nothing in it takes the focus, whatever its code opens.
      inert
      sandbox="allow-scripts"
      referrerPolicy="no-referrer"
      loading="lazy"
      srcDoc={srcDoc}
      onLoad={onShown}
      // Zoomed, not transformed: the page lays itself out at the smaller size and draws its
      // text at the screen's own resolution, where a transform would scale a drawn picture.
      style={{ width: WIDTH, height, zoom: scale, colorScheme: mode }}
    />
  );
}
