// An OpenCode process's status record, which Vendetta's worker reads. Records stay content-free.
import { mkdirSync, readFileSync, renameSync, unlinkSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { join } from "node:path";
import { processIdentity } from "./interactive.ts";
import type { Identity } from "./interactive.ts";

/** What a session is doing, as its record says it. */
export type Status = {
  state: "running" | "idle" | "input" | "approval" | "unknown";
  activity: "started" | "working" | "input" | "approval" | "completed" | "error" | "stopped";
  detail: string;
  question_pending?: boolean;
  /** The prompt its last reply answers, or a failed turn's end. */
  turn?: string;
  /** Its last turn ended on its provider refusing the login. */
  auth_failed?: { login_renewed: boolean };
  /** What runs in the background, which keeps an ended turn working until it ends; the worker judges
   * by a shell's `commands` whether it is a server, which does not. */
  background?: { id: string; kind: "shell" | "subagent" | "task"; serving?: true; commands?: number[] }[];
};

/** This process's record, one at a time: of the session it shows, `""` for none. */
export function createReporter() {
  const dir = join(process.env.XDG_STATE_HOME || join(homedir(), ".local/state"), "vendetta");
  let processStart = "";
  let session: string | undefined;
  /** The last record, and the last with its background left out: work that ends or begins there
   * leaves the time its turn ended. */
  let last = "", lastState = "", since = 0;
  const path = (id: string) => join(dir, `${process.pid}-${id}.json`);

  function remove(id: string) {
    try {
      const saved = JSON.parse(readFileSync(path(id), "utf8"));
      if (saved.pid === process.pid && saved.process_start === processStart) unlinkSync(path(id));
    } catch { /* Removed already. */ }
  }

  return {
    /** Whether the process can be named, which a record needs: a Mac asks `vendetta`, which may be too busy
     * to answer in time, so one that cannot yet is asked again. */
    known(): boolean {
      processStart ||= processIdentity([process.pid]).starts.get(String(process.pid)) ?? "";
      return /^\d+$/.test(processStart);
    },

    /** The agent as its record names it, or will: while it shows `shown`, and none once the record is another's. */
    identity(shown: string | undefined): Identity | null {
      return shown === undefined || session !== undefined && session !== shown ? null
        : { provider: "opencode", pid: process.pid, process_start: processStart, session_id: shown };
    },

    publish(id: string, status: Status) {
      if (!this.known()) return;
      const { background, ...rest } = status;
      const state = JSON.stringify([id, rest]), signature = state + JSON.stringify(background ?? []);
      if (signature === last) return;
      const updated_ms = state === lastState ? since : Date.now();
      const temporary = `${path(id)}.tmp`;
      try {
        mkdirSync(dir, { recursive: true, mode: 0o700 });
        writeFileSync(temporary, JSON.stringify({ provider: "opencode", pid: process.pid, process_start: processStart,
          session_id: id, ...status, updated_ms }), { mode: 0o600 });
        renameSync(temporary, path(id));
      } catch {
        // Observability must never interrupt the agent, nor name a session the terminal has left.
        if (session !== id) this.remove();
        return;
      }
      last = signature; lastState = state; since = updated_ms;
      if (session !== undefined && session !== id) remove(session);
      session = id;
    },

    remove() {
      if (session !== undefined) remove(session);
      session = undefined;
      last = lastState = "";
    },
  };
}
