// Keeps one authenticated WebSocket alive with reconnect and resume.
import type { Endpoints, WorkerAddress } from "../kit/connect";
import { Inflater } from "../kit/rust";
import { Backoff } from "../kit/support";

export type Credentials = { kind: "token"; token: string } | { kind: "pairing"; code: string; deviceName: string };

export type LinkState =
  | { kind: "idle" }
  | { kind: "connecting" }
  | { kind: "online" }
  | { kind: "waiting"; seconds: number }
  /** The server refused this device; reconnecting will not help. */
  | { kind: "refused"; code: string; message: string };

/** When a send checks the link before it goes, and how long it waits, in seconds. */
const CHECK_AFTER = 15;

export const LinkHealth = {
  /** A link silent this long may be dead without knowing it: a send pings first. */
  checkAfter: CHECK_AFTER,
  /** How long a send waits for the server to answer that ping. */
  pingWait: 3,
  /** How long a send waits for a fresh connection before it fails as not sent. */
  reconnectWait: 8,
  /** How long a connection may take from opening to being welcomed before it is tried again. */
  connectTimeout: 15,
  /** Whether a send must check the link: nothing came from the server for `after` seconds. */
  needsCheck(lastFrame: number, now: number = Date.now(), after: number = CHECK_AFTER): boolean {
    return now - lastFrame > after * 1000;
  },
};

/**
 * What became of one send written through `Session.sendChecked`: written to a
 * live connection, never left this browser, or a write that failed on the link,
 * which Vendetta may or may not have.
 */
export type SendDelivery = "written" | "notSent" | "unconfirmed";

/** The network as the browser reports it: usable or not, and over which kind of link. */
export interface NetworkPath {
  online: boolean;
  /** What `navigator.connection` says of the link, as far as it says. */
  via: string;
}

/**
 * Whether moving to `next` from `previous` should replace the connection at
 * once: the network came back, or now runs over another kind of link, where the
 * old socket is likely dead. The first report only says how things are.
 */
export function pathReconnects(next: NetworkPath, previous?: NetworkPath): boolean {
  if (!next.online || !previous) return false;
  return !previous.online || previous.via !== next.via;
}

export interface SessionOptions {
  url: string;
  /** A coordinator pairing's endpoints: where each connection goes. Without, always `url`. */
  endpoints?: Endpoints;
  /** The worker serving directly, or null on the paired server, after each change. */
  onEndpoint?: (direct: WorkerAddress | null) => void;
  /** The coordinator named its workers again, as a worker linked or dropped off. */
  onWorkers?: (workers: WorkerAddress[]) => void;
  credentials: Credentials;
  pingInterval?: number;
  resume: () => { epoch: string; seq: number };
  /** Content keys of the messages held: a snapshot leaves out history the client has. */
  known?: () => string[];
  onFrame: (frame: Record<string, unknown>, text?: string) => void;
  onState: (state: LinkState) => void;
  /** A frame this client could not read or apply: said, never a reason to drop the link. */
  onFrameError?: (error: unknown, frame?: Record<string, unknown>) => void;
}

/** A deflated frame's JSON text (RFC 1951, no header). */
async function inflate(data: ArrayBuffer): Promise<string> {
  // Written straight into the stream: a Blob's read goes through the browser's blob store,
  // which a busy host can fail ("NotReadableError: The I/O read operation failed").
  const stream = new DecompressionStream("deflate-raw");
  const writer = stream.writable.getWriter();
  // Data it cannot inflate fails the read below; these only say so again.
  writer.write(new Uint8Array(data)).catch(() => {});
  writer.close().catch(() => {});
  return new Response(stream.readable).text();
}

export class Session {
  private socket?: WebSocket;
  private backoff = new Backoff();
  private timer?: ReturnType<typeof setTimeout>;
  private pinger?: ReturnType<typeof setInterval>;
  private stopped = false;
  private lastFrame = Date.now();
  private authenticated = false;
  /** Counts connections that reached the server, so a wait can tell a fresh one. */
  private connections = 0;
  /** Bounds one attempt from opening the socket to being welcomed. */
  private connectTimer?: ReturnType<typeof setTimeout>;
  /** A check of a quiet link under way, which sends and nudges share. */
  private checking?: Promise<boolean>;
  /** The next hello asks for the full state instead of resuming. */
  private fresh = false;
  /** While a worker serves, how often the coordinator is looked for again. */
  private retrier?: ReturnType<typeof setInterval>;
  /** A connection that tries the coordinator, while a worker serves. */
  private trial?: WebSocket;
  /** Connections this session closed on purpose, to replace them: their end says nothing of their endpoint. */
  private replaced = new WeakSet<WebSocket>();
  state: LinkState = { kind: "idle" };
  private credentials: Credentials;

  constructor(private options: SessionOptions) {
    this.credentials = options.credentials;
  }

  start() {
    this.stopped = false;
    clearInterval(this.retrier);
    if (this.options.endpoints) this.retrier = setInterval(() => this.tryCoordinator(), 1000);
    this.connect();
  }

  stop() {
    this.stopped = true;
    clearInterval(this.retrier);
    this.trial?.close();
    this.trial = undefined;
    if (this.socket) this.replaced.add(this.socket);
    clearTimeout(this.timer);
    clearTimeout(this.connectTimer);
    clearInterval(this.pinger);
    this.socket?.close();
    this.socket = undefined;
    this.set({ kind: "idle" });
  }

  /** Reconnect now, e.g. after the network or the tab came back. A quiet
   *  link that looks open is checked as a send checks it: a ping, and a fresh
   *  connection if that goes unanswered. */
  nudge() {
    if (this.stopped || this.state.kind === "refused") return;
    this.backoff.reset();
    this.tryCoordinator(true);
    if (this.state.kind === "waiting") {
      clearTimeout(this.timer);
      this.connect();
    } else if (this.state.kind === "online" && LinkHealth.needsCheck(this.lastFrame)) {
      void this.check(LinkHealth.checkAfter, LinkHealth.pingWait);
    }
  }

  /** The network may have moved under an open link: ping it now, whether
   *  quiet or not, and replace it if nothing answers in time. */
  probe() {
    if (this.stopped || this.state.kind !== "online") return;
    void this.check(0, LinkHealth.pingWait);
  }

  /** The network went away: the link is down, and waits to be tried again. */
  down() {
    if (this.stopped || this.state.kind === "refused" || this.state.kind === "waiting") return;
    const old = this.socket;
    if (old) {
      this.replaced.add(old);
      old.onclose = old.onmessage = old.onerror = null;
      old.close();
      this.socket = undefined;
    }
    clearInterval(this.pinger);
    clearTimeout(this.connectTimer);
    this.retry();
  }

  /** Replace the connection at once, as when the page returns from being
   *  hidden: a socket the browser suspended can look open long after it died. */
  reconnect() {
    if (this.stopped || this.state.kind === "refused") return;
    this.backoff.reset();
    this.tryCoordinator(true);
    const old = this.socket;
    if (!old) return this.nudge();
    // The old socket's close must not schedule a retry of its own, nor count against its endpoint.
    this.replaced.add(old);
    old.onclose = old.onmessage = old.onerror = null;
    clearInterval(this.pinger);
    old.close();
    this.socket = undefined;
    clearTimeout(this.timer);
    this.connect();
  }

  /** Reconnect for the full state, as when the app may have missed
   *  something: the server answers a hello without a cursor with a snapshot. */
  resync() {
    this.fresh = true;
    this.reconnect();
  }

  /** Send a request on the live connection; false when offline. */
  send(frame: unknown): boolean {
    if (this.state.kind !== "online" || !this.socket || this.socket.readyState !== WebSocket.OPEN) return false;
    try {
      this.socket.send(JSON.stringify(frame));
      return true;
    } catch {
      this.socket.close();
      return false;
    }
  }

  /**
   * Sends a message the owner wrote, checking the link first when it has been
   * silent: a ping, and a fresh connection if that goes unanswered. Written at
   * most once and never again on its own: a send that finds no live link in
   * time is not sent, and one whose write fails is unconfirmed.
   */
  async sendChecked(
    frame: unknown,
    staleAfter: number = LinkHealth.checkAfter,
    pingWait: number = LinkHealth.pingWait,
    reconnectWait: number = LinkHealth.reconnectWait,
  ): Promise<SendDelivery> {
    const text = JSON.stringify(frame);
    if (!(await this.live(staleAfter, pingWait, reconnectWait))) return "notSent";
    const socket = this.socket;
    // A closing socket drops what it is given: nothing left.
    if (this.state.kind !== "online" || !socket || socket.readyState !== WebSocket.OPEN) return "notSent";
    try {
      socket.send(text);
      return "written";
    } catch {
      socket.close();
      return "unconfirmed";
    }
  }

  /** Whether a live connection is at hand, after a ping or a reconnect if needed. */
  private async live(staleAfter: number, pingWait: number, reconnectWait: number): Promise<boolean> {
    if (this.stopped || this.state.kind === "refused") return false;
    if (this.isOpen() && !LinkHealth.needsCheck(this.lastFrame, Date.now(), staleAfter)) return true;
    const before = this.connections;
    if (this.isOpen()) {
      if (await this.check(staleAfter, pingWait)) return true;
    } else {
      this.nudge();
    }
    return this.wait(reconnectWait, () => this.connections > before && this.state.kind === "online");
  }

  /** Pings a quiet link and replaces it if nothing answers in `pingWait`: true when it answered. */
  private check(staleAfter: number, pingWait: number): Promise<boolean> {
    if (!this.isOpen()) return Promise.resolve(false);
    if (!LinkHealth.needsCheck(this.lastFrame, Date.now(), staleAfter)) return Promise.resolve(true);
    this.checking ??= (async () => {
      const heard = this.lastFrame;
      const socket = this.socket;
      try {
        socket?.send(JSON.stringify({ type: "ping" }));
      } catch {
        /* the wait below finds it silent */
      }
      const answered = await this.wait(pingWait, () => this.lastFrame > heard && this.state.kind === "online");
      // Silent: the link is dead without knowing it. Replace it.
      if (!answered && this.socket === socket) this.reconnect();
      return answered;
    })().finally(() => (this.checking = undefined));
    return this.checking;
  }

  private isOpen(): boolean {
    return this.state.kind === "online" && this.socket?.readyState === WebSocket.OPEN;
  }

  /** Waits up to `seconds` for `condition`, checking it as time passes. */
  private wait(seconds: number, condition: () => boolean): Promise<boolean> {
    const deadline = Date.now() + seconds * 1000;
    return new Promise((resolve) => {
      const step = () => {
        if (condition()) return resolve(true);
        if (this.stopped || Date.now() >= deadline) return resolve(false);
        setTimeout(step, 50);
      };
      step();
    });
  }

  private set(state: LinkState) {
    if (JSON.stringify(state) === JSON.stringify(this.state)) return;
    this.state = state;
    this.options.onState(state);
  }

  /** Where this connection goes: the paired server, or a worker while the coordinator is silent. */
  private target(): string {
    const endpoints = this.options.endpoints;
    if (!endpoints) return this.options.url;
    const target = endpoints.target(Date.now());
    // Another endpoint holds other state: it is read whole.
    if (target.fresh) this.fresh = true;
    this.options.onEndpoint?.(target.worker);
    return target.url;
  }

  /** While a worker serves: once due, or `now` (the page came back, its timers maybe frozen
   *  meanwhile), a connection to the coordinator, and back to it if it answers. */
  private tryCoordinator(now = false) {
    const endpoints = this.options.endpoints;
    if (this.stopped || !endpoints || this.trial || this.credentials.kind !== "token") return;
    const url = now ? (endpoints.direct() ? endpoints.coordinator : undefined) : endpoints.retryDue(Date.now());
    if (!url) return;
    let trial: WebSocket;
    try {
      trial = new WebSocket(url);
    } catch {
      return;
    }
    this.trial = trial;
    const token = this.credentials.token;
    const done = setTimeout(() => trial.close(), LinkHealth.connectTimeout * 1000);
    trial.onopen = () => trial.send(JSON.stringify({ type: "hello", token, epoch: "", cursor: "0" }));
    trial.binaryType = "arraybuffer";
    trial.onmessage = async (event) => {
      const data: unknown = event.data;
      let type: unknown;
      try {
        // A large snapshot comes deflated.
        const text = typeof data === "string" ? data : await inflate(data as ArrayBuffer);
        type = (JSON.parse(text) as { type?: unknown }).type;
      } catch {
        return;
      }
      if (type !== "welcome" && type !== "snapshot") return;
      if (this.trial !== trial) return;
      trial.onclose = null;
      trial.close();
      clearTimeout(done);
      this.trial = undefined;
      if (this.stopped) return;
      endpoints.coordinatorAnswered();
      this.options.onEndpoint?.(null);
      this.reconnect();
    };
    trial.onclose = () => {
      clearTimeout(done);
      if (this.trial === trial) this.trial = undefined;
    };
    trial.onerror = () => trial.close();
  }

  private connect() {
    if (this.stopped) return;
    this.set({ kind: "connecting" });
    this.authenticated = false;
    let socket: WebSocket;
    try {
      socket = new WebSocket(this.target());
    } catch {
      this.options.endpoints?.failed(Date.now());
      this.retry();
      return;
    }
    this.socket = socket;
    socket.binaryType = "arraybuffer";
    let refused = false;
    // A socket stuck connecting, or never welcomed, is tried again.
    clearTimeout(this.connectTimer);
    this.connectTimer = setTimeout(() => {
      if (this.socket === socket && !this.authenticated) socket.close();
    }, LinkHealth.connectTimeout * 1000);
    socket.onopen = () => {
      this.lastFrame = Date.now();
      let first: Record<string, unknown>;
      if (this.credentials.kind === "pairing") {
        first = { type: "pair", code: this.credentials.code, device_name: this.credentials.deviceName };
      } else {
        const point = this.fresh ? { epoch: "", seq: 0 } : this.options.resume();
        this.fresh = false;
        first = { type: "hello", token: this.credentials.token, epoch: point.epoch, cursor: String(point.seq), deflate: "stream" };
        let known: string[] = [];
        try {
          known = this.options.known?.() ?? [];
        } catch (error) {
          // A state that cannot say what it holds asks for everything.
          console.error("Vendetta: the messages held could not be listed", error);
        }
        if (known.length) first.known = known;
      }
      socket.send(JSON.stringify(first));
      const interval = (this.options.pingInterval ?? 25) * 1000;
      clearInterval(this.pinger);
      // Each ping gets a pong; a silent link is closed so it reconnects quickly.
      this.pinger = setInterval(() => {
        if (Date.now() - this.lastFrame > interval * 2.5) {
          socket.close();
          return;
        }
        if (socket.readyState === WebSocket.OPEN) socket.send(JSON.stringify({ type: "ping" }));
      }, interval);
    };
    // Once the first frame agrees, every binary frame continues one deflate stream
    // (`features.deflate_stream`); before that, each is deflated on its own.
    let inflater: Inflater | undefined;
    let closed = false;
    const decode = async (data: unknown): Promise<string> => {
      if (typeof data === "string") return data;
      // A frame queued past the link's end is dropped, as receive drops what is not JSON.
      if (closed) return "";
      if (!inflater) return inflate(data as ArrayBuffer);
      return inflater.frame(new Uint8Array(data as ArrayBuffer));
    };
    /** The stream cannot go on past a frame it could not read: the link starts over. */
    const broken = (error: unknown) => {
      console.error("Vendetta: the link's deflate stream broke", error);
      if (this.socket === socket) socket.close();
    };
    // A deflated frame is inflated first; later frames wait for it, in order.
    let inflating: Promise<void> | undefined;
    socket.onmessage = (event) => {
      this.lastFrame = Date.now();
      const data: unknown = event.data;
      if (!inflating && (typeof data === "string" || inflater)) {
        let text: string;
        try {
          text = typeof data === "string" ? data : inflater!.frame(new Uint8Array(data as ArrayBuffer));
        } catch (error) {
          return broken(error);
        }
        return receive(text);
      }
      const step = (inflating ?? Promise.resolve()).then(async () => receive(await decode(data)));
      inflating = step;
      // A frame that cannot be inflated is said and skipped; the link stays, as closing it
      // only to be sent the same frame again would loop. Before the welcome, the link is of
      // no use without it: it is tried again now, not once the connect timeout ends it.
      // A stream's frame cannot be skipped.
      step.catch((error) => {
        if (inflater) broken(error);
        else if (this.socket === socket && !this.authenticated) {
          console.error("Vendetta: the server's first frame could not be read", error);
          socket.close();
        } else this.frameError(error);
      }).finally(() => {
        if (inflating === step) inflating = undefined;
      });
    };
    const receive = (text: string) => {
      let frame: Record<string, unknown>;
      try {
        frame = JSON.parse(text);
      } catch {
        return;
      }
      const type = frame.type;
      if (type === "error" && typeof frame.code === "string" && ["unauthorized", "pairing", "busy"].includes(frame.code)) {
        // A busy server is temporary; a refused device is not.
        if (frame.code !== "busy") {
          refused = true;
          this.set({ kind: "refused", code: frame.code, message: typeof frame.message === "string" ? frame.message : "Refused" });
        }
        this.options.onFrame(frame);
        return;
      }
      if (type === "paired" && typeof frame.token === "string") this.credentials = { kind: "token", token: frame.token };
      const endpoints = this.options.endpoints;
      if (endpoints && (type === "snapshot" || type === "welcome")) {
        // Before its list: a worker's pairing reads it for showing only.
        endpoints.serving(typeof frame.self_worker === "string" ? frame.self_worker : undefined);
        endpoints.workers(frame.workers);
        if (!this.authenticated) endpoints.answered(Date.now());
        this.options.onEndpoint?.(endpoints.direct());
        this.options.onWorkers?.(Array.isArray(frame.workers) ? (frame.workers as WorkerAddress[]) : []);
      }
      if (endpoints && type === "workers") {
        endpoints.workers(frame.workers);
        this.options.onEndpoint?.(endpoints.direct());
        this.options.onWorkers?.(Array.isArray(frame.workers) ? (frame.workers as WorkerAddress[]) : []);
      }
      if (!this.authenticated && (type === "snapshot" || type === "welcome")) {
        if ((frame.features as { deflate_stream?: boolean } | undefined)?.deflate_stream) inflater = new Inflater();
        this.authenticated = true;
        clearTimeout(this.connectTimer);
        this.connections++;
        this.backoff.reset();
        this.set({ kind: "online" });
      }
      try {
        this.options.onFrame(frame, text);
      } catch (error) {
        this.frameError(error, frame);
      }
    };
    socket.onclose = () => {
      // Frames still queued read none: the stream's memory goes with the link.
      closed = true;
      inflater?.free();
      inflater = undefined;
      // Only a connection's own end counts against its endpoint: one this session replaced does not.
      const own = this.socket === socket && !this.replaced.has(socket);
      clearInterval(this.pinger);
      if (this.socket === socket) clearTimeout(this.connectTimer);
      if (this.socket === socket) this.socket = undefined;
      if (refused || this.stopped) return;
      if (own) this.options.endpoints?.failed(Date.now());
      this.retry();
    };
    socket.onerror = () => socket.close();
  }

  private frameError(error: unknown, frame?: Record<string, unknown>) {
    console.error("Vendetta: a frame from the server could not be applied", frame?.type, error);
    try {
      this.options.onFrameError?.(error, frame);
    } catch (again) {
      console.error("Vendetta: handling that failure failed too", again);
    }
  }

  private retry() {
    if (this.stopped) return;
    // A coordinator pairing tries again soon enough to move to a worker on time.
    const delay = this.options.endpoints?.hasWorkers() ? Math.min(this.backoff.next(), 2) : this.backoff.next();
    this.set({ kind: "waiting", seconds: delay });
    clearTimeout(this.timer);
    this.timer = setTimeout(() => this.connect(), delay * 1000);
  }
}
