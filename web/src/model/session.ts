// Keeps one authenticated WebSocket alive with reconnect and resume.
import { Backoff } from "../kit/support";

export type Credentials = { kind: "token"; token: string } | { kind: "pairing"; code: string; deviceName: string };

export type LinkState =
  | { kind: "idle" }
  | { kind: "connecting" }
  | { kind: "online" }
  | { kind: "waiting"; seconds: number }
  /** The server refused this device; reconnecting will not help. */
  | { kind: "refused"; code: string; message: string };

export interface SessionOptions {
  url: string;
  credentials: Credentials;
  pingInterval?: number;
  resume: () => { epoch: string; seq: number };
  /** Content keys of the messages held: a snapshot leaves out history the client has. */
  known?: () => string[];
  onFrame: (frame: Record<string, unknown>) => void;
  onState: (state: LinkState) => void;
}

/** A deflated frame's JSON text (RFC 1951, no header). */
async function inflate(data: ArrayBuffer): Promise<string> {
  const stream = new Blob([data]).stream().pipeThrough(new DecompressionStream("deflate-raw"));
  return new Response(stream).text();
}

export class Session {
  private socket?: WebSocket;
  private backoff = new Backoff();
  private timer?: ReturnType<typeof setTimeout>;
  private pinger?: ReturnType<typeof setInterval>;
  private stopped = false;
  private lastFrame = Date.now();
  private authenticated = false;
  /** The next hello asks for the full state instead of resuming. */
  private fresh = false;
  state: LinkState = { kind: "idle" };
  private credentials: Credentials;

  constructor(private options: SessionOptions) {
    this.credentials = options.credentials;
  }

  start() {
    this.stopped = false;
    this.connect();
  }

  stop() {
    this.stopped = true;
    clearTimeout(this.timer);
    clearInterval(this.pinger);
    this.socket?.close();
    this.socket = undefined;
    this.set({ kind: "idle" });
  }

  /** Reconnect now, e.g. after the network or the tab came back. */
  nudge() {
    if (this.stopped || this.state.kind === "refused") return;
    this.backoff.reset();
    if (this.state.kind === "waiting") {
      clearTimeout(this.timer);
      this.connect();
    } else if (this.state.kind === "online" && Date.now() - this.lastFrame > 30_000) {
      // A sleeping laptop leaves a socket that looks open; prove it with a ping.
      this.socket?.send(JSON.stringify({ type: "ping" }));
    }
  }

  /** Replace the connection at once, as when the page returns from being
   *  hidden: a socket the browser suspended can look open long after it died. */
  reconnect() {
    if (this.stopped || this.state.kind === "refused") return;
    this.backoff.reset();
    const old = this.socket;
    if (!old) return this.nudge();
    // The old socket's close must not schedule a retry of its own.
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

  private set(state: LinkState) {
    if (JSON.stringify(state) === JSON.stringify(this.state)) return;
    this.state = state;
    this.options.onState(state);
  }

  private connect() {
    if (this.stopped) return;
    this.set({ kind: "connecting" });
    this.authenticated = false;
    let socket: WebSocket;
    try {
      socket = new WebSocket(this.options.url);
    } catch {
      this.retry();
      return;
    }
    this.socket = socket;
    socket.binaryType = "arraybuffer";
    let refused = false;
    socket.onopen = () => {
      this.lastFrame = Date.now();
      let first: Record<string, unknown>;
      if (this.credentials.kind === "pairing") {
        first = { type: "pair", code: this.credentials.code, device_name: this.credentials.deviceName };
      } else {
        const point = this.fresh ? { epoch: "", seq: 0 } : this.options.resume();
        this.fresh = false;
        first = { type: "hello", token: this.credentials.token, epoch: point.epoch, cursor: String(point.seq) };
        const known = this.options.known?.() ?? [];
        if (known.length) first.known = known;
      }
      // Long frames then come deflated, about a fifth of their size.
      if (typeof DecompressionStream !== "undefined") first.compress = "deflate";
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
    // A deflated frame is inflated first; later frames wait for it, in order.
    let inflating: Promise<void> | undefined;
    socket.onmessage = (event) => {
      this.lastFrame = Date.now();
      const data: unknown = event.data;
      if (typeof data === "string" && !inflating) return receive(data);
      const step = (inflating ?? Promise.resolve()).then(async () =>
        receive(typeof data === "string" ? data : await inflate(data as ArrayBuffer)),
      );
      inflating = step;
      step.catch(() => socket.close()).finally(() => {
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
      if (!this.authenticated && (type === "snapshot" || type === "welcome")) {
        this.authenticated = true;
        this.backoff.reset();
        this.set({ kind: "online" });
      }
      this.options.onFrame(frame);
    };
    socket.onclose = () => {
      clearInterval(this.pinger);
      if (this.socket === socket) this.socket = undefined;
      if (refused || this.stopped) return;
      this.retry();
    };
    socket.onerror = () => socket.close();
  }

  private retry() {
    if (this.stopped) return;
    const delay = this.backoff.next();
    this.set({ kind: "waiting", seconds: delay });
    clearTimeout(this.timer);
    this.timer = setTimeout(() => this.connect(), delay * 1000);
  }
}
