// Applying server frames and translating engine effects for the UI layer.
import { type Message, arr, obj, parseRefusal, str } from "../models";
import { type TaskList, parseTaskList } from "../tasks";
import type * as Wire from "../wire";
import type { Fault } from "../faults";
import { type ChatState, type KitEffect, take } from "./engine";
import { find } from "./messages";

/** The reply to a schedule, task, agents, queue, narration, or page request. */
export interface RequestResult {
  request: string;
  ok: boolean;
  value: unknown;
  message?: string;
  /** The request reached Vendetta but nobody knows whether it took effect. */
  uncertain: boolean;
  /** The worker refused it for a project sandbox before anything reached it; `message` says why. */
  reason?: Wire.Refusal;
  /** Refused because too many requests already wait: it ran nothing, and a read may be asked again. */
  busy?: boolean;
}

/** Side effects of applying a server frame, for the UI layer to act on. */
export type Effect =
  | { type: "paired"; device: string; token: string }
  | { type: "rejected"; code: string; message: string }
  | { type: "toast"; text: string; warning?: true }
  | { type: "sendFailed"; clientId: string; message: string }
  | { type: "sent"; clientId: string; id: string }
  /** What waits in this chat goes again after a rest, and nothing of it before. */
  | { type: "sendAgain"; topic: string; afterMs: number }
  | { type: "incoming"; message: Message }
  /** A live message or edit first brought an agent's alert, as a timer that rang. */
  | { type: "alerted"; message: Message }
  | { type: "blob"; id: string; mime: string; data: string; fileName?: string }
  | { type: "tasks"; list: TaskList }
  | { type: "requestFailed"; request: string; message: string }
  | { type: "result"; result: RequestResult }
  /** One piece of a narration's audio, as soon as the server has it, with the server's estimate of the whole reading's seconds at 1×. */
  | { type: "narrationPart"; request: string; index: number; mime: string; data: string; length?: number }
  | { type: "pushRegistered" }
  | { type: "webPushRegistered" }
  | { type: "webPushUnregistered" }
  /** A connection came online, with a `welcome` or a `snapshot`. */
  | { type: "connected" }
  | { type: "resynced" }
  /** A `progress` event did not apply to the held copy: ask for the message (`get_message`). */
  | { type: "getMessage"; topic?: string; id: string }
  /** Ask for a chat's messages before `before` (`older`): the owner scrolled up to the oldest held, or a snapshot left a gap the server fills. */
  | { type: "older"; topic?: string; before: string }
  /** A project record changed (its name, colour, default place, or checkouts): the projects are read again. */
  | { type: "projects" }
  /** A chat another person shared is gone here: the share ended, its role no longer covers it, or its sharer deleted it. */
  | { type: "unshared"; topic: string; project: string; by: string };

export function olderEffect(effect: { topic: string | null; id: string }): Effect {
  return { type: "older", ...(effect.topic ? { topic: effect.topic } : {}), before: effect.id };
}

/** Applies a frame from the server, as parsed, with its text when there is one. What of it failed is told apart: the state is the newest all the same, and every other effect is there. */
export function apply(state: ChatState, frame: unknown, text?: string): [ChatState, Effect[], Fault[]] {
  const f = obj(frame);
  const [next, report] = take(state, (e) => e.apply(text ?? JSON.stringify(f)));
  const faults: Fault[] = report.lost ? [report.lost] : [];
  const events = str(f.type) === "events" ? arr(f.events).map(obj) : [];
  const effects: Effect[] = [];
  const message = (topic: string | null, id: string) => find(next, topic ?? undefined, id);
  const read = (effect: KitEffect) => {
    switch (effect.kind) {
      case "tasks":
        effects.push({ type: "tasks", list: parseTaskList(effect.index === null ? f : (events[effect.index] ?? {})) });
        break;
      case "paired":
        effects.push({ type: "paired", device: effect.device, token: effect.token });
        break;
      case "connected":
      case "resynced":
        effects.push({ type: effect.kind });
        break;
      case "sent":
        effects.push({ type: "sent", clientId: effect.clientId, id: effect.id });
        break;
      case "send_failed":
        effects.push({ type: "sendFailed", clientId: effect.clientId, message: effect.message });
        break;
      case "send_again":
        effects.push({ type: "sendAgain", topic: effect.topic, afterMs: effect.afterMs });
        break;
      case "incoming":
      case "alerted": {
        const found = message(effect.topic, effect.id);
        if (found) effects.push({ type: effect.kind, message: found });
        break;
      }
      case "get_message":
        effects.push({ type: "getMessage", ...(effect.topic ? { topic: effect.topic } : {}), id: effect.id });
        break;
      case "older":
        effects.push(olderEffect(effect));
        break;
      case "unshared":
        effects.push({ type: "unshared", topic: effect.topic, project: effect.project, by: effect.by });
        break;
      case "rejected":
        effects.push({ type: "rejected", code: effect.code, message: effect.message });
        break;
      case "toast":
        effects.push(effect.warning ? { type: "toast", text: effect.text, warning: true } : { type: "toast", text: effect.text });
        break;
      case "blob":
        effects.push({ type: "blob", id: effect.id, mime: effect.mime, data: effect.data, ...(effect.fileName ? { fileName: effect.fileName } : {}) });
        break;
      case "request_failed":
        effects.push({ type: "requestFailed", request: effect.request, message: effect.message });
        break;
      case "result": {
        const reason = parseRefusal(effect.reason);
        const result: RequestResult = { request: effect.request, ok: effect.ok, value: effect.value, message: effect.message ?? undefined, uncertain: effect.uncertain, ...(reason ? { reason } : {}), ...(effect.busy ? { busy: true } : {}) };
        effects.push({ type: "result", result });
        break;
      }
      case "narration_part":
        effects.push({ type: "narrationPart", request: effect.request, index: effect.index, mime: effect.mime, data: effect.data, ...(effect.length !== null ? { length: effect.length } : {}) });
        break;
      case "push_registered":
        effects.push({ type: "pushRegistered" });
        break;
      case "web_push_registered":
        effects.push({ type: "webPushRegistered" });
        break;
      case "web_push_unregistered":
        effects.push({ type: "webPushUnregistered" });
        break;
      case "projects":
        effects.push({ type: "projects" });
        break;
    }
  };
  for (const effect of report.effects) {
    try {
      read(effect);
    } catch (error) {
      faults.push({ step: `reading ${effect.kind}`, error });
    }
  }
  return [next, effects, faults];
}
