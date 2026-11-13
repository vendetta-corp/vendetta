// Agent pages and timers: pins, a linked page, a page's saved state, and cancelling a timer.

import { linkedPageName, parseOpened, withoutPageLink } from "../../kit/pages";
import type { AppStore, RequestOutcome } from "../store";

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

  /** Replaces a page's saved state, which the agent and every device see. */
  savePageState(this: AppStore, blob: string, data: unknown): Promise<RequestOutcome> {
    return this.call("page", "save", { blob, data }, 20);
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
