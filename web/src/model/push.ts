// Web Push: the service worker that shows the server's pushes, and this
// browser's subscription with the server's key.
import * as kit from "../kit/rust";
import { WORKER } from "./hosts";
import { Session } from "./session";

/** Why this browser cannot take pushes, in the sentence Settings shows; undefined when it can. */
export function unsupported(): string | undefined {
  if ("serviceWorker" in navigator && "PushManager" in window && "Notification" in window) return undefined;
  const ios = /iPhone|iPad|iPod/.test(navigator.userAgent);
  const standalone = (navigator as Navigator & { standalone?: boolean }).standalone === true || matchMedia("(display-mode: standalone)").matches;
  if (ios && !standalone) return "On an iPhone, add Vendetta to the Home Screen first, then turn this on there.";
  return "This browser has no push notifications.";
}

/** The service worker, registered once; it lives beside the page as `sw.js`. */
export async function registration(): Promise<ServiceWorkerRegistration> {
  const existing = await navigator.serviceWorker.getRegistration("./");
  if (existing?.active?.scriptURL === new URL(WORKER, location.href).href) return existing;
  await navigator.serviceWorker.register(WORKER, { scope: "./" });
  return navigator.serviceWorker.ready;
}

export function decodeKey(key: string): Uint8Array<ArrayBuffer> {
  const base64 = key.replace(/-/g, "+").replace(/_/g, "/").padEnd(Math.ceil(key.length / 4) * 4, "=");
  return Uint8Array.from(atob(base64), (char) => char.charCodeAt(0));
}

function sameKey(subscription: PushSubscription, key: Uint8Array): boolean {
  const own = subscription.options?.applicationServerKey;
  if (!own) return false;
  const bytes = new Uint8Array(own);
  return bytes.length === key.length && bytes.every((byte, index) => byte === key[index]);
}

/**
 * This browser's subscription for `key`: the one it has, or a new one when
 * it has none or one made with another key (the server's state was reset).
 */
export async function subscribe(key: string): Promise<PushSubscriptionJSON> {
  const manager = (await registration()).pushManager;
  const wanted = decodeKey(key);
  let subscription = await manager.getSubscription();
  if (subscription && !sameKey(subscription, wanted)) {
    await subscription.unsubscribe();
    subscription = null;
  }
  subscription ??= await manager.subscribe({ userVisibleOnly: true, applicationServerKey: wanted });
  return subscription.toJSON();
}

/** Where this browser's subscription is pushed to; undefined without one. */
export async function endpoint(): Promise<string | undefined> {
  const existing = await navigator.serviceWorker?.getRegistration("./");
  return (await existing?.pushManager.getSubscription())?.endpoint;
}

/** How long a server told over a connection of its own may take. */
const TELL_MS = 20_000;

/**
 * Turns this browser's pushes from `url` on or off over a connection made for that alone. Resolves
 * with the endpoint it was told, or `why` it takes none; rejects when it can't be reached.
 */
export async function tell(url: string, token: string, on: boolean): Promise<{ endpoint?: string; why?: string }> {
  let session: Session | undefined;
  let timer: ReturnType<typeof setTimeout> | undefined;
  try {
    return await new Promise((resolve, reject) => {
      timer = setTimeout(() => reject(new Error("No answer")), TELL_MS);
      let told: string | undefined;
      const greet = async (key: string | undefined) => {
        if (!on) return void session!.send({ type: "web_push_unsubscribe" });
        if (!key) return resolve({ why: "Web Push is turned off there." });
        const subscription = await subscribe(key);
        told = subscription.endpoint;
        if (!session!.send({ type: "web_push_subscribe", key, subscription })) throw new Error("The connection ended");
      };
      session = new Session({
        url,
        credentials: { kind: "token", token },
        resume: () => ({ epoch: "", seq: 0 }),
        liveDiffs: () => false,
        onState: (state) => state.kind === "refused" && resolve({ why: state.message }),
        onFrame: (frame) => {
          if (frame.type === "snapshot") greet((frame.features as { web_push_key?: string } | undefined)?.web_push_key).catch(reject);
          else if (frame.type === "web_push_registered") resolve({ endpoint: told });
          else if (frame.type === "web_push_unregistered") resolve({});
          else if (frame.type === "error") resolve({ why: String(frame.message) });
        },
      });
      session.start();
    });
  } finally {
    clearTimeout(timer);
    session?.stop();
  }
}

/** Ends this browser's subscription, if it has one. */
export async function unsubscribe(): Promise<void> {
  const existing = await navigator.serviceWorker?.getRegistration("./");
  const subscription = await existing?.pushManager.getSubscription();
  await subscription?.unsubscribe();
}

/**
 * The chat a push names. Each endpoint of a coordinator's fleet numbers its chats itself and
 * the coordinator pushes for the whole fleet, so `topic` may be another endpoint's id: its
 * `fleetKey`, the same on every endpoint, finds the chat first.
 */
export interface PushTarget {
  /** The sender's id for the chat; undefined for the root chat (Notices). */
  topic?: string;
  fleetKey?: string;
  /** The specific notice message ID to focus when opening Notices. */
  message?: string;
}

/** `#/push/<topic or root>[/<fleet key>][?m=<message>]`, as the service worker opens a page for a clicked push. */
export function parsePushLink(hash: string): PushTarget | undefined {
  const [path, query] = hash.split("?", 2);
  const match = /^#\/push\/([^/]+)(?:\/([^/]+))?$/.exec(path);
  if (!match) return undefined;
  const topic = decodeURIComponent(match[1]);
  const message = query ? new URLSearchParams(query).get("m") ?? undefined : undefined;
  return {
    topic: topic === "root" ? undefined : topic,
    fleetKey: match[2] ? decodeURIComponent(match[2]) : undefined,
    ...(message ? { message } : {}),
  };
}

/** That address for `target`. */
export const pushLink = ({ topic, fleetKey, message }: PushTarget): string =>
  `#/push/${topic ? encodeURIComponent(topic) : "root"}${fleetKey ? `/${encodeURIComponent(fleetKey)}` : ""}${message ? `?m=${encodeURIComponent(message)}` : ""}`;

/** Calls `open` with the chat a clicked push names, as the service worker says. */
export function onOpen(open: (target: PushTarget) => void) {
  navigator.serviceWorker?.addEventListener("message", (event: MessageEvent) => {
    const data = event.data as { type?: string; topic?: string | null; fleetKey?: string | null; message?: string | null } | undefined;
    if (data?.type === "vendetta-open") open({ topic: data.topic ?? undefined, fleetKey: data.fleetKey ?? undefined, ...(data.message ? { message: data.message } : {}) });
  });
}

/** Answers the service worker, which asks the page in front whether it shows a push itself. */
export function onAsked(shows: (target: PushTarget) => boolean) {
  navigator.serviceWorker?.addEventListener("message", (event: MessageEvent) => {
    const data = event.data as { type?: string; topic?: string | null; fleetKey?: string | null } | undefined;
    if (data?.type === "vendetta-shows") event.ports[0]?.postMessage(shows({ topic: data.topic ?? undefined, fleetKey: data.fleetKey ?? undefined }));
  });
}

/** Notices a read or an answer makes stale: a chat's up to a message, or one message. */
export interface Cleared {
  topic: string | null;
  upto?: string;
  message?: string;
}

/** Whether a shown notice, by its data, is one `clear` removes (`crates/kit/src/push.rs`). */
export function cleared(data: { topic?: string | null; message?: string | null }, clear: Cleared): boolean {
  return kit.pushCleared(data.topic ?? undefined, data.message ?? undefined, clear.topic ?? undefined, clear.upto, clear.message);
}

/**
 * Closes the service worker's notices that reads and answers here or anywhere
 * made stale. Browsers must show every push, so the server sends them no clear;
 * an open page closes them as the events arrive.
 */
export async function closeShown(clears: Cleared[]): Promise<void> {
  if (!clears.length) return;
  const registration = await navigator.serviceWorker?.getRegistration("./");
  for (const shown of (await registration?.getNotifications()) ?? []) {
    if (clears.some((clear) => cleared(shown.data ?? {}, clear))) shown.close();
  }
}
