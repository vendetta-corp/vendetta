// A voice call (docs/app-protocol.md, Voice conversation), played whole: the hub, the
// provider and brain behind it, and ElevenLabs' agent WebSocket the client streams to
// (transport `elevenlabs-websocket`). The owner's turns are found by level in the audio
// the client sends: speech over a playing voice is a barge-in, and 0.7 s of quiet ends a
// turn. What each side did is in `/voice-log` for the tests.
//   POST /voice-script {said?, progress?, progress_ms?, reply?, ack?, think_ms?, first?}  what the owner's turns say and what follows
//   GET  /voice-nudge?text=…&seconds=…&continue=1                       the brain has something to say; continue: the rest of a cut answer
//   GET  /voice-end?reason=…                                            the server ends the call
import { type J, newId } from "./base";
import { emit, out, setState } from "./engine";
import { add, features, topics } from "./world";

/** A chunk this loud (RMS of 16-bit PCM, 0 to 1) is the owner speaking. */
const SPEECH_RMS = 0.05;
/** This much quiet after speech ends the owner's turn. */
const TURN_END_MS = 700;
/** Spoken audio: PCM at 16 kHz, sent in chunks of this length. */
const RATE = 16_000;
const CHUNK_S = 0.25;

interface Script {
  /** What each owner turn said, in order. */
  said: string[];
  /** The acknowledgement after a relay. */
  ack: string;
  /** Progress lines while the agent works, one each `progress_ms`. */
  progress: string[];
  progress_ms: number;
  /** The agent's reply once the progress lines are said; none leaves it working. */
  reply?: string;
  /** How long the brain thinks before the acknowledgement. */
  think_ms: number;
  /** The first `voice` event's phase: `connecting`, or already `live`. */
  first: "connecting" | "live";
}

const defaults = (): Script => ({ said: ["Run the tests and tell me how it goes."], ack: "On it.", progress: ["It's running the tests now."], progress_ms: 2500, reply: "All forty tests pass.", think_ms: 300, first: "connecting" });

interface Session {
  id: string;
  conversation: string;
  app: any;
  el?: any;
  topic?: string;
  eventId: number;
  /** A barge-in's interruption named the owner's next turn already. */
  bargeTurn: boolean;
  held: Map<string, { text: string; seconds?: number }>;
  playingUntil: number;
  speech: boolean;
  quietMs: number;
  timers: ReturnType<typeof setTimeout>[];
  /** A turn is open and unanswered. */
  thinking: boolean;
}

let session: Session | undefined;
let script = defaults();
/** What happened, in order, with when: the tests' view of both sides. */
const voiceLog: J[] = [];
const started = Date.now();

function note(kind: string, fields: J = {}) {
  voiceLog.push({ kind, at: Date.now() - started, ...fields });
}

export function resetVoice() {
  if (session) end(session, "stopped", false);
  session = undefined;
  script = defaults();
  voiceLog.length = 0;
  delete features.voice_conversation;
}

const chatTopic = (s: Session) => s.topic ?? "master";

function phase(s: Session, phase: string, reason?: string) {
  s.thinking = phase === "thinking";
  const topic = s.topic ? { topic: s.topic } : {};
  const agent = topics[chatTopic(s)]?.state;
  out(s.app, JSON.stringify({ type: "voice", session: s.id, phase, ...topic, ...(agent ? { agent } : {}), ...(reason ? { reason } : {}) }));
  note("phase", { phase, ...(reason ? { reason } : {}) });
}

function el(s: Session, frame: J) {
  if (s.el?.readyState === 1) s.el.send(JSON.stringify(frame));
}

function end(s: Session, reason: string, tell = true) {
  for (const t of s.timers) clearTimeout(t);
  if (tell) phase(s, "ended", reason);
  try {
    s.el?.close(1000, "ended");
  } catch {}
  if (session === s) session = undefined;
}

// MARK: The hub's side

/** `voice_start`, `voice_focus`, `voice_provider`, `voice_stop`; false for any other frame. */
export function handleVoice(ws: any, frame: J): boolean {
  switch (frame.type) {
    case "voice_start": {
      note("voice_start", { topic: frame.topic ?? null, transports: frame.transports });
      if (!features.voice_conversation) {
        out(ws, JSON.stringify({ type: "voice_started", request: frame.request, ok: false, message: "Voice conversation isn't set up." }));
        return true;
      }
      if (!Array.isArray(frame.transports) || !frame.transports.includes("elevenlabs-websocket")) {
        out(ws, JSON.stringify({ type: "voice_started", request: frame.request, ok: false, message: "No transport in common." }));
        return true;
      }
      // A second start ends the first.
      if (session) end(session, "replaced");
      const s: Session = {
        id: "vs-" + newId(),
        conversation: "conv_" + newId(),
        app: ws,
        topic: typeof frame.topic === "string" ? frame.topic : undefined,
        eventId: 0,
        bargeTurn: false,
        held: new Map(),
        playingUntil: 0,
        speech: false,
        quietMs: 0,
        timers: [],
        thinking: false,
      };
      session = s;
      const port = Number(process.argv[process.argv.indexOf("--port") + 1]) || 8797;
      const url = `ws://127.0.0.1:${port}/elevenlabs/v1/convai/conversation?agent_id=seng_mock&conversation_signature=${s.conversation}`;
      // The first event may come before the reply, and may already be live.
      if (script.first === "live") phase(s, "live");
      out(ws, JSON.stringify({ type: "voice_started", request: frame.request, ok: true, session: s.id, transport: { kind: "elevenlabs-websocket", url }, expires_ms: 120_000 }));
      if (script.first !== "live") phase(s, "connecting");
      return true;
    }
    case "voice_focus":
      if (!session || session.id !== frame.session) return true;
      session.topic = typeof frame.topic === "string" ? frame.topic : undefined;
      note("voice_focus", { topic: frame.topic ?? null });
      phase(session, "live");
      return true;
    case "voice_provider":
      if (!session || session.id !== frame.session) return true;
      note("voice_provider", { event: frame.event });
      return true;
    case "voice_stop":
      note("voice_stop");
      if (session && session.id === frame.session) end(session, "stopped");
      return true;
    default:
      return false;
  }
}

/** The app's connection dropped: its conversation ends. */
export function voiceDropped(ws: any) {
  if (session && session.app === ws) end(session, "connection", false);
}

/** The brain speaks first: the provider's nudge, which the client's transport sends when quiet. */
function nudge(s: Session, text: string, seconds?: number, more = false) {
  const nonce = [...crypto.getRandomValues(new Uint8Array(16))].map((b) => b.toString(16).padStart(2, "0")).join("");
  s.held.set(nonce, { text, seconds });
  out(s.app, JSON.stringify({ type: "voice_provider", session: s.id, event: { kind: "nudge", nonce, ...(more && { continue: true }) } }));
  note("nudge", { nonce, text });
}

function later(s: Session, fn: () => void, ms: number) {
  s.timers.push(setTimeout(() => session === s && fn(), ms));
}

/** The owner finished a turn: sent to the agent as Voice's, acknowledged, then progress and the reply by nudge. */
function ownerTurn(s: Session) {
  const said = script.said.shift() ?? "Thanks.";
  if (!s.bargeTurn) s.eventId += 1;
  s.bargeTurn = false;
  el(s, { type: "user_transcript", user_transcription_event: { user_transcript: said, event_id: s.eventId } });
  note("user_transcript", { text: said, event_id: s.eventId });
  phase(s, "thinking");
  later(s, () => {
    const topic = chatTopic(s);
    emit({ type: "message", message: add({ topic, from: "owner", ts: Date.now(), text: said, format: "plain", origin: { kind: "plugin", name: "Voice" } }) });
    if (topics[topic]) setState(topic, "running");
    speak(s, script.ack);
    const lines = [...script.progress];
    const reply = script.reply;
    const step = () => {
      const line = lines.shift();
      if (line) {
        nudge(s, line);
        return later(s, step, script.progress_ms);
      }
      if (!reply) return;
      emit({ type: "message", message: add({ topic, from: "agent", ts: Date.now(), text: reply, format: "plain" }) });
      if (topics[topic]) setState(topic, "idle");
      nudge(s, reply);
    };
    later(s, step, script.progress_ms);
  }, script.think_ms);
}

// MARK: ElevenLabs' side

/** Speaks `text`: its words, then audio, all at once as ElevenLabs streams faster than it plays. */
function speak(s: Session, text: string, seconds = Math.max(1.2, text.split(/\s+/).length * 0.3)) {
  const eventId = s.eventId;
  el(s, { type: "agent_response", agent_response_event: { agent_response: text, event_id: eventId } });
  const chunks = Math.ceil(seconds / CHUNK_S);
  for (let i = 0; i < chunks; i++) el(s, { type: "audio", audio_event: { audio_base_64: tone(i), event_id: eventId } });
  s.playingUntil = Date.now() + seconds * 1000;
  note("spoken", { text, seconds, event_id: eventId });
  // The turn is answered.
  if (s.thinking) phase(s, "live");
}

/** A quarter second of a soft 220 Hz tone, as 16-bit PCM in base64. */
function tone(index: number): string {
  const samples = Math.round(RATE * CHUNK_S);
  const pcm = new Int16Array(samples);
  for (let i = 0; i < samples; i++) pcm[i] = Math.round(Math.sin((2 * Math.PI * 220 * (index * samples + i)) / RATE) * 6000);
  return Buffer.from(pcm.buffer).toString("base64");
}

function rms(base64: string): { level: number; ms: number } {
  const bytes = Buffer.from(base64, "base64");
  const pcm = new Int16Array(bytes.buffer, bytes.byteOffset, Math.floor(bytes.length / 2));
  let sum = 0;
  for (const x of pcm) sum += x * x;
  return { level: pcm.length ? Math.sqrt(sum / pcm.length) / 32768 : 0, ms: (pcm.length / RATE) * 1000 };
}

function heard(s: Session, chunk: string) {
  const { level, ms } = rms(chunk);
  if (level > SPEECH_RMS) {
    s.quietMs = 0;
    if (s.speech) return;
    s.speech = true;
    note("speech");
    // Barge-in: the voice stops on the client; the agent goes on.
    if (Date.now() < s.playingUntil) {
      // The interruption names the owner's new turn; the cut response is older.
      const cut = s.eventId;
      s.eventId += 1;
      s.bargeTurn = true;
      el(s, { type: "interruption", interruption_event: { event_id: s.eventId } });
      // Pieces of the cut response still on their way, which the client must not play.
      for (let i = 0; i < 4; i++) el(s, { type: "audio", audio_event: { audio_base_64: tone(i), event_id: cut } });
      s.playingUntil = 0;
      note("interruption", { event_id: s.eventId, cut });
    }
    return;
  }
  if (!s.speech) return;
  s.quietMs += ms;
  if (s.quietMs < TURN_END_MS) return;
  s.speech = false;
  note("speech_end", { quiet_ms: Math.round(s.quietMs) });
  ownerTurn(s);
}

/** The upgrade to ElevenLabs' socket: only the conversation just started, under its `convai` protocol. */
export function voiceUpgrade(request: Request, server: any): Response | undefined {
  const url = new URL(request.url);
  if (!url.pathname.startsWith("/elevenlabs/")) return undefined;
  if (!session || url.searchParams.get("conversation_signature") !== session.conversation) return new Response("Forbidden", { status: 403 });
  if (server.upgrade(request, { data: { elevenlabs: true }, headers: { "Sec-WebSocket-Protocol": "convai" } })) return undefined;
  return new Response("Upgrade failed", { status: 400 });
}

export function elevenLabsOpen(ws: any) {
  if (!session) return ws.close(1008, "no conversation");
  session.el = ws;
  note("el_open");
}

export function elevenLabsClose(ws: any) {
  if (!session || session.el !== ws) return;
  note("el_close");
  end(session, "provider");
}

export function elevenLabsMessage(ws: any, raw: string) {
  const s = session;
  if (!s || s.el !== ws) return;
  const frame = JSON.parse(raw) as J;
  // Audio comes bare, without a type.
  if (typeof frame.user_audio_chunk === "string") return heard(s, frame.user_audio_chunk);
  switch (frame.type) {
    case "conversation_initiation_client_data":
      ws.send(JSON.stringify({ type: "conversation_initiation_metadata", conversation_initiation_metadata_event: { conversation_id: s.conversation, agent_output_audio_format: "pcm_16000", user_input_audio_format: "pcm_16000" } }));
      note("el_init");
      phase(s, "live");
      return;
    case "user_message": {
      const nonce = /^⟦vt ([0-9a-f]{32})⟧$/.exec(frame.text ?? "")?.[1];
      note("user_message", { text: frame.text, nonce: nonce ?? null });
      const line = nonce && s.held.get(nonce);
      if (!line) return;
      s.held.delete(nonce);
      // ElevenLabs passes the nudge on as the owner's turn, and the client sees its transcript.
      s.eventId += 1;
      s.bargeTurn = false;
      el(s, { type: "user_transcript", user_transcription_event: { user_transcript: frame.text, event_id: s.eventId } });
      return speak(s, line.text, line.seconds);
    }
    default:
      return;
  }
}

// MARK: The tests' routes

export function voiceRoute(request: Request, url: URL): Response | Promise<Response> | undefined {
  switch (url.pathname) {
    case "/voice-script":
      // Also turns conversations on: clients see it once they reconnect.
      features.voice_conversation = true;
      if (request.method !== "POST") return new Response("on");
      return request.json().then((body: Partial<Script>) => {
        script = { ...defaults(), ...body };
        return new Response("scripted");
      });
    case "/voice-log":
      return Response.json(voiceLog);
    case "/voice-nudge":
      if (!session) return new Response("no conversation", { status: 409 });
      nudge(session, url.searchParams.get("text") ?? "Still working.", Number(url.searchParams.get("seconds")) || undefined, url.searchParams.get("continue") === "1");
      return new Response("nudged");
    case "/voice-end":
      if (!session) return new Response("no conversation", { status: 409 });
      end(session, url.searchParams.get("reason") ?? "limit");
      return new Response("ended");
    default:
      return undefined;
  }
}
