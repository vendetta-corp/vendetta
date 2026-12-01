// Web Push: the service worker that shows the server's pushes, and this
// browser's subscription with the server's key.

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
  if (existing?.active?.scriptURL.endsWith("/sw.js")) return existing;
  await navigator.serviceWorker.register("./sw.js", { scope: "./" });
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
  /** The sender's id for the chat; undefined for the root chat. */
  topic?: string;
  fleetKey?: string;
}

/** Where a push leads among the chats listed here: `{topic}` to open (undefined, the root chat), or "wait" while its chat is not listed. */
export function resolvePush(target: PushTarget, topics: Record<string, { id: string; fleetKey?: string }>): { topic?: string } | "wait" {
  if (!target.topic && !target.fleetKey) return {};
  if (target.fleetKey) {
    for (const topic of Object.values(topics)) if (topic.fleetKey === target.fleetKey) return { topic: topic.id };
  }
  const byId = target.topic ? topics[target.topic] : undefined;
  // The same id names another conversation when its key differs.
  if (!byId || (target.fleetKey && byId.fleetKey)) return "wait";
  return { topic: byId.id };
}

/** `#/push/<topic or root>[/<fleet key>]`, as the service worker opens a page for a clicked push. */
export function parsePushLink(hash: string): PushTarget | undefined {
  const match = /^#\/push\/([^/]+)(?:\/([^/]+))?$/.exec(hash);
  if (!match) return undefined;
  const topic = decodeURIComponent(match[1]);
  return { topic: topic === "root" ? undefined : topic, fleetKey: match[2] ? decodeURIComponent(match[2]) : undefined };
}

/** Calls `open` with the chat a clicked push names, as the service worker says. */
export function onOpen(open: (target: PushTarget) => void) {
  navigator.serviceWorker?.addEventListener("message", (event: MessageEvent) => {
    const data = event.data as { type?: string; topic?: string | null; fleetKey?: string | null } | undefined;
    if (data?.type === "vendetta-open") open({ topic: data.topic ?? undefined, fleetKey: data.fleetKey ?? undefined });
  });
}

/** Notices a read or an answer makes stale: a chat's up to a message, or one message. */
export interface Cleared {
  topic: string | null;
  upto?: string;
  message?: string;
}

/** Whether a shown notice, by its data, is one `clear` removes. */
export function cleared(data: { topic?: string | null; message?: string | null }, clear: Cleared): boolean {
  if ((data.topic ?? null) !== (clear.topic ?? null)) return false;
  if (clear.message) return data.message === clear.message;
  if (!clear.upto) return false;
  // A notice that names no message is the chat's older kind: it goes with the chat.
  return !data.message || BigInt(data.message) <= BigInt(clear.upto);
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
