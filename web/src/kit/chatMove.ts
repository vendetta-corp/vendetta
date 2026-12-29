// Moving a chat to another computer, as the kit decides it (crates/kit/src/chat_move.rs).
import * as kit from "./rust";
import type * as Wire from "./wire";

export const MOVE_POLL_MS = 2_000;

export interface MoveTarget {
  id: string;
  name: string;
  os: string;
  icon?: string;
}

export interface MoveBanner {
  title: string;
  trouble?: string;
  cancel: string;
}

export type MoveDecision =
  | { kind: "confirmCopy"; knowing: "copy_lacks" | "copy_unclear"; message: string }
  | { kind: "pickProject"; message: string }
  | { kind: "failed"; message: string };

export function moveTargets(workers: readonly Wire.WorkerAddress[], topicWorkerId?: string, selfWorker?: string): MoveTarget[] {
  return JSON.parse(kit.chatMoveTargets(JSON.stringify(workers), topicWorkerId, selfWorker)) as MoveTarget[];
}

export function currentComputer(workers: readonly Wire.WorkerAddress[], topicWorkerId?: string, topicWorkerName?: string, selfWorker?: string): string | undefined {
  return kit.chatMoveCurrentComputer(JSON.stringify(workers), topicWorkerId, topicWorkerName, selfWorker) ?? undefined;
}

export function harnessMoves(provider: string | undefined, harnesses: readonly Wire.Harness[]): boolean {
  return kit.chatMoveHarnessMoves(provider, JSON.stringify(harnesses));
}

export function moveConfirmSentence(to: string, inTurn: boolean): string {
  return kit.chatMoveConfirmSentence(to, inTurn);
}

export function moveBanner(to: string, from?: string, state?: string, waiting?: string, trouble?: string): MoveBanner {
  return JSON.parse(kit.chatMoveBanner(to, from, state, waiting, trouble)) as MoveBanner;
}

export function decideMoveRefusal(reason: string | undefined, message: string): MoveDecision {
  return JSON.parse(kit.chatMoveDecide(reason, message)) as MoveDecision;
}
