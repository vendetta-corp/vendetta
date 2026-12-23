// What a chat's row shows, as the kit decides it (crates/kit/src/chat_row.rs).
import { type AgentState, type Topic, sandboxDown, sandboxOnItsWay, unreachableWorker } from "./models";
import * as kit from "./rust";

/** What a row is drawn from. */
export interface RowFacts {
  state?: AgentState;
  away?: boolean;
  sandbox_down?: boolean;
  /** Its sandbox is on its way: starting, or being updated. */
  sandbox_starting?: boolean;
  unlinked?: boolean;
  muted?: boolean;
  kept?: boolean;
  unread?: number;
  starting?: boolean;
  failed?: string;
  busy?: { deleting?: boolean; stopping?: boolean; force_stopping?: boolean; restarting?: boolean; interrupting?: boolean; renaming?: boolean; muting?: boolean; keeping?: boolean; team_updating?: boolean };
  /** Drawn in a chat's header: a force stop and an interrupt show; a row reads a force stop as stopping. */
  header?: boolean;
}

export type Tone = "live" | "ready" | "ask" | "alarm" | "limit" | "quiet";

export interface RowLook {
  /** The state its mark draws: unknown while its worker is out of reach. */
  state: AgentState;
  tone: Tone;
  ring: boolean;
  dimmed: boolean;
  /** The dot before the title. */
  unread: boolean;
  /** The count at the end, from two. */
  count: string | null;
  mark: { kind: "start" } | { kind: "failed"; label: string } | { kind: "busy"; label: string } | null;
  spoken: string;
}

/** Kept by their facts: rows redraw often with few combinations. */
const looks = new Map<string, RowLook>();

export function rowLook(facts: RowFacts): RowLook {
  const key = JSON.stringify(facts);
  let look = looks.get(key);
  if (!look) {
    if (looks.size >= 1024) looks.clear();
    look = JSON.parse(kit.rowLook(key)) as RowLook;
    looks.set(key, look);
  }
  return look;
}

/** What keeps an agent from hearing anything: its host (`away`), its sandbox or its share out of reach. */
export function reach(topic: Topic | undefined, away: boolean): Pick<RowFacts, "away" | "sandbox_down" | "sandbox_starting" | "unlinked"> {
  const starting = sandboxOnItsWay(topic?.sandbox);
  return { away, sandbox_down: !starting && sandboxDown(topic?.sandbox), sandbox_starting: starting, unlinked: !!topic?.shared && topic.shared.state !== "linked" };
}

/** Whether a chat's agent is out of reach: nothing in it is answered or replied to. An ended one's message starts a stopped
    sandbox again, and what is written to a new one waits for a sandbox on its way. */
export function outOfReach(topic: Topic | undefined, endpoints: Parameters<typeof unreachableWorker>[1]): boolean {
  const exited = topic?.state === "exited";
  const { away, unlinked } = reach(topic, !!unreachableWorker(topic, endpoints));
  return !!away || (!!unlinked && !exited) || (!!topic?.sandbox && kit.sandboxHolds(topic.sandbox.state, exited, !!topic.start));
}

/** The kit's words for marks drawn apart from a chat's row, as a history entry's or a chat header's. */
export interface BusyWords {
  deleting: string;
  stopping: string;
  forceStopping: string;
  restarting: string;
  interrupting: string;
  renaming: string;
  /** Muting it, or unmuting, as its mute is on its way. */
  muting(muted: boolean): string;
  /** Keeping it, or no longer, as its keep is on its way. */
  keeping(kept: boolean): string;
}

let words: BusyWords | undefined;

/** Asked of the kit once. */
export function busyWords(): BusyWords {
  if (words) return words;
  const label = (busy: RowFacts["busy"], held: Pick<RowFacts, "muted" | "kept"> = {}) => {
    const mark = rowLook({ state: "idle", header: true, ...held, busy }).mark;
    return mark?.kind === "busy" ? mark.label : "";
  };
  const [muting, unmuting] = [label({ muting: true }), label({ muting: true }, { muted: true })];
  const [keeping, unkeeping] = [label({ keeping: true }), label({ keeping: true }, { kept: true })];
  words = {
    deleting: label({ deleting: true }),
    stopping: label({ stopping: true }),
    forceStopping: label({ force_stopping: true }),
    restarting: label({ restarting: true }),
    interrupting: label({ interrupting: true }),
    renaming: label({ renaming: true }),
    muting: (muted) => (muted ? unmuting : muting),
    keeping: (kept) => (kept ? unkeeping : keeping),
  };
  return words;
}

/** The order states are counted in: what needs the owner first, exited last. */
export const COUNTED_ORDER = kit.countedStates() as AgentState[];
