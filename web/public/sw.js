// The web client's service worker: it shows the server's Web Push notices,
// as the iPhone app shows its pushes, and a click opens the chat. It caches
// nothing; the page loads as it always does.

self.addEventListener("install", () => self.skipWaiting());
self.addEventListener("activate", (event) => event.waitUntil(self.clients.claim()));

/** The page's route for a chat; the root chat's topic is null. */
function route(topic) {
  return topic ? `#/topic/${encodeURIComponent(topic)}` : "#/root";
}

/** A tab in front: like the iPhone app open, it shows the notice in the page, or nothing in that chat. */
function inFront(client) {
  return client.focused && client.visibilityState === "visible";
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
  event.waitUntil(
    (async () => {
      const windows = await self.clients.matchAll({ type: "window", includeUncontrolled: true });
      badge(notice.badge);
      if (windows.some(inFront)) return;
      await self.registration.showNotification(notice.title || "Vendetta", {
        body: notice.body || "New message",
        // A chat's newer message replaces its older one, as the page's own notifications do.
        tag: notice.alert ? `vendetta-alert-${Date.now()}` : `vendetta-${topic ?? "root"}`,
        renotify: !notice.alert,
        requireInteraction: notice.alert === "alarm",
        data: { topic, message: typeof notice.message === "string" ? notice.message : null },
      });
    })(),
  );
});

self.addEventListener("notificationclick", (event) => {
  event.notification.close();
  const topic = event.notification.data?.topic ?? null;
  event.waitUntil(
    (async () => {
      const windows = await self.clients.matchAll({ type: "window", includeUncontrolled: true });
      const client = windows.find((candidate) => candidate.focused) ?? windows[0];
      if (client) {
        client.postMessage({ type: "vendetta-open", topic });
        // The browser may refuse focus; the chat opens either way.
        await client.focus().catch(() => {});
        return;
      }
      await self.clients.openWindow(new URL(route(topic), self.registration.scope).href);
    })(),
  );
});
