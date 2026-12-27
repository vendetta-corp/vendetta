// Choosing among the servers this browser is paired with: what is unsent stays with its own, and
// goes on once that one is chosen again.
import * as chat from "../../kit/chatState";
import type { Message } from "../../kit/models";
import { type ServerLink, hostOf, serverLink } from "../../kit/serverLink";
import { pairing } from "../../kit/support";
import { apart } from "../apart";
import { allKept } from "../local";
import { type Place, choose, here, placeAt, placeHere } from "../servers";
import { type HeldSend, heldSends, persistence } from "../storage";
import type { AppStore } from "../store";
import { unfinishedWork } from "../unfinished";
import { UNCONFIRMED, routePath } from "./types";

/** How long after it first went a send goes by itself: past a day its server forgets it had it, and would run it twice. */
const KNOWN_MS = 23 * 60 * 60 * 1000;
/** Further ahead than this, it was timed by a clock since set right: how long ago it was is not known. */
const AHEAD_MS = 60 * 1000;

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
   * `#/at/HOST/ROUTE`, a link that says which server it is about. This page's own opens here, and another
   * this browser is paired with in this tab, which stays no choice of the owner's. One it isn't paired
   * with, and one with a pairing code, asks first.
   */
  serverLink(this: AppStore): boolean {
    const link = apart ? serverLink(location.hash) : undefined;
    if (!link) return false;
    // The pairing page: loaded again, it is filled in from the link.
    if (!this.hasCredentials) {
      location.reload();
      return true;
    }
    history.replaceState(null, "", "#/" + routePath(this.route));
    const place = placeAt(link.host);
    if (!place || link.code) {
      this.asking = { ...link, place };
      this.changed();
    } else if (place.key !== here) void this.moveTo(place, { hash: link.hash, visit: "link" });
    else location.hash = link.hash;
    return true;
  }

  /** The owner's answer to a link that asks: nothing, to pair with its server, or to open the one paired already. */
  answerLink(this: AppStore, answer?: "pair" | "open") {
    const link = this.asking;
    this.asking = undefined;
    this.changed();
    if (!link || !answer) return;
    if (answer === "pair") void this.moveTo(undefined, { hash: link.at, next: link.code ? pairing(link.url, link.code) : undefined });
    else if (link.place && link.place.key !== here) void this.moveTo(link.place, { hash: link.hash, visit: "link" });
  }

  /** What a web link opens on this page's own server, `#/ROUTE`; none for another server's link, or one that pairs. */
  ownRoute(this: AppStore, link: ServerLink): string | undefined {
    return !link.code && (link.host === hostOf(this.server ?? "") || (apart && placeAt(link.host)?.key === here)) ? link.hash : undefined;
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
    // What still uploads or waits for an answer goes on by itself; what was stopped goes now.
    for (const id of this.held) if (this.uploading.has(id) || this.unanswered.has(id)) this.held.delete(id);
    if (this.isOnline) void this.sendHeld();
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
    const own = unsent(this.state).map((m) => m.clientId!);
    this.record(own, true);
    this.cancelSave();
    await persistence.save(this.state);
    // Without anything unsent, only a copy of what the server has was not kept.
    return (await allKept()) || !(own.length || [this.drafts, this.draftMedia, this.marks.drafts, this.marks.sends].some((held) => Object.keys(held).length));
  }

  /** Keeps these unconfirmed messages as they now are, beside the chats, of which another tab saves its own copy. */
  record(this: AppStore, ids: readonly string[], leaving = false) {
    const sends: Record<string, HeldSend> = {};
    for (const id of ids) {
      const message = chat.findLocal(this.state, id);
      if (message?.delivery !== "sending" && message?.delivery !== "failed") continue;
      if (!this.firstSent.has(id)) this.firstSent.set(id, {});
      sends[id] = { ...this.firstSent.get(id), message: JSON.parse(JSON.stringify(message)) as Message, ...(leaving && message.delivery === "sending" ? { left: true } : {}) };
    }
    if (Object.keys(sends).length) void heldSends.keep(sends);
  }

  /**
   * The state as saved, with the sends held beside it: a message another tab's copy lacks is put
   * back. Those on their way as this server was left go again (`sendHeld`) while they may.
   */
  takeHeld(this: AppStore, state: chat.ChatState, kept: Record<string, HeldSend>): chat.ChatState {
    for (const [id, { message, left, ...first }] of Object.entries(kept)) {
      this.firstSent.set(id, first);
      if (!chat.findLocal(state, id)) {
        state = chat.addOutgoing(state, { ...message, clientId: id });
        for (const server of first.to ?? []) state = chat.wentTo(state, id, server || undefined);
        if (message.delivery === "failed") state = chat.failLocal(state, id, message.error ?? "Not sent");
      }
      if (left && message.delivery === "sending" && chat.findLocal(state, id)?.delivery === "sending" && this.mayRepeat(id)) this.held.add(id);
    }
    return state;
  }

  /** Notes that a send goes now; of when, only the first time from this pairing counts. */
  noteSent(this: AppStore, id: string) {
    const first = this.firstSent.get(id);
    if (first?.at === undefined || first.device !== this.device) this.firstSent.set(id, { ...first, at: Date.now(), device: this.device });
    this.record([id]);
  }

  /** Notes the server a send was written to, or with `refused` that the last one ran nothing. */
  noteWent(this: AppStore, id: string, server = "", refused = false) {
    const known = this.firstSent.get(id);
    if (!known) return;
    const { to = [], ...first } = known;
    this.firstSent.set(id, { ...first, to: refused ? to.slice(0, -1) : [...to.filter((other) => other !== server), server] });
    this.record([id]);
  }

  /** Whether a send may go by itself: it never went, or its server still knows it and would run it once. */
  mayRepeat(this: AppStore, id: string): boolean {
    const first = this.firstSent.get(id);
    if (first?.at === undefined) return true;
    const ago = Date.now() - first.at;
    return first.device === this.device && ago > -AHEAD_MS && ago < KNOWN_MS;
  }

  /** `mayRepeat`, by the server that serves now: the send went to no other. */
  knownHere(this: AppStore, id: string): boolean {
    const server = this.direct?.id ?? "";
    return this.mayRepeat(id) && !this.firstSent.get(id)?.to?.some((to) => to !== server);
  }

  /** Forgets the sends held that Vendetta has by now, and the `ended` one: answered, or discarded. */
  settleHeld(this: AppStore, ended?: string) {
    const settled = (id: string) => !["sending", "failed", undefined].includes(chat.findLocal(this.state, id)?.delivery);
    const done = [...this.firstSent.keys()].filter((id) => id === ended || settled(id));
    if (!done.length) return;
    for (const id of done) this.firstSent.delete(id);
    void heldSends.drop(done);
  }

  /**
   * Forgets the sends whose chat is no longer there, as `before` had them. A chat a server that just
   * started names by no key yet may be one of them: the kit keeps theirs until it does.
   */
  forgetGone(this: AppStore, before: chat.ChatState) {
    const unnamed = Object.values(this.state.topics).some((topic) => !topic.fleetKey);
    for (const id of [...this.firstSent.keys()]) {
      const topic = chat.findLocal(before, id)?.topic;
      if (topic && !this.state.topics[topic] && !chat.findLocal(this.state, id) && !(unnamed && before.topics[topic]?.fleetKey)) this.settleHeld(id);
    }
  }

  /** Another tab on this server discarded a send: here it goes too, or this copy would bring it back. */
  discarded(this: AppStore, id: string) {
    if (chat.findLocal(this.state, id)?.delivery !== "failed") return;
    this.state = chat.discard(this.state, id);
    this.settleHeld(id);
    this.scheduleSave();
    this.changed();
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
      if (message?.delivery === "sending") {
        this.askAgain.add(id);
        const why = this.knownHere(id) ? await this.sendAgain(message, id) : UNCONFIRMED;
        if (why) this.failLocal(id, why);
      }
      if (!this.leaving) this.held.delete(id);
    }
    this.sendingHeld = false;
  }

  /** Whether this page is on the server `place`, or one of the same coordinator's. */
  sameFleet(place: Place): boolean {
    return here === place.key || placeHere()?.pairing.key === place.pairing.key;
  }
}
