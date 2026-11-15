import Foundation
import MuxscopeKit

/// The capabilities the admin gives each person on People (`instances`):
/// switching one starts a job, which the switch follows.
extension AppModel {
    /// Turns a provider the admin gives on or off for a person and follows
    /// its job; a refusal is shown under their switches, which show the
    /// registry again once the job ended and `instances` was read.
    func shareProvider(_ share: ProviderShare) async {
        providerSwitches.asked(share)
        switch await sharing(share.request) {
        case .done(let value):
            guard let job = startedJob(value) else {
                providerSwitches.refused(share, "Muxscope started no job to change it.")
                return await refreshInstances()
            }
            providerSwitches.began(share, job: job)
            // A job that ended before its reply came was read past already.
            if let found = jobs[job], !found.running { await refreshInstances() }
        case .refused(let message, _):
            Haptics.error()
            providerSwitches.refused(share, message)
            await refreshInstances()
        case .uncertain(let message):
            Haptics.error()
            providerSwitches.refused(share, "\(message) It may have started; check before switching again.")
            await refreshInstances()
        }
    }
}
