// Agents' interactive pages: the card in the chat, the full-size viewer, the
// host side of the page API, and what a page sent with the agent's answer.
import { KIT } from "../kit/constants";
import { ArrowUpRight, Download, House, HousePlus, Maximize2, MoreHorizontal, PackagePlus, Pin as PinIcon, PinOff, X } from "lucide-react";
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { displayName } from "../kit/chatState";
import { type Blob, inFlight, toolText } from "../kit/models";
import { exchange, pageDocument, pageName, pageTitle, pinOf, stateProblem, waitingText } from "../kit/pages";
import { opensPageView, saveAsAppDraft } from "../kit/ui";
import { pageKey } from "../model/slices/ui";
import { type RequestOutcome, store, useApp } from "../model/store";
import { Dots } from "./Bars";
import { Button, Dialog, Menu, type MenuItem, Spinner, cx, useBlobUrl, useMenu } from "./common";
import { Markdown, ToolLine } from "./Markdown";
import { DeliveryMark } from "./MessageRow";
import { AnsweredCard } from "./QuestionCard";

/** A page by its blob: the one a message carries, or the one a pin names. */
export interface PageRef {
  id: string;
  fileName?: string;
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

/** A page's HTML, downloaded once and cached; `missing` once it cannot be had. */
export function usePage(id: string): { url?: string; html?: string; missing: boolean } {
  const { url, done } = useBlobUrl(id);
  const [loaded, setLoaded] = useState<{ url: string; html?: string; failed?: boolean }>();
  useEffect(() => {
    if (!url) return;
    let alive = true;
    fetch(url)
      .then((r) => r.text())
      .then((html) => alive && setLoaded({ url, html }))
      .catch(() => alive && setLoaded({ url, failed: true }));
    return () => {
      alive = false;
    };
  }, [url]);
  const current = loaded && loaded.url === url ? loaded : undefined;
  return { url, html: current?.html, missing: (done && !url) || !!current?.failed };
}

/** The pin of this page in its chat, and pinning or unpinning it. */
export function usePin(topic: string | null | undefined, page: PageRef) {
  const pins = useApp((s) => (topic ? s.state.topics[topic]?.pins : undefined));
  const pin = pinOf(pins, page);
  const [busy, setBusy] = useState(false);
  const toggle = useCallback(async () => {
    if (!topic) return;
    setBusy(true);
    if (pin) await store.unpinPage(topic, pin.page);
    else await store.pinPage(topic, page.id);
    setBusy(false);
  }, [topic, pin, page.id]);
  return { pinned: !!pin, busy, toggle, canPin: typeof topic === "string" };
}

/** Whether a page by its name is on the Home Screen, and adding or removing it. */
export function useHomePin(name: string | undefined) {
  const pinned = useApp((s) => !!name && s.homePins.some((pin) => pin.page === name));
  const [busy, setBusy] = useState(false);
  const toggle = useCallback(async () => {
    if (!name) return;
    setBusy(true);
    if (pinned) await store.homeUnpin(name);
    else await store.homePin(name);
    setBusy(false);
  }, [name, pinned]);
  return { pinned, busy, toggle, canPin: !!name, label: pinned ? "Remove from Home Screen" : "Add to Home Screen" };
}

/** A button that adds a page to the Home Screen or removes it; `title` names the page in its label, where several show. */
export function HomePinButton({ name, title, size = 16 }: { name: string | undefined; title?: string; size?: number }) {
  const home = useHomePin(name);
  if (!home.canPin) return null;
  const label = title ? (home.pinned ? `Remove ${title} from Home Screen` : `Add ${title} to Home Screen`) : home.label;
  return <Button variant="ghost" size="sm" label={label} icon={home.pinned ? <House size={size} /> : <HousePlus size={size} />} onClick={home.toggle} busy={home.busy} pressed={home.pinned} />;
}

export function download(url: string, name: string) {
  const link = document.createElement("a");
  link.href = url;
  link.download = name;
  link.click();
}

const answer = (port: MessagePort, id: unknown, outcome: RequestOutcome) =>
  port.postMessage(outcome.kind === "done" ? { id, ok: true, value: outcome.value ?? null } : { id, ok: false, message: outcome.message });

/**
 * A page running sandboxed, offline, and without storage of its own. Its
 * script asks for sends and saved state on a private channel; this answers.
 * It sends to `topic`, the root chat without one, and nowhere with `null`;
 * a `preview` neither sends nor saves.
 */
export function PageFrame({ html, page, topic, full, mode, preview, onSent }: { html: string; page: PageRef; topic?: string | null; full?: boolean; mode: "light" | "dark"; preview?: boolean; onSent?: (clientId: string) => void }) {
  const ref = useRef<HTMLIFrameElement>(null);
  const token = useMemo(() => crypto.randomUUID(), []);
  // Unseen until the page says how tall it is, so it never jumps once shown. Not
  // `visibility: hidden`: Chrome stops laying out a hidden cross-origin frame, so
  // the page could not measure itself and every card waited for the fallback.
  const [height, setHeight] = useState<number>();
  const srcDoc = useMemo(() => pageDocument(html, token), [html, token]);
  const title = useMemo(() => pageTitle(html, page.fileName), [html, page.fileName]);
  const portRef = useRef<MessagePort>(undefined);
  /** This frame's ear for its page's state: the agent's rewrites and other devices' saves reach the page's `onchange`. */
  const heard = useRef<(value: unknown) => void>((value) => portRef.current?.postMessage({ method: "state", value }));
  const name = pageName(page);
  useEffect(() => {
    if (!name) return;
    return store.watchPageState(name, page.id, heard.current);
  }, [name, page.id]);
  const latest = useRef({ page, topic, title, preview, onSent });
  latest.current = { page, topic, title, preview, onSent };
  useEffect(() => {
    const fallback = setTimeout(() => setHeight((known) => known ?? 360), 1500);
    return () => clearTimeout(fallback);
  }, []);
  // Before the page loads, so its first message finds someone listening.
  useLayoutEffect(() => {
    let port: MessagePort | undefined;
    const handle = async (from: MessagePort, data: Record<string, unknown>) => {
      const { page, topic, title, preview, onSent } = latest.current;
      switch (data.method) {
        case "height": {
          const value = Number(data.height);
          if (value > 0) setHeight(Math.max(120, Math.min(value, 20_000)));
          return;
        }
        case "send": {
          if (preview) return answer(from, data.id, { kind: "failed", message: "This is a preview: sending is off" });
          if (topic === null) return answer(from, data.id, { kind: "failed", message: "This page was opened from a link without its chat, so it cannot send to an agent" });
          const sending = store.sendFromPage(topic, String(data.text ?? ""), { blob: page.id, title });
          if (sending.clientId) onSent?.(sending.clientId);
          const outcome = await sending.accepted;
          return answer(from, data.id, outcome.kind === "done" ? { kind: "done", value: null } : outcome);
        }
        case "load":
          return answer(from, data.id, await store.loadPageState(page.id));
        case "save": {
          if (preview) return answer(from, data.id, { kind: "failed", message: "This is a preview: saving is off" });
          let value: unknown;
          try {
            value = JSON.parse(String(data.json));
          } catch {
            return answer(from, data.id, { kind: "failed", message: "vendetta.state.save takes plain JSON" });
          }
          const problem = stateProblem(value);
          if (problem) return answer(from, data.id, { kind: "failed", message: problem });
          return answer(from, data.id, await store.savePageState(page.id, value, pageName(page), heard.current));
        }
      }
    };
    const listen = (event: MessageEvent) => {
      // Only Vendetta's own script knows the token; it removes itself before the page runs.
      if (event.source !== ref.current?.contentWindow || event.data?.vendettaPage !== token || event.data.kind !== "hello" || !event.ports[0]) return;
      port?.close();
      const opened = event.ports[0];
      port = opened;
      portRef.current = opened;
      opened.onmessage = (message) => void handle(opened, (message.data ?? {}) as Record<string, unknown>);
    };
    window.addEventListener("message", listen);
    return () => {
      window.removeEventListener("message", listen);
      port?.close();
    };
  }, [token]);
  return (
    <>
      <iframe
        ref={ref}
        className={cx("page-frame", full && "page-frame--full")}
        title={title}
        sandbox="allow-scripts allow-modals allow-popups allow-popups-to-escape-sandbox"
        referrerPolicy="no-referrer"
        srcDoc={srcDoc}
        style={{ height: full ? undefined : Math.min(height ?? 360, 520), ...(height === undefined && { opacity: 0, pointerEvents: "none" }), colorScheme: mode }}
      />
      {height === undefined && (
        <div className="page-frame__loading">
          <Spinner label="Opening the page" />
        </div>
      )}
    </>
  );
}

/** What the page sent and the agent's answer as it comes, from the chat itself. */
export function SentPanel({ topic, clientId, onOpenChat, onDismiss }: { topic?: string; clientId: string; onOpenChat: () => void; onDismiss: () => void }) {
  const list = useApp((s) => s.state.messages[topic ?? ""]);
  const info = useApp((s) => (topic ? s.view.topics[topic] : undefined));
  const agent = useApp((s) => (info?.master ? "Master" : displayName(s.state, topic)));
  const { sent, reply } = useMemo(() => exchange(list ?? [], clientId), [list, clientId]);
  const tool = inFlight(info).at(-1);
  const running = info?.state === "running";
  if (!sent) return null;
  // As iOS words it: the reply, an answered question's card, a question to answer, the work, or how the send went.
  let answer: React.ReactNode;
  if (reply.kind === "reply" && reply.message.answered) answer = <AnsweredCard answered={reply.message.answered} />;
  else if (reply.kind === "reply")
    answer = (
      <div className="sent-panel__reply" aria-label="Reply">
        <Markdown text={reply.message.text} />
      </div>
    );
  else if (reply.kind === "question")
    answer = (
      <div className="sent-panel__working" role="status">
        <span>The agent asked you a question</span>
        <button type="button" className="sent-panel__link" onClick={onOpenChat}>
          Answer
        </button>
      </div>
    );
  else if (reply.kind === "working")
    answer = (
      <div className="sent-panel__working" role="status">
        {running && <Dots />}
        {running && tool ? <ToolLine name={tool.name} detail={tool.detail} done={tool.done} title={toolText(tool)} /> : <span className={cx(!reply.line && "muted")}>{reply.line ?? (running ? "Working" : KIT.noReply)}</span>}
      </div>
    );
  else
    answer = (
      <div className="sent-panel__waiting muted small" role="status">
        {(running || sent.delivery === "sending") && <Dots />}
        {waitingText(sent)}
      </div>
    );
  return (
    <section className="sent-panel" aria-label="Sent from this page">
      <header className="sent-panel__head">
        <span className="sent-panel__label">Sent to {agent}</span>
        <button type="button" className="sent-panel__link" onClick={onOpenChat}>
          Open chat <ArrowUpRight size={14} aria-hidden />
        </button>
        <Button variant="ghost" size="sm" label="Dismiss" icon={<X size={15} />} onClick={onDismiss} />
      </header>
      <div className="sent-panel__body">
        <div className="sent-panel__sent">
          <p className="sent-panel__text">{sent.text}</p>
          <span className="sent-panel__mark">
            <DeliveryMark message={sent} />
          </span>
        </div>
        {sent.delivery === "failed" && sent.error && <p className="sent-panel__error tone-alarm-text small">{sent.error}</p>}
        {answer}
      </div>
    </section>
  );
}

/**
 * Save as app, for a page with a chat that no plugin page opens as its own (an app's
 * instance, as the Apps page lists them): puts a draft in that chat's composer asking
 * its agent to make the page an app in the owner's marketplace. It never sends.
 */
export function SaveAsApp({ name, title, topic, onSaved }: { name: string; title: string; topic: string; onSaved: () => void }) {
  const instance = useApp((s) => [...s.uiPages.values()].some((held) => !!held.data && opensPageView(held.data, name)));
  // The Apps page lists the instances: read once while this shows, and no button until it has come.
  const apps = useApp((s) => s.uiContributions().find((c) => c.slot === "nav" && c.plugin === "apps" && "page" in c.on));
  const appsPage = apps && "page" in apps.on ? apps.on.page : undefined;
  const reading = useApp((s) => !!appsPage && !s.uiPages.get(pageKey("apps", appsPage))?.data && s.uiPages.get(pageKey("apps", appsPage))?.status !== "gone");
  useEffect(() => {
    if (!appsPage) return;
    store.openUiPage("apps", appsPage);
    return () => store.closeUiPage("apps", appsPage);
  }, [appsPage]);
  if (instance || reading) return null;
  return (
    <Button
      variant="secondary"
      size="sm"
      icon={<PackagePlus size={14} />}
      onClick={() => {
        store.putDraft(saveAsAppDraft(title, name), topic);
        onSaved();
      }}
    >
      Save as app
    </Button>
  );
}

/** A page full size, still interactive, with its pin and what it sends; `topic` is its chat, `null` for none. */
export function PageViewer({ page, topic, title: known, onClose }: { page: PageRef; topic?: string | null; title?: string; onClose: () => void }) {
  const { url, html, missing } = usePage(page.id);
  const mode = useMode();
  const pin = usePin(topic, page);
  const [sent, setSent] = useState<string>();
  const title = html ? pageTitle(html, page.fileName) : (known ?? pageTitle("", page.fileName));
  const name = pageName(page);
  const actions = (
    <>
      {pin.canPin && (
        <Button variant="ghost" size="sm" label={pin.pinned ? "Unpin from chat" : "Pin to chat"} icon={pin.pinned ? <PinOff size={16} /> : <PinIcon size={16} />} onClick={pin.toggle} busy={pin.busy} pressed={pin.pinned} />
      )}
      <HomePinButton name={name} />
      {url && <Button variant="ghost" size="sm" label="Download page" icon={<Download size={16} />} onClick={() => download(url, page.fileName ?? "page.html")} />}
      {typeof topic === "string" && name && (
        <SaveAsApp
          name={name}
          title={title}
          topic={topic}
          onSaved={() => {
            onClose();
            store.show({ kind: "topic", topic });
          }}
        />
      )}
    </>
  );
  return (
    <Dialog title={title} onClose={onClose} wide="full" className="dialog--page" actions={actions}>
      <div className="page-viewer__frame">
        {html ? (
          <PageFrame html={html} page={page} topic={topic} full mode={mode} onSent={setSent} />
        ) : missing ? (
          <p className="muted page-card__missing">This page is no longer available.</p>
        ) : (
          <div className="page-card__loading">
            <Spinner label="Opening the page" />
          </div>
        )}
      </div>
      {sent && topic !== null && (
        <SentPanel
          key={sent}
          topic={topic}
          clientId={sent}
          onDismiss={() => setSent(undefined)}
          onOpenChat={() => {
            onClose();
            store.show({ kind: "topic", topic });
          }}
        />
      )}
    </Dialog>
  );
}

/** An agent's interactive page in the chat, openable full size and pinnable to the chat. */
export function PageCard({ blob, topic }: { blob: Blob; topic?: string }) {
  const { url, html, missing } = usePage(blob.id);
  const [full, setFull] = useState(false);
  const mode = useMode();
  const pin = usePin(topic, blob);
  const home = useHomePin(pageName(blob));
  const menu = useMenu();
  useEffect(() => {
    // A link to this page in the reply opens it full size.
    const open = (event: Event) => (event as CustomEvent<string>).detail === blob.id && setFull(true);
    window.addEventListener("vendetta-open-page", open);
    return () => window.removeEventListener("vendetta-open-page", open);
  }, [blob.id]);
  const title = pageTitle(html ?? "", blob.fileName);
  const items: MenuItem[] = [
    ...(pin.canPin ? [{ label: pin.pinned ? "Unpin from chat" : "Pin to chat", icon: pin.pinned ? <PinOff size={15} /> : <PinIcon size={15} />, disabled: pin.busy, onSelect: pin.toggle }] : []),
    ...(home.canPin ? [{ label: home.label, icon: home.pinned ? <House size={15} /> : <HousePlus size={15} />, disabled: home.busy, onSelect: home.toggle }] : []),
    { label: "Open full size", icon: <Maximize2 size={15} />, disabled: !html, onSelect: () => setFull(true) },
    { label: "Download page", icon: <Download size={15} />, disabled: !url, onSelect: () => url && download(url, blob.fileName ?? "page.html") },
  ];
  return (
    <div className="page-card">
      <div className="page-card__bar">
        <span className="page-card__title">{title}</span>
        {pin.pinned && <PinIcon size={13} className="page-card__pinned" aria-label="Pinned" />}
        <Button variant="ghost" size="sm" label="Open full size" icon={<Maximize2 size={15} />} onClick={() => setFull(true)} disabled={!html} />
        <Button variant="ghost" size="sm" label="Page actions" icon={<MoreHorizontal size={15} />} onClick={menu.fromButton} />
      </div>
      {html ? <PageFrame html={html} page={blob} topic={topic} mode={mode} /> : missing ? <p className="muted page-card__missing">This page is no longer available.</p> : <div className="page-card__loading"><Spinner /></div>}
      {menu.at && <Menu items={items} at={menu.at} onClose={menu.close} />}
      {full && html && <PageViewer page={blob} topic={topic} title={title} onClose={() => setFull(false)} />}
    </div>
  );
}
