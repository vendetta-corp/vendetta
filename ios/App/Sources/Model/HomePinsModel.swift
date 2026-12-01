import Foundation
import HomePins
import VendettaKit
import WidgetKit

/// A Home Screen pin opened full screen, by its page's name.
struct HomePinAsk: Identifiable, Hashable {
    var page: String
    var id: String { page }
}

/// The owner's Home Screen pins (docs/app-protocol.md, Home Screen pins): the server's
/// list, putting pages on and off it, opening one, and the file the widget reads.
extension AppModel {
    /// The list from a snapshot's `home` or a `home` event's `pins`; null is none.
    func takeHome(_ list: JSON) {
        let pins = (try? list.decode([WireHomePin].self)) ?? []
        if pins != homePins { homePins = pins }
        writeHomePins()
    }

    func homePin(_ page: String) -> WireHomePin? { homePins.first { $0.page == page } }

    func isOnHomeScreen(_ page: String) -> Bool { homePin(page) != nil }

    /// Puts a page on the Home Screen for every device; the `home` event brings it.
    @discardableResult
    func addToHomeScreen(_ page: String) async -> Bool {
        let added = await changeHome(page, .homePin(page: page))
        if added {
            toast = Toast(text: "Added to your Home Screen pins. The Vendetta widget shows them.")
        }
        return added
    }

    @discardableResult
    func removeFromHomeScreen(_ page: String) async -> Bool {
        await changeHome(page, .homeUnpin(page: page))
    }

    private func changeHome(_ page: String, _ action: PageAction) async -> Bool {
        homePinning.insert(page)
        defer { homePinning.remove(page) }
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

    /// `vendetta://pin/PAGE`: the page full screen, without its chat, over whatever shows.
    func openHomePin(_ page: String) {
        pageViewAsk = nil
        homePinOpen = HomePinAsk(page: page)
    }

    /// The SF Symbol a pin draws: its plugin-UI icon as plugin pages draw it, else a page's.
    static func homeSymbol(_ pin: WireHomePin) -> String {
        pin.icon.map { UiSymbol.system($0) } ?? "doc.richtext"
    }

    /// What the widget reads of a pin.
    static func homeItem(_ pin: WireHomePin) -> HomePin {
        HomePin(page: pin.page, title: pin.title, symbol: homeSymbol(pin), glance: pin.glance, app: pin.app)
    }

    /// Writes the pins for the widget when they changed, and has it read them again.
    private func writeHomePins() {
        let items = homePins.map(Self.homeItem)
        guard let homeStore, items != homeWritten else { return }
        do {
            try homeStore.write(items)
            homeWritten = items
            WidgetCenter.shared.reloadTimelines(ofKind: HomePinWidget.kind)
        } catch {
            // The widget keeps the last list; the next change tries again.
        }
    }
}
