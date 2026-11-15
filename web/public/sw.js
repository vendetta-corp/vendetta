// The web client's service worker: it shows the server's Web Push notices,
// as the iPhone app shows its pushes, and a click opens the chat. It caches
// nothing; the page loads as it always does.

self.addEventListener("install", () => self.skipWaiting());
self.addEventListener("activate", (event) => event.waitUntil(self.clients.claim()));

/** The page's route for a chat; the root chat's topic is null. */
function route(topic) {
  return topic ? `#/topic/${encodeURIComponent(topic)}` : "#/root";
}

/** A focused tab showing that chat: like the iPhone app in front on it, it shows nothing. */
function viewing(client, topic) {
  return client.focused && client.visibilityState === "visible" && new URL(client.url).hash === route(topic);
}

/** Shows the unread count on the app's icon, or none. */
function badge(count) {
  if (typeof count !== "number") return;
  if (count > 0) self.navigator.setAppBadge?.(count).catch(() => {});
  else self.navigator.clearAppBadge?.().catch(() => {});
}

/** Whether a shown notice, by its data, is one a clear removes: its chat read past it, or it answered. */
function cleared(data, clear) {
  if ((data.topic ?? null) !== (clear.topic ?? null)) return false;
  if (clear.message) return data.message === clear.message;
  if (!clear.upto) return false;
  // A chat's notice is replaced by its newer one, so a read past the newest clears it.
  return !data.message || BigInt(data.message) <= BigInt(clear.upto);
}

self.addEventListener("push", (event) => {
  let notice;
  try {
    notice = event.data.json();
  } catch {
    notice = {};
  }
  const topic = typeof notice.topic === "string" ? notice.topic : null;
  if (Array.isArray(notice.clear)) {
    // A read here or anywhere, or an answer: those notices are done, and the badge follows.
    event.waitUntil(
      (async () => {
        badge(notice.badge);
        for (const shown of await self.registration.getNotifications()) {
          if (notice.clear.some((clear) => cleared(shown.data ?? {}, clear))) shown.close();
        }
      })(),
    );
    return;
  }
  event.waitUntil(
    (async () => {
      const windows = await self.clients.matchAll({ type: "window", includeUncontrolled: true });
      badge(notice.badge);
      if (windows.some((client) => viewing(client, topic))) return;
      await self.registration.showNotification(notice.title || "Muxscope", {
        body: notice.body || "New message",
        // A chat's newer message replaces its older one, as the page's own notifications do.
        tag: notice.alert ? `muxscope-alert-${Date.now()}` : `muxscope-${topic ?? "root"}`,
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
        client.postMessage({ type: "muxscope-open", topic });
        // The browser may refuse focus; the chat opens either way.
        await client.focus().catch(() => {});
        return;
      }
      await self.clients.openWindow(new URL(route(topic), self.registration.scope).href);
    })(),
  );
});
