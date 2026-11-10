import Foundation
import MuxscopeKit

/// Providers: what this person can connect or is given (docs/app-protocol.md,
/// "Providers"), as the server describes them. Their state arrives as
/// `providers` events; nothing here polls or retries a call.
extension AppModel {
    /// The server has the providers layer: Settings shows Connections, and
    /// New project its sources.
    var providersShown: Bool { state.providersVersion > 0 }

    /// Every provider now; an event since it was asked for is newer than the reply.
    func refreshProviders() async {
        guard providersShown else { return }
        let before = providers
        switch await request(ProviderRequest.list.fields, timeout: ProviderRequest.list.timeout) {
        case .done(let value):
            providersError = nil
            if providers == before { providers = Providers(json: value) }
        case .failed(let message), .uncertain(let message):
            if providers == nil { providersError = message }
        }
    }

    /// Calls a provider's action. Its new state comes as a `providers` event;
    /// a refusal is toasted, and an uncertain one says to check first.
    @discardableResult
    func providerCall(_ request: ProviderRequest, provider: String) async -> Bool {
        providerBusy.insert(provider)
        defer { providerBusy.remove(provider) }
        switch await self.request(request.fields, timeout: request.timeout) {
        case .done:
            Haptics.success()
            return true
        case .failed(let message):
            Haptics.error()
            toast = Toast(text: message, isError: true)
        case .uncertain(let message):
            Haptics.error()
            toast = Toast(text: "\(message) It may have happened; check before trying again.", isError: true)
        }
        return false
    }

    /// A project source's items for New project, `query` as typed.
    func providerItems(_ provider: String, query: String) async -> Result<ProviderItems, ProviderItemsError> {
        let request = ProviderRequest.items(provider, query: query)
        switch await self.request(request.fields, timeout: request.timeout) {
        case .done(let value): return .success(ProviderItems(value))
        case .failed(let message), .uncertain(let message): return .failure(ProviderItemsError(message: message))
        }
    }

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

struct ProviderItemsError: Error, Equatable {
    var message: String
}
