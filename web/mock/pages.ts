// Pages and timers: the `page` and `timer` requests.

import { type J, sockets } from "./base";
import { emit, later, out } from "./engine";
import { messages, pageBlobId, pageNameOf, pageStates, pageTitleOf, topics } from "./world";

/** Pages here that no chat's agent may show. */
const NOT_SHOWN = new Set(["mine"]);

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
      // `away~NAME`: page NAME of a worker out of reach, opened from a copy.
      const [name, copy] = typeof args.page === "string" && args.page.startsWith("away~") ? [args.page.slice(5), true] : [args.page, undefined];
      if (args.topic && NOT_SHOWN.has(name)) return result({ ok: false, reason: "page_not_shown", message: "This chat's agent has no page of that name." });
      const blobId = typeof name === "string" ? pageBlobId(name) : undefined;
      if (!blobId) return result({ ok: false, message: "No page has that name" });
      const carrier = messages.findLast((m) => m.topic && topics[m.topic] && m.blobs?.some((b: J) => pageNameOf(b.id) === name));
      return result({ ok: true, data: { blob: blobId, title: pageTitleOf(blobId), topic: carrier?.topic ?? args.topic ?? null, copy } });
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
      // Every other connection following it hears the save; this one does not.
      tellFollowers(name, ws);
      return result({ ok: true });
    }
    case "watch": {
      const name = pageNameOf(args.blob);
      if (!name) return result({ ok: false, message: "That page is no longer available" });
      const following = followed(ws);
      if (!following.has(name) && following.size >= 16) return result({ ok: false, message: "A connection follows at most 16 pages" });
      following.add(name);
      watches.push({ action: "watch", page: name });
      return result({ ok: true, data: { page: name, state: pageStates[name] ?? null } });
    }
    case "unwatch": {
      followed(ws).delete(String(args.page));
      watches.push({ action: "unwatch", page: String(args.page) });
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

/** The pages each connection follows (`watch`), by name. */
const followed = (ws: any): Set<string> => (ws.data.pageWatch ??= new Set<string>());
/** Every watch and unwatch the mock took, in order, for tests. */
export const watches: { action: string; page: string }[] = [];

/** `page_state` to each connection following `page` but `except`, with its saved value now. */
function tellFollowers(page: string, except?: any) {
  const frame = JSON.stringify({ type: "page_state", page, data: pageStates[page] ?? null });
  for (const ws of sockets) if (ws !== except && ws.data.authed && followed(ws).has(page)) out(ws, frame);
}

/** `POST /page-state?page=NAME` with JSON writes the page's state as an agent rewrites its file; `GET /page-watches` lists the watches. */
export async function pageStateRoute(request: Request, url: URL): Promise<Response | undefined> {
  if (url.pathname === "/page-watches") return Response.json(watches);
  if (url.pathname !== "/page-state" || request.method !== "POST") return undefined;
  const page = url.searchParams.get("page") ?? "";
  pageStates[page] = await request.json();
  tellFollowers(page);
  return new Response("ok");
}
