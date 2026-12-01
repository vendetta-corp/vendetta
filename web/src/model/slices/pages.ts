// Agent pages and timers: pins, a linked page, a page's saved state, and cancelling a timer.

import { type HomePin, linkedPageName, parseOpened, withoutPageLink } from "../../kit/pages";
import { writeLocal } from "../storage";
import { type AppStore, type PageStateListener, type RequestOutcome, parseRoute } from "../store";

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
   * `?page=<name>` link asks. The address loses the parameter once it is
   * open or refused; a dropped connection tries again on the next.
   */
  async openPageLink(this: AppStore, name: string): Promise<boolean> {
    if (this.openingLink) return false;
    this.openingLink = true;
    const outcome = await this.call("page", "open", { page: name }, 20);
    this.openingLink = false;
    if (outcome.kind === "uncertain") return false;
    if (this.pageLink === name) {
      this.pageLink = undefined;
      if (linkedPageName(location.search) === name) history.replaceState(history.state, "", withoutPageLink(location.href));
    }
    const opened = outcome.kind === "done" ? parseOpened(name, outcome.value) : undefined;
    if (!opened) {
      this.showToast(outcome.kind === "failed" ? outcome.message : "The server sent a page this client cannot open", true);
      return false;
    }
    this.linkedPage = opened;
    this.changed();
    return true;
  }

  /** Whether a web link points at this app or the server it pairs with, as agents link pages. */
  isOwnOrigin(this: AppStore, origin: string): boolean {
    if (origin === location.origin) return true;
    try {
      return !!this.server && new URL(this.server.replace(/^ws/, "http")).origin === origin;
    } catch {
      return false;
    }
  }

  // MARK: Home Screen pins

  /** Puts a page on the Home Screen by its name; the `home` event brings it. False after a failure, which is a toast. */
  async homePin(this: AppStore, page: string): Promise<boolean> {
    return homeChange(this, "home_pin", page, "Added to the Home Screen");
  }

  /** Takes a page off the Home Screen; the `home` event shows it gone. */
  async homeUnpin(this: AppStore, page: string): Promise<boolean> {
    return homeChange(this, "home_unpin", page, "Removed from the Home Screen");
  }

  /** The server's list of Home Screen pins: kept, and saved for the next load when it changed. */
  homeHeard(this: AppStore, pins: HomePin[]) {
    if (JSON.stringify(pins) === JSON.stringify(this.homePins)) return;
    this.homePins = pins;
    writeLocal("homePins", pins);
    this.changed();
  }

  /**
   * Leaves a pin's full screen for the app: the chat it sends to (`""` the root chat),
   * or the chat list. The address loses its `?pin=`.
   */
  closePin(this: AppStore, topic?: string) {
    const url = new URL(location.href);
    url.searchParams.delete("pin");
    url.hash = topic === undefined ? "#/" : topic ? `#/topic/${encodeURIComponent(topic)}` : "#/root";
    history.replaceState(history.state, "", url.pathname + url.search + url.hash);
    this.pinView = undefined;
    this.route = parseRoute(location.hash);
    this.changed();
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

async function homeChange(store: AppStore, action: "home_pin" | "home_unpin", page: string, success: string): Promise<boolean> {
  const outcome = await store.call("page", action, { page }, 20);
  if (outcome.kind === "done") {
    store.showToast(success);
    return true;
  }
  store.showToast(outcome.kind === "uncertain" ? `${outcome.message} Check the Home Screen list in Settings.` : outcome.message, true);
  return false;
}
