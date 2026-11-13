import Foundation
import MuxscopeKit

/// Agent pages: requests for a page's state, and pins.
extension AppModel {
    // MARK: Pages

    /// One `page` request: a pin, or a page's saved state.
    func pageRequest(_ action: PageAction, timeout: Double = 30) async -> RequestOutcome {
        await request(action.fields, timeout: timeout)
    }

    /// Pins a page to its chat for every device; the chat's topic event brings the pin.
    @discardableResult
    func pin(_ page: PageRef, topic: String) async -> Bool {
        await changePin(page.blob, .pin(topic: topic, blob: page.blob))
    }

    @discardableResult
    func unpin(_ pin: PagePin, topic: String) async -> Bool {
        await changePin(pin.blob, .unpin(topic: topic, page: pin.page))
    }

    private func changePin(_ blob: String, _ action: PageAction) async -> Bool {
        pinning.insert(blob)
        defer { pinning.remove(blob) }
        switch await pageRequest(action) {
        case .done:
            Haptics.success()
            return true
        case .failed(let message), .uncertain(let message):
            Haptics.error()
            toast = Toast(text: message, isError: true)
            return false
        }
    }
}
