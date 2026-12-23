import Foundation
import VendettaKit

/// Schedules and personal tasks: reads and changes, each reread afterwards.
extension AppModel {
    func refreshTasks() {
        tasksLoading = true
        let task = send(["type": "tasks"])
        Task { [weak self] in
            if await task.value == false {
                self?.tasksLoading = false
                if self?.tasks == nil { self?.tasks = TaskList(available: false, message: "Offline") }
            }
        }
    }

    // MARK: Schedules

    func refreshSchedules() {
        schedulesLoading = true
        Task {
            let outcome = await request("schedule", "list")
            schedulesLoading = false
            switch outcome {
            case .done(let value):
                schedules = SchedulerStatus(json: value)
                schedulesError = nil
            case .failed(let message), .uncertain(let message):
                schedulesError = message
            }
            schedulesRead += 1
        }
    }

    /// Checks a draft's timing with the scheduler: its next run and cron in
    /// words, or why it is invalid.
    func previewSchedule(_ args: JSON) async -> Result<TimingPreview, PreviewProblem> {
        switch await request("schedule", "preview", args, timeout: 10) {
        case .done(let value): return .success(TimingPreview(json: value))
        case .failed(let message), .uncertain(let message): return .failure(PreviewProblem(message: message))
        }
    }

    struct PreviewProblem: Error, Equatable {
        var message: String
    }

    /// A schedule change; the list is reread afterwards whatever happened.
    @discardableResult
    func changeSchedule(_ action: String, _ args: JSON, success: String? = nil) async -> RequestOutcome {
        let outcome = await request("schedule", action, args, timeout: action == "run" ? 200 : 45)
        switch outcome {
        case .done:
            Haptics.success()
            if let success { toast = Toast(text: success) }
        case .failed(let message):
            Haptics.error()
            toast = Toast(text: message, isError: true)
        case .uncertain(let message):
            Haptics.error()
            toast = Toast(text: "\(message) Check the schedule's history before trying again.", isError: true)
        }
        refreshSchedules()
        return outcome
    }

    // MARK: Personal tasks

    /// Applies one task edit and returns the hub's result, which holds the
    /// task's new `hash`. A conflict means the task changed elsewhere; either
    /// way the list is reread rather than the edit retried.
    @discardableResult
    func changeTask(_ change: TaskChange, success: String? = nil) async -> JSON? {
        let outcome = await request("task", "mutate", change.args)
        var applied: JSON?
        switch outcome {
        case .done(let value):
            Haptics.success()
            applied = value
            if let success { toast = Toast(text: success) }
        case .failed(let message):
            Haptics.error()
            let conflict = message.contains("expected_hash") || message.contains("conflict")
            toast = Toast(
                text: conflict ? "This task changed elsewhere. Showing the latest version." : message, isError: true)
        case .uncertain(let message):
            Haptics.error()
            toast = Toast(text: "\(message) The change may or may not be saved; showing the latest.", isError: true)
        }
        refreshTasks()
        return applied
    }
}
