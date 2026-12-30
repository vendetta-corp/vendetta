// Agent pages and timers: pins, a linked page, a page's saved state, and cancelling a timer.

import { parseOpened } from "../../kit/pages";
import { type AppStore, type PageStateListener, type RequestOutcome } from "../store";

export class PagesSlice {
  // MARK: Pages

  /** Pins a page to its chat; the chat's topic event brings the pin. False after a failure, which is a toast. */
  async pinPage(this: AppStore, topic: string, blob: string): Promise<boolean> {
    return pageChange(this, "pin", { topic, blob }, "Pinned to this chat");
  }

  /** Removes a page's pin by its name; the chat's topic event shows it gone. */
  async unpinPage(this: AppStore, topic: string, page: string): Promise<boolean> {
    return pageChange(this, "unpin", { topic, page }, "Unpinned");
  }

  /**
   * Opens a page by name full size, bound to the chat it was sent in, as a
   * link in a message asks. `from`: the chat the link is in; one the server says
   * is to no page of that chat's opens as any other web link.
   */
  async openPageLink(this: AppStore, name: string, from?: { topic?: string; href: string; preview?: boolean }): Promise<boolean> {
    if (this.openingLink) return false;
    this.openingLink = true;
    const outcome = await this.call("page", "open", { page: name, ...(from?.topic ? { topic: from.topic } : {}) }, 20);
    this.openingLink = false;
    if (outcome.kind === "uncertain") return false;
    if (from && outcome.kind === "failed" && outcome.reason === "page_not_shown") {
      window.open(from.href, "_blank", "noopener,noreferrer");
      return false;
    }
    const opened = outcome.kind === "done" ? parseOpened(name, outcome.value) : undefined;
    if (!opened) {
      this.showToast(outcome.kind === "failed" ? outcome.message : "The server sent a page this client cannot open", true);
      return false;
    }
    if (from?.preview) {
      this.show({ kind: "page_view", page: name, preview: true });
      return true;
    }
    this.linkedPage = opened;
    this.changed();
    return true;
  }

  /** Whether a web link points at this app or the server it pairs with, as agents link pages. */
  isOwnOrigin(this: AppStore, origin: string): boolean {
    if (origin === location.origin) return true;
    return [this.server?.replace(/^ws/, "http"), this.webBase].some((own) => !!own && URL.parse(own)?.origin === origin);
  }

  closeLinkedPage(this: AppStore) {
    this.linkedPage = undefined;
    this.changed();
  }

  /** Cancels an agent's running timer; its message's edit then shows it cancelled. False after a failure, which is a toast. */
  async cancelTimer(this: AppStore, id: string): Promise<boolean> {
    const outcome = await this.request({ type: "timer", action: "cancel", id }, 20);
    if (outcome.kind === "done") return true;
    this.showToast(outcome.kind === "uncertain" ? `${outcome.message} The timer may still ring.` : outcome.message, true);
    return false;
  }

  /** A page's saved state, `null` before it saved any. */
  loadPageState(this: AppStore, blob: string): Promise<RequestOutcome> {
    return this.call("page", "load", { blob }, 20);
  }

  /**
   * Replaces a page's saved state, which the agent and every device see. Others showing
   * the page here (`name`) hear it at once, but `from`: the server tells only other devices.
   */
  async savePageState(this: AppStore, blob: string, data: unknown, name?: string, from?: PageStateListener): Promise<RequestOutcome> {
    const outcome = await this.call("page", "save", { blob, data }, 20);
    const watched = name ? this.pageWatch.get(name) : undefined;
    if (outcome.kind === "done" && watched) {
      watched.last = JSON.stringify(data ?? null);
      for (const listener of watched.listeners) if (listener !== from) listener(data ?? null);
    }
    return outcome;
  }

  /**
   * Follows a page's saved state while it shows (`watch`): `listener` hears each new value
   * the agent or another device writes. The returned function stops it; the last one
   * showing the page unwatches it.
   */
  watchPageState(this: AppStore, name: string, blob: string, listener: PageStateListener): () => void {
    let watched = this.pageWatch.get(name);
    if (!watched) {
      watched = { blob, listeners: new Set() };
      this.pageWatch.set(name, watched);
      if (this.link.kind === "online") void watchOne(this, name);
    }
    watched.listeners.add(listener);
    return () => {
      const now = this.pageWatch.get(name);
      if (!now?.listeners.delete(listener) || now.listeners.size) return;
      this.pageWatch.delete(name);
      // Frames keep their order on a connection, so this follows a watch still unanswered.
      if (this.link.kind === "online") void this.call("page", "unwatch", { page: name }, 20);
    };
  }

  /** A `page_state` frame: those showing the page hear its new value. */
  pageStateHeard(this: AppStore, frame: Record<string, unknown>) {
    const watched = typeof frame.page === "string" ? this.pageWatch.get(frame.page) : undefined;
    if (!watched) return;
    const value = frame.data ?? null;
    watched.last = JSON.stringify(value);
    for (const listener of watched.listeners) listener(value);
  }

  /** Follows every shown page again on a new connection. */
  rewatchPages(this: AppStore) {
    for (const [name, watched] of this.pageWatch) {
      watched.on = false;
      void watchOne(this, name);
    }
  }
}

async function pageChange(store: AppStore, action: "pin" | "unpin", args: Record<string, string>, success: string): Promise<boolean> {
  const outcome = await store.call("page", action, args, 20);
  if (outcome.kind === "done") {
    store.showToast(success);
    return true;
  }
  store.showToast(outcome.kind === "uncertain" ? `${outcome.message} Check the chat's pins.` : outcome.message, true);
  return false;
}

/** Asks to follow one page; its answer's value, when it differs from the last heard, reaches those showing it. */
async function watchOne(store: AppStore, name: string) {
  const watched = store.pageWatch.get(name);
  if (!watched) return;
  const outcome = await store.call("page", "watch", { blob: watched.blob }, 20);
  // A server without it answers no: the page goes without changes.
  if (outcome.kind !== "done" || store.pageWatch.get(name) !== watched) return;
  watched.on = true;
  const data = outcome.value && typeof outcome.value === "object" ? (outcome.value as Record<string, unknown>) : {};
  const value = data.state ?? null;
  const json = JSON.stringify(value);
  const changed = watched.last !== undefined && watched.last !== json;
  watched.last = json;
  if (changed) for (const listener of watched.listeners) listener(value);
}
