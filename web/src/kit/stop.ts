// A chat's Stop control: Stop, then Stopping with its time, then Force stop: the shared kit's `stop_control`.
import * as kit from "./rust";

/** What a chat's Stop control shows and does (crates/kit/src/stop.rs). */
export interface StopControl {
  phase: "stop" | "stopping" | "force_stop";
  /** "Stop", "Stopping 0:07", or "Force stop". */
  label: string;
  /** The `agents` action it sends; none while stopping. */
  action?: "stop" | "force_stop";
  /** Shown as destructive: Force stop. */
  destructive: boolean;
  /** While stopping, when its label next changes: draw it again then. */
  redrawInMs?: number;
}

/** The control for a chat whose `stoppingMs` is as given, at `now`. */
export function stopControl(stoppingMs: number | undefined, now = Date.now()): StopControl {
  const view = JSON.parse(kit.stopControl(stoppingMs ?? -1, now)) as { phase: StopControl["phase"]; label: string; action: StopControl["action"] | null; destructive: boolean; redraw_in_ms: number | null };
  return {
    phase: view.phase,
    label: view.label,
    destructive: view.destructive,
    ...(view.action ? { action: view.action } : {}),
    ...(view.redraw_in_ms !== null ? { redrawInMs: view.redraw_in_ms } : {}),
  };
}
