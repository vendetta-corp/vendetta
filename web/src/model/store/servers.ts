// Choosing among the servers this browser is paired with: what is unsent stays with its own, and
// goes on once that one is chosen again.
import * as chat from "../../kit/chatState";
import { allKept } from "../local";
import { type Place, choose, here, placeHere, readHere, writeHere } from "../servers";
import type { AppStore } from "../store";
import { unfinishedWork } from "../unfinished";

/** What was on its way to a server when the owner chose another. */
interface HeldSends {
  at: number;
  ids: string[];
}

/** How long a held send goes by itself: past a day the server forgets which it had, and would run one twice. */
const HELD_MS = 23 * 60 * 60 * 1000;

export class ServersSlice {
  /** Opens, or closes, the list of servers. */
  showServers(this: AppStore, open: boolean) {
    this.choosing = open;
    this.changed();
  }

  /**
   * Chooses another server, or without one pairs with another: the page loads again on it, at
   * `hash`. Whatever is unsent is kept first, for this one alone; what can't be kept keeps the page here.
   */
  async moveTo(this: AppStore, place?: Place, hash?: string) {
    if (this.leaving) return;
    const work = unfinishedWork();
    if (work) return this.showToast(work, true);
    this.leaving = true;
    this.changed();
    if (await this.leave()) return choose(place, hash);
    this.leaving = false;
    this.showToast(`This browser has no room to keep what you haven't sent. Send or discard it before you leave ${placeHere()?.name ?? "this server"}.`, true);
  }

  /** Keeps what is unsent: messages still on their way go again, under their own IDs, once this server is chosen again. */
  async leave(this: AppStore): Promise<boolean> {
    const own = Object.values(this.state.messages).flatMap((list) => list.filter((m) => m.from === "owner" && m.clientId));
    const ids = own.flatMap((m) => (m.delivery === "sending" ? m.clientId! : []));
    // One held before, its server silent ever since, is as old as it was then.
    const before = readHere<HeldSends | null>("held", null);
    const at = before?.ids.some((id) => ids.includes(id)) ? before.at : Date.now();
    writeHere("held", ids.length ? ({ at, ids } satisfies HeldSends) : null);
    this.held = new Set(ids);
    this.flush();
    if (await allKept()) return true;
    const unsent = own.some((m) => m.delivery === "sending" || m.delivery === "failed") || [this.drafts, this.draftMedia, this.marks.drafts, this.marks.sends].some((held) => Object.keys(held).length);
    // Only a copy of what the server has was not kept.
    if (!unsent) return true;
    this.held.clear();
    writeHere("held", null);
    return false;
  }

  /** Reads the sends held since this server was left; those too old wait for the owner's Send again. */
  readHeld(this: AppStore) {
    const { at, ids } = readHere<HeldSends>("held", { at: 0, ids: [] });
    this.held = new Set(Date.now() - at < HELD_MS ? ids : []);
    if (ids.length && !this.held.size) writeHere("held", null);
  }

  /** The server is back and has said what it holds: each held send it never had goes, in order. */
  async sendHeld(this: AppStore) {
    if (!this.held.size || this.sendingHeld) return;
    this.sendingHeld = true;
    await this.marks.loaded;
    for (const id of this.held) {
      // The rest stay held until it answers again.
      if (!this.isOnline) break;
      const message = chat.findLocal(this.state, id);
      const why = message?.delivery === "sending" ? await this.sendAgain(message, id) : undefined;
      if (why) this.failLocal(id, why);
      this.held.delete(id);
    }
    this.sendingHeld = false;
    if (!this.held.size) writeHere("held", null);
  }

  /** Whether this page is on the server `place`, or one of the same coordinator's. */
  sameFleet(place: Place): boolean {
    return here === place.key || placeHere()?.pairing.key === place.pairing.key;
  }
}
