import Foundation
import MuxscopeKit

/// Agents' timers, as the owner can cancel them.
extension AppModel {
    // MARK: Timers

    /// Cancels an agent's running timer; its edit then marks it cancelled.
    /// Nothing is retried.
    func cancelTimer(_ id: String) async {
        cancellingTimers.insert(id)
        defer { cancellingTimers.remove(id) }
        switch await request(TimerAction.cancel(id: id).fields) {
        case .done:
            Haptics.success()
        case .failed(let message):
            Haptics.error()
            toast = Toast(text: message, isError: true)
        case .uncertain(let message):
            Haptics.error()
            toast = Toast(text: "\(message) It may have been cancelled.", isError: true)
        }
    }
}
