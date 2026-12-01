// Home Screen pins: a pin's page full screen without the app around it (`/?pin=PAGE`),
// installable as its own web app, and Settings' list of the owner's pins.
import { AppWindow, Download, X } from "lucide-react";
import { useEffect, useState, useSyncExternalStore } from "react";
import { type HomePin, pageTitle, pinHeadTags, pinHref, pinLetter } from "../kit/pages";
import { store, useApp } from "../model/store";
import { Button, SectionLabel, Spinner } from "./common";
import { Opening, useOpened } from "./PageScreen";
import { PageFrame, SentPanel, useMode, usePage } from "./Pages";
import { UiIcon } from "./plugin/icons";

// MARK: Installing

/** The event Chromium fires when the open page could be installed; its `prompt` asks the owner. */
type InstallPrompt = Event & { prompt: () => Promise<void> };

let offered: InstallPrompt | undefined;
const hearers = new Set<() => void>();
const tell = () => hearers.forEach((hear) => hear());
// Listened for from the start: Chromium fires it once the pin's manifest is read.
window.addEventListener("beforeinstallprompt", (event) => {
  event.preventDefault();
  offered = event as InstallPrompt;
  tell();
});
window.addEventListener("appinstalled", () => {
  offered = undefined;
  tell();
});

/** The browser's offer to install the open pin, while it has one. */
function useInstallOffer(): InstallPrompt | undefined {
  return useSyncExternalStore(
    (hear) => {
      hearers.add(hear);
      return () => hearers.delete(hear);
    },
    () => offered,
  );
}

/** Whether this window is an installed web app, started from the Home Screen. */
function standalone(): boolean {
  return matchMedia("(display-mode: standalone)").matches || (navigator as Navigator & { standalone?: boolean }).standalone === true;
}

/**
 * The pin's Home Screen icon as a PNG data URL, the tile `/pin-icon.svg` draws:
 * iOS takes no SVG touch icon. Nothing when the browser cannot draw it.
 */
export function pinTouchIcon(title: string, size = 180): string | undefined {
  try {
    const canvas = document.createElement("canvas");
    canvas.width = canvas.height = size;
    const draw = canvas.getContext("2d");
    if (!draw) return undefined;
    const k = size / 512;
    draw.fillStyle = "#141518";
    draw.fillRect(0, 0, size, size);
    draw.fillStyle = "#ff4d5e";
    draw.fillRect(176 * k, 392 * k, 160 * k, 16 * k);
    draw.fillStyle = "#edeef0";
    draw.font = `600 ${260 * k}px -apple-system, system-ui, sans-serif`;
    draw.textAlign = "center";
    draw.textBaseline = "alphabetic";
    draw.fillText(pinLetter(title), 256 * k, 330 * k);
    return canvas.toDataURL("image/png");
  } catch {
    return undefined;
  }
}

/** The tags a pin's own web app takes from the document: they replace the app's own while the pin shows. */
const PIN_HEAD = 'link[rel="manifest"], link[rel="apple-touch-icon"], meta[name="apple-mobile-web-app-capable"], meta[name="mobile-web-app-capable"], meta[name="apple-mobile-web-app-title"], meta[name="apple-mobile-web-app-status-bar-style"]';

/** Names the document as the pin's web app while it shows: its manifest, title, metas, and touch icon. */
function usePinHead(page: string, title: string) {
  useEffect(() => {
    const head = document.head;
    const replaced = [...head.querySelectorAll(PIN_HEAD)];
    for (const tag of replaced) tag.remove();
    const added = pinHeadTags(page, title, pinTouchIcon(title)).map(({ tag, attrs }) => {
      const element = document.createElement(tag);
      for (const [name, value] of Object.entries(attrs)) element.setAttribute(name, value);
      head.append(element);
      return element;
    });
    const before = document.title;
    document.title = title;
    return () => {
      for (const element of added) element.remove();
      head.append(...replaced);
      document.title = before;
    };
  }, [page, title]);
}

// MARK: Full screen

/**
 * A Home Screen pin's page full screen, live as in its chat: saved state, changes,
 * and sends to the pin's chat, with the reply as the viewer shows it. A page not on
 * the Home Screen opens as `open` names it.
 */
export function PinScreen({ name }: { name: string }) {
  const pin = useApp((s) => s.homePins.find((p) => p.page === name));
  const opening = useOpened(name, !pin);
  const opened = opening.kind === "open" ? opening.page : undefined;
  const blob = pin?.blob ?? opened?.blob;
  // A pin sends to its chat, the root chat when it names none; a page off the Home Screen, where `open` says, or nowhere.
  const topic: string | null | undefined = pin ? pin.topic : opened?.topic;
  const known = pin?.title ?? opened?.title ?? pageTitle("", `${name}.html`);
  const [title, setTitle] = useState(known);
  useEffect(() => setTitle(known), [known]);
  usePinHead(name, title);
  const offer = useInstallOffer();
  // The chat it sends to, while it is there; else the chat list.
  const chat = useApp((s) => (topic === null ? undefined : topic === undefined ? "" : s.state.topics[topic] ? topic : undefined));
  const close = () => store.closePin(chat);
  return (
    <main className="pin-screen" aria-label={title}>
      <header className="pin-screen__bar">
        <Button variant="ghost" size="sm" label="Close" icon={<X size={18} />} onClick={close} />
        <h1 className="pin-screen__title">{title}</h1>
        {offer && !standalone() && (
          <Button size="sm" icon={<Download size={14} />} onClick={() => void offer.prompt().finally(() => ((offered = undefined), tell()))}>
            Install
          </Button>
        )}
      </header>
      {blob ? <PinnedPage key={blob} blob={blob} name={name} topic={topic} onTitle={setTitle} onOpenChat={close} /> : <Opening opening={opening} />}
    </main>
  );
}

function PinnedPage({ blob, name, topic, onTitle, onOpenChat }: { blob: string; name: string; topic: string | null | undefined; onTitle: (title: string) => void; onOpenChat: () => void }) {
  const page = { id: blob, fileName: `${name}.html` };
  const { html, missing } = usePage(blob);
  const mode = useMode();
  const [sent, setSent] = useState<string>();
  useEffect(() => {
    if (html) onTitle(pageTitle(html, page.fileName));
  }, [html, page.fileName, onTitle]);
  return (
    <>
      <div className="pin-screen__frame">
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
      {sent && topic !== null && <SentPanel key={sent} topic={topic} clientId={sent} onDismiss={() => setSent(undefined)} onOpenChat={onOpenChat} />}
    </>
  );
}

// MARK: Settings

/** Settings' list of the owner's Home Screen pins: each opens full screen, from where it installs, or comes off. */
export function HomeScreenPanel() {
  const pins = useApp((s) => s.homePins);
  return (
    <section className="panel" aria-label="Home Screen">
      <SectionLabel title="Home Screen" />
      {pins.length === 0 ? (
        <p className="small muted">Add a page or an app in use with Add to Home Screen in its viewer. It opens here full screen and installs as its own app.</p>
      ) : (
        <>
          {pins.map((pin) => (
            <HomePinRow key={pin.page} pin={pin} />
          ))}
          <p className="small muted">To install one, open it, then choose Install in your browser’s menu, or Share → Add to Home Screen on an iPhone.</p>
        </>
      )}
    </section>
  );
}

function HomePinRow({ pin }: { pin: HomePin }) {
  const [busy, setBusy] = useState(false);
  return (
    <div className="setting home-pin">
      {pin.icon ? <UiIcon icon={pin.icon} size={18} /> : <AppWindow size={18} aria-hidden />}
      <div className="setting__text">
        <strong>{pin.title}</strong>
        {pin.glance && <span className="small muted">{pin.glance}</span>}
      </div>
      <a className="btn btn--secondary btn--sm" href={pinHref(pin.page)} aria-label={`Open ${pin.title}`}>
        Open
      </a>
      <Button
        variant="ghost"
        size="sm"
        label={`Remove ${pin.title} from Home Screen`}
        icon={<X size={15} />}
        busy={busy}
        onClick={async () => {
          setBusy(true);
          await store.homeUnpin(pin.page);
          setBusy(false);
        }}
      />
    </div>
  );
}
