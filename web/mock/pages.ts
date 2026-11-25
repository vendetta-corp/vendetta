// Pages and timers: the `page` and `timer` requests.

import type { J } from "./base";
import { instanceTopic } from "./apps";
import { emit, later, out } from "./engine";
import { messages, pageBlobId, pageNameOf, pageStates, pageTitleOf, topics } from "./world";

export function handlePage(ws: any, frame: J) {
  const args = frame.args ?? {};
  const result = (fields: J) => later(() => out(ws, JSON.stringify({ type: "page_result", request: frame.request, ...fields })), 150);
  switch (frame.action) {
    case "pin": {
      const topic = topics[args.topic];
      const name = pageNameOf(args.blob);
      if (!topic || !name) return result({ ok: false, message: !topic ? "Only agent chats keep pins" : "That page is no longer available" });
      const pins: J[] = topic.pins ?? [];
      if (!pins.some((p) => p.page === name)) {
        if (pins.length >= 10) return result({ ok: false, message: "A chat keeps at most ten pinned pages" });
        topic.pins = [...pins, { page: name, title: pageTitleOf(args.blob), blob: pageBlobId(name) }];
      }
      emit({ type: "topic", topic });
      return result({ ok: true });
    }
    case "unpin": {
      const topic = topics[args.topic];
      if (!topic) return result({ ok: false, message: "Only agent chats keep pins" });
      const pins = (topic.pins ?? []).filter((p: J) => p.page !== args.page);
      if (pins.length) topic.pins = pins;
      else delete topic.pins;
      emit({ type: "topic", topic });
      return result({ ok: true });
    }
    case "open": {
      // A page by name, as `?page=` links name it: its current blob, title, and the chat it was sent in.
      const blobId = typeof args.page === "string" ? pageBlobId(args.page) : undefined;
      if (!blobId) return result({ ok: false, message: "No page has that name" });
      const carrier = messages.findLast((m) => m.topic && topics[m.topic] && m.blobs?.some((b: J) => pageNameOf(b.id) === args.page));
      return result({ ok: true, data: { blob: blobId, title: pageTitleOf(blobId), topic: carrier?.topic ?? instanceTopic(args.page) ?? null } });
    }
    case "load": {
      const name = pageNameOf(args.blob);
      if (!name) return result({ ok: false, message: "That page is no longer available" });
      return result({ ok: true, data: pageStates[name] ?? null });
    }
    case "save": {
      const name = pageNameOf(args.blob);
      if (!name) return result({ ok: false, message: "That page is no longer available" });
      if (Buffer.byteLength(JSON.stringify(args.data ?? null)) > 256 * 1024) return result({ ok: false, message: "A page's state is at most 256 KiB" });
      pageStates[name] = args.data ?? null;
      return result({ ok: true });
    }
  }
  return result({ ok: false, message: "Unknown page action" });
}

export function handleTimer(ws: any, frame: J) {
  // The owner cancels a running timer; an edit then shows it cancelled and nothing sounds.
  const message = messages.find((m) => m.timer?.id === frame.id);
  if (frame.action !== "cancel" || !message) return out(ws, JSON.stringify({ type: "timer_result", request: frame.request, ok: false, message: "No such timer" }));
  if (message.timer.state !== "running") return out(ws, JSON.stringify({ type: "timer_result", request: frame.request, ok: false, message: message.timer.state === "done" ? "That timer already rang" : "That timer was cancelled" }));
  message.timer = { ...message.timer, state: "cancelled" };
  message.edited = Date.now();
  out(ws, JSON.stringify({ type: "timer_result", request: frame.request, ok: true }));
  emit({ type: "edit", message });
  return;
}
