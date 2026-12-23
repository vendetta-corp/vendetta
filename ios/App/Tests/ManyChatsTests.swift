import SwiftUI
import VendettaKit
import XCTest

@testable import Vendetta

/// The screens that list chats, with 600 of them: what one chat's change costs the model and the redraw.
@MainActor
final class ManyChatsTests: XCTestCase {
    private static let chats = 600, projects = 20

    private static func topic(_ index: Int, state: String = "idle", title: String? = nil) -> JSON {
        // The first two of each project's chats lead the rest.
        let lead = index % 40 < projects
        return [
            "id": .string("t\(index)"), "title": .string(title ?? "Agent \(index) on the checkout"), "state": .string(state),
            "group": .string("g\(index % projects)"), "master": .bool(index == 0), "manager": .bool(lead && index != 0), "read": "0",
            "managers": lead || index % 3 == 0 ? [] : [.string("t\(index % projects + 40)")],
            "created_ms": .number(1_700_000_000_000 + Double(index)), "muted": false, "reload_pending": false, "ephemeral": false, "kept": false,
        ]
    }

    private static func snapshot(_ chats: Int = chats) -> JSON {
        [
            "type": "snapshot", "epoch": "e1", "seq": 1000, "device": "d1",
            "features": ["personal_hub": true, "narration": false, "narration_rewrite": false, "voice_max_seconds": 900],
            "groups": .array((0..<projects).map { ["id": .string("g\($0)"), "name": .string("project-\($0)")] }),
            "topics": .array((0..<chats).map { topic($0, state: $0 % 7 == 0 ? "running" : "idle") }),
            "messages": [], "root_read": "0", "queues": [],
            "list": [
                "master": "t0",
                "sections": .array((0..<projects).map { project in
                    [
                        "id": .string("g\(project)"), "title": .string("project-\(project)"),
                        // One more than there are chats: the one that comes meanwhile.
                        "rows": .array((Array(stride(from: project, to: chats, by: projects)) + (chats < 81 && project == 1 ? [81] : [])).filter { $0 != 0 }.map {
                            ["topic": .string("t\($0)"), "depth": 0, "band": "live"]
                        }),
                    ]
                }),
            ],
        ]
    }

    private func model(_ chats: Int) -> AppModel {
        let base = FileManager.default.temporaryDirectory.appendingPathComponent("many-\(UUID().uuidString)")
        let model = AppModel(
            factory: MockServer(), keychain: MemoryCredentialStore(nil),
            persistence: StatePersistence(url: base.appendingPathComponent("state.json")),
            blobs: BlobCache(directory: base.appendingPathComponent("blobs"), kept: base.appendingPathComponent("kept")))
        model.change { $0.applying(Self.snapshot(chats)).changes }
        return model
    }

    /// The home list's order, its menu's Mark all as read and a card's last reply follow the chats, and hold
    /// still for what does not touch them.
    func testWhatScreensReadFollowsTheChats() {
        let model = model(45)
        var seq = 1000
        func send(_ event: JSON) {
            seq += 1
            guard case .object(var event) = event else { return }
            event["seq"] = .number(Double(seq))
            model.change { $0.applying(.object(event)).changes }
        }
        func say(_ topic: String, _ id: Int, _ text: String, more: [String: JSON] = [:]) {
            let message: [String: JSON] = [
                "id": .string(String(id)), "topic": .string(topic), "from": "agent", "ts": .number(1_800_000_000_000 + Double(id)),
                "kind": "text", "format": "plain", "text": .string(text),
            ]
            send(["type": "message", "message": .object(message.merging(more) { $1 })])
        }
        let feed = model.feed("t21"), layout = model.homeLayout
        XCTAssertNil(feed.lastReply)
        XCTAssertFalse(model.hasHomeUnreadChats)
        say("t21", 2001, "First")
        XCTAssertEqual(feed.lastReply, "First")
        XCTAssertTrue(model.hasHomeUnreadChats)
        say("t21", 2002, "All of it", more: ["responses": ["Weighing it", "Second"], "thinking": [0]])
        XCTAssertEqual(feed.lastReply, "Second")
        XCTAssertEqual(model.homeLayout, layout, "a message moves no row")
        send(["type": "topic", "topic": Self.topic(81)])
        XCTAssertNotEqual(model.homeLayout, layout, "a new chat does")
    }

    /// A screen left open lists a chat that comes meanwhile.
    func testOpenScreensListAChatThatComesMeanwhile() async throws {
        let screens: [(String, AnyView)] = [
            ("project", AnyView(NavigationStack { ProjectView(project: "project-1") })),
            ("search", AnyView(SearchSheet(query: "Agent 21"))),
            ("add to manager", AnyView(ManagerPicker(members: ["t2"]) {})),
            ("managers", AnyView(ManagersSheet(topic: "t2"))),
            ("send to agent", AnyView(ForwardSheet(draft: "Hello"))),
            ("mentions", AnyView(MentionPicker(term: "Zebra") { _ in })),
        ]
        let scene = try XCTUnwrap(UIApplication.shared.connectedScenes.lazy.compactMap { $0 as? UIWindowScene }.first)
        for (name, screen) in screens {
            let model = model(45)
            let window = UIWindow(windowScene: scene)
            window.rootViewController = UIHostingController(rootView: screen.environment(model).environment(AudioPlayback()))
            window.makeKeyAndVisible()
            defer { window.isHidden = true }
            func settle(until done: () -> Bool) async throws {
                for _ in 0..<150 where !done() {
                    window.layoutIfNeeded()
                    try await Task.sleep(for: .milliseconds(20))
                }
            }
            // Until it holds still.
            var (before, still) = (Self.length(window), 0)
            try await settle {
                let now = Self.length(window)
                still = now == before ? still + 1 : 0
                before = now
                return still == 15
            }
            let event: JSON = ["type": "topic", "seq": 1001, "topic": Self.topic(81, title: "Agent 21 Zebra")]
            model.change { $0.applying(event).changes }
            XCTAssertNotNil(model.listing.topics["t81"])
            try await settle { Self.length(window) != before }
            XCTAssertNotEqual(Self.length(window), before, name)
        }
    }

    /// How many rows a screen lists, or how tall they are where they are no list of UIKit's.
    private static func length(_ view: UIView) -> CGFloat {
        let own: CGFloat =
            if let list = view as? UICollectionView {
                CGFloat((0..<list.numberOfSections).reduce(0) { $0 + list.numberOfItems(inSection: $1) })
            } else if let list = view as? UIScrollView {
                list.contentSize.height
            } else {
                0
            }
        return view.subviews.reduce(own) { $0 + length($1) }
    }

    /// What a screen shows is worked out once for the same chats and words, and again for others.
    func testChatsAreGoneThroughOnlyAsTheyChange() {
        let model = model(45), worked = WorkedOut<ChatsAsked, Int>()
        var times = 0
        func draw(_ query: String = "") -> Int {
            worked(ChatsAsked(chats: model.listing.shown, query: query)) { asked in
                times += 1
                return asked.agents().count
            }
        }
        let count = draw()
        XCTAssertEqual(draw(), count)
        XCTAssertEqual(times, 1)
        XCTAssertLessThan(draw("Agent 21"), count)
        XCTAssertEqual(times, 2)
        XCTAssertEqual(draw(), count)
        model.change { $0.applying(["type": "topic", "seq": 1001, "topic": Self.topic(81)]).changes }
        XCTAssertEqual(draw(), count + 1)
        XCTAssertEqual(times, 4)
    }

    /// The first field that takes text.
    private static func field(_ view: UIView) -> UITextInput? {
        if let field = view as? UITextField { return field }
        if let field = view as? UITextView, field.isEditable { return field }
        return view.subviews.lazy.compactMap(field).first
    }

    private static let audio = AudioPlayback()

    func testWhatRedrawsCostEachScreen() async throws {
        #if targetEnvironment(simulator) && arch(x86_64)
            throw XCTSkip("isim's drawing says nothing of what a redraw costs")
        #endif
        typealias Again = (AppModel, UIHostingController<AnyView>, Int) -> Void
        /// Shows a screen again as something else of it changes.
        func shown(_ screen: @escaping (Int) -> some View) -> (AnyView, Again) {
            (AnyView(screen(0)), { model, host, round in
                host.rootView = AnyView(AnyView(screen(round)).environment(model).environment(Self.audio))
            })
        }
        func typed(_ screen: some View) -> (AnyView, Again) {
            (AnyView(screen), { _, host, _ in Self.field(host.view)?.insertText("a") })
        }
        let screens: [(String, (AnyView, Again?))] = [
            ("home", (AnyView(NavigationStack { TopicListView() }), nil)),
            ("project", (AnyView(NavigationStack { ProjectView(project: "project-1") }), { model, _, round in
                model.schedules = round % 2 == 0 ? nil : SchedulerStatus(json: ["schedules": []])
            })),
            ("search", (AnyView(SearchSheet(query: "agent")), nil)),
            ("managers", (AnyView(ManagersSheet(topic: "t61")), nil)),
            ("add to manager", shown { round in ManagerPicker(members: ["t61"]) { _ = round } }),
            ("send to agent", shown { ForwardSheet(draft: "Hello \($0)") }),
            ("mentions", shown { MentionPicker(term: "agent", photos: [(number: $0, preview: nil)]) { _ in } }),
            ("new agent", typed(NewChatScreen())),
            ("task", typed(TaskEditor(target: .new(nil), zone: "UTC"))),
            ("schedule", typed(ScheduleEditor(original: nil))),
        ]
        let scene = try XCTUnwrap(UIApplication.shared.connectedScenes.lazy.compactMap { $0 as? UIWindowScene }.first)
        var costs: [String] = []
        for (name, (screen, again)) in screens {
            // Each its own model, so a screen measured before redraws nothing.
            let model = model(Self.chats)
            XCTAssertEqual(model.listing.topics.count, Self.chats)
            let window = UIWindow(windowScene: scene)
            let host = UIHostingController(rootView: AnyView(screen.environment(model).environment(Self.audio)))
            window.rootViewController = host
            window.makeKeyAndVisible()
            defer { (window.isHidden, window.rootViewController) = (true, nil) }
            for _ in 0..<20 {
                window.layoutIfNeeded()
                try await Task.sleep(for: .milliseconds(50))
            }
            func measure(_ change: (Int) -> Void) async throws -> Double {
                var drawn: [Double] = []
                for round in 1...20 {
                    change(round)
                    let start = CACurrentMediaTime()
                    window.layoutIfNeeded()
                    CATransaction.flush()
                    drawn.append((CACurrentMediaTime() - start) * 1000)
                    try await Task.sleep(for: .milliseconds(20))
                }
                return drawn.sorted()[drawn.count / 2]
            }
            let chat = try await measure { round in
                let event: JSON = [
                    "type": "topic", "seq": .number(Double(1000 + round)), "topic": Self.topic(21, state: round % 2 == 0 ? "running" : "idle"),
                ]
                model.change { $0.applying(event).changes }
            }
            costs.append(String(format: "benchmark %d chats, %@: a chat's change %.2f ms", Self.chats, name, chat))
            guard let again else { continue }
            let other = try await measure { again(model, host, $0) }
            costs.append(String(format: "benchmark %d chats, %@: the same chats %.2f ms", Self.chats, name, other))
        }
        let report = XCTAttachment(string: costs.joined(separator: "\n"))
        report.name = "many-chats"
        report.lifetime = .keepAlways
        add(report)
    }
}
