// The web client's service worker: it shows the server's Web Push notices,
// as the iPhone app shows its pushes, and those a page shows itself where no push
// comes; a click opens the chat. It also keeps a
// copy of the app, which opens while the server of the page is off.

// The build writes these three (vite.config.ts), so each build is a new worker:
const BUILD = "";
/** the app's files, kept together as one set; */
const APP = [];
/** and those only voice needs, large ones, each kept once used. */
const LATER = [];
/** Vite's dev server lists none, and there it keeps nothing. */
const KEEP = APP.length > 0;

const CACHE = `app-${BUILD}`;
const VOICE = "voice";
const ROOT = new URL("./", self.location.href);
/** How long the server may take to send the page before the kept one opens. */
const WAIT = 2500;

self.addEventListener("install", (event) => {
  self.skipWaiting();
  if (KEEP) event.waitUntil(keep());
});

self.addEventListener("activate", (event) =>
  event.waitUntil(
    (async () => {
      if (KEEP) await clean();
      await self.clients.claim();
    })(),
  ),
);

/** Keeps this build's files, all or none: failing leaves the earlier worker and its set. */
async function keep() {
  const cache = await caches.open(CACHE);
  try {
    await fill(cache);
  } catch (error) {
    // An empty set, or a mixed one, must not count as this browser's last.
    await caches.delete(CACHE);
    throw error;
  }
}

async function fill(cache) {
  await cache.addAll(APP.map((file) => new Request(new URL(file, ROOT), { cache: file.startsWith("assets/") ? "default" : "reload" })));
  // An update while they came gives another build's page, whose script is not in this set.
  const page = await (await cache.match(ROOT)).text();
  if ([...page.matchAll(/"\.\/(assets\/[^"]+)"/g)].some(([, file]) => !APP.includes(file))) throw new Error("The app changed while it was kept");
}

/** Drops older sets but the last whole one, whose page may still be open, and voice files of older builds. */
async function clean() {
  const older = (await caches.keys()).filter((name) => name.startsWith("app-") && name !== CACHE);
  let last;
  // One without its page was cut short as it was filled.
  for (const name of older) if (await (await caches.open(name)).match(ROOT)) last = name;
  await Promise.all(older.filter((name) => name !== last).map((name) => caches.delete(name)));
  const voice = await caches.open(VOICE);
  for (const request of await voice.keys()) if (!LATER.includes(nameOf(request))) await voice.delete(request);
}

/** A file's name as the lists have it. */
const nameOf = (request) => request.url.slice(ROOT.href.length).split(/[?#]/)[0];

self.addEventListener("fetch", (event) => {
  const { request } = event;
  if (!KEEP || request.method !== "GET" || !request.url.startsWith(ROOT.href)) return;
  const name = nameOf(request);
  if (request.mode === "navigate") {
    if (name === "" || name === "index.html") event.respondWith(page(request));
  } else if (name.startsWith("assets/")) event.respondWith(asset(request, name));
});

/** The page from the server, so an update shows at once; the kept one when it does not come. */
async function page(request) {
  const kept = await (await caches.open(CACHE)).match(ROOT);
  const served = fetch(request);
  if (!kept) return served;
  return Promise.race([
    served.then(
      (answer) => (answer.ok ? answer : kept),
      () => kept,
    ),
    new Promise((resolve) => setTimeout(resolve, WAIT, kept)),
  ]);
}

/** A file whose name changes with its content: the kept one, from whichever set has it. */
async function asset(request, name) {
  const kept = await caches.match(request.url);
  if (kept) return kept;
  const served = await fetch(request);
  if (served.ok && LATER.includes(name)) {
    const copy = served.clone();
    // A full disk costs only the copy.
    await caches.open(VOICE).then((voice) => voice.put(request.url, copy)).catch(() => {});
  }
  return served;
}

/** The page's route for a clicked push: its chat (the root chat's topic is null) and the chat's fleet key, which the page opens it by. */
function route(topic, fleetKey, message, server) {
  const named = new URLSearchParams({ ...(!topic && message ? { m: message } : {}), ...(server ? { s: server } : {}) }).toString();
  return `#/push/${topic ? encodeURIComponent(topic) : "root"}${fleetKey ? `/${encodeURIComponent(fleetKey)}` : ""}${named ? `?${named}` : ""}`;
}

/** A tab in front: like the iPhone app open, it shows the notice in the page, or nothing in that chat. */
function inFront(client) {
  return client.focused && client.visibilityState === "visible";
}

/** How long a page may take to say whether it shows a push. */
const ASK = 400;

/**
 * Whether the page in `client` shows the push itself: it may be on another server than the push came
 * from. One that does not answer shows nothing.
 */
function shows(client, target) {
  return new Promise((resolve) => {
    const { port1, port2 } = new MessageChannel();
    port1.onmessage = (event) => resolve(event.data === true);
    setTimeout(resolve, ASK, false);
    client.postMessage({ type: "vendetta-shows", ...target }, [port2]);
  });
}

/** The clients whose page shows the push itself. */
async function showing(clients, target) {
  const answers = await Promise.all(clients.map((client) => shows(client, target)));
  return clients.filter((_, index) => answers[index]);
}

/** Shows the unread count on the app's icon, or none. */
function badge(count) {
  if (typeof count !== "number") return;
  if (count > 0) self.navigator.setAppBadge?.(count).catch(() => {});
  else self.navigator.clearAppBadge?.().catch(() => {});
}

/** What a notice is about: a push's, or a page's, which names its server too. */
function targetOf(notice) {
  return {
    topic: typeof notice.topic === "string" ? notice.topic : null,
    fleetKey: typeof notice.fleet_key === "string" ? notice.fleet_key : null,
    ...(typeof notice.server === "string" ? { server: notice.server } : {}),
  };
}

/** The messages shown, kept so each shows once: several tabs and a push may bring it, and this worker stops when idle. */
const SHOWN = "shown";
const REMEMBERED = 200;

/** Whether the message's notice was shown. A store that fails knows of none: a second copy beats none. */
async function wasShown(key) {
  try {
    return !!(await (await caches.open(SHOWN)).match(key));
  } catch {
    return false;
  }
}

async function remember(key) {
  try {
    const shown = await caches.open(SHOWN);
    await shown.put(key, new Response(""));
    const kept = await shown.keys();
    await Promise.all(kept.slice(0, -REMEMBERED).map((old) => shown.delete(old)));
  } catch {
    // It shows again if brought again.
  }
}

/** Shows a notice, unless a tab in front shows it itself or its message was shown. */
async function present(notice) {
  const target = targetOf(notice);
  const { topic, fleetKey, server } = target;
  const message = typeof notice.message === "string" ? notice.message : null;
  const windows = await self.clients.matchAll({ type: "window", includeUncontrolled: true });
  badge(notice.badge);
  const key = message && new URL(`${SHOWN}/${encodeURIComponent(`${fleetKey ?? topic ?? "root"} ${message}`)}`, ROOT).href;
  if (key && (await wasShown(key))) return;
  if ((await showing(windows.filter(inFront), target)).length) return;
  await self.registration.showNotification(notice.title || "Vendetta", {
    body: notice.body || "New message",
    // A chat's newer message replaces its older one.
    tag: notice.alert ? `vendetta-alert-${message ?? Date.now()}` : `vendetta-${topic ?? "root"}`,
    renotify: !notice.alert,
    // Only what needs the owner rings, as on the iPhone; a server that does not say rings.
    silent: notice.rings === false,
    requireInteraction: notice.alert === "alarm",
    data: { topic, fleetKey, message, ...(server ? { server } : {}) },
  });
  if (key) await remember(key);
}

/** One notice at a time, so a second copy of a message finds the first one shown. */
let turn = Promise.resolve();
function inTurn(notice) {
  turn = turn.catch(() => {}).then(() => present(notice));
  return turn;
}

self.addEventListener("push", (event) => {
  let notice;
  try {
    notice = event.data.json();
  } catch {
    notice = {};
  }
  event.waitUntil(inTurn(notice));
});

self.addEventListener("message", (event) => {
  if (event.data?.type === "vendetta-notice") event.waitUntil(inTurn(event.data.notice));
});

self.addEventListener("notificationclick", (event) => {
  event.notification.close();
  const topic = event.notification.data?.topic ?? null;
  const fleetKey = event.notification.data?.fleetKey ?? null;
  const message = event.notification.data?.message ?? null;
  const server = event.notification.data?.server;
  const target = { topic, fleetKey, ...(server ? { server } : {}) };
  event.waitUntil(
    (async () => {
      const all = await self.clients.matchAll({ type: "window", includeUncontrolled: true });
      // A tab on the server it came from, before one that would leave its own for it; idle or not.
      const own = await showing(all, { ...target, click: true });
      const windows = own.length ? own : all;
      const client = windows.find((candidate) => candidate.focused) ?? windows[0];
      if (client) {
        client.postMessage({ type: "vendetta-open", ...target, message });
        // The browser may refuse focus; the chat opens either way.
        await client.focus().catch(() => {});
        return;
      }
      await self.clients.openWindow(new URL(route(topic, fleetKey, message, server), self.registration.scope).href);
    })(),
  );
});
