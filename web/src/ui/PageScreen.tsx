// A pages-folder page opened by name (`page_view`), as a plugin's page opens an
// app in use: the page with its chat beside it on a wide window, under it as a
// sheet on a narrow one. A preview runs with sending and saving off and no chat.
import { ChevronUp, Download, Pin as PinIcon, PinOff } from "lucide-react";
import { useEffect, useState } from "react";
import { displayName, rowPreview } from "../kit/chatState";
import { type OpenedPage, parseOpened, pageTitle } from "../kit/pages";
import { store, useApp } from "../model/store";
import { Chat } from "./Chat";
import { Button, Spinner, cx } from "./common";
import { PageFrame, SaveAsApp, download, useMode, usePage, usePin } from "./Pages";

export type Opening = { kind: "loading" } | { kind: "open"; page: OpenedPage } | { kind: "failed"; message: string };

/** What `open` answers for the page, asked again whenever the link comes back before it opened; never while not `wanted`. `topic`: the chat it opens from. */
export function useOpened(name: string, wanted = true, topic?: string): Opening {
  const online = useApp((s) => s.link.kind === "online");
  const [opening, setOpening] = useState<Opening>({ kind: "loading" });
  const opened = opening.kind === "open";
  useEffect(() => {
    if (!online || opened || !wanted) return;
    let alive = true;
    void store.call("page", "open", { page: name, ...(topic ? { topic } : {}) }, 20).then((outcome) => {
      if (!alive || outcome.kind === "uncertain") return;
      const page = outcome.kind === "done" ? parseOpened(name, outcome.value) : undefined;
      setOpening(page ? { kind: "open", page } : { kind: "failed", message: outcome.kind === "failed" ? outcome.message : "The server sent a page this client cannot open" });
    });
    return () => {
      alive = false;
    };
  }, [name, online, opened, wanted, topic]);
  return opening;
}

/** `chatHint`: the chat messaging named for the page (an app in use), which it opens from. */
export function PageScreen({ name, preview = false, chatHint, narrow }: { name: string; preview?: boolean; chatHint?: string; narrow: boolean }) {
  const opening = useOpened(name, true, preview ? undefined : chatHint);
  const opened = opening.kind === "open" ? opening.page : undefined;
  // A preview has no chat; a page with none cannot send.
  const topic = preview ? null : (opened?.topic ?? null);
  const known = useApp((s) => (topic ? !!s.state.topics[topic] : false));
  const chat = topic !== null && known ? topic : undefined;
  const [sheet, setSheet] = useState(false);
  // The chat counts as read while it shows: beside the page, or as the open sheet.
  const showing = chat !== undefined && (!narrow || sheet) ? chat : undefined;
  useEffect(() => {
    store.setPageViewChat(showing);
    return () => store.setPageViewChat(undefined);
  }, [showing]);
  const title = opened?.title ?? pageTitle("", `${name}.html`);
  return (
    <main className={cx("screen page-view", narrow && "is-narrow", chat && "has-chat")} aria-label={title}>
      {opened ? <ViewedPage page={opened} topic={topic} chat={chat} preview={preview} onDrafted={() => setSheet(true)} /> : <Opening opening={opening} />}
      {chat && !narrow && (
        <aside className="page-view__chat" aria-label="Chat">
          <Chat key={chat} topic={chat} inspector={false} beside={{}} />
        </aside>
      )}
      {chat && narrow && (sheet ? (
        <aside className="page-view__sheet" aria-label="Chat">
          <Chat key={chat} topic={chat} inspector={false} beside={{ onClose: () => setSheet(false) }} />
        </aside>
      ) : (
        <ChatPeek topic={chat} onOpen={() => setSheet(true)} />
      ))}
    </main>
  );
}

export function Opening({ opening }: { opening: Opening }) {
  return (
    <div className="page-view__main">
      {opening.kind === "failed" ? (
        <p className="muted page-card__missing" role="alert">
          {opening.message}
        </p>
      ) : (
        <div className="page-card__loading">
          <Spinner label="Opening the page" />
        </div>
      )}
    </div>
  );
}

/** The page's bar, its pin and download, and the page itself. */
function ViewedPage({ page, topic, chat, preview, onDrafted }: { page: OpenedPage; topic: string | null; chat?: string; preview: boolean; onDrafted: () => void }) {
  const ref = { id: page.blob, fileName: `${page.name}.html` };
  const { url, html, missing } = usePage(page.blob);
  const mode = useMode();
  const pin = usePin(chat, ref);
  const title = html ? pageTitle(html, ref.fileName) : page.title;
  return (
    <div className="page-view__main">
      <header className="screen__head page-view__head">
        <div className="page-view__titles">
          <h1>{title}</h1>
          {preview && <p className="page-view__note">Preview: what you do here is not sent or saved</p>}
          {page.note && <p className="page-view__note">{page.note}</p>}
        </div>
        <div className="page-view__actions">
          {pin.canPin && (
            <Button variant="ghost" size="sm" label={pin.pinned ? "Unpin from chat" : "Pin to chat"} icon={pin.pinned ? <PinOff size={16} /> : <PinIcon size={16} />} onClick={pin.toggle} busy={pin.busy} pressed={pin.pinned} />
          )}
          {url && <Button variant="ghost" size="sm" label="Download page" icon={<Download size={16} />} onClick={() => download(url, ref.fileName)} />}
          {chat && !preview && <SaveAsApp name={page.name} title={title} topic={chat} onSaved={onDrafted} />}
        </div>
      </header>
      <div className="page-view__frame">
        {html ? (
          <PageFrame html={html} page={ref} topic={topic} full mode={mode} preview={preview} />
        ) : missing ? (
          <p className="muted page-card__missing">This page is no longer available.</p>
        ) : (
          <div className="page-card__loading">
            <Spinner label="Opening the page" />
          </div>
        )}
      </div>
    </div>
  );
}

/** A narrow window's chat, folded under the page: its agent and newest line; a tap opens the sheet. */
function ChatPeek({ topic, onOpen }: { topic: string; onOpen: () => void }) {
  const name = useApp((s) => (s.view.topics[topic]?.master ? "Master" : displayName(s.state, topic)));
  const line = useApp((s) => rowPreview(s.state, topic, s.view.topics[topic]?.state ?? "idle"));
  return (
    <button type="button" className="page-view__peek" onClick={onOpen} aria-label={`Chat with ${name}`}>
      <span className="page-view__peek-text">
        <span className="page-view__peek-name">{name}</span>
        {line && <span className="page-view__peek-line">{line}</span>}
      </span>
      <ChevronUp size={18} aria-hidden />
    </button>
  );
}
