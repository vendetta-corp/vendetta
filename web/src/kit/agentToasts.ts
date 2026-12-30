// What the toast says after an action on an agent, in the kit's words (`agent_toasts`).
import * as kit from "./rust";

/** What a toast is about, beyond how it went; a part not named is empty. */
export interface ToastSubject {
  name?: string;
  count?: number;
  on?: boolean;
  detail?: string;
  unnotified?: string;
  /** For a restart that switched where the agent runs: headless, or in a terminal. */
  headless?: boolean;
  /** For a restart with another login: its words. */
  login?: string;
}

export interface AgentToast {
  text: string;
  tone: "done" | "warning" | "error";
  /** A warning, or a refusal that also says whose work goes on: it stays longer. */
  stays: boolean;
}

/** The toast after `action` went as `outcome`; none when nothing is shown. */
export function agentToast(action: string, outcome: "done" | "failed" | "uncertain" | "unread", message = "", subject: ToastSubject = {}): AgentToast | undefined {
  const said = kit.agentActionToast(action, outcome, message, JSON.stringify(subject));
  return said ? (JSON.parse(said) as AgentToast) : undefined;
}

/** "30 min", "90 min", "2 h", "1 d": how long an ephemeral chat may stay idle. */
export const idleWords = (ms: number) => kit.agentIdleWords(ms);
