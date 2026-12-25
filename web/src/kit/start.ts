// A new agent's start as its chat and row show it: the shared kit's `start_view`.
import * as kit from "./rust";
import type * as Wire from "./wire";

/** What the chat shows of a start (crates/kit/src/start.rs). */
export interface StartView {
  phase: Wire.StartPhase;
  /** The line beside the spinner or warning. */
  title: string;
  /** The sentence under it. */
  detail?: string;
  tone: "quiet" | "attention" | "error";
  spinner: boolean;
  /** Offer Retry (`agents retry {topic}`). */
  retry: boolean;
  /** The composer adds to the chat's queue instead of sending. */
  queues: boolean;
}

/** Where the agent will run, as its chat names it once it does, and the run that is, by whose mark it is drawn. */
export const startPlace = (start: Wire.Start, workers: readonly Wire.WorkerAddress[]): { host?: string | null; sandbox?: string | null; run?: Wire.RunKind | null } => JSON.parse(kit.startPlace(JSON.stringify(start), JSON.stringify(workers)) ?? "{}");

/** The start as both apps show it at `now`; undefined when the kit cannot read it. */
export function startView(start: Wire.Start, now = Date.now()): StartView | undefined {
  const json = kit.startView(JSON.stringify(start), now);
  if (!json) return undefined;
  const view = JSON.parse(json) as Omit<StartView, "detail"> & { detail: string | null };
  const { detail, ...rest } = view;
  return detail ? { ...rest, detail } : rest;
}
