import Foundation
import XCTest

@testable import HomePins

final class HomePinsTests: XCTestCase {
    private var root: URL!
    private var store: HomePinStore { HomePinStore(root: root.appendingPathComponent("Home")) }

    override func setUpWithError() throws {
        root = FileManager.default.temporaryDirectory.appendingPathComponent("home-\(UUID().uuidString)")
    }

    override func tearDown() {
        try? FileManager.default.removeItem(at: root)
    }

    private let gym = HomePin(page: "gym-log-3f9a1c", title: "Gym log", symbol: "list.bullet", glance: "Arms + Core · 9/22 sets", app: "vendetta/gym-log")
    private let plan = HomePin(page: "2026-10-31-training-log", title: "Training log", symbol: "doc.richtext")
    private let meals = HomePin(page: "meal-log-1", title: "Meals", symbol: "fork.knife", glance: "1,840 kcal", app: "vendetta/meal-log")

    func testTheFileRoundTripsWithItsFieldsAndTime() throws {
        XCTAssertNil(store.read(), "nothing before the app writes")
        let now = Date(timeIntervalSince1970: 1_780_000_000.25)
        try store.write([gym, plan], now: now)
        let read = try XCTUnwrap(store.read())
        XCTAssertEqual(read.pins, [gym, plan])
        XCTAssertEqual(read.updated_ms, 1_780_000_000_250)
        // The format the widget reads: one-word and snake keys, absent fields left out.
        let text = try String(contentsOf: store.file, encoding: .utf8)
        XCTAssertTrue(text.contains(#""page":"2026-10-31-training-log""#), text)
        XCTAssertTrue(text.contains(#""glance":"Arms + Core · 9/22 sets""#), text)
        XCTAssertTrue(text.contains(#""updated_ms":1780000000250"#), text)
        try store.write([])
        XCTAssertEqual(store.read()?.pins, [], "an empty list replaces the last")
    }

    func testAnUnreadableFileReadsAsNone() throws {
        try FileManager.default.createDirectory(at: store.root, withIntermediateDirectories: true)
        try Data("{not json".utf8).write(to: store.file)
        XCTAssertNil(store.read())
        XCTAssertEqual(HomePinsContent.load(store, picked: nil, family: .systemMedium), .empty)
    }

    func testTheGroupIsTheAppsFromTheAppOrAnExtension() {
        XCTAssertEqual(HomePinStore.groupIdentifier(bundleIdentifier: "dev.gngeorgiev.vendetta"), "group.dev.gngeorgiev.vendetta")
        XCTAssertEqual(HomePinStore.groupIdentifier(bundleIdentifier: "dev.gngeorgiev.vendetta.widgets"), "group.dev.gngeorgiev.vendetta")
        XCTAssertEqual(HomePinStore.groupIdentifier(bundleIdentifier: "dev.gngeorgiev.vendetta.dev.widgets"), "group.dev.gngeorgiev.vendetta.dev")
        XCTAssertEqual(HomePinStore.groupIdentifier(bundleIdentifier: "dev.gngeorgiev.vendetta.dev.share"), "group.dev.gngeorgiev.vendetta.dev")
    }

    func testAPinLinksToItsPageAndTheLinkReadsBack() throws {
        XCTAssertEqual(gym.link.absoluteString, "vendetta://pin/gym-log-3f9a1c")
        XCTAssertEqual(HomePinLink.page(gym.link), "gym-log-3f9a1c")
        let machine = HomePinLink.url("box--notes page")
        XCTAssertEqual(machine.absoluteString, "vendetta://pin/box--notes%20page")
        XCTAssertEqual(HomePinLink.page(machine), "box--notes page")
        XCTAssertNil(HomePinLink.page(try XCTUnwrap(URL(string: "vendetta://view/gym-log-3f9a1c"))))
        XCTAssertNil(HomePinLink.page(try XCTUnwrap(URL(string: "vendetta://pin"))))
        XCTAssertNil(HomePinLink.page(try XCTUnwrap(URL(string: "vendetta://pin/a/b"))))
    }

    func testEachSizeShowsTheFirstPinsItHoldsWhenNonePicked() {
        let pins = (0..<9).map { HomePin(page: "p\($0)", title: "P\($0)", symbol: "doc.richtext") }
        XCTAssertEqual(HomePinsContent.choose(pins, picked: nil, family: .systemSmall).map(\.page), ["p0"])
        XCTAssertEqual(HomePinsContent.choose(pins, picked: [], family: .systemMedium).map(\.page), ["p0", "p1", "p2", "p3"])
        XCTAssertEqual(HomePinsContent.choose(pins, picked: nil, family: .systemLarge).count, 6)
        for family in [HomePinFamily.accessoryCircular, .accessoryRectangular, .accessoryInline] {
            XCTAssertEqual(HomePinsContent.choose(pins, picked: nil, family: family).map(\.page), ["p0"], family.rawValue)
        }
        XCTAssertEqual(HomePinsContent.choose([], picked: nil, family: .systemLarge), [])
    }

    func testPickedPinsShowInTheirOrderWhileStillPinned() {
        let pins = [gym, plan, meals]
        XCTAssertEqual(HomePinsContent.choose(pins, picked: [meals.page, gym.page], family: .systemMedium), [meals, gym])
        XCTAssertEqual(HomePinsContent.choose(pins, picked: [meals.page, gym.page], family: .systemSmall), [meals])
        // One removed from the Home Screen since: left out; a duplicate shows once.
        XCTAssertEqual(HomePinsContent.choose(pins, picked: ["gone", plan.page, plan.page], family: .systemLarge), [plan])
        // Every one picked is gone: the first pins, rather than an empty widget.
        XCTAssertEqual(HomePinsContent.choose(pins, picked: ["gone"], family: .systemMedium), [gym, plan, meals])
    }

    func testAWidgetWithoutTheGroupOrPinsSaysSo() throws {
        XCTAssertEqual(HomePinsContent.load(nil, picked: nil, family: .systemSmall), .unavailable)
        XCTAssertEqual(HomePinsContent.load(store, picked: nil, family: .systemSmall), .empty, "never written yet")
        try store.write([gym, plan])
        XCTAssertEqual(HomePinsContent.load(store, picked: nil, family: .accessoryRectangular), .pins([gym]))
        XCTAssertEqual(HomePinsContent.load(store, picked: [plan.page], family: .systemMedium), .pins([plan]))
        try store.write([])
        XCTAssertEqual(HomePinsContent.load(store, picked: [plan.page], family: .systemMedium), .empty)
    }

    func testOnlyTheRoomierSizesShowAGlance() {
        XCTAssertEqual(HomePinFamily.allCases.filter(\.showsGlance), [.systemSmall, .systemMedium, .systemLarge, .accessoryRectangular])
    }
}
