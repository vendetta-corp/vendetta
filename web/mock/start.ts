// A new agent's start, as the server shows it in the chat Create replied with: the
// scenarios of fixtures/kit/fast_create.json, played frame by frame on the mock's chat.
// `/start?scenario=NAME&step=MS&hold=PHASE&age=MS` picks the next starts' script.
import fixture from "../../fixtures/kit/fast_create.json";
import { type J } from "./base";
import { emit, later } from "./engine";
import { add, sandboxes, stoppedMs, topics } from "./world";

interface Scenario {
  name: string;
  frames: J[];
}
const SCENARIOS: Scenario[] = (fixture as { scenarios: Scenario[] }).scenarios;
const scenario = (name: string) => SCENARIOS.find((s) => s.name === name) ?? SCENARIOS.find((s) => s.name === "ready")!;
/** The fixture's own first message, replaced by the one the owner wrote. */
const FIRST = "701";

/** What the next starts play: a scenario (by default "ready", or "manager" for a manager), ms between frames, a phase to stay in, and how long ago each phase began. */
export const script: { scenario?: string; step: number; hold?: string; age: number } = { step: 400, age: 0 };

/** A start in a chat: its first message (added once shown), whether it is a manager's, its title once ready, and what runs then. */
interface Start {
  first?: J;
  shown: boolean;
  manager: boolean;
  title?: string;
  then?: () => void;
}
const starts: Record<string, Start> = {};
/** Each chat's frames still to play. */
const playing: Record<string, J[]> = {};

export function resetStarts() {
  script.scenario = undefined;
  script.step = 400;
  script.hold = undefined;
  script.age = 0;
  for (const k of Object.keys(playing)) delete playing[k];
  for (const k of Object.keys(starts)) delete starts[k];
}

/** Sets the next starts' script from `/start`'s query; `go` plays on the starts a hold stopped. */
export function setScript(params: URLSearchParams) {
  script.scenario = params.get("scenario") || undefined;
  script.step = Number(params.get("step") ?? 400);
  script.hold = params.get("hold") || undefined;
  script.age = Number(params.get("age") ?? 0);
  if (params.has("go")) for (const topic of Object.keys(playing)) next(topic, script.step);
}

/**
 * Plays a start in a chat made for it: `topic` exists, `first` is its first message
 * (not yet added), and `then` runs once it is ready.
 */
export function playStart(topic: string, first: J | undefined, manager: boolean, then?: () => void) {
  const title = typeof first?.text === "string" && first.text.trim() ? first.text.trim().split("\n")[0].slice(0, 40) : undefined;
  starts[topic] = { first, shown: false, manager, title, then };
  playing[topic] = scenario(script.scenario ?? (manager ? "manager" : "ready")).frames.filter((f) => f.type !== "snapshot");
  // The chat and its first message come at once, with Create's reply; the rest one step apart.
  next(topic, 0);
}

/** `retry {topic}`: refused unless the start failed with Retry; else the retried scenario's frames after its failure. */
export function retryStart(topic: string): string | undefined {
  const t = topics[topic];
  if (!t || !starts[topic]) return "That chat has no agent conversation";
  if (t.start?.phase !== "failed" || !t.start.retry) return "Only a failed start is retried";
  const frames = scenario("retried").frames;
  playing[topic] = frames.slice(frames.findIndex((f) => f.type === "topic" && f.topic.start?.phase === "failed") + 1);
  next(topic, script.step);
  return undefined;
}

/** Deleting a starting chat ends its start: its first message never goes. */
export function endStart(topic: string) {
  delete playing[topic];
  delete starts[topic];
}

function next(topic: string, delay: number) {
  const run = () => {
    const frames = playing[topic];
    const start = starts[topic];
    if (!frames || !start || !topics[topic]) return;
    const frame = frames.shift()!;
    const held = play(topic, start, frame);
    if (!frames.length) {
      delete playing[topic];
      if (!topics[topic].start) start.then?.();
      return;
    }
    // The first message shows with the chat; a hold stops only before the next phase.
    if (held) {
      while (frames.length && frames[0].type !== "topic") play(topic, start, frames.shift()!);
      return;
    }
    next(topic, frames[0].type === "message" && !start.shown ? 0 : script.step);
  };
  if (delay) later(run, delay);
  else run();
}

/** One frame, on this chat; true when the script holds here. */
function play(topic: string, s: Start, frame: J): boolean {
  if (frame.type === "topic") {
    const { state, title } = frame.topic;
    // The fixture's sandbox is on garage; this one's where it was picked.
    const start = frame.topic.start && { ...frame.topic.start, ...(frame.topic.start.reason ? { reason: frame.topic.start.reason.replace("garage", sandboxes[topic]?.host ?? "garage") } : {}) };
    const { start: _, ...base } = topics[topic];
    // Failed, its agent exited: auto-delete would count from now, as for any stopped chat.
    if (state === "exited") stoppedMs[topic] ??= Date.now();
    else delete stoppedMs[topic];
    // Its sandbox is up once its agent starts, and is no place of the chat's when it was not made.
    if (sandboxes[topic]?.state === "starting" && start?.phase !== "sandbox") {
      if (start?.phase === "failed") delete sandboxes[topic];
      else sandboxes[topic] = { ...sandboxes[topic], state: "running", reason: undefined };
    }
    const named = title !== "Claude" && title !== "Manager" && s.title ? { title: s.title } : {};
    topics[topic] = { ...base, ...named, state, ...(start ? { start: { ...start, ...(s.manager ? { manager: true } : {}), since_ms: Date.now() - script.age } } : {}) };
    emit({ type: "topic", topic: topics[topic] });
    return !!start && start.phase === script.hold;
  }
  if (!s.first || (frame.message?.id ?? frame.id) !== FIRST) return false;
  if (frame.type === "message") {
    if (!s.shown) {
      s.first = add({ ...s.first, receipt: frame.message.receipt });
      s.shown = true;
      emit({ type: "message", message: s.first });
    } else {
      s.first.receipt = frame.message.receipt;
      emit({ type: "edit", message: s.first });
    }
  } else if (frame.type === "outcome" && s.shown) {
    s.first.outcome = frame.outcome;
    emit({ type: "outcome", topic, id: s.first.id, outcome: frame.outcome });
  }
  return false;
}

/** The first message as the chat shows it at once: the caption with its photos and files, or the voice note transcribed. */
export function firstMessage(topic: string, text: string | undefined, blobs: J[], kind: string): J {
  const message: J = { topic, from: "owner", ts: Date.now(), kind, text: text ?? "", format: "plain", ...(blobs.length ? { blobs } : {}) };
  return kind === "voice" ? { ...message, transcript: "This is what the voice note said, transcribed." } : message;
}
