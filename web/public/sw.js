// The web client's service worker: it shows the server's Web Push notices,
// as the iPhone app shows its pushes, and a click opens the chat. It also keeps a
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
function route(topic, fleetKey) {
  return `#/push/${topic ? encodeURIComponent(topic) : "root"}${fleetKey ? `/${encodeURIComponent(fleetKey)}` : ""}`;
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
function shows(client, topic, fleetKey) {
  return new Promise((resolve) => {
    const { port1, port2 } = new MessageChannel();
    port1.onmessage = (event) => resolve(event.data === true);
    setTimeout(resolve, ASK, false);
    client.postMessage({ type: "vendetta-shows", topic, fleetKey }, [port2]);
  });
}

/** The clients whose page shows the push itself. */
async function showing(clients, topic, fleetKey) {
  const answers = await Promise.all(clients.map((client) => shows(client, topic, fleetKey)));
  return clients.filter((_, index) => answers[index]);
}

/** Shows the unread count on the app's icon, or none. */
function badge(count) {
  if (typeof count !== "number") return;
  if (count > 0) self.navigator.setAppBadge?.(count).catch(() => {});
  else self.navigator.clearAppBadge?.().catch(() => {});
}

self.addEventListener("push", (event) => {
  let notice;
  try {
    notice = event.data.json();
  } catch {
    notice = {};
  }
  const topic = typeof notice.topic === "string" ? notice.topic : null;
  const fleetKey = typeof notice.fleet_key === "string" ? notice.fleet_key : null;
  event.waitUntil(
    (async () => {
      const windows = await self.clients.matchAll({ type: "window", includeUncontrolled: true });
      badge(notice.badge);
      if ((await showing(windows.filter(inFront), topic, fleetKey)).length) return;
      await self.registration.showNotification(notice.title || "Vendetta", {
        body: notice.body || "New message",
        // A chat's newer message replaces its older one, as the page's own notifications do.
        tag: notice.alert ? `vendetta-alert-${Date.now()}` : `vendetta-${topic ?? "root"}`,
        renotify: !notice.alert,
        // Only what needs the owner rings, as on the iPhone; a server that does not say rings.
        silent: notice.rings === false,
        requireInteraction: notice.alert === "alarm",
        data: { topic, fleetKey, message: typeof notice.message === "string" ? notice.message : null },
      });
    })(),
  );
});

self.addEventListener("notificationclick", (event) => {
  event.notification.close();
  const topic = event.notification.data?.topic ?? null;
  const fleetKey = event.notification.data?.fleetKey ?? null;
  const message = event.notification.data?.message ?? null;
  event.waitUntil(
    (async () => {
      const all = await self.clients.matchAll({ type: "window", includeUncontrolled: true });
      // A tab on the server it came from, before one that would leave its own for it.
      const own = await showing(all, topic, fleetKey);
      const windows = own.length ? own : all;
      const client = windows.find((candidate) => candidate.focused) ?? windows[0];
      if (client) {
        client.postMessage({ type: "vendetta-open", topic, fleetKey, message });
        // The browser may refuse focus; the chat opens either way.
        await client.focus().catch(() => {});
        return;
      }
      const target = route(topic, fleetKey) + (!topic && message ? `?m=${encodeURIComponent(message)}` : "");
      await self.clients.openWindow(new URL(target, self.registration.scope).href);
    })(),
  );
});
