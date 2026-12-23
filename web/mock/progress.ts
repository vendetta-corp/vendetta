// Agents' Progress, from `fixtures/app/progress-plan.json`, which the server builds:
// each chat's plan for the strip, the card and updates its steps post, and owner replies to an item.
// `/progress?topic=T&step=N` plays the fixture's step N in chat T;
// `/progress?topic=T&plan=1` gives T the fixture's plan (`&id=` another plan's ID); `&clear=1` clears it.

import framesFixture from "../../fixtures/app/progress-plan.json";

const planFixture = framesFixture.plan;
import type { J } from "./base";
import { emit } from "./engine";
import { add, messages, progress, topics } from "./world";

/** The fixture's chats, as the mock's: the lead is the chat played into; its members are mock agents. */
const MEMBERS: Record<string, string> = { "t-login": "t1", "t-tests": "t6", "t-docs": "t3" };

/** The fixture's message IDs, as the mock gave them, so an edit finds its message. */
const ids: Record<string, string> = {};

function remap(value: unknown, topic: string): any {
  if (Array.isArray(value)) return value.map((v) => remap(v, topic));
  if (value && typeof value === "object") {
    const out: J = {};
    for (const [k, v] of Object.entries(value)) out[k] = k === "topic" && typeof v === "string" ? (v === "t-lead" ? topic : MEMBERS[v] ?? v) : remap(v, topic);
    return out;
  }
  return value;
}

export function setProgress(topic: string, plan: J | undefined) {
  if (plan) progress[topic] = plan;
  else delete progress[topic];
  emit({ type: "agent_progress", topic, ...(plan ? { progress: plan } : {}) });
}

function play(topic: string, step: J) {
  for (const raw of step.frames as J[]) {
    const frame = remap(raw, topic);
    if (frame.type === "agent_progress") setProgress(topic, frame.progress);
    else if (frame.type === "message" && frame.message.from === "agent") {
      const { id, ...message } = frame.message;
      const added = add({ ...message, ts: Date.now() });
      ids[id] = added.id;
      emit({ type: "message", message: added });
    } else if (frame.type === "edit") {
      const id = ids[frame.message.id];
      const index = messages.findIndex((m) => m.id === id);
      if (index < 0) continue;
      messages[index] = { ...messages[index], ...frame.message, id, ts: messages[index].ts };
      emit({ type: "edit", message: messages[index] });
    }
  }
}

/** Answers `/progress`; undefined for any other path. */
export function progressRoute(url: URL): Response | undefined {
  if (url.pathname !== "/progress") return undefined;
  const topic = url.searchParams.get("topic") ?? "";
  if (!topics[topic]) return new Response("no such topic", { status: 404 });
  if (url.searchParams.has("clear")) setProgress(topic, undefined);
  // `&set=` is a whole Progress as JSON.
  else if (url.searchParams.has("set")) setProgress(topic, JSON.parse(url.searchParams.get("set")!));
  // `&id=` names the plan another, as a replaced one is.
  else if (url.searchParams.has("plan")) setProgress(topic, { ...remap(planFixture.progress, topic), ...(url.searchParams.get("id") ? { id: url.searchParams.get("id") } : {}) });
  else {
    const step = (framesFixture.steps as J[])[Number(url.searchParams.get("step") ?? 0)];
    if (!step) return new Response("no such step", { status: 404 });
    play(topic, step);
  }
  return Response.json(progress[topic] ?? null);
}

/** What a send replying to an item carries: the owner copy's quote, or why it fails as the server's would. */
export function progressItemOf(frame: J): { item?: J; failed?: string } {
  const target = frame.progress_item;
  if (!target) return {};
  if (frame.reply_to) return { failed: "Reply to a message or a Progress item, not both" };
  const plan = frame.topic ? progress[frame.topic] : undefined;
  const item = plan && plan.id === target.plan ? plan.phases.flatMap((p: J) => p.items).find((i: J) => i.id === target.item) : undefined;
  if (!item) return { failed: "That Progress item is no longer in the plan" };
  return { item: { plan: target.plan, item: target.item, text: item.text } };
}

export function resetProgress() {
  for (const k of Object.keys(progress)) delete progress[k];
  for (const k of Object.keys(ids)) delete ids[k];
}
