// The conversations a terminal showed, each in a file the message log reads: OpenCode's own store is
// private to it. `STATE/transcripts/opencode/SESSION.jsonl`, in the shape of omp's records
// (`crates/omp-records`), and the pictures of its prompts in the folder `SESSION` beside it. It holds
// what the log keeps and no more, for the owner alone, and Vendetta deletes it with the chat.
import { createHash, randomBytes } from "node:crypto";
import { appendFileSync, closeSync, existsSync, fstatSync, linkSync, mkdirSync, openSync, readSync, renameSync, unlinkSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { join } from "node:path";

/** A message as OpenCode 2.6 lists it, of any type. */
export type Listed = {
  id: string; type: string; time: { created: number; streamed?: number; completed?: number };
  text?: string; metadata?: Record<string, unknown>; files?: { data?: string; mime?: string }[];
  content?: Part[]; finish?: string; error?: { type: string }; outcome?: string; command?: string; skill?: string; name?: string;
};
type Part = { type: string; text?: string; id?: string; name?: string; executed?: boolean; time?: { completed?: number };
  state?: { status: string; input?: unknown; content?: { type: string; text?: string }[]; metadata?: Record<string, unknown>;
    error?: { type?: string; message?: string } } };
type Page = { data: readonly Listed[]; cursor?: { next?: string | null } };
/** What of OpenCode's client this asks. */
export type Source = {
  messages(input: { sessionID: string; limit: number; order?: "desc"; cursor?: string }): Promise<Page>;
  inbox(sessionID: string): Promise<readonly { id: string }[]>;
  directory(sessionID: string): string | undefined;
  /** Whether this terminal has it on screen. */
  shows(sessionID: string): boolean;
};

/** The most of one text in a call's input, as the log keeps no more of the whole. */
const INPUT = 64 * 1024;
/** The most of a call's output that is ever shown: its end (`app_wire::tools::DETAIL_OUTPUT_*`). */
const OUTPUT = 4096, LINES = 40;
/** The pictures the apps show, by the ending of their files, and the most one may have. */
const PICTURES: Record<string, string> = { "image/png": "png", "image/jpeg": "jpg", "image/webp": "webp" };
const PICTURE = 8 * 1024 * 1024;
const DECLINED = "The user declined this tool call";
/** How long a terminal that closes waits for the last lines. */
const LAST = 1500;
const AGAIN = Number(process.env.VENDETTA_TEST_OPENCODE_AGAIN_MS) || 1000;

/** A tool call's id. A model may name its calls the same in each message. */
export const callID = (message: string, call: string) => `${message}:${call}`;

function shortened(value: unknown): unknown {
  if (typeof value === "string") return value.length > INPUT ? `${value.slice(0, INPUT)}…` : value;
  if (Array.isArray(value)) return value.map(shortened);
  if (value && typeof value === "object") return Object.fromEntries(Object.entries(value).map(([key, item]) => [key, shortened(item)]));
  return value;
}

/** The end of an output. One line and some bytes more than is shown, by which the reader tells that it was cut. */
const ending = (text: string) => text.trimEnd().split("\n").slice(-LINES - 1).join("\n").slice(-OUTPUT - 1);

/** One line of the file, made only when it is to be written. */
type Line = { id: string; make: (picture: (data: string, ending: string) => string) => object };
const line = (id: string, at: number, message: object, more: object = {}): Line =>
  ({ id, make: () => ({ type: "message", id, timestamp: new Date(at).toISOString(), ...more, message }) });

/** What a message says to the log, and whether nothing more of it is to come. */
export function linesOf(message: Listed): { lines: Line[]; done: boolean } {
  const { id, time } = message;
  const one = (...lines: Line[]) => ({ lines, done: true });
  switch (message.type) {
    case "user": {
      const given = message.metadata?.vendetta;
      return one({ id, make: picture => ({ type: "message", id, timestamp: new Date(time.created).toISOString(),
        ...(typeof given === "string" ? { vendetta: given } : {}),
        message: { role: "user", content: [...(message.text ? [{ type: "text", text: message.text }] : []),
          ...(message.files ?? []).map(file => {
            const kind = PICTURES[file.mime ?? ""];
            return kind && file.data && file.data.length <= PICTURE * 4 / 3
              ? { type: "image", mimeType: file.mime, data: picture(file.data, kind) } : { type: "file" };
          })] } }) });
    }
    case "assistant": {
      const at = time.streamed ?? time.completed;
      if (!at) return { lines: [], done: false };
      const parts = message.content ?? [];
      const tools = parts.filter(part => part.type === "tool");
      // Streamed comes first, also of a reply that was stopped, failed or cut off: how it ended comes after.
      // Only one that waits for a tool here is no end already.
      if (!time.completed && tools.every(part => part.executed)) return { lines: [], done: false };
      const content = parts.flatMap((part): object[] => part.type === "tool"
        ? [{ type: "toolCall", id: callID(id, part.id!), name: part.name, arguments: shortened(typeof part.state?.input === "object" ? part.state.input : {}) }]
        : !part.text ? [] : part.type === "reasoning" ? [{ type: "thinking", thinking: part.text }]
          : part.type === "text" ? [{ type: "text", text: part.text }] : []);
      // What a stopped or failed reply says up to there is no answer: the end of its turn follows.
      const goesOn = message.error || message.finish === "error" || message.finish === "tool-calls" || tools.some(part => !part.executed);
      const ended = tools.filter(({ state }) => state?.status === "completed" || state?.status === "error" || time.completed);
      return {
        lines: [
          ...(content.length ? [line(id, at, { role: "assistant", content, stopReason: goesOn ? "toolUse" : message.finish === "length" ? "length" : "stop" })] : []),
          ...ended.map(part => result(id, part, time.completed ?? at)),
        ],
        done: ended.length === tools.length,
      };
    }
    // How a turn ended.
    case "idle":
      return message.outcome === "failed" || message.outcome === "interrupted"
        ? one(line(id, time.created, { role: "assistant", content: [], stopReason: message.outcome === "failed" ? "error" : "aborted" })) : one();
    // What the owner ran with `!`.
    case "shell": return one(line(id, time.created, { role: "bashExecution", command: message.command ?? "" }));
    case "skill": return one(line(id, time.created, { role: "skill", name: message.name ?? message.skill ?? "" }));
    // Work in the background that ended, or context.
    case "synthetic": {
      const job = message.metadata?.jobID;
      return typeof job === "string" ? one(line(id, time.created, { role: "followUp", job })) : one();
    }
    default: return one();
  }
}

function result(message: string, part: Part, at: number): Line {
  const { state } = part, call = callID(message, part.id!);
  const text = (state?.content ?? []).flatMap(item => item.type === "text" && item.text ? [item.text] : []).join("\n");
  const why = state?.error?.message ?? "";
  const answers = part.name === "question" ? state?.metadata?.answers : undefined;
  return line(`${call}:end`, part.time?.completed ?? at, { role: "toolResult", toolCallId: call, toolName: part.name,
    isError: state?.status !== "completed", content: [{ type: "text", text: ending(text || why) }],
    ...(answers ? { answers: shortened(answers) } : {}), ...(why.startsWith(DECLINED) ? { declined: true } : {}) });
}

/** A conversation's file, and the ids of the lines read of it. */
class Kept {
  private known = new Set<string>();
  private read = 0;
  private inode = 0;
  /** Its last line has no end: whoever wrote it was stopped. */
  private half = false;
  constructor(private folder: string, private session: string) {}

  private get path() { return join(this.folder, `${this.session}.jsonl`); }

  /** Reads on what this or another terminal wrote. */
  refresh(): Set<string> {
    let file: number;
    try { file = openSync(this.path, "r"); }
    catch (error) {
      if ((error as NodeJS.ErrnoException).code !== "ENOENT") throw error;
      this.known = new Set(); this.read = this.inode = 0; this.half = false;
      return this.known;
    }
    try {
      const { ino, size } = fstatSync(file);
      if (ino !== this.inode || size < this.read) { this.known = new Set(); this.read = 0; this.inode = ino; }
      const bytes = Buffer.alloc(size - this.read);
      const end = bytes.subarray(0, readSync(file, bytes, 0, bytes.length, this.read)).lastIndexOf("\n") + 1;
      for (const text of bytes.subarray(0, end).toString().split("\n")) {
        const id = /^\{"type":"message","id":"([^"]+)"/.exec(text)?.[1];
        // One that was cut short has an id all the same.
        if (id && text.endsWith("}")) this.known.add(id);
      }
      this.read += end;
      this.half = end < bytes.length;
    } finally { closeSync(file); }
    return this.known;
  }

  /** Whether it is there, as last read. */
  get there() { return this.inode !== 0; }

  /** Writes those of `lines` it lacks, in one piece: nobody reads a part of an old conversation as news. They
   * are what is missing after the lines `seen`. */
  add(directory: string, lines: Line[], seen: Set<string>) {
    for (let tries = 0; tries < 2; tries++) {
      const known = this.refresh();
      if (!this.there && seen.size) throw new Error("Its file is gone");
      const text = lines.filter(({ id }) => !known.has(id)).map(({ make }) => `${JSON.stringify(make(this.picture))}\n`).join("");
      if (!text) return;
      if (this.there) { appendFileSync(this.path, (this.half ? "\n" : "") + text, { mode: 0o600 }); return; }
      mkdirSync(this.folder, { recursive: true, mode: 0o700 });
      const whole = this.path + this.aside();
      try {
        writeFileSync(whole, `${JSON.stringify({ type: "session", id: this.session, cwd: directory })}\n${text}`, { mode: 0o600, flag: "wx" });
        linkSync(whole, this.path);
        this.refresh();
        return;
      } catch (error) {
        // Another terminal was first.
        if ((error as NodeJS.ErrnoException).code !== "EEXIST") throw error;
      } finally { try { unlinkSync(whole); } catch { /* Never written. */ } }
    }
  }

  private aside = () => `.${process.pid}-${randomBytes(4).toString("hex")}.tmp`;

  private picture = (data: string, ending: string): string => {
    const bytes = Buffer.from(data, "base64");
    const name = `${createHash("sha256").update(bytes).digest("hex")}.${ending}`;
    const path = join(this.folder, this.session, name);
    if (!existsSync(path)) {
      mkdirSync(join(this.folder, this.session), { recursive: true, mode: 0o700 });
      const whole = path + this.aside();
      writeFileSync(whole, bytes, { mode: 0o600, flag: "wx" });
      renameSync(whole, path);
    }
    return name;
  };
}

/** Keeps the files of the conversations it is told of. */
export function createTranscripts(source: Source) {
  const folder = join(process.env.XDG_STATE_HOME || join(homedir(), ".local/state"), "vendetta/transcripts/opencode");
  const files = new Map<string, Kept>();
  /** Those being written, until when, and whether to look again after. */
  const writing = new Map<string, { again: boolean; done: Promise<void> }>();
  const retries = new Map<string, NodeJS.Timeout>();
  /** The messages Vendetta gave that are not in a file yet, by its name for each. */
  const given = new Map<string, { session: string; id: string }>();
  const dropped = new Set<string>();
  let closed = false;

  async function write(session: string, file: Kept) {
    // First: what has left the queue by now is in the conversation when that is read, or nowhere.
    const mine = [...given].filter(([, message]) => message.session === session);
    const queued = mine.length ? new Set((await source.inbox(session)).map(({ id }) => id)) : undefined;
    const was = file.there, known = file.refresh();
    // Deleted with its chat, and not opened since.
    if (was && !file.there && !source.shows(session)) { files.delete(session); return; }
    const found: ReturnType<typeof linesOf>[] = [];
    // The newest first, back to one that is there whole: so is all before it.
    back: for (let cursor: string | undefined, limit = 20; ; limit = 200) {
      const page = await source.messages({ sessionID: session, limit, ...(cursor ? { cursor } : { order: "desc" }) });
      for (const message of page.data) {
        const said = linesOf(message);
        if (said.done && said.lines.length && said.lines.every(({ id }) => known.has(id))) break back;
        found.push(said);
      }
      cursor = page.cursor?.next ?? undefined;
      if (!cursor || !page.data.length) break;
    }
    const lines: Line[] = [];
    for (const said of found.reverse()) {
      lines.push(...said.lines);
      // What comes after it waits, so that all stays in order.
      if (!said.done) break;
    }
    const directory = source.directory(session);
    if (closed || !files.has(session)) return;
    if (directory && lines.length) file.add(directory, lines, known);
    const there = new Set(found.flatMap(said => said.lines.map(({ id }) => id)));
    for (const [name, { id }] of mine) {
      const isRead = there.has(id) || known.has(id);
      if (!isRead && queued!.has(id)) continue;
      given.delete(name);
      if (!isRead) dropped.add(name);
    }
    for (const name of [...dropped].slice(0, -64)) dropped.delete(name);
  }

  /** Brings the conversation's file up to date; one that fails is tried again, ever later. */
  function sync(session: string, wait = AGAIN): Promise<void> {
    const file = files.get(session), current = writing.get(session);
    if (closed || !file) return Promise.resolve();
    if (current) { current.again = true; return current.done; }
    const run = { again: true, done: Promise.resolve() };
    writing.set(session, run);
    return run.done = bring(session, file, run, wait);
  }

  async function bring(session: string, file: Kept, run: { again: boolean }, wait: number) {
    clearTimeout(retries.get(session));
    retries.delete(session);
    try {
      while (run.again && !closed) { run.again = false; await write(session, file); }
    } catch {
      // Nothing is said of it: an error may quote the conversation.
      if (!closed) {
        const retry = setTimeout(() => void sync(session, Math.min(wait * 2, 60_000)), wait);
        retry.unref?.();
        retries.set(session, retry);
      }
    } finally { writing.delete(session); }
  }

  return {
    /** Follows the conversation from now on, as long as this terminal runs. */
    follow(session: string) {
      if (!/^[\w-]{1,128}$/.test(session) || files.has(session)) return;
      files.set(session, new Kept(folder, session));
      void sync(session);
    },
    forget(session: string) { files.delete(session); clearTimeout(retries.get(session)); },
    sync: (session: string) => void sync(session),
    /** OpenCode was given message `id` that Vendetta calls `name`. */
    given(name: string, session: string, id: string) { given.set(name, { session, id }); void sync(session); },
    /** Those it dropped from its queue unread. */
    dropped: () => [...dropped],
    /** Writes what was said last, as this terminal closes: nobody else may show the conversation again. */
    async close() {
      const last = [...files.keys()].filter(session => source.shows(session) || writing.has(session) || retries.has(session));
      let timer: NodeJS.Timeout;
      const late = new Promise<void>(resolve => { timer = setTimeout(resolve, LAST); });
      await Promise.race([Promise.all(last.map(session => sync(session))), late]);
      clearTimeout(timer!);
      closed = true;
      for (const retry of retries.values()) clearTimeout(retry);
    },
  };
}
