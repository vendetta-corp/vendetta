// Choosing among the servers this browser is paired with: what is unsent stays with its own, and
// goes on once that one is chosen again.
import * as chat from "../../kit/chatState";
import type { Message } from "../../kit/models";
import { allKept } from "../local";
import { type Place, choose, here, placeHere } from "../servers";
import { type HeldSend, heldSends } from "../storage";
import type { AppStore } from "../store";
import { unfinishedWork } from "../unfinished";

/** How long a held send goes by itself: past a day the server forgets which it had, and would run one twice. */
const HELD_MS = 23 * 60 * 60 * 1000;

/** The owner's messages Vendetta has not confirmed: on their way, or failed. */
const unsent = (state: chat.ChatState): Message[] =>
  Object.values(state.messages).flatMap((list) => list.filter((m) => m.from === "owner" && m.clientId && (m.delivery === "sending" || m.delivery === "failed")));

export class ServersSlice {
  /** Opens, or closes, the list of servers. */
  showServers(this: AppStore, open: boolean) {
    this.choosing = open;
    this.changed();
  }

  /**
   * Chooses another server, or without one pairs with another: the page loads again on it.
   * Whatever is unsent is kept first, for this one alone; what can't be kept keeps the page here.
   */
  async moveTo(this: AppStore, place?: Place, to?: Parameters<typeof choose>[1]) {
    if (this.leaving) return;
    const work = unfinishedWork();
    if (work) return this.showToast(work, true);
    // Nothing more is written or pressed here, as it might not be kept.
    document.body.inert = this.leaving = true;
    this.changed();
    if (await this.leave()) return choose(place, to);
    document.body.inert = this.leaving = false;
    this.showToast(`This browser has no room to keep what you haven't sent. Send or discard it before you leave ${placeHere()?.name ?? "this server"}.`, true);
  }

  /**
   * Keeps what is unsent: messages still on their way go again, under their own IDs, once this
   * server is chosen again. Then the link ends, as an answer now would settle what the page can no
   * longer keep, and what changed meanwhile is kept too. False with all as it was when there is no room.
   */
  async leave(this: AppStore): Promise<boolean> {
    if (!(await this.keepUnsent())) return false;
    this.held = new Set(unsent(this.state).flatMap((m) => (m.delivery === "sending" ? m.clientId! : [])));
    this.session?.stop();
    if (await this.keepUnsent()) return true;
    this.session?.start();
    return false;
  }

  /** Whether this browser kept all that is unsent here. */
  async keepUnsent(this: AppStore): Promise<boolean> {
    const own = unsent(this.state);
    const now = Date.now();
    // One held before, its server silent ever since, is as old as it was then.
    if (own.length) void heldSends.add(Object.fromEntries(own.map((m): [string, HeldSend] => [m.clientId!, { at: this.heldAt.get(m.clientId!) ?? now, message: JSON.parse(JSON.stringify(m)) }])));
    this.flush();
    // Without anything unsent, only a copy of what the server has was not kept.
    if ((await allKept()) || !(own.length || [this.drafts, this.draftMedia, this.marks.drafts, this.marks.sends].some((held) => Object.keys(held).length))) return true;
    void heldSends.drop(own.map((m) => m.clientId!).filter((id) => !this.heldAt.has(id)));
    return false;
  }

  /**
   * The state as saved, with what was held as this server was left: a message another tab's copy
   * lacks is put back. Those on their way go again (`sendHeld`), the ones too old to wait for the
   * owner's Send again.
   */
  takeHeld(this: AppStore, state: chat.ChatState, kept: Record<string, HeldSend>): chat.ChatState {
    for (const [id, { at, message }] of Object.entries(kept)) {
      if (!chat.findLocal(state, id)) {
        state = chat.addOutgoing(state, { ...message, clientId: id });
        if (message.delivery === "failed") state = chat.failLocal(state, id, message.error ?? "Not sent");
      }
      if (message.delivery === "sending" && chat.findLocal(state, id)?.delivery === "sending") {
        this.heldAt.set(id, at);
        if (Date.now() - at < HELD_MS) this.held.add(id);
      }
    }
    return state;
  }

  /** Forgets the sends held that Vendetta has by now, and the `discarded` one. */
  settleHeld(this: AppStore, discarded?: string) {
    const settled = (id: string) => !["sending", "failed", undefined].includes(chat.findLocal(this.state, id)?.delivery);
    const done = [...this.heldAt.keys()].filter((id) => id === discarded || settled(id));
    if (!done.length) return;
    for (const id of done) this.heldAt.delete(id);
    void heldSends.drop(done);
  }

  /** The server is back and has said what it holds: each held send it never had goes, in order. */
  async sendHeld(this: AppStore) {
    if (!this.held.size || this.sendingHeld) return;
    this.sendingHeld = true;
    await this.marks.loaded;
    for (const id of this.held) {
      // The rest stay held until it answers again, or this server is chosen again.
      if (!this.isOnline || this.leaving) break;
      const message = chat.findLocal(this.state, id);
      const why = message?.delivery === "sending" ? await this.sendAgain(message, id) : undefined;
      if (why) this.failLocal(id, why);
      if (!this.leaving) this.held.delete(id);
    }
    this.sendingHeld = false;
  }

  /** Whether this page is on the server `place`, or one of the same coordinator's. */
  sameFleet(place: Place): boolean {
    return here === place.key || placeHere()?.pairing.key === place.pairing.key;
  }
}
