// The owner's marks in this browser: a draft per reply, and each marked send
// with its pictures and recordings, kept in their own IndexedDB stores until
// the agent accepts it, so a rejected or failed send goes again whole.
import { type UseStore, del, get, set, clear, update } from "idb-keyval";
import type { ChatState } from "../kit/chatState";
import * as chat from "../kit/chatState";
import {
  type MarkDraft,
  type MarkSend,
  type VoiceClip,
  draftClips,
  isEmptyDraft,
  sendVoices,
  sentText,
  wireMark,
} from "../kit/marks";
import type { Message } from "../kit/models";
import type * as Wire from "../kit/wire";
import { keeping, unneeded } from "./local";
import { openStore } from "./servers";
import { blobToBase64 } from "./storage";
import { refreshViewer } from "./viewer";

let opened: { kv: UseStore; files: UseStore } | undefined;
/** Opened on first use, and never where there is no IndexedDB. */
function stores(): { kv: UseStore; files: UseStore } {
  if (typeof indexedDB === "undefined") throw new Error("No IndexedDB");
  opened ??= { kv: openStore("vendetta-marks", "kv"), files: openStore("vendetta-mark-files", "files") };
  return opened;
}

/** What a marked send needs of the app: the chat, and a way to send as the owner. */
export interface MarkHost {
  readonly state: ChatState;
  /** The worker the server is, which lists its own chats alone. */
  readonly pairedWorker?: string;
  /** Puts the owner's message in the chat. */
  stageMarked(clientId: string, message: { topic?: string; text: string; replyTo: string; marks: Wire.Mark[]; marked: Wire.BlobRef[]; spoken?: Wire.Spoken[] }): void;
  /** Sends a frame for that message, checking a quiet link first; one that can't go fails it at once. */
  sendOwned(frame: Record<string, unknown>, clientId: string): unknown;
  /** Takes a failed message out of the chat. */
  /** Takes the owner's copy of a send out of the chat, as it goes again under its client ID. */
  forget(clientId: string): void;
  showToast(text: string, error?: boolean): void;
  changed(): void;
}

/** A picture to send: its JPEG and the mark numbers it shows. */
export interface PreparedPicture {
  data: Blob;
  numbers: number[];
}

/** Where the marks editor opens: a chat's media, at one item, at a time for a video or sound. */
export interface EditorStart {
  topic?: string;
  blob: string;
  /** Seconds. */
  time?: number;
}

export class MarkStore {
  /** The editor, while it is open. */
  editing?: EditorStart;
  /** Drafts by reply (its first message's ID). */
  drafts: Record<string, MarkDraft> = {};
  /** Sends not yet accepted, by client ID. */
  sends: Record<string, MarkSend> = {};
  ready = false;
  /** What this browser kept of them is read. */
  readonly loaded: Promise<void>;
  private urls = new Map<string, string>();
  private resending = new Set<string>();

  constructor(private readonly host: MarkHost) {
    // After the app around it is made.
    this.loaded = Promise.resolve().then(() => this.load());
  }

  private async load() {
    try {
      const [drafts, sends] = await Promise.all([get("drafts", stores().kv), get("sends", stores().kv)]);
      // Changes made before the stores were read win over what they held.
      if (drafts && typeof drafts === "object") this.drafts = { ...(drafts as Record<string, MarkDraft>), ...this.drafts };
      if (sends && typeof sends === "object") this.sends = { ...(sends as Record<string, MarkSend>), ...this.sends };
    } catch {
      // Private windows: drafts last this page.
    }
    this.ready = true;
    this.settle();
    this.host.changed();
  }

  /** Keeps what `ids` are now, and leaves what other tabs keep beside them. */
  private save(what: "drafts" | "sends", ids: string[]) {
    const own: Record<string, unknown> = what === "drafts" ? this.drafts : this.sends;
    const now = Object.fromEntries(ids.map((id) => [id, own[id]]));
    try {
      void keeping(
        `marks ${what}`,
        update<Record<string, unknown>>(what, (kept) => Object.fromEntries(Object.entries({ ...kept, ...now }).filter(([, value]) => value !== undefined)), stores().kv),
      );
    } catch {
      // Kept for this page only.
    }
  }

  /** Opens the marks editor on a chat's media. */
  open(start: EditorStart) {
    this.editing = start;
    this.host.changed();
  }

  close() {
    this.editing = undefined;
    this.host.changed();
  }

  // MARK: Drafts

  draft(group: string): MarkDraft | undefined {
    return this.drafts[group];
  }

  /** Keeps a draft, or forgets it once empty; its recordings stay until released. */
  setDraft(group: string, draft: MarkDraft | undefined) {
    const value = draft && !isEmptyDraft(draft) ? draft : undefined;
    if (this.drafts[group] === value) return;
    if (value) this.drafts = { ...this.drafts, [group]: value };
    else {
      const { [group]: _, ...rest } = this.drafts;
      this.drafts = rest;
    }
    this.save("drafts", [group]);
    // The viewer's filmstrip shows the draft's marks.
    refreshViewer();
    this.host.changed();
  }

  /** A sent draft: it and its recordings go, but those another draft or send still holds. */
  private settleDraft(group: string) {
    const draft = this.drafts[group];
    if (!draft) return;
    this.setDraft(group, undefined);
    this.releaseClips(draftClips(draft));
  }

  /**
   * Drafts whose chat is gone: one of `deleted`, else, once Vendetta has said which chats there are, one it lacks.
   * A worker lists its own alone, so there only a deletion says it: another computer's chat may be back.
   */
  prune(deleted?: ReadonlySet<string>) {
    if (!deleted && this.host.pairedWorker) return;
    const gone: string[] = [];
    for (const [group, draft] of Object.entries(this.drafts)) {
      if (draft.topic && !this.host.state.topics[draft.topic] && (deleted ? deleted.has(draft.topic) : this.host.state.epoch)) {
        const { [group]: _, ...rest } = this.drafts;
        this.drafts = rest;
        this.releaseClips(draftClips(draft));
        gone.push(group);
      }
    }
    if (gone.length) this.save("drafts", gone);
  }

  // MARK: Recordings and pictures

  /** Keeps a recording in this browser, apart from every cache, until its send is settled. */
  async keepClip(data: Blob, duration?: number): Promise<VoiceClip> {
    const id = `local-voice-${crypto.randomUUID()}`;
    await this.put(id, data);
    return { id, mime: data.type || "audio/webm", size: data.size, ...(duration !== undefined ? { duration } : {}) };
  }

  private async put(id: string, data: Blob) {
    this.urls.set(id, URL.createObjectURL(data));
    try {
      await keeping(id, set(id, data, stores().files));
    } catch {
      // Kept for this page only.
    }
  }

  async file(id: string): Promise<Blob | undefined> {
    try {
      return (await get(id, stores().files)) as Blob | undefined;
    } catch {
      return undefined;
    }
  }

  /** A kept recording's or picture's URL, while this browser has it. */
  async url(id: string): Promise<string | undefined> {
    const known = this.urls.get(id);
    if (known) return known;
    const data = await this.file(id);
    if (!data) return undefined;
    const url = URL.createObjectURL(data);
    this.urls.set(id, url);
    return url;
  }

  private drop(id: string) {
    const url = this.urls.get(id);
    if (url) URL.revokeObjectURL(url);
    this.urls.delete(id);
    unneeded(id);
    try {
      del(id, stores().files).catch(() => {});
    } catch {
      /* nothing kept */
    }
  }

  /** Lets go of recordings no draft or pending send holds. */
  releaseClips(clips: VoiceClip[]) {
    const held = new Set([...Object.values(this.drafts).flatMap(draftClips), ...Object.values(this.sends).flatMap((s) => sendVoices(s).map((v) => v.clip))].map((c) => c.id));
    for (const clip of clips) if (!held.has(clip.id)) this.drop(clip.id);
  }

  private releasePictures(send: MarkSend) {
    for (const picture of send.pictures) this.drop(picture.id);
  }

  // MARK: Sending

  /**
   * Sends marks as a reply, with the pictures that show them and the
   * recordings that speak for them, all kept here until the agent accepts it.
   * Returns false when a recording is no longer in this browser. `replacing`
   * takes the failed copy it goes again for out of the chat, once nothing can stop it.
   */
  async post(send: Omit<MarkSend, "pictures">, pictures: PreparedPicture[], clientId: string = crypto.randomUUID(), replacing?: () => void): Promise<boolean> {
    if (!send.marks.length) return false;
    const voices = sendVoices(send);
    const clips: Blob[] = [];
    for (const voice of voices) {
      const data = await this.file(voice.clip.id);
      if (!data) return false;
      clips.push(data);
    }
    const kept: MarkSend["pictures"] = [];
    for (const [index, picture] of pictures.entries()) {
      const id = `local-${clientId}-m${index}`;
      await this.put(id, picture.data);
      kept.push({ id, mime: picture.data.type || "image/jpeg", numbers: picture.numbers });
    }
    const full: MarkSend = { ...send, pictures: kept };
    this.sends = { ...this.sends, [clientId]: full };
    this.save("sends", [clientId]);
    const text = sentText(send);
    const marks = send.marks.map(wireMark);
    const spoken: Wire.Spoken[] = voices.map((v) => ({ ...(v.mark !== undefined ? { mark: v.mark } : {}), blob: { id: v.clip.id, mime: v.clip.mime, size: v.clip.size, ...(v.clip.duration !== undefined ? { duration: v.clip.duration } : {}) } }));
    // In one step: a page left between the two would have neither copy.
    replacing?.();
    this.host.stageMarked(clientId, { topic: send.topic, text, replyTo: send.replyTo, marks, marked: send.marked, ...(spoken.length ? { spoken } : {}) });
    const frame: Record<string, unknown> = { type: "send", client_id: clientId, topic: send.topic ?? null, reply_to: send.replyTo, marks };
    if (text) frame.text = text;
    const attachments: Record<string, unknown>[] = [];
    for (const [index, picture] of pictures.entries()) {
      attachments.push({ kind: "photo", mime: kept[index].mime, data: await blobToBase64(picture.data), marks: picture.numbers });
    }
    for (const [index, voice] of voices.entries()) {
      const value: Record<string, unknown> = { kind: "voice", mime: voice.clip.mime, data: await blobToBase64(clips[index]) };
      if (voice.clip.duration !== undefined) value.duration = voice.clip.duration;
      if (voice.mark !== undefined) value.marks = [voice.mark];
      attachments.push(value);
    }
    if (attachments.length) frame.attachments = attachments;
    await this.host.sendOwned(frame, clientId);
    return true;
  }

  /** Whether a message is a marked send this browser keeps. */
  holds(message: Message): boolean {
    return !!message.clientId && !!this.sends[message.clientId];
  }

  /** A marked send that went before, sent again whole: marks, pictures, recordings, and words. */
  async resend(message: Message): Promise<boolean> {
    const why = await this.again(message);
    if (why) this.host.showToast(why, true);
    return why === undefined;
  }

  /**
   * Sends a marked send again whole. With `sameId` (a failed one, or one a
   * restart lost) it goes under its own ID, which Vendetta runs at most once,
   * and replaces it, or keeps its place `inPlace`; else as a new send, the old one staying as it was.
   * Undefined once on its way, else why not ("" while it already goes).
   */
  async again(message: Message, sameId = message.delivery === "failed", inPlace = false): Promise<string | undefined> {
    const client = message.clientId;
    if (!client || this.resending.has(client)) return "";
    const send = this.sends[client];
    if (!send) return "Its marked pictures or recordings are no longer in this browser.";
    this.resending.add(client);
    try {
      const pictures: PreparedPicture[] = [];
      for (const picture of send.pictures) {
        const data = await this.file(picture.id);
        if (!data) return "Its marked pictures or recordings are no longer in this browser.";
        pictures.push({ data, numbers: picture.numbers });
      }
      const { pictures: _, ...rest } = send;
      if (!(await this.post(rest, pictures, sameId ? client : undefined, sameId && !inPlace ? () => this.host.forget(client) : undefined))) {
        return "Its recordings are no longer in this browser.";
      }
      if (sameId) return undefined;
      // The new send keeps the recordings; the old one's pictures go.
      const { [client]: old, ...others } = this.sends;
      this.sends = others;
      this.save("sends", [client]);
      if (old) this.releasePictures(old);
      this.host.changed();
      return undefined;
    } finally {
      this.resending.delete(client);
    }
  }

  /** A failed marked send given up: its pictures go; its draft and recordings stay for the owner. */
  discarded(clientId: string) {
    const send = this.sends[clientId];
    if (!send) return;
    const { [clientId]: _, ...rest } = this.sends;
    this.sends = rest;
    this.save("sends", [clientId]);
    this.releasePictures(send);
    this.releaseClips(sendVoices(send).map((v) => v.clip));
  }

  /** Lets go of what the sends the agent accepted kept: their drafts, pictures, and recordings. */
  settle() {
    if (!this.ready) return;
    const accepted = Object.keys(this.sends).filter((client) => chat.findLocal(this.host.state, client)?.delivery === "accepted");
    if (!accepted.length) return;
    for (const client of accepted) {
      const send = this.sends[client];
      const { [client]: _, ...rest } = this.sends;
      this.sends = rest;
      this.releasePictures(send);
      if (send.draft) this.settleDraft(send.draft);
      this.releaseClips(sendVoices(send).map((v) => v.clip));
    }
    this.save("sends", accepted);
  }

  /** Unpairing forgets every draft, send, picture, and recording. */
  async clear() {
    for (const url of this.urls.values()) URL.revokeObjectURL(url);
    this.urls.clear();
    this.drafts = {};
    this.sends = {};
    try {
      await Promise.all([clear(stores().kv), clear(stores().files)]);
    } catch {
      /* nothing kept */
    }
  }
}
