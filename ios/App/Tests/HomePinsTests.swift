import HomePins
import VendettaKit
import XCTest

@testable import Vendetta

/// Home Screen pins against the mock's apps (MockApps): the snapshot's `home` and each `home`
/// event, `home_pin` and `home_unpin`, the file the widget reads, and opening a pin.
extension AppModelTests {
    /// A model on the mock's apps whose widget file is in the test's folder, started with
    /// `home` the mock's pins.
    func homeModel(home: [String]) async -> (AppModel, HomePinStore) {
        MockApps.testing = true
        MockApps.reset()
        MockApps.home = home
        addTeardownBlock { @MainActor in
            MockApps.testing = false
            MockApps.reset()
        }
        let store = HomePinStore(root: directory.appendingPathComponent("group/Home"))
        let model = model()
        model.homeStore = store
        model.homeWritten = nil
        model.start()
        _ = await wait { model.isOnline && model.synced }
        return (model, store)
    }

    func testTheSnapshotsPinsReachTheModelAndTheWidgetsFile() async throws {
        let (model, store) = await homeModel(home: [MockApps.instance])
        let got = await wait { model.homePins.count == 1 }
        XCTAssertTrue(got, "the snapshot's home: \(model.homePins)")
        let pin = try XCTUnwrap(model.homePins.first)
        XCTAssertEqual(pin.page, MockApps.instance)
        XCTAssertEqual(pin.title, "Gym log")
        XCTAssertEqual(pin.app, "vendetta/gym-log")
        XCTAssertEqual(pin.icon, "list")
        XCTAssertEqual(pin.glance, "Full body · 2/11 sets")
        XCTAssertTrue(model.isOnHomeScreen(MockApps.instance))
        // The widget reads the page, its title, the symbol the app draws, the glance, and the app.
        let written = await wait { store.read()?.pins.count == 1 }
        XCTAssertTrue(written)
        XCTAssertEqual(
            store.read()?.pins,
            [HomePin(page: MockApps.instance, title: "Gym log", symbol: "list.bullet", glance: "Full body · 2/11 sets", app: "vendetta/gym-log")])
    }

    func testAddingAndRemovingSendTheirActionsAndEachHomeEventReplacesTheList() async throws {
        let (model, store) = await homeModel(home: [MockApps.instance])
        _ = await wait { model.homePins.count == 1 }
        let added = await model.addToHomeScreen("2026-10-31-training-log")
        XCTAssertTrue(added)
        XCTAssertEqual(MockApps.home, [MockApps.instance, "2026-10-31-training-log"], "home_pin reached the server")
        let two = await wait { model.homePins.map(\.page) == [MockApps.instance, "2026-10-31-training-log"] }
        XCTAssertTrue(two, "the home event: \(model.homePins.map(\.page))")
        // A page an agent wrote: no app or icon, the page's own symbol, and the chat it is pinned in.
        let page = try XCTUnwrap(model.homePin("2026-10-31-training-log"))
        XCTAssertNil(page.app)
        XCTAssertEqual(page.topic, "t-coach")
        XCTAssertEqual(AppModel.homeSymbol(page), "doc.richtext")
        XCTAssertNotNil(model.toast, "says where the pins show")
        let removed = await model.removeFromHomeScreen(MockApps.instance)
        XCTAssertTrue(removed)
        XCTAssertEqual(MockApps.home, ["2026-10-31-training-log"], "home_unpin reached the server")
        let one = await wait { model.homePins.map(\.page) == ["2026-10-31-training-log"] }
        XCTAssertTrue(one)
        let file = await wait { store.read()?.pins.map(\.page) == ["2026-10-31-training-log"] }
        XCTAssertTrue(file, "the widget's file follows: \(String(describing: store.read()?.pins))")
        XCTAssertTrue(model.homePinning.isEmpty)
    }

    func testARefusedPinSaysWhyAndChangesNothing() async throws {
        let (model, store) = await homeModel(home: [])
        let added = await model.addToHomeScreen("no-such-page")
        XCTAssertFalse(added)
        XCTAssertEqual(model.toast?.text, "That page is no longer in the pages folder")
        XCTAssertEqual(model.toast?.isError, true)
        XCTAssertEqual(model.homePins, [])
        // The first snapshot writes the file even when empty, so a widget never keeps old pins.
        XCTAssertEqual(store.read()?.pins, [])
    }

    func testUnpairingEmptiesTheWidgetsPins() async throws {
        let (model, store) = await homeModel(home: [MockApps.instance])
        _ = await wait { store.read()?.pins.count == 1 }
        model.unpair()
        XCTAssertEqual(model.homePins, [])
        XCTAssertEqual(store.read()?.pins, [], "the widget no longer opens this pairing's pages")
    }

    func testAPinsLinkOpensItsPageAloneOverAnyPageView() async throws {
        let (model, _) = await homeModel(home: [MockApps.instance])
        model.openPageView(PageView(page: "2026-10-31-training-log"))
        let link = try XCTUnwrap(URL(string: "vendetta://pin/\(MockApps.instance)"))
        model.openHomePin(try XCTUnwrap(HomePinLink.page(link)))
        XCTAssertEqual(model.homePinOpen, HomePinAsk(page: MockApps.instance))
        XCTAssertNil(model.pageViewAsk, "one page shows at a time")
        // A page the pins do not hold opens by name, with the chat it was pinned in.
        let opened = try await model.openPage(named: "2026-10-31-training-log").get()
        XCTAssertEqual(opened.topic, "t-coach")
        XCTAssertEqual(Route(path: Route.homePins.path), .homePins)
    }
}
