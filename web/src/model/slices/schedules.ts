// Schedules and personal tasks: reads and changes, each list reread afterwards.

import { type TimingPreview, parsePreview, parseStatus } from "../../kit/schedules";
import { type TaskChange, changeArgs } from "../../kit/tasks";
import type { AppStore, RequestOutcome } from "../store";
import { RUN_WAIT } from "../store/types";

export class SchedulesSlice {
  // MARK: Tasks

  refreshTasks(this: AppStore) {
    this.tasksLoading = true;
    this.changed();
    if (!this.sendFrame({ type: "tasks" })) {
      this.tasksLoading = false;
      this.tasks ??= { available: false, message: "Offline", tasks: [], timezone: "UTC", pending: 0 };
      this.changed();
    }
  }

  /**
   * Applies one task edit and returns the hub's result with the task's new hash.
   * A conflict means it changed elsewhere; either way the list is reread, never retried.
   */
  async changeTask(this: AppStore, change: TaskChange, success?: string): Promise<Record<string, unknown> | undefined> {
    const outcome = await this.call("task", "mutate", changeArgs(change));
    let applied: Record<string, unknown> | undefined;
    if (outcome.kind === "done") {
      applied = (outcome.value as Record<string, unknown>) ?? {};
      if (success) this.showToast(success);
    } else if (outcome.kind === "failed") {
      const conflict = outcome.message.includes("expected_hash") || outcome.message.includes("conflict");
      this.showToast(conflict ? "This task changed elsewhere. Showing the latest version." : outcome.message, true);
    } else {
      this.showToast(`${outcome.message} The change may or may not be saved; showing the latest.`, true);
    }
    this.refreshTasks();
    return applied;
  }

  // MARK: Schedules

  async refreshSchedules(this: AppStore) {
    this.schedulesLoading = true;
    this.changed();
    const outcome = await this.call("schedule", "list");
    this.schedulesLoading = false;
    if (outcome.kind === "done") {
      this.schedules = parseStatus(outcome.value);
      this.schedulesError = undefined;
    } else {
      this.schedulesError = outcome.message;
    }
    this.changed();
  }

  /** A schedule change; the list is reread afterwards whatever happened. */
  /** Checks a draft's timing with the scheduler: its next run and cron in words, or why it is invalid. */
  async previewSchedule(this: AppStore, args: Record<string, unknown>): Promise<TimingPreview | { problem: string }> {
    const outcome = await this.call("schedule", "preview", args, 10);
    return outcome.kind === "done" ? parsePreview(outcome.value) : { problem: outcome.message };
  }

  async changeSchedule(this: AppStore, action: string, args: unknown, success?: string): Promise<RequestOutcome> {
    const outcome = await this.call("schedule", action, args, action === "run" ? RUN_WAIT : 45);
    if (outcome.kind === "done") {
      if (success) this.showToast(success);
    } else if (outcome.kind === "failed") {
      this.showToast(outcome.message, true);
    } else {
      this.showToast(`${outcome.message} Check the schedule's history before trying again.`, true);
    }
    this.refreshSchedules();
    return outcome;
  }
}
