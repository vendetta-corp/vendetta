import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { LinkHealth, type LinkState, type SendDelivery, Session, pathReconnects } from "./session";

/** A WebSocket the test plays the server for. */
class FakeSocket {
  static CONNECTING = 0;
  static OPEN = 1;
  static CLOSING = 2;
  static CLOSED = 3;
  static all: FakeSocket[] = [];
  readyState = FakeSocket.CONNECTING;
  binaryType = "blob";
  sent: Record<string, unknown>[] = [];
  throwOnSend = false;
  onopen: (() => void) | null = null;
  onmessage: ((event: { data: unknown }) => void) | null = null;
  onclose: (() => void) | null = null;
  onerror: (() => void) | null = null;
  constructor(public url: string) {
    FakeSocket.all.push(this);
  }
  send(text: string) {
    if (this.throwOnSend) throw new Error("broken");
    this.sent.push(JSON.parse(text));
  }
  close() {
    if (this.readyState === FakeSocket.CLOSED) return;
    this.readyState = FakeSocket.CLOSED;
    this.onclose?.();
  }
  /** The server accepts the connection and welcomes it. */
  welcome() {
    this.readyState = FakeSocket.OPEN;
    this.onopen?.();
    this.frame({ type: "welcome", epoch: "e", seq: 1 });
  }
  frame(value: Record<string, unknown>) {
    this.onmessage?.({ data: JSON.stringify(value) });
  }
  pings() {
    return this.sent.filter((f) => f.type === "ping").length;
  }
}

const latest = () => FakeSocket.all[FakeSocket.all.length - 1];

function session() {
  const states: LinkState[] = [];
  const s = new Session({
    url: "ws://test",
    credentials: { kind: "token", token: "t" },
    // Keep the heartbeat out of these timelines.
    pingInterval: 1000,
    resume: () => ({ epoch: "", seq: 0 }),
    onFrame: () => {},
    onState: (state) => states.push(state),
  });
  return { s, states };
}

/** An online session, its link last heard `quiet` seconds ago. */
function online(quiet = 0) {
  const made = session();
  made.s.start();
  latest().welcome();
  vi.advanceTimersByTime(quiet * 1000);
  return made;
}

/** Runs a checked send, reporting what became of it and when. */
function track(s: Session, frame: unknown = { type: "send", client_id: "c1" }) {
  const started = Date.now();
  const result: { delivery?: SendDelivery; after?: number } = {};
  void s.sendChecked(frame).then((delivery) => {
    result.delivery = delivery;
    result.after = (Date.now() - started) / 1000;
  });
  return result;
}

/** Lets timers and promise callbacks run for `seconds`. */
async function pass(seconds: number) {
  await vi.advanceTimersByTimeAsync(seconds * 1000);
}

beforeEach(() => {
  vi.useFakeTimers();
  FakeSocket.all = [];
  vi.stubGlobal("WebSocket", FakeSocket);
});

afterEach(() => {
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

describe("LinkHealth", () => {
  it("uses iOS's timings", () => {
    expect(LinkHealth).toMatchObject({ checkAfter: 15, pingWait: 3, reconnectWait: 8, connectTimeout: 15 });
    expect(LinkHealth.needsCheck(0, 15_000)).toBe(false);
    expect(LinkHealth.needsCheck(0, 15_001)).toBe(true);
  });
});

describe("a checked send", () => {
  it("goes at once on a link heard from lately, without a ping", async () => {
    const { s } = online(10);
    const result = track(s);
    await pass(0);
    expect(result).toEqual({ delivery: "written", after: 0 });
    expect(latest().pings()).toBe(0);
    expect(latest().sent.at(-1)).toMatchObject({ type: "send", client_id: "c1" });
  });

  it("pings a quiet link first and goes once it answers", async () => {
    const { s } = online(16);
    const socket = latest();
    const result = track(s);
    await pass(0);
    expect(socket.pings()).toBe(1);
    expect(socket.sent.some((f) => f.type === "send")).toBe(false);
    await pass(1);
    socket.frame({ type: "pong" });
    await pass(0.1);
    expect(result.delivery).toBe("written");
    expect(FakeSocket.all).toHaveLength(1);
    expect(socket.sent.at(-1)).toMatchObject({ type: "send" });
  });

  it("replaces a silent link after 3 s and goes on the fresh one", async () => {
    const { s, states } = online(20);
    const dead = latest();
    const result = track(s);
    await pass(2.9);
    expect(FakeSocket.all).toHaveLength(1);
    await pass(0.2);
    expect(FakeSocket.all).toHaveLength(2);
    expect(dead.readyState).toBe(FakeSocket.CLOSED);
    expect(states.at(-1)).toEqual({ kind: "connecting" });
    latest().welcome();
    await pass(0.1);
    expect(result.delivery).toBe("written");
    expect(dead.sent.some((f) => f.type === "send")).toBe(false);
    expect(latest().sent.at(-1)).toMatchObject({ type: "send", client_id: "c1" });
  });

  it("fails as not sent after about 11 s when no fresh link comes", async () => {
    const { s } = online(20);
    const result = track(s);
    await pass(10.9);
    expect(result.delivery).toBeUndefined();
    await pass(0.3);
    expect(result.delivery).toBe("notSent");
    expect(result.after).toBeGreaterThanOrEqual(11);
    expect(result.after).toBeLessThan(11.2);
    // Never written anywhere.
    expect(FakeSocket.all.flatMap((socket) => socket.sent).some((f) => f.type === "send")).toBe(false);
  });

  it("waits for the link while reconnecting, and goes once it is back", async () => {
    const { s } = online();
    latest().close();
    const result = track(s);
    await pass(0);
    // The nudge connects at once instead of waiting out the backoff.
    expect(FakeSocket.all).toHaveLength(2);
    await pass(2);
    latest().welcome();
    await pass(0.1);
    expect(result.delivery).toBe("written");
    expect(result.after).toBeLessThan(2.2);
  });

  it("fails as not sent after 8 s while a connection never comes", async () => {
    const { s } = session();
    s.start();
    const result = track(s);
    await pass(7.9);
    expect(result.delivery).toBeUndefined();
    await pass(0.2);
    expect(result.delivery).toBe("notSent");
  });

  it("is unconfirmed when the write itself fails", async () => {
    const { s } = online();
    const socket = latest();
    socket.throwOnSend = true;
    const result = track(s);
    await pass(0);
    expect(result.delivery).toBe("unconfirmed");
    expect(socket.readyState).toBe(FakeSocket.CLOSED);
  });

  it("is not sent once the session stopped", async () => {
    const { s } = online();
    s.stop();
    const result = track(s);
    await pass(0);
    expect(result.delivery).toBe("notSent");
  });

  it("shares one ping between sends checking at once", async () => {
    const { s } = online(16);
    const socket = latest();
    const a = track(s, { type: "send", client_id: "a" });
    const b = track(s, { type: "send", client_id: "b" });
    await pass(0.5);
    expect(socket.pings()).toBe(1);
    socket.frame({ type: "pong" });
    await pass(0.1);
    expect([a.delivery, b.delivery]).toEqual(["written", "written"]);
  });
});

describe("the link", () => {
  it("tries again when a connection is not welcomed within 15 s", async () => {
    const { s, states } = session();
    s.start();
    await pass(14.9);
    expect(latest().readyState).toBe(FakeSocket.CONNECTING);
    await pass(0.2);
    expect(FakeSocket.all[0].readyState).toBe(FakeSocket.CLOSED);
    expect(states.at(-1)?.kind).toBe("waiting");
  });

  it("keeps a welcomed connection past 15 s", async () => {
    online(30);
    expect(FakeSocket.all).toHaveLength(1);
    expect(latest().readyState).toBe(FakeSocket.OPEN);
  });

  it("checks a quiet link on a nudge, replacing it when the ping goes unanswered", async () => {
    const { s } = online(16);
    s.nudge();
    expect(latest().pings()).toBe(1);
    await pass(3.1);
    expect(FakeSocket.all).toHaveLength(2);
  });

  it("keeps a quiet link that answers a nudge's ping", async () => {
    const { s } = online(16);
    s.nudge();
    latest().frame({ type: "pong" });
    await pass(4);
    expect(FakeSocket.all).toHaveLength(1);
  });

  it("pings an open link at once on a probe, however lately heard, and replaces it when silent", async () => {
    const { s } = online(1);
    s.probe();
    expect(latest().pings()).toBe(1);
    await pass(3.1);
    expect(FakeSocket.all).toHaveLength(2);
  });

  it("leaves a link heard from lately alone on a nudge", () => {
    const { s } = online(5);
    s.nudge();
    expect(latest().pings()).toBe(0);
  });

  it("goes down when the network does, and back on a nudge", async () => {
    const { s, states } = online();
    s.down();
    expect(FakeSocket.all[0].readyState).toBe(FakeSocket.CLOSED);
    expect(states.at(-1)?.kind).toBe("waiting");
    s.nudge();
    expect(FakeSocket.all).toHaveLength(2);
    latest().welcome();
    expect(states.at(-1)).toEqual({ kind: "online" });
  });

  it("replaces the connection on reconnect", () => {
    const { s } = online();
    s.reconnect();
    expect(FakeSocket.all).toHaveLength(2);
    expect(FakeSocket.all[0].readyState).toBe(FakeSocket.CLOSED);
  });
});

describe("network changes", () => {
  it("reconnect when the network comes back or changes kind, never on the first report", () => {
    expect(pathReconnects({ online: true, via: "wifi" })).toBe(false);
    expect(pathReconnects({ online: true, via: "wifi" }, { online: false, via: "wifi" })).toBe(true);
    expect(pathReconnects({ online: true, via: "cellular" }, { online: true, via: "wifi" })).toBe(true);
    expect(pathReconnects({ online: true, via: "wifi" }, { online: true, via: "wifi" })).toBe(false);
    expect(pathReconnects({ online: false, via: "" }, { online: true, via: "wifi" })).toBe(false);
  });
});

describe("a frame this client cannot apply", () => {
  beforeEach(() => {
    FakeSocket.all = [];
    vi.useFakeTimers();
    vi.stubGlobal("WebSocket", FakeSocket);
  });
  afterEach(() => {
    vi.useRealTimers();
    vi.unstubAllGlobals();
  });

  /** A session whose frame handler throws on snapshots, as on a state an older build saved. */
  function failing() {
    const errors: unknown[] = [];
    const s = new Session({
      url: "ws://test",
      credentials: { kind: "token", token: "t" },
      pingInterval: 1000,
      resume: () => ({ epoch: "", seq: 0 }),
      onFrame: (frame) => {
        if (frame.type === "snapshot") throw new Error("unreadable state");
      },
      onState: () => {},
      onFrameError: (error) => errors.push(error),
    });
    return { s, errors };
  }

  it("is said, and the link stays open: no closing and reopening in a loop", () => {
    vi.spyOn(console, "error").mockImplementation(() => {});
    const { s, errors } = failing();
    s.start();
    const socket = latest();
    socket.readyState = FakeSocket.OPEN;
    socket.onopen?.();
    socket.frame({ type: "snapshot", epoch: "e", seq: 1 });
    expect(errors).toHaveLength(1);
    expect(socket.readyState).toBe(FakeSocket.OPEN);
    vi.advanceTimersByTime(5000);
    expect(FakeSocket.all).toHaveLength(1);
  });

  it("deflated, it is said too, and the link stays open", async () => {
    vi.useRealTimers();
    vi.spyOn(console, "error").mockImplementation(() => {});
    const { s, errors } = failing();
    s.start();
    const socket = latest();
    socket.readyState = FakeSocket.OPEN;
    socket.onopen?.();
    const deflated = await new Response(new Blob([JSON.stringify({ type: "snapshot", epoch: "e", seq: 1 })]).stream().pipeThrough(new CompressionStream("deflate-raw"))).arrayBuffer();
    socket.onmessage?.({ data: deflated });
    await vi.waitFor(() => expect(errors).toHaveLength(1));
    expect(socket.readyState).toBe(FakeSocket.OPEN);
    // Garbage that cannot be inflated is skipped the same way.
    socket.onmessage?.({ data: new Uint8Array([1, 2, 3]).buffer });
    await vi.waitFor(() => expect(errors).toHaveLength(2));
    expect(socket.readyState).toBe(FakeSocket.OPEN);
    s.stop();
  });

  it("first, before the welcome, the link is tried again at once", async () => {
    vi.spyOn(console, "error").mockImplementation(() => {});
    const { s, errors } = failing();
    s.start();
    const socket = latest();
    socket.readyState = FakeSocket.OPEN;
    socket.onopen?.();
    socket.onmessage?.({ data: new Uint8Array([1, 2, 3]).buffer });
    await vi.waitFor(() => expect(socket.readyState).toBe(FakeSocket.CLOSED));
    expect(errors).toHaveLength(0);
    await vi.advanceTimersByTimeAsync(1000);
    expect(FakeSocket.all).toHaveLength(2);
    s.stop();
  });
});

describe("the deflate stream", () => {
  /** Frames as the server writes them: one raw deflate stream, each to a sync flush, its tail left off. */
  async function streamed(texts: string[]): Promise<ArrayBuffer[]> {
    const zlib = await import("node:zlib");
    const deflate = zlib.createDeflateRaw();
    const frames: ArrayBuffer[] = [];
    for (const text of texts) {
      const chunks: Buffer[] = [];
      const take = (chunk: Buffer) => chunks.push(chunk);
      deflate.on("data", take);
      deflate.write(text);
      await new Promise<void>((done) => deflate.flush(zlib.constants.Z_SYNC_FLUSH, () => done()));
      deflate.off("data", take);
      const all = Buffer.concat(chunks);
      frames.push(new Uint8Array(all.subarray(0, all.length - 4)).buffer);
    }
    return frames;
  }

  it("is asked for, follows a first frame that agrees, and a broken one starts the link over", async () => {
    vi.useRealTimers();
    vi.spyOn(console, "error").mockImplementation(() => {});
    const frames: Record<string, unknown>[] = [];
    const s = new Session({
      url: "ws://test",
      credentials: { kind: "token", token: "t" },
      pingInterval: 1000,
      resume: () => ({ epoch: "", seq: 0 }),
      onFrame: (frame) => frames.push(frame),
      onState: () => {},
    });
    s.start();
    const socket = latest();
    socket.readyState = FakeSocket.OPEN;
    socket.onopen?.();
    expect(socket.sent[0]).toMatchObject({ type: "hello", deflate: "stream" });
    socket.frame({ type: "welcome", epoch: "e", seq: 1, features: { deflate_stream: true } });
    const topic = { type: "topic", topic: { id: "t1", title: "Deltas", state: "working" } };
    for (const data of await streamed([JSON.stringify(topic), JSON.stringify(topic)])) socket.onmessage?.({ data });
    await vi.waitFor(() => expect(frames).toHaveLength(3));
    expect(frames[2]).toEqual(topic);
    socket.onmessage?.({ data: new Uint8Array([0xff, 0xff, 0xff]).buffer });
    expect(socket.readyState).toBe(FakeSocket.CLOSED);
    s.stop();
  });
});

describe("a coordinator pairing's endpoints", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    FakeSocket.all = [];
    vi.stubGlobal("WebSocket", FakeSocket);
  });
  afterEach(() => {
    vi.useRealTimers();
    vi.unstubAllGlobals();
  });

  it("counts only a connection's own end against the worker serving, never one replaced on purpose", async () => {
    const { Endpoints } = await import("../kit/connect");
    const endpoints = new Endpoints("ws://coordinator", { fallback: 10_000, retry: 30_000 });
    const s = new Session({
      url: "ws://coordinator",
      endpoints,
      credentials: { kind: "token", token: "t" },
      pingInterval: 1000,
      resume: () => ({ epoch: "", seq: 0 }),
      onFrame: () => {},
      onState: () => {},
    });
    s.start();
    const coordinator = latest();
    coordinator.readyState = FakeSocket.OPEN;
    coordinator.onopen?.();
    coordinator.frame({ type: "welcome", epoch: "e", seq: 1, workers: [{ id: "00112233aabbccdd", name: "desk", url: "ws://desk", state: "linked" }, { id: "ffeeddccbbaa9988", name: "lab", url: "ws://lab", state: "linked" }] });
    // Silent past 10 s: a worker serves.
    coordinator.close();
    for (let i = 0; i < 8 && latest().url !== "ws://desk"; i++) {
      vi.advanceTimersByTime(2000);
      if (latest().url === "ws://coordinator" && latest().readyState === FakeSocket.CONNECTING) latest().close();
    }
    expect(latest().url).toBe("ws://desk");
    latest().welcome();
    expect(endpoints.direct()?.name).toBe("desk");
    // Replaced on purpose, as after the network or the tab came back: still desk.
    s.reconnect();
    expect(latest().url).toBe("ws://desk");
    latest().welcome();
    s.down();
    vi.advanceTimersByTime(2000);
    expect(latest().url).toBe("ws://desk");
    expect(endpoints.direct()?.name).toBe("desk");
    // Its own end does count: the next worker serves.
    latest().close();
    vi.advanceTimersByTime(2000);
    expect(latest().url).toBe("ws://lab");
    s.stop();
  });
});

describe("a coordinator pairing's way back (#390)", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    FakeSocket.all = [];
    vi.stubGlobal("WebSocket", FakeSocket);
  });
  afterEach(() => {
    vi.useRealTimers();
    vi.unstubAllGlobals();
  });

  const WORKERS = [
    { id: "00112233aabbccdd", name: "desk", os: "linux", url: "ws://desk", state: "linked" },
    { id: "ffeeddccbbaa9988", name: "mac", os: "macos", url: "ws://mac", state: "linked" },
  ];

  async function directToDesk() {
    const { Endpoints } = await import("../kit/connect");
    const endpoints = new Endpoints("ws://coordinator", { fallback: 10_000, retry: 30_000 });
    const directs: (string | null)[] = [];
    const s = new Session({
      url: "ws://coordinator",
      endpoints,
      credentials: { kind: "token", token: "t" },
      pingInterval: 1000,
      resume: () => ({ epoch: "e", seq: 1 }),
      onFrame: () => {},
      onState: () => {},
      onEndpoint: (worker) => directs.push(worker?.name ?? null),
    });
    s.start();
    latest().readyState = FakeSocket.OPEN;
    latest().onopen?.();
    latest().frame({ type: "welcome", epoch: "e", seq: 1, workers: WORKERS });
    latest().close();
    for (let i = 0; i < 10 && latest().url !== "ws://desk"; i++) {
      await vi.advanceTimersByTimeAsync(2000);
      if (latest().url === "ws://coordinator" && latest().readyState === FakeSocket.CONNECTING) latest().close();
    }
    expect(latest().url).toBe("ws://desk");
    const desk = latest();
    desk.readyState = FakeSocket.OPEN;
    desk.onopen?.();
    // desk names itself and the list it last heard, with no endpoints.
    desk.frame({ type: "snapshot", epoch: "d", seq: 1, self_worker: "00112233aabbccdd", workers: WORKERS.map(({ url: _, ...w }) => ({ ...w, state: w.name === "desk" ? "linked" : "unreachable" })) });
    expect(endpoints.direct()?.name).toBe("desk");
    return { s, endpoints, desk, directs };
  }

  it("tries the coordinator every 30 s while direct and moves back once it answers", async () => {
    const { s, endpoints, desk } = await directToDesk();
    // Still down: the trial goes unanswered, and desk keeps serving.
    await vi.advanceTimersByTimeAsync(30_000);
    const first = FakeSocket.all.find((socket) => socket.url === "ws://coordinator" && socket !== FakeSocket.all[0] && socket.sent.length === 0 && socket.readyState === FakeSocket.CONNECTING);
    expect(first).toBeDefined();
    first!.close();
    expect(endpoints.direct()?.name).toBe("desk");
    // Back: the next trial is welcomed, and the session moves to the coordinator.
    const before = FakeSocket.all.length;
    await vi.advanceTimersByTimeAsync(31_000);
    const trial = FakeSocket.all.slice(before).find((socket) => socket.url === "ws://coordinator");
    expect(trial).toBeDefined();
    trial!.readyState = FakeSocket.OPEN;
    trial!.onopen?.();
    expect(trial!.sent[0]).toMatchObject({ type: "hello", token: "t" });
    trial!.frame({ type: "snapshot", epoch: "c", seq: 1, workers: WORKERS });
    expect(desk.readyState).toBe(FakeSocket.CLOSED);
    expect(latest().url).toBe("ws://coordinator");
    expect(endpoints.direct()).toBeNull();
    latest().readyState = FakeSocket.OPEN;
    latest().onopen?.();
    expect(latest().sent[0]).toMatchObject({ type: "hello", epoch: "" });
    latest().frame({ type: "snapshot", epoch: "c", seq: 1, workers: WORKERS });
    await vi.advanceTimersByTimeAsync(60_000);
    expect(latest().url).toBe("ws://coordinator");
    expect(endpoints.direct()).toBeNull();
    s.stop();
  });
});

describe("a page that comes back while direct (#390)", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    FakeSocket.all = [];
    vi.stubGlobal("WebSocket", FakeSocket);
  });
  afterEach(() => {
    vi.useRealTimers();
    vi.unstubAllGlobals();
  });

  const WORKERS = [{ id: "00112233aabbccdd", name: "desk", os: "linux", url: "ws://desk", state: "linked" }];

  it("tries the coordinator at once, its timers having been frozen, and moves back when it answers", async () => {
    const { Endpoints } = await import("../kit/connect");
    const endpoints = new Endpoints("ws://coordinator", { fallback: 10_000, retry: 30_000 });
    const s = new Session({ url: "ws://coordinator", endpoints, credentials: { kind: "token", token: "t" }, pingInterval: 1000, resume: () => ({ epoch: "e", seq: 1 }), onFrame: () => {}, onState: () => {} });
    s.start();
    latest().readyState = FakeSocket.OPEN;
    latest().onopen?.();
    latest().frame({ type: "welcome", epoch: "e", seq: 1, workers: WORKERS });
    latest().close();
    for (let i = 0; i < 10 && latest().url !== "ws://desk"; i++) {
      await vi.advanceTimersByTimeAsync(2000);
      if (latest().url === "ws://coordinator" && latest().readyState === FakeSocket.CONNECTING) latest().close();
    }
    latest().welcome();
    expect(endpoints.direct()?.name).toBe("desk");
    // Back from the background before the retry is due: the trial goes out with the reconnect.
    const before = FakeSocket.all.length;
    s.reconnect();
    const made = FakeSocket.all.slice(before).map((socket) => socket.url);
    expect(made).toContain("ws://coordinator");
    const trial = FakeSocket.all.slice(before).find((socket) => socket.url === "ws://coordinator")!;
    trial.readyState = FakeSocket.OPEN;
    trial.onopen?.();
    trial.frame({ type: "snapshot", epoch: "c", seq: 1, workers: WORKERS });
    expect(endpoints.direct()).toBeNull();
    expect(latest().url).toBe("ws://coordinator");
    s.stop();
  });

  it("a worker's pairing names itself and never falls back, nor tries a coordinator", async () => {
    const { Endpoints } = await import("../kit/connect");
    const endpoints = new Endpoints("ws://desk", { fallback: 10_000, retry: 30_000 });
    const s = new Session({ url: "ws://desk", endpoints, credentials: { kind: "token", token: "t" }, pingInterval: 1000, resume: () => ({ epoch: "e", seq: 1 }), onFrame: () => {}, onState: () => {} });
    s.start();
    latest().readyState = FakeSocket.OPEN;
    latest().onopen?.();
    latest().frame({ type: "welcome", epoch: "e", seq: 1, self_worker: "00112233aabbccdd", workers: [{ id: "00112233aabbccdd", name: "desk", os: "linux", state: "linked" }, { id: "ffeeddccbbaa9988", name: "mac", os: "macos", state: "linked" }] });
    expect(endpoints.pairedWorker()).toBe("00112233aabbccdd");
    // Another worker's chats are in reach through it, until that worker is unlinked.
    expect(endpoints.workerUnreachable("ffeeddccbbaa9988")).toBe(false);
    latest().frame({ type: "workers", seq: 2, workers: [{ id: "00112233aabbccdd", name: "desk", os: "linux", state: "linked" }, { id: "ffeeddccbbaa9988", name: "mac", os: "macos", state: "unreachable" }] });
    expect(endpoints.workerUnreachable("ffeeddccbbaa9988")).toBe(true);
    expect(endpoints.unreachableNote("mac")).toMatch(/^mac isn't linked to the coordinator\./);
    latest().close();
    for (let i = 0; i < 20; i++) {
      await vi.advanceTimersByTimeAsync(2000);
      if (latest().readyState === FakeSocket.CONNECTING) latest().close();
    }
    expect(new Set(FakeSocket.all.map((socket) => socket.url))).toEqual(new Set(["ws://desk"]));
    s.stop();
  });
});

describe("back from away with a switched-off worker listed first (#997)", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    FakeSocket.all = [];
    vi.stubGlobal("WebSocket", FakeSocket);
  });
  afterEach(() => {
    vi.useRealTimers();
    vi.unstubAllGlobals();
  });

  const WORKERS = [
    { id: "00112233aabbccdd", name: "off", os: "linux", url: "ws://off", state: "linked" },
    { id: "ffeeddccbbaa9988", name: "mac", os: "macos", url: "ws://mac", state: "linked" },
  ];

  /** Welcomed by the coordinator, whose link then ended. */
  async function dropped() {
    const { Endpoints } = await import("../kit/connect");
    const endpoints = new Endpoints("ws://coordinator", { fallback: 10_000, retry: 30_000 });
    const s = new Session({ url: "ws://coordinator", endpoints, credentials: { kind: "token", token: "t" }, pingInterval: 1000, resume: () => ({ epoch: "e", seq: 1 }), onFrame: () => {}, onState: () => {} });
    s.start();
    latest().readyState = FakeSocket.OPEN;
    latest().onopen?.();
    latest().frame({ type: "welcome", epoch: "e", seq: 1, workers: WORKERS });
    latest().close();
    return { s, endpoints };
  }

  /** The coordinator silent until the switched-off worker is tried. */
  async function onTheWorkerThatIsOff() {
    const made = await dropped();
    for (let i = 0; i < 10 && latest().url !== "ws://off"; i++) {
      await vi.advanceTimersByTimeAsync(2000);
      if (latest().url === "ws://coordinator" && latest().readyState === FakeSocket.CONNECTING) latest().close();
    }
    expect(latest().url).toBe("ws://off");
    return made;
  }

  it("a page frozen as its link ended tries the coordinator, its timers running before it hears it is shown", async () => {
    const { s, endpoints } = await dropped();
    vi.setSystemTime(Date.now() + 60_000);
    await vi.advanceTimersByTimeAsync(700);
    expect(FakeSocket.all.map((socket) => socket.url)).toEqual(["ws://coordinator", "ws://coordinator"]);
    expect(endpoints.direct()).toBeNull();
    s.stop();
  });

  it("a hidden tab whose timers are slowed to once a minute still moves to a worker", async () => {
    vi.stubGlobal("document", { visibilityState: "hidden" });
    const { s, endpoints } = await dropped();
    await vi.advanceTimersByTimeAsync(1000);
    for (let i = 0; i < 5 && !endpoints.direct(); i++) {
      if (latest().readyState === FakeSocket.CONNECTING) latest().close();
      vi.setSystemTime(Date.now() + 59_000);
      await vi.advanceTimersByTimeAsync(1000);
    }
    expect(endpoints.direct()?.name).toBe("off");
    s.stop();
  });

  it("leaves the worker that never answered for the coordinator at once", async () => {
    const { s, endpoints } = await onTheWorkerThatIsOff();
    const before = FakeSocket.all.length;
    s.reconnect();
    expect(FakeSocket.all.slice(before).map((socket) => socket.url)).toEqual(["ws://coordinator"]);
    latest().welcome();
    expect(s.state.kind).toBe("online");
    expect(endpoints.direct()).toBeNull();
    s.stop();
  });

  it("replaces a try at the coordinator begun before, while a worker serves", async () => {
    const { s, endpoints } = await onTheWorkerThatIsOff();
    latest().welcome();
    await vi.advanceTimersByTimeAsync(31_000);
    const stale = latest();
    expect(stale.url).toBe("ws://coordinator");
    expect(stale.readyState).toBe(FakeSocket.CONNECTING);
    const before = FakeSocket.all.length;
    s.reconnect();
    expect(stale.readyState).toBe(FakeSocket.CLOSED);
    const trial = FakeSocket.all.slice(before).find((socket) => socket.url === "ws://coordinator")!;
    trial.welcome();
    expect(endpoints.direct()).toBeNull();
    expect(latest().url).toBe("ws://coordinator");
    s.stop();
  });
});

describe("workers named in a batch of events", () => {
  it("are heard as a frame of their own is", async () => {
    const { Endpoints } = await import("../kit/connect");
    const endpoints = new Endpoints("ws://desk", { fallback: 10_000, retry: 30_000 });
    const heard: string[][] = [];
    const s = new Session({
      url: "ws://desk",
      endpoints,
      credentials: { kind: "token", token: "t" },
      pingInterval: 1000,
      resume: () => ({ epoch: "e", seq: 1 }),
      onFrame: () => {},
      onState: () => {},
      onWorkers: (workers) => heard.push(workers.map((worker) => worker.state ?? "")),
    });
    const workers = (mac: string) => [
      { id: "00112233aabbccdd", name: "desk", os: "linux", state: "linked" },
      { id: "ffeeddccbbaa9988", name: "mac", os: "macos", state: mac },
    ];
    const batch = (seq: number, mac: string) => ({ type: "events", seq, events: [{ type: "typing", topic: "t" }, { type: "workers", workers: workers(mac) }, { type: "typing", topic: "t" }] });
    s.start();
    const socket = latest();
    socket.readyState = FakeSocket.OPEN;
    socket.onopen?.();
    socket.frame({ type: "welcome", epoch: "e", seq: 1, self_worker: "00112233aabbccdd", workers: workers("linked") });
    socket.frame(batch(4, "unreachable"));
    expect(endpoints.workerUnreachable("ffeeddccbbaa9988")).toBe(true);
    socket.frame(batch(7, "linked"));
    expect(endpoints.workerUnreachable("ffeeddccbbaa9988")).toBe(false);
    expect(heard).toEqual([["linked", "linked"], ["linked", "unreachable"], ["linked", "linked"]]);
    s.stop();
  });
});

it("a frame still on its way as the session is stopped, or its connection replaced, is dropped", () => {
  const frames: unknown[] = [];
  const s = new Session({ url: "ws://test", credentials: { kind: "token", token: "t" }, pingInterval: 1000, resume: () => ({ epoch: "", seq: 0 }), onFrame: (frame) => frames.push(frame.type), onState: () => {} });
  s.start();
  const first = latest();
  first.welcome();
  const late = first.onmessage!;
  s.reconnect();
  late({ data: JSON.stringify({ type: "sent" }) });
  const second = latest();
  second.welcome();
  const last = second.onmessage!;
  s.stop();
  last({ data: JSON.stringify({ type: "sent" }) });
  expect(frames).toEqual(["welcome", "welcome"]);
});

describe("busy refusals", () => {
  it("pass a request's on to the app, the link staying up", () => {
    const frames: Record<string, unknown>[] = [];
    const s = new Session({
      url: "ws://test",
      credentials: { kind: "token", token: "t" },
      pingInterval: 1000,
      resume: () => ({ epoch: "", seq: 0 }),
      onFrame: (frame) => frames.push(frame),
      onState: () => {},
    });
    s.start();
    const socket = latest();
    socket.welcome();
    const busy = { type: "error", code: "busy", request: "agents", id: "r1", message: "Too many requests at once; try again shortly" };
    socket.frame(busy);
    expect(frames.at(-1)).toEqual(busy);
    expect(socket.readyState).toBe(FakeSocket.OPEN);
    expect(s.state.kind).toBe("online");
  });

  it("end a connection the server is too busy for, which waits its turn", () => {
    const { s, states } = session();
    s.start();
    const socket = latest();
    socket.readyState = FakeSocket.OPEN;
    socket.onopen?.();
    socket.frame({ type: "error", code: "busy", message: "Too many connections" });
    expect(socket.readyState).toBe(FakeSocket.CLOSED);
    expect(states.at(-1)?.kind).toBe("waiting");
  });

  it("a connection that never opens is tried again after the connect timeout, even after a welcome", () => {
    const { s } = session();
    s.start();
    latest().welcome();
    s.reconnect();
    const stuck = latest();
    expect(stuck.readyState).toBe(FakeSocket.CONNECTING);
    vi.advanceTimersByTime(LinkHealth.connectTimeout * 1000 + 1);
    expect(stuck.readyState).toBe(FakeSocket.CLOSED);
  });
});
