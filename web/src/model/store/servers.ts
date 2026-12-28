// Choosing among the servers this browser is paired with: what is unsent stays with its own, and
// goes on once that one is chosen again.
import * as chat from "../../kit/chatState";
import { type Message, unreachableWorker } from "../../kit/models";
import { type ServerLink, hostOf, serverLink } from "../../kit/serverLink";
import { pairing } from "../../kit/support";
import { allKept } from "../local";
import { type Place, choose, here, placeAt, placeHere } from "../servers";
import { type HeldSend, heldSends, persistence } from "../storage";
import type { AppStore } from "../store";
import { unfinishedWork } from "../unfinished";
import { UNCONFIRMED, UNREADABLE, routePath } from "./types";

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
    const link = serverLink(location.hash);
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
    return !link.code && (link.host === hostOf(this.server ?? "") || placeAt(link.host)?.key === here) ? link.hash : undefined;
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
    // What still uploads goes on by itself; what was stopped goes now.
    this.state = chat.failUnconfirmed(this.state, [...this.uploading.keys(), ...this.underWay.keys()])[0];
    this.sendAllWaiting();
    this.showToast(`This browser has no room to keep what you haven't sent. Send or discard it before you leave ${placeHere()?.name ?? "this server"}.`, true);
  }

  /**
   * Keeps what is unsent: messages still on their way go again, under their own IDs, once this
   * server is chosen again. Then the link ends, as an answer now would settle what the page can no
   * longer keep, and what changed meanwhile is kept too. False with all as it was when there is no room.
   */
  async leave(this: AppStore): Promise<boolean> {
    if (!(await this.keepUnsent())) return false;
    this.session?.stop();
    if (await this.keepUnsent()) return true;
    this.session?.start();
    return false;
  }

  /** Whether this browser kept all that is unsent here. */
  async keepUnsent(this: AppStore): Promise<boolean> {
    const own = unsent(this.state).map((m) => m.clientId!);
    this.record(own);
    this.cancelSave();
    await persistence.save(this.state);
    // Without anything unsent, only a copy of what the server has was not kept.
    return (await allKept()) || !(own.length || [this.drafts, this.draftMedia, this.marks.drafts, this.marks.sends].some((held) => Object.keys(held).length));
  }

  /** Keeps these messages as they now are, beside the chats, of which another tab saves its own copy. */
  record(this: AppStore, ids: readonly string[]) {
    const sends: Record<string, string> = {};
    for (const id of ids) {
      const saved = chat.keeps(this.state, id) || chat.findLocal(this.state, id)?.delivery === "failed" ? chat.saveSend(this.state, id) : undefined;
      if (!saved) continue;
      this.recorded.add(id);
      sends[id] = saved;
    }
    if (Object.keys(sends).length) void heldSends.keep(sends);
  }

  /** The state as saved, with the sends kept beside it: a message another tab's copy lacks is put back. */
  takeHeld(this: AppStore, state: chat.ChatState, kept: Record<string, string | HeldSend>): chat.ChatState {
    for (const [id, saved] of Object.entries(kept)) {
      this.recorded.add(id);
      if (typeof saved === "string") {
        state = chat.loadSend(state, id, saved);
        continue;
      }
      if (chat.saveSend(state, id)) continue;
      const { message, at, device, went } = saved;
      state = chat.addOutgoing(state, { ...message, clientId: id });
      if (message.unsent) state = chat.keepSend(state, id, JSON.parse(message.unsent) as Record<string, unknown>);
      // Of an earlier pairing, its server knows nothing.
      if (went) state = chat.wentTo(state, id, (device === this.device && at) || 1);
      if (message.delivery === "failed") state = chat.failLocal(state, id, message.error ?? "Not sent");
    }
    return state;
  }

  /** Puts the sends kept into the chats as `saved`, or as they are, each to go again as it may. */
  loadHeld(this: AppStore, kept: Record<string, string | HeldSend>, saved = this.state) {
    const [state, failed] = chat.failUnconfirmed(this.takeHeld(saved, kept));
    this.state = state;
    this.record([...failed, ...Object.keys(kept)]);
  }

  /** Lets go of the sends seen to have arrived, with their attachments, and of the `ended` one, which was discarded. */
  settleHeld(this: AppStore, ended?: string) {
    const done = [...this.recorded].filter((id) => id === ended || chat.isSettled(this.state, id));
    if (!done.length) return;
    for (const id of done) {
      this.recorded.delete(id);
      this.letGo(id, chat.findLocal(this.state, id)?.blobs.length ?? 0);
    }
    void heldSends.drop(done);
  }

  /**
   * Forgets the sends whose chat is no longer there, as `before` had them. A chat a server that just
   * started names by no key yet may be one of them, but for the `deleted`: the kit keeps theirs until it does.
   */
  forgetGone(this: AppStore, before: chat.ChatState, deleted: ReadonlySet<string> = new Set()) {
    const unnamed = Object.values(this.state.topics).some((topic) => !topic.fleetKey);
    for (const id of [...this.recorded]) {
      const topic = chat.findLocal(before, id)?.topic;
      if (!topic || this.state.topics[topic] || chat.findLocal(this.state, id) || (unnamed && !deleted.has(topic) && before.topics[topic]?.fleetKey)) continue;
      const lost = chat.findLocal(before, id);
      this.settleHeld(id);
      if (lost?.delivery !== "sending") continue;
      const waited = chat.isHeld(lost);
      if (!waited) this.gone.add(id);
      this.stopUpload(id);
      if (!waited) this.state = chat.failLocal(this.state, id, UNCONFIRMED);
      this.state = chat.discard(this.state, id);
      this.letGo(id, lost.blobs.length);
      this.showToast(`“${before.topics[topic]?.title ?? "Its chat"}” is no longer on this server. Your message there was not ${waited ? "sent" : "confirmed"}${lost.text ? `: ${lost.text}` : "."}`, true);
    }
  }

  /** Another tab on this server discarded a send: here it goes too, or this copy would bring it back. */
  discarded(this: AppStore, id: string) {
    const message = chat.findLocal(this.state, id);
    if (message?.delivery !== "failed" && !(message && chat.isHeld(message))) return;
    this.state = chat.discard(this.state, id);
    this.settleHeld(id);
    this.scheduleSave();
    this.changed();
  }

  /** Has every chat's waiting messages go, in the chats that can be reached. */
  sendAllWaiting(this: AppStore) {
    if (!this.isOnline) return;
    for (const topic of new Set(chat.held(this.state).map((held) => held.topic ?? undefined))) void this.sendWaiting(topic);
  }

  /** Sends a chat's waiting messages one after another, in the order written, while its server answers. */
  async sendWaiting(this: AppStore, topic: string | undefined) {
    if (this.waitingChats.has(topic)) return;
    this.waitingChats.add(topic);
    try {
      await this.marks.loaded;
      // A chat whose computer is away is gone on with once that is back (`onWorkers`).
      while (this.isOnline && !this.leaving && !unreachableWorker(this.state.topics[topic ?? ""], this.endpoints)) {
        const next = chat.held(this.state).find((held) => (held.topic ?? undefined) === topic);
        if (!next) break;
        const id = next.clientId;
        const list = this.state.messages[chat.key(topic)] ?? [];
        const before = list.slice(0, list.findIndex((m) => m.clientId === id)).map((m) => this.underWay.get(m.clientId ?? ""));
        const earlier = [...before, this.underWay.get(id)].filter((course) => !!course);
        if (earlier.length) {
          this.state = chat.holdNext(this.state, id);
          this.changed();
          await Promise.allSettled(earlier);
          continue;
        }
        try {
          await this.sendWaited(next);
        } catch {
          this.failLocal(id, UNREADABLE);
        }
        // Not even written, or into a link that ended: this one is ending, or another has just come.
        if (chat.held(this.state).some((held) => held.clientId === id)) await new Promise((resolve) => setTimeout(resolve, 1000));
      }
    } finally {
      this.waitingChats.delete(topic);
    }
  }

  /** Sends one message that waited, with its attachments as this browser kept them. */
  async sendWaited(this: AppStore, { clientId, frame }: chat.Held) {
    const message = chat.findLocal(this.state, clientId);
    if (!message) return;
    this.state = chat.go(this.state, clientId);
    if (!chat.keeps(this.state, clientId)) return this.failLocal(clientId, UNCONFIRMED);
    if (message.marks?.length) {
      const why = await this.marks.again({ ...message, clientId }, true);
      if (why) this.failLocal(clientId, why);
      return;
    }
    const attachments = message.blobs.length ? await this.heldAttachments(message) : [];
    // Taken back meanwhile.
    if (!chat.findLocal(this.state, clientId)) return;
    if (!attachments) return this.failLocal(clientId, "Its attachments are no longer in this browser.");
    if (attachments.length) this.localUploads.set(clientId, attachments);
    this.changed();
    await this.deliver(frame, clientId, attachments);
  }

  /** Whether this page is on the server `place`, or one of the same coordinator's. */
  sameFleet(place: Place): boolean {
    return here === place.key || placeHere()?.pairing.key === place.pairing.key;
  }
}
