// Web Push: the service worker that shows the server's pushes, and this
// browser's subscription with the server's key.

/** Why this browser cannot take pushes, in the sentence Settings shows; undefined when it can. */
export function unsupported(): string | undefined {
  if ("serviceWorker" in navigator && "PushManager" in window && "Notification" in window) return undefined;
  const ios = /iPhone|iPad|iPod/.test(navigator.userAgent);
  const standalone = (navigator as Navigator & { standalone?: boolean }).standalone === true || matchMedia("(display-mode: standalone)").matches;
  if (ios && !standalone) return "On an iPhone, add Muxscope to the Home Screen first, then turn this on there.";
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

/** Calls `open` with the chat a clicked push names, as the service worker says. */
export function onOpen(open: (topic: string | undefined) => void) {
  navigator.serviceWorker?.addEventListener("message", (event: MessageEvent) => {
    const data = event.data as { type?: string; topic?: string | null } | undefined;
    if (data?.type === "muxscope-open") open(data.topic ?? undefined);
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
