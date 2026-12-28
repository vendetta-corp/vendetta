// Sending messages, uploads, resends, kept voice notes, button presses, and manager editing.
import * as chat from "../../kit/chatState";
import { type MentionRef, photoOutgoing, photoRefs } from "../../kit/mentions";
import { type Blob as WireBlob, type Choice, type Message, type MessageKind } from "../../kit/models";
import { type KeptVoice, boundKept } from "../../kit/voice";
import type * as Wire from "../../kit/wire";
import { type VoiceNote } from "../recorder";
import { type SendDelivery } from "../session";
import { keptVoice, writeHere } from "../storage";
import { UploadFailed, UploadStopped, uploads as uploaded } from "../upload";
import type { AppStore } from "../store";
import { type LostSend, CANCEL_WAITING, CHAT_AWAY, type Outgoing, PAGE_MARKS_AGAIN, PAGE_SEND_DROPPED, type PageOrigin, type ReplyTarget, type RequestOutcome, UNCONFIRMED, UNREADABLE, uploadId, uploads } from "./types";

export class SendingSlice {
  /** Sends a message as the owner; `page` names the page it came from. Returns its client ID. */
  send(this: AppStore, text: string, topic?: string, replyTo?: ReplyTarget, attachments: Outgoing[] = [], mentions: MentionRef[] = [], page?: PageOrigin, sameAs?: string): string | undefined {
    const trimmed = text.trim();
    if (!trimmed && !attachments.length) return undefined;
    // What it brings has a view of its own and is never a message.
    if (trimmed === "/read" && !attachments.length) {
      this.inspect(topic);
      return undefined;
    }
    // Its photo references show as chips while it goes, as Vendetta's copy will.
    const clientId = this.stage(photoOutgoing(trimmed, mentions, attachments.length), topic, replyTo, attachments, page, sameAs);
    if (mentions.length) this.firstSent.set(clientId, { ...this.firstSent.get(clientId), mentions });
    const frame: Record<string, unknown> = { type: "send", client_id: clientId, topic: topic ?? null };
    if (trimmed) frame.text = trimmed;
    if (mentions.length) frame.mentions = mentions;
    if (typeof replyTo === "string") {
      frame.reply_to = replyTo;
      const entry = chat.replyEntry(this.state, topic, replyTo);
      if (entry) frame.reply_entry = entry;
    } else if (replyTo) frame.progress_item = { plan: replyTo.plan, item: replyTo.item };
    // A page hears at once when it was not sent, and asks again itself.
    if (page) frame.page = page.blob;
    else this.state = chat.keepSend(this.state, clientId, frame);
    if (!this.waits(clientId, attachments)) void this.deliver(frame, clientId, attachments);
    this.scheduleSave();
    return clientId;
  }

  /** Whether a message waits rather than goes: earlier ones of its chat wait, or its server is away and it has files to upload. Others wait once the link was checked (`sendOwned`). */
  waits(this: AppStore, clientId: string, attachments: Outgoing[]): boolean {
    this.state = !this.isOnline && attachments.some(uploaded) ? chat.hold(this.state, clientId) : chat.holdBehind(this.state, clientId);
    const message = chat.findLocal(this.state, clientId);
    if (!message || !chat.isHeld(message)) return false;
    this.keepHeld(clientId);
    return true;
  }

  /** Keeps a message that waits, at once: it must survive the page closing right after. */
  keepHeld(this: AppStore, clientId: string) {
    this.record([clientId]);
    this.flush();
    this.changed();
  }

  /** Uploads what a message brings, then writes it; one whose server goes away before that waits. */
  deliver(this: AppStore, frame: Record<string, unknown>, clientId: string, attachments: Outgoing[]): Promise<void> {
    if (attachments.length) this.record([clientId]);
    const course = this.uploadAndSend(frame, clientId, attachments).finally(() => {
      if (this.underWay.get(clientId) === course) this.underWay.delete(clientId);
    });
    this.underWay.set(clientId, course);
    return course;
  }

  async uploadAndSend(this: AppStore, frame: Record<string, unknown>, clientId: string, attachments: Outgoing[]) {
    if (attachments.length) {
      // Taken meanwhile, it goes no more, in a chat a snapshot set aside too; one a restart lost
      // does, and one found nowhere.
      const going = () => {
        const shown = chat.findLocal(this.state, clientId);
        return shown ? shown.delivery === "sending" : (chat.asideSending(this.state, clientId) ?? true);
      };
      try {
        await this.uploadFiles(attachments, (fraction) => this.setUploading(clientId, fraction), clientId);
      } catch (error) {
        this.lostUploading.delete(clientId);
        this.setUploading(clientId, undefined);
        // Its server went away, or the owner leaves it: it waits. Stopped by the owner, or failed: Send again resumes it.
        if (this.leaving || (!this.isOnline && !(error instanceof UploadStopped))) this.holdOr(clientId, "It could not be uploaded.");
        else if (going()) this.failLocal(clientId, error instanceof UploadStopped ? "Upload stopped" : error instanceof UploadFailed ? error.message : "It could not be uploaded.");
        return;
      }
      this.setUploading(clientId, undefined);
      const read = await uploads(attachments).catch(() => this.readKept(clientId, attachments));
      if (!read) return this.failLocal(clientId, UNREADABLE);
      frame.attachments = read;
      if (!this.lostUploading.delete(clientId) && !going()) return;
      // Its chat may have another ID by now, or none while it is set aside.
      const shown = chat.findLocal(this.state, clientId);
      if (shown) frame.topic = shown.topic ?? null;
      // Set aside with its chat, it goes once that is back.
      else if (chat.asideSending(this.state, clientId) !== undefined) return this.holdOr(clientId, CHAT_AWAY);
      if (typeof frame.reply_to === "string") {
        const entry = chat.replyEntry(this.state, (frame.topic as string | null) ?? undefined, frame.reply_to);
        if (entry) frame.reply_entry = entry;
      }
    }
    await this.sendOwned(frame, clientId);
  }

  /** A message's attachments from the copies this browser kept, for a file changed or gone since it was attached. */
  async readKept(this: AppStore, clientId: string, attachments: Outgoing[]) {
    const message = chat.findLocal(this.state, clientId);
    try {
      const kept = message && (await this.savedAttachments(message));
      return kept && (await uploads(kept.map((a, index) => ({ ...a, upload: attachments[index]?.upload }))));
    } catch {
      return undefined;
    }
  }

  /** Has a message wait for its server; one that can't, as a page's or one written before, fails saying `why`. */
  holdOr(this: AppStore, clientId: string, why: string) {
    this.state = chat.hold(this.state, clientId);
    const message = chat.findLocal(this.state, clientId);
    if (message ? chat.isHeld(message) : chat.asideHeld(this.state, clientId)) this.keepHeld(clientId);
    else this.failLocal(clientId, why);
  }

  /**
   * Uploads the videos and large files among `attachments`, one after another,
   * each under the ID it keeps for sending again, made from the message's
   * `clientId` when it has one, so sending it again finds what Vendetta holds;
   * `progress` gets the share of their bytes held.
   */
  async uploadFiles(this: AppStore, attachments: Outgoing[], progress: (fraction: number) => void, clientId?: string) {
    const files = attachments.filter(uploaded);
    if (!files.length) return;
    const total = files.reduce((sum, a) => sum + a.data.size, 0) || 1;
    let before = 0;
    progress(0);
    for (const file of files) {
      file.upload ??= clientId ? uploadId(clientId, attachments.indexOf(file)) : crypto.randomUUID();
      await this.videoUploads.upload(file.upload, file.kind === "video" ? "video" : "document", file.data, file.mime, file.fileName, (received) => progress((before + received) / total));
      before += file.data.size;
    }
  }

  setUploading(this: AppStore, clientId: string, fraction: number | undefined) {
    if (this.uploading.get(clientId) === fraction) return;
    const next = new Map(this.uploading);
    if (fraction === undefined) next.delete(clientId);
    else next.set(clientId, fraction);
    this.uploading = next;
    this.changed();
  }

  /** Stops a message's uploads: it waits, failed, and Send again resumes it. */
  stopUpload(this: AppStore, clientId: string) {
    for (const a of this.localUploads.get(clientId) ?? []) if (a.upload) this.videoUploads.stop(a.upload);
  }

  /**
   * Sends a frame the owner wrote, checking a silent link first. Offline, it
   * waits for its server, but for a page's, which fails at once; a failed write may
   * have reached Vendetta, so it is unconfirmed. One written whose connection
   * drops before Vendetta answers goes again once on the next (`again`), for a day at most
   * (`mayRepeat`). One the server would have known as its files began to go up (`askAgain`)
   * waits for the owner when it no longer would.
   */
  sendOwned(this: AppStore, frame: Record<string, unknown>, clientId: string, again = false): Promise<SendDelivery> {
    const topic = (frame.topic as string | null) ?? undefined;
    const course = this.writeOwned(frame, clientId, again, this.writing.get(topic)).finally(() => {
      if (this.writing.get(topic) === course) this.writing.delete(topic);
    });
    this.writing.set(topic, course);
    return course;
  }

  /** `sendOwned`, once its chat's one `before` was written; when that one waits instead, it waits behind it. */
  async writeOwned(this: AppStore, frame: Record<string, unknown>, clientId: string, again: boolean, before?: Promise<unknown>): Promise<SendDelivery> {
    if (before) {
      await before.catch(() => {});
      if (this.waits(clientId, [])) {
        this.goOn(clientId);
        return "notSent";
      }
    }
    const known = (!this.askAgain.delete(clientId) && !again) || this.mayRepeat(clientId);
    if (this.leaving) {
      if (chat.findLocal(this.state, clientId)?.unsent) this.holdOr(clientId, UNCONFIRMED);
      else this.held.add(clientId);
      return "notSent";
    }
    const first = this.firstSent.get(clientId);
    if (!known) {
      this.unanswered.delete(clientId);
      this.failLocal(clientId, UNCONFIRMED);
      return "notSent";
    }
    this.noteSent(clientId);
    const delivery: SendDelivery = (await this.session?.sendChecked(frame)) ?? "notSent";
    if (delivery !== "notSent") this.noteWent(clientId);
    // Nothing left this browser: however long it waits, the server never had it.
    else if (first?.at === undefined) this.firstSent.set(clientId, { ...this.firstSent.get(clientId), at: undefined, device: undefined });
    if (delivery !== "notSent") this.state = chat.wentTo(this.state, clientId);
    // Held as the owner leaves this server, it goes again there; or here, when leaving fails.
    if (this.leaving) {
      if (chat.findLocal(this.state, clientId)?.unsent) this.holdOr(clientId, UNCONFIRMED);
      else this.held.add(clientId);
      return delivery;
    }
    if (delivery === "written") this.unanswered.set(clientId, { frame, again });
    else {
      this.unanswered.delete(clientId);
      if (delivery === "notSent") {
        this.holdOr(clientId, "Offline. Not sent.");
        this.goOn(clientId);
      } else this.failLocal(clientId, UNCONFIRMED);
    }
    return delivery;
  }

  /** Has a message just held go when its server answers already: the next link may have come before the last was given up. */
  goOn(this: AppStore, clientId: string) {
    const message = chat.findLocal(this.state, clientId);
    if (message && chat.isHeld(message)) void this.sendWaiting(message.topic);
  }

  /** Puts the owner's marked reply in the chat; its pictures and recordings are the marks store's. */
  stageMarked(this: AppStore, clientId: string, message: { topic?: string; text: string; replyTo: string; marks: Wire.Mark[]; marked: Wire.BlobRef[]; spoken?: Wire.Spoken[] }) {
    this.state = chat.addOutgoing(this.state, { clientId, kind: "text", blobs: [], ...message });
    // What it sends is the marks store's too: only that it never went is kept here.
    this.state = chat.keepSend(this.state, clientId, {});
    this.scheduleSave();
    this.changed();
  }

  /** Takes a failed message out of the chat, as Send again replaces it. */
  discardFailed(this: AppStore, clientId: string) {
    this.state = chat.discard(this.state, clientId);
    this.settleHeld(clientId);
    this.scheduleSave();
    this.changed();
  }

  /** Puts the owner's message in the chat, its attachments kept in this browser until it is sent or discarded. Returns its client ID. */
  stage(this: AppStore, text: string, topic: string | undefined, replyTo: ReplyTarget | undefined, attachments: Outgoing[], page?: PageOrigin, sameAs?: string): string {
    const clientId = sameAs ?? crypto.randomUUID();
    let kind: MessageKind = "text";
    if (attachments.length === 1) kind = attachments[0].kind === "photo" ? "image" : attachments[0].kind;
    else if (attachments.length > 1) kind = "album";
    const local: WireBlob[] = attachments.map((a, index) => {
      const id = `local-${clientId}-${index}`;
      this.blobs.store(id, a.data);
      return { id, mime: a.mime, size: a.data.size, fileName: a.fileName, duration: a.duration };
    });
    const reply = typeof replyTo === "string" ? { replyTo } : replyTo ? { progressItem: { plan: replyTo.plan, item: replyTo.item, text: replyTo.text } } : {};
    this.state = chat.addOutgoing(this.state, { clientId, topic, text, kind, blobs: local, ...reply, page: page?.title });
    if (attachments.length) this.localUploads.set(clientId, attachments);
    if (kind === "voice") this.keep({ clientId, topic, blobs: local.map((b) => b.id), at: Date.now() });
    this.changed();
    return clientId;
  }

  /**
   * A voice note recorded but not sent, as when its chat closed while
   * recording: it waits in its chat, failed, until the owner sends or discards it.
   */
  keepVoice(this: AppStore, topic: string | undefined, note: VoiceNote, reason: string, replyTo?: ReplyTarget) {
    const clientId = this.stage("", topic, replyTo, [{ kind: "voice", mime: note.mime, data: note.data, fileName: note.fileName, duration: note.duration }]);
    this.failLocal(clientId, reason);
  }

  /**
   * Sends what a page asked to, as the owner, from that page. `accepted`
   * settles once Vendetta took it or refused it; it is never resent.
   */
  sendFromPage(this: AppStore, topic: string | undefined, text: string, page: PageOrigin): { clientId?: string; accepted: Promise<RequestOutcome> } {
    let settle: (outcome: RequestOutcome) => void = () => {};
    const accepted = new Promise<RequestOutcome>((resolve) => (settle = resolve));
    const clientId = this.send(text, topic, undefined, [], [], page);
    if (!clientId) {
      settle({ kind: "failed", message: "Nothing to send" });
      return { accepted };
    }
    const timer = setTimeout(() => this.settlePageSend(clientId, { kind: "uncertain", message: "Vendetta did not answer; check the chat before sending again." }), 30_000);
    // An offline send fails before this is set; its outcome is already in the chat.
    const failed = chat.find(this.state, topic, `local-${clientId}`)?.delivery === "failed";
    this.pageSends.set(clientId, { resolve: settle, timer });
    if (failed) this.settlePageSend(clientId, { kind: "failed", message: "Offline. Not sent." });
    return { clientId, accepted };
  }

  /**
   * Sends the owner's marks on a plugin page to its chat, shown there at once
   * with `shown`. Settles once Vendetta took or refused it; a refused or failed
   * send leaves the chat, as its drafts stay on the page to send again.
   */
  sendPageMarks(this: AppStore, topic: string, text: string, marks: Wire.PageMark[], shown: Wire.PageMarkShown[]): Promise<RequestOutcome> {
    const clientId = crypto.randomUUID();
    const trimmed = text.trim();
    this.state = chat.addOutgoing(this.state, { clientId, topic, text: trimmed, kind: "text", blobs: [], pageMarks: shown });
    this.scheduleSave();
    this.changed();
    const accepted = new Promise<RequestOutcome>((resolve) => {
      const timer = setTimeout(() => this.settlePageSend(clientId, { kind: "uncertain", message: "Vendetta did not answer; check the chat before sending again." }), 30_000);
      this.pageSends.set(clientId, { resolve, timer });
    });
    void this.sendOwned({ type: "send", client_id: clientId, topic, ...(trimmed ? { text: trimmed } : {}), page_marks: marks }, clientId);
    return accepted.then((outcome) => {
      if (outcome.kind === "failed") this.discardFailed(clientId);
      return outcome;
    });
  }

  settlePageSend(this: AppStore, clientId: string, outcome: RequestOutcome) {
    const pending = this.pageSends.get(clientId);
    if (!pending) return;
    clearTimeout(pending.timer);
    this.pageSends.delete(clientId);
    pending.resolve(outcome);
  }

  sendVoice(this: AppStore, topic: string | undefined, note: VoiceNote, replyTo?: ReplyTarget): string | undefined {
    return this.send("", topic, replyTo, [{ kind: "voice", mime: note.mime, data: note.data, fileName: note.fileName, duration: note.duration }]);
  }

  failLocal(this: AppStore, clientId: string, message: string) {
    this.state = chat.failLocal(this.state, clientId, message);
    const unconfirmed = chat.findLocal(this.state, clientId)?.error === UNCONFIRMED;
    this.record([clientId]);
    this.settlePageSend(clientId, unconfirmed ? { kind: "uncertain", message: PAGE_SEND_DROPPED } : { kind: "failed", message });
    this.flush();
    this.changed();
  }

  /** Send a failed or refused message again. A failed one goes under its own
   *  ID, which Vendetta runs at most once, and is replaced; a refused one goes
   *  as a new message and stays as it was. */
  async resend(this: AppStore, message: Message) {
    const retry = message.clientId ?? message.id;
    // Only what the kit offers Send again on: a sandbox refusal never reached the sandbox; only the owner sends it anew, once the sandbox is back.
    if (!message.offersSendAgain || this.retrying.has(retry)) return;
    this.retrying.add(retry);
    try {
      if (message.delivery === "failed" && message.clientId) {
        // If Vendetta got it before the link dropped, it answers with that message and runs nothing twice.
        if (this.mayRepeat(message.clientId)) this.askAgain.add(message.clientId);
        else this.askAgain.delete(message.clientId);
        const why = await this.sendAgain(message, message.clientId);
        if (why) this.showToast(why, true);
      } else if (message.pageMarks?.length) {
        this.showToast(PAGE_MARKS_AGAIN, true);
      } else if (message.marks?.length && message.clientId) {
        // A marked send goes again whole, as a new send, with the pictures and recordings this browser kept.
        await this.marks.resend(message);
      } else if (message.delivery === "rejected") {
        const attachments = await this.savedAttachments(message);
        if (!attachments) return this.showToast("Its attachments are no longer in this browser", true);
        // As it was sent: drawn from the message log, it names what is on screen.
        const replyTo = chat.find(this.state, message.topic, message.id)?.replyTo ?? message.replyTo;
        this.send(message.text, message.topic, replyTo ?? message.progressItem, attachments, photoRefs(message.text, attachments));
      }
    } finally {
      this.retrying.delete(retry);
    }
  }

  /**
   * Sends one of the owner's messages again under its own client ID, as it
   * first went: its words, reply, marks, and attachments as this browser kept
   * them, its uploads under the same IDs. Its old copy goes as the new one is
   * staged. Undefined once it is on its way, else why not; "" when it changed meanwhile.
   */
  async sendAgain(this: AppStore, message: Message, clientId: string): Promise<string | undefined> {
    if (message.pageMarks?.length) return PAGE_MARKS_AGAIN;
    const held = { ...message, clientId };
    if (message.marks?.length) return this.marks.again(held, true);
    if (!message.blobs.length && !message.text.trim()) return "Nothing to send.";
    // After a reload its attachments are only in this browser's storage.
    const attachments = message.blobs.length ? await this.heldAttachments(held) : [];
    if (!attachments) return "Its attachments are no longer in this browser.";
    const current = chat.find(this.state, message.topic, message.id);
    if (!current || current.delivery !== message.delivery) return "";
    this.removeCopy(current);
    // A voice note is kept again as it goes.
    this.release(clientId);
    // It names the same agents, tasks and photos again, as it did the first time.
    const named = this.firstSent.get(clientId)?.mentions?.filter((mention) => mention.kind !== "photo") ?? [];
    this.send(message.text, message.topic, current.replyTo ?? message.progressItem, attachments, [...named, ...photoRefs(message.text, attachments)], undefined, clientId);
    return undefined;
  }

  /** Takes the owner's copy of a send out of the chat, as it goes again under its client ID. */
  forget(this: AppStore, clientId: string) {
    const copy = chat.findLocal(this.state, clientId);
    if (copy) this.removeCopy(copy);
  }

  removeCopy(this: AppStore, copy: Message) {
    this.state = chat.removeWhere(this.state, copy.topic, (m) => m.id === copy.id);
    this.scheduleSave();
    this.changed();
  }

  /** A failed send's attachments: those it went with, else as this browser kept them. */
  async heldAttachments(this: AppStore, message: Message): Promise<Outgoing[] | undefined> {
    return (message.clientId && this.localUploads.get(message.clientId)) || (await this.savedAttachments(message));
  }

  /** A message's attachments, as this browser kept them, or else as Vendetta still holds them. */
  async savedAttachments(this: AppStore, message: Message): Promise<Outgoing[] | undefined> {
    const attachments: Outgoing[] = [];
    for (const [index, blob] of message.blobs.entries()) {
      const video = blob.mime === "video/mp4" || blob.mime === "video/quicktime";
      // Kept under its client ID until Vendetta passed it on.
      let data = (await this.blobs.blob(blob.id)) ?? (message.clientId ? await this.blobs.blob(`local-${message.clientId}-${index}`) : undefined);
      // Read whole, so the copy this browser kept can go once it is sent again.
      if (data) data = new Blob([await data.arrayBuffer()], { type: data.type });
      else if (blob.id.startsWith("m-")) {
        // What Vendetta keeps as media (a video, an uploaded file) comes from its URL, never through `fetch`.
        const grant = await this.media.grant(blob.id);
        data = grant.kind === "url" ? await fetch(grant.url).then((r) => (r.ok ? r.blob() : undefined)).catch(() => undefined) : undefined;
      } else if (!blob.id.startsWith("local-")) {
        const url = await this.blobUrl(blob.id);
        data = url ? await fetch(url).then((r) => r.blob()).catch(() => undefined) : undefined;
      }
      if (!data) return undefined;
      const kind = message.kind === "voice" ? "voice" : blob.mime.startsWith("image/") ? "photo" : video ? "video" : "document";
      attachments.push({ kind, mime: blob.mime, data, fileName: blob.fileName, duration: blob.duration });
    }
    return attachments;
  }

  discard(this: AppStore, message: Message) {
    if (!message.clientId) return;
    const current = chat.findLocal(this.state, message.clientId);
    if (current?.delivery !== "failed" && !(current && chat.isHeld(current))) return;
    this.state = chat.discard(this.state, message.clientId);
    this.unanswered.delete(message.clientId);
    // Its uploads are no longer wanted: Vendetta drops what it holds of them.
    this.letGo(message.clientId, current.blobs.length);
    this.release(message.clientId);
    this.marks.discarded(message.clientId);
    this.settleHeld(message.clientId);
    this.discards?.postMessage(message.clientId);
    this.scheduleSave();
    this.changed();
  }

  /** Vendetta passed a send on, or the owner discarded it: what this browser kept to send it again goes, and Vendetta drops its uploads. */
  letGo(this: AppStore, clientId: string, count: number) {
    const held = this.localUploads.get(clientId) ?? [];
    for (const a of held) if (a.upload) this.videoUploads.cancel(a.upload);
    this.localUploads.delete(clientId);
    for (let index = 0; index < Math.max(count, held.length); index++) this.blobs.remove(`local-${clientId}-${index}`);
  }

  /** Vendetta passed the owner's message `id` on, or settled it: its attachments need not be kept to send again. */
  passedOn(this: AppStore, id: string) {
    for (const list of Object.values(this.state.messages)) {
      const message = list.find((m) => m.id === id);
      if (!message) continue;
      if (message.from === "owner" && message.clientId && message.blobs.length) this.letGo(message.clientId, message.blobs.length);
      return;
    }
  }

  /**
   * Sends Vendetta lost in a restart before passing them on, as one `lost`
   * frame names them: each copy this browser still holds goes again once,
   * under its own ID and with its attachments, and runs; one it can no longer
   * send stays, not sent, for the owner.
   */
  async sendLost(this: AppStore, sends: LostSend[]) {
    const seen = new Set<string>();
    for (const lost of sends) {
      const clientId = lost?.client_id;
      if (typeof clientId !== "string" || lost.id == null || seen.has(clientId)) continue;
      seen.add(clientId);
      if (this.uploading.has(clientId)) this.lostUploading.add(clientId);
      // Already on its way, or said it cannot go: Vendetta says `lost` on every connection until it arrives.
      if (this.held.has(clientId) || this.unanswered.has(clientId) || this.uploading.has(clientId) || this.retrying.has(clientId) || this.lostUnsendable.has(clientId)) continue;
      // Only the stale copy: one already going again is a local one.
      const id = String(lost.id);
      const copy = chat.find(this.state, lost.topic ?? undefined, id) ?? chat.findLocal(this.state, clientId);
      if (!copy || copy.id !== id || copy.from !== "owner") continue;
      this.retrying.add(clientId);
      this.askAgain.delete(clientId);
      if (copy.blobs.length) this.lostUploading.add(clientId);
      let why: string | undefined;
      try {
        why = await this.sendAgain(copy, clientId);
      } finally {
        this.retrying.delete(clientId);
      }
      if (!why) continue;
      this.lostUploading.delete(clientId);
      this.lostUnsendable.add(clientId);
      this.failLocal(clientId, "Not sent");
      this.showToast(`Vendetta restarted before your message reached its agent. ${why}`, true);
    }
  }

  /** The voice limit Vendetta last said, kept in this browser, which every recording reads at its start. */
  rememberVoiceLimit(this: AppStore) {
    const seconds = this.state.voiceMaxSeconds;
    if (seconds === undefined || seconds === this.voiceLimit) return;
    this.voiceLimit = seconds;
    writeHere("voiceMaxSeconds", seconds);
  }

  // MARK: Kept voice notes

  /** Keeps a voice note's audio in this browser, within the bound: older or surplus notes' audio goes. */
  keep(this: AppStore, note: KeptVoice) {
    this.kept.push(note);
    this.saveKept();
  }

  /** Stops keeping a note: accepted, discarded, or sent again as another. Its audio stays as any attachment's. */
  release(this: AppStore, clientId: string) {
    const note = this.kept.find((k) => k.clientId === clientId);
    if (!note) return;
    this.kept = this.kept.filter((k) => k !== note);
    // Vendetta has it: its audio is a download like any other now, under the bound.
    for (const id of note.blobs) void this.blobs.unkeep(id);
    this.saveKept();
  }

  /** Releases notes Vendetta accepted, or that have their transcription, as the chat now says. */
  reconcileKept(this: AppStore) {
    for (const note of [...this.kept]) {
      if (!note.message) continue;
      const message = chat.find(this.state, note.topic, note.message);
      if (message && (message.delivery === "accepted" || !!message.transcript)) this.release(note.clientId);
    }
  }

  saveKept(this: AppStore) {
    if (!this.keptReady) return;
    // One never written to its server is nowhere else: it stays until it goes, fails, or is cancelled.
    const waits = (id: string) => !!chat.findLocal(this.state, id)?.unsent || chat.asideHeld(this.state, id);
    const { dropped } = boundKept(this.kept.filter((note) => !waits(note.clientId)), Date.now());
    const gone = new Set(dropped);
    this.kept = this.kept.filter((note) => !gone.has(note));
    for (const note of dropped) for (const id of note.blobs) this.blobs.remove(id);
    void keptVoice.save(this.kept);
  }

  /** Takes a waiting message back: one that waits in this browser is gone, and Vendetta drops one it holds. */
  cancelWaiting(this: AppStore, message: Message): boolean {
    if (!chat.isHeld(message)) return this.press({ text: "Cancel", data: CANCEL_WAITING }, message);
    this.discard(message);
    return true;
  }

  /** Presses a message's button; false when it could not be sent. */
  /** Presses a message's button; a secret request's choice on a save carries the `vault` the owner saw picked. */
  /** Each press carries its own `request`, which a retry of the same press reuses, so Vendetta runs it once. */
  /** A secret ask's Send carries `value`, what the owner typed: sent with the press and kept nowhere. */
  press(this: AppStore, button: Choice, message: Message, vault?: string, request: string = crypto.randomUUID(), value?: string): boolean {
    const sent = this.sendFrame({ type: "press", topic: message.topic ?? null, message: message.id, data: button.data, ...(vault !== undefined ? { vault } : {}), ...(value !== undefined ? { value } : {}), request });
    if (!sent) this.showToast("Offline. Choice not sent.", true);
    return sent;
  }

  /** Opens, or with none closes, the dialog that changes a chat's managers. */
  editManagers(this: AppStore, topic?: string) {
    this.editingManagers = topic;
    this.changed();
  }
}
