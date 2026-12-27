// The chats read from the message log (docs/app-protocol.md, "The message log"): sends what the kit's book asks for
// while a screen shows them, hands it each answer, and keeps it on this device, so they open at once and offline.
import { type LogAsk, type LogBook, type LogDrawn, type LogStand, type LogUnreadable, type LoggedChat, drawLog, logBlobs, logKey, newBook } from "../kit/log";
import type * as Wire from "../kit/wire";
import { base64ToBlob, keptLog } from "./storage";
import type { AppStore } from "./store";

interface Changed {
  list: boolean;
  chats: [worker: string, chat: string][];
  /** Chats deleted, shown here or not. */
  gone: [worker: string, chat: string][];
  /** What the book follows was refused: `again` after so long. */
  again_ms?: number;
}

/** One chat as it stands: another object once its rows or its standing change. */
export interface LogView {
  stand: LogStand;
}

const SAVE_MS = 3000;
const SAVE_BY_MS = 15_000;
/** A save this browser had no room for is tried again after this, twice as long each time. */
const SAVE_AGAIN_MS = 60_000;
const SAVE_AGAIN_MOST_MS = 3_600_000;

export class LogReader {
  /** Every chat of every computer, the last active first; none until what this device keeps is read. */
  chats?: LoggedChat[];
  /** Every computer's chats were listed since the page loaded. */
  listed = false;
  /** The computers whose log can't be read now: what is new there is not in the list. */
  unreadable: LogUnreadable[] = [];
  /** Why the last listing failed. */
  error?: string;
  private book?: LogBook;
  private loading?: Promise<void>;
  /** How many screens show the list, and the chats that are open. */
  private lists = 0;
  private open = new Map<string, { worker: string; chat: string }>();
  private views = new Map<string, LogView>();
  private listing = 0;
  /** Why a part of the listing under way failed. */
  private refused?: string;
  private again?: { at: number; timer: ReturnType<typeof setTimeout> };
  private unsaved = false;
  /** The pause after a save there was no room for, and when it is over: each try writes the whole book. */
  private savePause = 0;
  private saveFrom = 0;
  /** The pairing ended while the book was being read from storage. */
  private forgetting = false;
  private files = new Map<string, Promise<string | undefined>>();

  constructor(private readonly app: AppStore) {}

  // MARK: What screens show

  /** Lists the chats, and follows them until the returned call. */
  showList(): () => void {
    this.lists++;
    this.begin();
    return () => void this.lists--;
  }

  /** Reads a chat, and follows it until the returned call. */
  show(worker: string, chat: string): () => void {
    const key = logKey(worker, chat);
    this.open.set(key, { worker, chat });
    this.book?.open(worker, chat);
    this.look();
    this.begin();
    return () => {
      this.open.delete(key);
      this.views.delete(key);
      this.book?.close(worker, chat);
    };
  }

  /** An open chat; none until what this device keeps is read. */
  view(worker: string, chat: string): LogView | undefined {
    return this.views.get(logKey(worker, chat));
  }

  draw(worker: string, chat: string, options: { showThinking: boolean; showToolCalls: boolean; mode: string }): LogDrawn | undefined {
    return this.book && drawLog(this.book, worker, chat, options);
  }

  /** The top of an open chat's rows was reached. */
  older(worker: string, chat: string) {
    this.book?.older(worker, chat);
    this.ask();
  }

  /** Tries a chat again that could not be read. */
  retry(worker: string, chat: string) {
    this.book?.open(worker, chat);
    if (this.look()) this.app.changed();
    this.ask();
  }

  /** Lists the computers and their chats again. */
  refresh() {
    this.error = undefined;
    this.book?.refresh();
    this.ask();
  }

  // MARK: The link

  connected() {
    this.book?.connected();
    this.ask();
  }

  told(worker?: string) {
    this.book?.told(worker);
    this.ask();
  }

  private begin() {
    if (this.book) return this.ask();
    this.loading ??= this.load();
  }

  private async load() {
    const saved = await keptLog.load();
    if (this.forgetting) return;
    const book = newBook(saved);
    this.book = book;
    if (this.app.isOnline) book.connected();
    for (const { worker, chat } of this.open.values()) book.open(worker, chat);
    this.chats = JSON.parse(book.kept()) as LoggedChat[];
    this.look();
    this.app.changed();
    this.ask();
  }

  /** Sends what the book asks for, while something shows it: nothing is asked for a list nobody looks at. */
  private ask() {
    const book = this.book;
    if (!book || !this.app.isOnline || !(this.lists || this.open.size)) return;
    for (const ask of JSON.parse(book.asks()) as LogAsk[]) {
      const lists = ask.action === "computers" || ask.action === "chats";
      if (lists && !this.listing++) this.refused = undefined;
      void this.app.call("log", ask.action, ask.args).then((outcome) => {
        if (lists) {
          this.listing--;
          if (outcome.kind !== "done" && this.app.isOnline) this.refused = outcome.message;
          if (!this.listing) this.error = this.refused;
        }
        if (this.book !== book) return;
        const done = outcome.kind === "done";
        const changed = JSON.parse(done ? book.answered(ask.id, JSON.stringify(outcome.value ?? null)) : book.failed(ask.id)) as Changed;
        // A connection that ended says so itself, and the next one asks again; so does the book for a gap it fills.
        if (!done && this.app.isOnline && ask.args.before !== undefined && changed.again_ms === undefined) this.app.showToast("Earlier messages couldn't be read", true);
        if (changed.gone.length) this.forgetFiles(changed.gone.map(([worker, chat]) => logBlobs(worker, chat)));
        if (changed.again_ms !== undefined) this.askAgain(changed.again_ms);
        if (changed.list) {
          this.chats = JSON.parse(book.kept()) as LoggedChat[];
          this.unreadable = JSON.parse(book.unreadable()) as LogUnreadable[];
        }
        if (changed.list || changed.chats.length) {
          this.unsaved = true;
          this.app.scheduleSave(SAVE_MS, SAVE_BY_MS);
        }
        this.look(new Set(changed.chats.map(([worker, chat]) => logKey(worker, chat))));
        this.ask();
        if (lists && !this.listing && !this.error && done) this.listed = true;
        this.app.changed();
      });
    }
  }

  /** What was refused goes again by itself, once for all of it. */
  private askAgain(ms: number) {
    const at = Date.now() + ms;
    if (this.again && this.again.at <= at) return;
    clearTimeout(this.again?.timer);
    const timer = setTimeout(() => {
      this.again = undefined;
      this.book?.again();
      this.ask();
    }, ms);
    this.again = { at, timer };
  }

  /** Looks at the open chats again: whether one stands otherwise, or is among the `changed`. */
  private look(changed?: ReadonlySet<string>): boolean {
    const book = this.book;
    if (!book) return false;
    let any = false;
    for (const [key, { worker, chat }] of this.open) {
      const stand = JSON.parse(book.stand(worker, chat)) as LogStand;
      const known = this.views.get(key);
      if (known && !changed?.has(key) && JSON.stringify(known.stand) === JSON.stringify(stand)) continue;
      this.views.set(key, { stand });
      any = true;
    }
    return any;
  }

  // MARK: Pictures

  /** A stored file's object URL, read in parts and cached as any attachment. */
  file(id: string, { worker, hash, mime }: { worker: string; hash: string; mime: string }): Promise<string | undefined> {
    let reading = this.files.get(id);
    if (!reading) {
      reading = this.readFile(id, worker, hash, mime).finally(() => this.files.delete(id));
      this.files.set(id, reading);
    }
    return reading;
  }

  private async readFile(id: string, worker: string, hash: string, mime: string): Promise<string | undefined> {
    const parts: Blob[] = [];
    for (let offset = 0; ; ) {
      const outcome = await this.app.call("log", "file", { worker, hash, offset });
      const data = outcome.kind === "done" ? (outcome.value as Wire.LogFilePart).data : undefined;
      if (data === undefined) return undefined;
      if (!data) break;
      const part = base64ToBlob(data, mime);
      parts.push(part);
      offset += part.size;
    }
    // Its chat was deleted, or the pairing ended, meanwhile.
    if (!this.files.has(id)) return undefined;
    return parts.length ? this.app.blobs.store(id, new Blob(parts, { type: mime })) : undefined;
  }

  /** The pictures of deleted chats go from this device too. */
  private forgetFiles(starts: string[]) {
    for (const id of [...this.files.keys()]) if (starts.some((start) => id.startsWith(start))) this.files.delete(id);
    void this.app.blobs.removeAll(starts);
  }

  // MARK: Keeping

  /** Keeps the book on this device, if it changed, and tries again when that fails. */
  async save() {
    const book = this.book;
    if (!this.unsaved || !book) return;
    const wait = this.saveFrom - Date.now();
    if (wait > 0) return this.app.scheduleSave(wait);
    this.unsaved = false;
    const kept = await keptLog.save(book.saved());
    if (this.book !== book) return;
    this.savePause = kept ? 0 : Math.min(Math.max(this.savePause * 2, SAVE_AGAIN_MS), SAVE_AGAIN_MOST_MS);
    this.saveFrom = Date.now() + this.savePause;
    if (kept) return;
    this.unsaved = true;
    this.app.scheduleSave(this.savePause);
  }

  /** Forgets every chat, as the pairing ends. */
  async clear() {
    this.forgetting = true;
    clearTimeout(this.again?.timer);
    this.again = undefined;
    this.book = undefined;
    this.chats = undefined;
    this.unreadable = [];
    this.views.clear();
    this.files.clear();
    this.listed = false;
    this.error = undefined;
    this.unsaved = false;
    this.savePause = this.saveFrom = 0;
    await this.loading;
    this.loading = undefined;
    this.forgetting = false;
    await keptLog.clear();
  }
}
