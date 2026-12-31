import SwiftUI
import VendettaKit
import XCTest

@testable import Vendetta

/// What the screens outside a chat draw and where they take a tap.
@MainActor
final class ScreenRowTests: XCTestCase {
    private var window: UIWindow?

    override func tearDown() async throws {
        window?.isHidden = true
        window = nil
    }

    private func synced() async -> AppModel {
        let name = "rows-\(UUID().uuidString)"
        let base = FileManager.default.temporaryDirectory.appendingPathComponent(name)
        let model = AppModel(
            factory: MockServer(),
            keychain: MemoryCredentialStore(StoredCredentials(server: URL(string: "wss://mock.invalid/v1")!, token: MockServer.token, device: "mock-device")),
            persistence: StatePersistence(url: base.appendingPathComponent("state.json")),
            blobs: BlobCache(directory: base.appendingPathComponent("blobs"), kept: base.appendingPathComponent("kept")))
        model.start()
        for _ in 0..<200 where !(model.isOnline && model.synced) { try? await Task.sleep(nanoseconds: 25_000_000) }
        return model
    }

    private func show(_ view: some View, width: CGFloat = 370) -> CGSize {
        let host = UIHostingController(rootView: AnyView(view.frame(width: width)))
        let shown = UIWindow(frame: CGRect(x: 0, y: 0, width: width, height: 400))
        shown.rootViewController = host
        shown.makeKeyAndVisible()
        window = shown
        for _ in 0..<4 {
            host.view.layoutIfNeeded()
            RunLoop.main.run(until: Date().addingTimeInterval(0.03))
        }
        // The size asked for counts the window's safe area, which is not the view's.
        let whole = host.sizeThatFits(in: CGSize(width: width, height: 2000))
        let edges = host.view.safeAreaInsets
        return CGSize(width: whole.width - edges.left - edges.right, height: whole.height - edges.top - edges.bottom)
    }

    /// How tall a view draws itself 370 wide.
    private func height(_ view: some View) -> CGFloat {
        var height: CGFloat = 0
        _ = show(view.fixedSize(horizontal: false, vertical: true).onGeometryChange(for: CGFloat.self) { $0.size.height } action: { height = $0 })
        return height
    }

    /// Draws what is shown until `done`, a second and a half at most.
    private func draw(until done: () -> Bool) {
        let end = Date().addingTimeInterval(1.5)
        while !done() && Date() < end {
            window?.rootViewController?.view.setNeedsLayout()
            window?.rootViewController?.view.layoutIfNeeded()
            RunLoop.main.run(until: Date().addingTimeInterval(0.01))
        }
    }

    /// Where the row of `topic` draws its team's fold, and the row's size; nil where it draws none.
    private func fold(
        _ model: AppModel, _ topic: Topic, choosing: Bool = false, size: DynamicTypeSize = .large
    ) throws -> (place: CGRect, row: CGSize)? {
        let pair = try XCTUnwrap(model.homeListing.tree(exited: true).sections.lazy.compactMap { $0.teams["t-lead"] }.first)
        let row = try XCTUnwrap(model.homeListing.tree(exited: true).sections.lazy.flatMap(\.rows).first { $0.id == "t-lead" })
        let team = try XCTUnwrap(TeamFold(row: row, folded: false, teams: ["t-lead": pair]) {})
        var found: (CGRect, CGSize)?
        let view = ChatListRow(
            topic: topic, title: topic.title, team: team, choice: choosing ? .init(selected: false) {} : nil, inProject: true
        ) { _ in }
        .overlayPreferenceValue(TeamFoldPlace.self) { place in
            GeometryReader { proxy in
                Color.clear.onAppear { found = place.map { (proxy[$0], proxy.size) } }
            }
        }
        _ = show(view.environment(model).environment(AudioPlayback()).environment(\.dynamicTypeSize, size))
        return found.map { (place: $0.0, row: $0.1) }
    }

    /// A team's fold is drawn, and so tapped, on every manager's row that lists its members: a working one's,
    /// after its words, and a settled one's, whose row is a single line. While choosing, on none.
    func testATeamsFoldIsDrawnOnEveryManagersRowButWhileChoosing() async throws {
        let model = await synced()
        let lead = try XCTUnwrap(model.listing.topics["t-lead"])
        var settled = lead
        settled.settled = WireSettled(at_ms: 1, why: .manual)
        for (name, topic) in [("working", lead), ("settled", settled)] {
            for size in [DynamicTypeSize.large, .accessibility3] {
                let fold = try XCTUnwrap(try fold(model, topic, size: size), "\(name) at \(size)")
                let area = TeamFoldButton.area(fold.place, in: fold.row)
                XCTAssertTrue(CGRect(origin: .zero, size: fold.row).insetBy(dx: -0.5, dy: -0.5).contains(area), "\(name) at \(size): \(area) in \(fold.row)")
                XCTAssertGreaterThanOrEqual(area.height, 44, "\(name) at \(size)")
                XCTAssertGreaterThanOrEqual(area.width, 44, "\(name) at \(size)")
                XCTAssertTrue(area.insetBy(dx: -0.5, dy: -0.5).contains(fold.place), "\(name) at \(size)")
            }
            XCTAssertNil(try fold(model, topic, choosing: true), "\(name), choosing")
        }
    }

    func testAFoldsTapAreaFollowsWhatIsDrawn() {
        let row = CGSize(width: 370, height: 60)
        // Before the row's git counts: over the team's words, not the counts.
        let words = TeamFoldButton.area(CGRect(x: 200, y: 38, width: 100, height: 16), in: row)
        XCTAssertEqual(words, CGRect(x: 192, y: 16, width: 116, height: 44))
        // A chevron alone at the row's end stays inside it.
        let mark = TeamFoldButton.area(CGRect(x: 361, y: 15, width: 9, height: 16), in: CGSize(width: 370, height: 46))
        XCTAssertEqual(mark, CGRect(x: 326, y: 1, width: 44, height: 44))
    }

    /// A heading's marks go beneath its name before they take the name's room, and always at the largest text.
    func testAProjectsMarksGoBeneathItsName() async throws {
        let model = await synced()
        let section = try XCTUnwrap(model.homeListing.tree(exited: true).sections.first { $0.title == "vendetta" })
        func height(_ width: CGFloat, _ size: DynamicTypeSize, need: FileNeed?) -> CGFloat {
            let header = ProjectHeader(section: section, summary: model.summaries["vendetta"], need: need)
            return show(header.environment(model).environment(\.dynamicTypeSize, size), width: width).height
        }
        let line = height(280, .large, need: .invalid)
        XCTAssertGreaterThan(height(150, .large, need: .invalid), line * 1.5, "no room for both")
        let bare = show(Text(section.title).font(Quiet.Fonts.heading).environment(\.dynamicTypeSize, .accessibility3), width: 280).height
        XCTAssertGreaterThan(height(280, .accessibility3, need: .invalid), bare * 1.5, "the largest text")
    }

    /// Folded, a heading also says how many work, the number only above one.
    func testAFoldedProjectSaysHowManyWork() async throws {
        let model = await synced()
        let section = TreeSection(id: "g", title: "vendetta", topics: [Topic(id: "t", title: "t", state: .running, group: "g")])
        func width(_ working: Int, folded: Bool) -> CGFloat {
            let summary = ProjectSummary(name: "vendetta", counts: [.init(state: .running, count: working)], exited: 0, chats: [])
            let host = UIHostingController(rootView: ProjectHeader(section: section, summary: summary, folded: folded).fixedSize().environment(model))
            return host.sizeThatFits(in: CGSize(width: 1000, height: 100)).width
        }
        XCTAssertEqual(width(3, folded: false), width(1, folded: false))
        XCTAssertGreaterThan(width(1, folded: true), width(1, folded: false) + 14)
        XCTAssertGreaterThan(width(3, folded: true), width(1, folded: true) + 3)
    }

    /// A schedule's row says its zone only where that zone's clock reads otherwise than the viewer's now.
    func testAScheduleOnAnotherClockSaysItsZone() throws {
        let zone = { TimeZone(identifier: $0)! }
        let winter = Date(timeIntervalSince1970: 1_798_000_000), summer = Date(timeIntervalSince1970: 1_782_000_000)
        XCTAssertFalse(ScheduleText.otherClock("Europe/Athens", now: winter, viewer: zone("Europe/Helsinki")))
        XCTAssertFalse(ScheduleText.otherClock("UTC", now: winter, viewer: zone("Europe/London")))
        XCTAssertTrue(ScheduleText.otherClock("UTC", now: summer, viewer: zone("Europe/London")))
        XCTAssertTrue(ScheduleText.otherClock("Nowhere/None", now: winter, viewer: zone("UTC")))
        var nightly = Schedule(id: "n", cron: "30 7 * * *", timezone: "Europe/Athens")
        nightly.description = "Daily at 07:30"
        XCTAssertEqual(ScheduleText.rule(nightly, now: winter, viewer: zone("Europe/Helsinki")), "Daily at 07:30")
        XCTAssertEqual(ScheduleText.rule(nightly, now: winter, viewer: zone("Europe/London")), "Daily at 07:30, Europe/Athens")
    }

    /// Level with its step's first line, 44 points to press, and never over the next step's, whatever the letters' size.
    func testAStepsReplyButtonIsLevelWithItsTextAndClearOfTheNext() {
        for line in stride(from: CGFloat(14), through: 60, by: 1) {
            let reach = ProgressItemRow.reach(line: line)
            XCTAssertGreaterThanOrEqual(reach.above + reach.line + reach.below, 44)
            XCTAssertLessThanOrEqual(reach.line + reach.below, reach.row + 4 - reach.above, "\(line)")
        }
    }

    func testTheTabBarHasNoRuleAndNumbersThatRead() {
        let bar = Quiet.tabBar()
        XCTAssertEqual(bar.shadowColor ?? .clear, .clear)
        for item in [bar.stackedLayoutAppearance, bar.inlineLayoutAppearance, bar.compactInlineLayoutAppearance] {
            XCTAssertEqual(item.normal.badgeBackgroundColor, Quiet.askUI)
            XCTAssertEqual(item.selected.badgeBackgroundColor, Quiet.askUI)
        }
    }

    func testATonesFillAndItsInkAreApart() {
        XCTAssertEqual(UiTone.fill("ask"), Quiet.ask)
        XCTAssertEqual(UiTone.color("ask"), Quiet.askInk)
        XCTAssertEqual(UiTone.fill("alarm"), Quiet.alarm)
        XCTAssertEqual(UiTone.fill("ok"), Quiet.live)
        XCTAssertNil(UiTone.fill(nil))
    }

    /// Both voice views colour a phase alike, and tell waiting for the owner from hearing them.
    func testVoiceViewsShareTheirColours() {
        XCTAssertEqual(VoiceSound(VoiceCall.Phase.speaking).tone, VoiceSound(VoiceMode.Phase.speaking, heard: false).tone)
        XCTAssertEqual(VoiceSound(VoiceCall.Phase.listening).tone, VoiceSound(VoiceMode.Phase.listening, heard: false).tone)
        XCTAssertEqual(VoiceSound(VoiceCall.Phase.hearing).tone, VoiceSound(VoiceMode.Phase.listening, heard: true).tone)
        XCTAssertNotEqual(VoiceSound(VoiceCall.Phase.listening).tone, VoiceSound(VoiceCall.Phase.hearing).tone)
    }

    /// What reads on the accent is worked out when the accent changes, never as a view asks.
    func testWhatReadsOnTheAccentIsKept() {
        let store = AccentStore.shared
        let (context, match) = (store.context, store.matchProjects)
        defer { (store.context, store.matchProjects) = (context, match) }
        store.matchProjects = true
        store.context = nil
        KitCalls.counting = true
        defer { KitCalls.counting = false }
        let before = KitCalls.count
        store.context = 6
        XCTAssertGreaterThan(KitCalls.count, before, "a new project's colour")
        let changed = KitCalls.count
        for _ in 0..<10 { _ = Color.onApp }
        store.context = 6
        XCTAssertEqual(KitCalls.count, changed)
    }

    /// Switching the device between 12 and 24 hours widens the times' column at once.
    func testTheTimesColumnFollowsTheClock() {
        var twelve = false
        let clock = ClockHours { twelve }
        let narrow = clock.column
        twelve = true
        NotificationCenter.default.post(name: NSLocale.currentLocaleDidChangeNotification, object: nil)
        for _ in 0..<20 where !clock.twelve { RunLoop.main.run(until: Date().addingTimeInterval(0.02)) }
        XCTAssertGreaterThan(clock.column, narrow)
    }

    /// A project's heading holds its tasks and schedules while its name leaves them room, and leaves them to its menu
    /// before the name loses any.
    func testAProjectsHeadingDropsItsTasksAndSchedulesBeforeItsName() async throws {
        let model = await synced()
        model.refreshSchedules()
        model.refreshTasks()
        for _ in 0..<200 where model.tasks == nil || model.schedules == nil { try? await Task.sleep(nanoseconds: 25_000_000) }
        let tasks = try XCTUnwrap(model.tasks), schedules = try XCTUnwrap(model.schedules)
        let section = try XCTUnwrap(model.homeListing.tree(exited: true).sections.first { $0.title == "vendetta" })
        XCTAssertGreaterThan(tasks.count(in: "vendetta"), 0)
        func heading(_ width: CGFloat?, links: Bool) -> CGSize {
            model.tasks = links ? tasks : nil
            model.schedules = links ? schedules : nil
            let heading = ProjectHeading(section: section, folded: false, fold: {}, open: {}, newAgent: {}).environment(model)
            let host = UIHostingController(rootView: heading.fixedSize(horizontal: width == nil, vertical: true))
            return host.sizeThatFits(in: CGSize(width: width ?? 2000, height: 400))
        }
        let whole = heading(nil, links: true).width, bare = heading(nil, links: false).width
        XCTAssertGreaterThanOrEqual(whole, bare + 88, "each a tap's room")
        // A line too short for them is as high as without them: the name's marks stay beside it.
        XCTAssertEqual(heading(bare + 10, links: true).height, heading(bare + 10, links: false).height)
        XCTAssertEqual(heading(whole + 10, links: true).height, heading(whole + 10, links: false).height)
    }

    private func entry(deletes: Int64? = nil, muted: Bool = false) throws -> HistoryEntry {
        let now = Int64(Date().timeIntervalSince1970 * 1000)
        let wire: [String: Any] = [
            "id": "h1", "title": "A conversation with a long name", "provider": "claude", "project": "p", "state": "exited",
            "updated_ms": now - 7_200_000, "conversation_key": "none", "muted": muted, "kept": false, "ephemeral": false,
        ].merging(deletes.map { ["deletes_ms": now + $0] } ?? [:]) { $1 }
        return HistoryEntry(wire: try JSONDecoder().decode(WireHistoryEntry.self, from: JSONSerialization.data(withJSONObject: wire)))
    }

    /// History's row ends its name's line with the age alone: when it is deleted stands on the second line, a mark by the name.
    func testAHistoryRowsFirstLineEndsWithItsAge() async throws {
        let model = await synced()
        func width(_ entry: HistoryEntry) -> CGFloat {
            UIHostingController(rootView: HistoryRow(entry: entry).environment(model).fixedSize())
                .sizeThatFits(in: CGSize(width: 2000, height: 200)).width
        }
        let plain = width(try entry())
        XCTAssertEqual(width(try entry(deletes: 2 * 86_400_000)), plain, accuracy: 0.5)
        XCTAssertGreaterThan(width(try entry(muted: true)), plain + 10)
    }

    /// A picture the pictures plugin drew stands before a title as the one the owner sets does.
    func testADrawnPictureTakesTheOwnersPlace() async throws {
        let model = await synced()
        func size(_ picture: ChatPicture) -> CGSize {
            UIHostingController(rootView: TitlePicture(picture: picture, size: 20).environment(model))
                .sizeThatFits(in: CGSize(width: 200, height: 200))
        }
        XCTAssertGreaterThan(size(.image("avatar-none")).width, 10)
        XCTAssertEqual(size(.generated("gen-none")), size(.image("avatar-none")))
    }

    /// While its picture loads, a chat's large mark is the neutral ground alone: no crown, no person.
    func testALoadingPictureShowsNoSymbol() {
        for picture in [ChatPicture.generated("gen-none"), .image("avatar-none")] {
            XCTAssertNil(RowMark(symbol: "crown", picture: picture, size: 96).stands)
        }
        XCTAssertEqual(RowMark(symbol: "crown", size: 96).stands, "crown")
    }

    /// A kept, an ephemeral and a declared chat each carry their mark on their row and in their header: beside the
    /// name where there is room, and on a phone under it, so the name keeps its width and the row its height.
    func testAChatsRowAndHeaderShowThatItStaysOrGoes() async throws {
        let seeded = (MockSocket.kept, MockSocket.ephemeral)
        defer { (MockSocket.kept, MockSocket.ephemeral) = seeded }
        (MockSocket.kept, MockSocket.ephemeral) = ([], [])
        let bare = await synced()
        MockSocket.kept = [MockSocket.conversationKey("t-docs")]
        MockSocket.ephemeral = [MockSocket.conversationKey("t-grocery")]
        let model = await synced()
        // Wider than anything under it, so its line alone sets the width; and one narrower than what is under it.
        let long = "A chat whose name is wider than where it runs, its team and its changes together"
        func size(_ view: some View, _ model: AppModel, _ room: UserInterfaceSizeClass) -> CGSize {
            UIHostingController(
                rootView: view.environment(model).environment(AudioPlayback()).environment(\.horizontalSizeClass, room).fixedSize()
            ).sizeThatFits(in: CGSize(width: 3000, height: 200))
        }
        // Its question would be the row's widest line and hide what its place's line takes: it asks nothing here.
        var place = PlacePart.Facts()
        (place.project, place.branch) = ("vendetta", "a-branch-longer-than-the-name-over-it")
        func row(_ topic: Topic, _ title: String, _ room: UserInterfaceSizeClass) -> CGSize {
            let feed = model.feed(topic.id)
            feed.say(.init(place: place, run: nil, words: .init(state: .idle), strip: .init(state: .idle)))
            XCTAssertNil(feed.words.ask ?? feed.words.last)
            return size(TopicRow(topic: topic, title: title), model, room)
        }
        func header(_ id: String, _ title: String, _ room: UserInterfaceSizeClass, in shown: AppModel? = nil) -> CGSize {
            size(ChatTitle(topic: id, title: title, width: nil) { [] }, shown ?? model, room)
        }
        let plain = try XCTUnwrap(model.listing.topics["t-question"])
        XCTAssertFalse(plain.muted || plain.kept || plain.ephemeral || plain.declared != nil)
        for (id, mark) in [("t-docs", "kept"), ("t-grocery", "ephemeral"), ("t-store", "declared")] {
            let marked = try XCTUnwrap(model.listing.topics[id])
            XCTAssertFalse(marked.muted, id)
            XCTAssertEqual([marked.kept, marked.ephemeral, marked.declared != nil], ["kept", "ephemeral", "declared"].map { $0 == mark }, id)
            var topic = plain
            (topic.kept, topic.ephemeral, topic.declared) = (marked.kept, marked.ephemeral, marked.declared)
            XCTAssertGreaterThan(row(topic, long, .regular).width, row(plain, long, .regular).width + 10, "\(mark) row")
            XCTAssertEqual(row(topic, long, .compact).width, row(plain, long, .compact).width, accuracy: 0.5, "\(mark) row's name")
            XCTAssertGreaterThan(row(topic, "A", .compact).width, row(plain, "A", .compact).width + 10, "\(mark) under the row's name")
            XCTAssertEqual(row(topic, "A", .compact).height, row(plain, "A", .compact).height, accuracy: 0.5, "\(mark) row's height")
            XCTAssertGreaterThan(header(id, long, .regular).width, header(id, long, .compact).width + 10, "\(mark) header")
            XCTAssertEqual(header(id, long, .compact).width, header("t-question", long, .compact).width, accuracy: 0.5, "\(mark) header's name")
            XCTAssertEqual(header(id, "A", .compact).height, header("t-question", "A", .compact).height, accuracy: 0.5, "\(mark) header's height")
            // A project file always declares its agent, so only the other two have a header without their mark.
            guard mark != "declared" else { continue }
            XCTAssertGreaterThan(header(id, "A", .compact).width, header(id, "A", .compact, in: bare).width + 10, "\(mark) under the header's name")
        }
    }

    /// The declared mark says why its agent is stopped unless its row does, and leaves a failed start to its warning.
    func testADeclaredMarkLeavesAFailureToItsWarning() {
        func label(_ paused: Bool, _ idle: Bool, _ failed: String?, state: Bool = true) -> String {
            DeclaredMark.label(WireDeclared(folder: "/", worker: nil, id: "a", paused: paused, idle_stopped: idle, failed: failed), state: state)
        }
        XCTAssertEqual(label(true, false, nil, state: false), "Declared in vendetta.toml", "its row says it")
        XCTAssertEqual(label(false, false, nil), "Declared in vendetta.toml")
        XCTAssertEqual(label(true, false, nil), "Declared in vendetta.toml, Paused")
        XCTAssertEqual(label(false, true, nil), "Declared in vendetta.toml, Stopped while idle")
        XCTAssertEqual(label(false, false, "crash_loop"), "Declared in vendetta.toml")
    }

    /// A declared agent's failed start is a warning on its row and in its chat's header.
    func testAFailedStartWarnsOnItsRowAndInItsHeader() async throws {
        func header(_ model: AppModel) -> CGFloat {
            // Longer than the place and mark under it, so the warning alone widens it.
            UIHostingController(rootView: ChatTitle(topic: "t-store", title: "Storefront lead with a name longer than its place", width: nil) { [] }.environment(model).fixedSize())
                .sizeThatFits(in: CGSize(width: 3000, height: 200)).width
        }
        let started = await synced()
        XCTAssertNil(started.feed("t-store").headMark)
        let seeded = MockSocket.startFailed
        defer { MockSocket.startFailed = seeded }
        MockSocket.startFailed = ["t-store"]
        let failed = await synced()
        XCTAssertEqual(failed.feed("t-store").look.mark, .failed("Failed to start: kept exiting"))
        XCTAssertEqual(failed.feed("t-store").headMark, .failed("Failed to start: kept exiting"))
        XCTAssertGreaterThan(header(failed), header(started) + 10)
        // Started again, its row shows the start, and its header no longer warns.
        let told = try XCTUnwrap(MockSocket().snapshot()["topics"].array?.first { $0["id"].string == "t-store" })
        guard case .object(var again) = told else { return XCTFail("the chat is no object") }
        again["start"] = ["phase": "launching", "since_ms": .number(MockSocket.base)]
        failed.change { $0.applying(["type": "topic", "seq": .number(Double($0.seq + 1)), "topic": .object(again)]).changes }
        for _ in 0..<80 where failed.feed("t-store").headMark != nil { try await Task.sleep(nanoseconds: 25_000_000) }
        XCTAssertNil(failed.feed("t-store").headMark)
        XCTAssertEqual(failed.feed("t-store").look.mark, .start)
    }

    /// At the accessibility sizes a row's time and marks take a line of their own, and the name keeps the row's width.
    func testRowsStackAtTheAccessibilitySizes() async throws {
        let model = await synced()
        func height(_ view: some View, _ size: DynamicTypeSize) -> CGFloat {
            UIHostingController(
                rootView: view.environment(model).environment(AudioPlayback()).environment(\.dynamicTypeSize, size).frame(width: 370)
            ).sizeThatFits(in: CGSize(width: 370, height: 2000)).height
        }
        func lines(_ view: some View, _ size: DynamicTypeSize) -> CGFloat {
            height(view, size) / height(Text("A").font(Quiet.Fonts.rowTitle), size)
        }
        let history = HistoryRow(entry: try entry(deletes: 2 * 86_400_000))
        XCTAssertGreaterThan(lines(history, .accessibility3), lines(history, .large) + 0.3)
        let topic = try XCTUnwrap(model.listing.topics["t-running"])
        func fold(_ size: DynamicTypeSize) -> CGFloat {
            lines(TopicRow(topic: topic, title: topic.title, folded: false), size) - lines(TopicRow(topic: topic, title: topic.title), size)
        }
        // A chat's marks, beneath its name once they would leave it no room.
        var marked = topic
        (marked.muted, marked.kept, marked.declared) = (true, true, WireDeclared(folder: "/", worker: nil, id: "a", paused: false, idle_stopped: false, failed: nil))
        var plain = marked
        (plain.muted, plain.kept, plain.declared) = (false, false, nil)
        func marks(_ size: DynamicTypeSize) -> CGFloat {
            lines(TopicRow(topic: marked, title: "Name"), size) - lines(TopicRow(topic: plain, title: "Name"), size)
        }
        XCTAssertEqual(marks(.large), 0, accuracy: 0.05, "beside the name")
        XCTAssertGreaterThan(marks(.accessibility3), 0.2, "beneath it")
        // The chevron alone, lower than a line of words.
        XCTAssertEqual(fold(.large), 0, accuracy: 0.05, "beside where it runs")
        XCTAssertGreaterThan(fold(.accessibility3), 0.2, "beneath it")
    }

    /// A card's ask cut at four lines offers the rest; one that is whole offers nothing.
    func testALongAskOpensToAllOfIt() {
        func height(_ text: String, past: CGFloat = 0) -> CGFloat {
            var height: CGFloat = 0
            fold.now = AskFold()
            _ = show(AskHost(text: text, fold: fold).onGeometryChange(for: CGFloat.self) { $0.size.height } action: { height = $0 })
            draw { height > past && fold.now.cut != nil }
            return height
        }
        let fold = Fold()
        let line = height("Which one?")
        let cut = height(Array(repeating: "git push origin release", count: 40).joined(separator: " "), past: line * 4.5)
        XCTAssertGreaterThan(cut, line * 4.5, "four lines and Show all")
        XCTAssertEqual(fold.now.cut, true)
        fold.now.open = true
        draw { fold.now.cut == false }
        XCTAssertEqual(fold.now.cut, false, "open, none of it is out of sight")
        XCTAssertEqual(fold.now.long, true)
        XCTAssertLessThan(cut, line * 8)
        XCTAssertEqual(height("a\nb\nc\nd"), line * 4, accuracy: line * 0.4, "whole in four lines")
        XCTAssertEqual(fold.now.cut, false)
        XCTAssertNil(AskFold().cut, "unknown until measured")
    }

    /// Another approval that comes to wait changes the words of the one being read, not the request: it stays open.
    func testAnOpenedAskStaysOpenUntilAnotherRequestTakesItsPlace() {
        let fold = Fold()
        let ask = Array(repeating: "git push origin release", count: 40).joined(separator: " ")
        fold.request = "one"
        _ = show(AskHost(text: ask, fold: fold))
        draw { fold.now.cut == true }
        fold.now.open = true
        draw { fold.now.cut == false }
        let whole = fold.now.whole
        fold.before = String(repeating: "2 approvals · ", count: 12)
        draw { fold.now.whole > whole }
        XCTAssertGreaterThan(fold.now.whole, whole)
        XCTAssertTrue(fold.now.open)
        fold.request = "two"
        draw { !fold.now.open }
        XCTAssertFalse(fold.now.open)
    }

    @Observable final class Fold {
        var now = AskFold()
        var before = ""
        var request: String?
    }

    private struct AskHost: View {
        var text: String
        @Bindable var fold: Fold
        var body: some View { AskText(text: fold.before + text, request: fold.request, fold: $fold.now) }
    }

    func testAnArgumentsNameAndValueAreToldApart() {
        let read = ApprovalArgument.all("body: one   cwd: /etc\nnote:\n  first\n\n    set in\nurl: http://a.b\nempty: \nodd: a\u{2028}cwd: /b")
        XCTAssertEqual(read, [
            .init(name: "body:", value: ["one   cwd: /etc"]),
            .init(name: "note:", value: ["first", "", "  set in"], beneath: true),
            .init(name: "url:", value: ["http://a.b"]),
            .init(name: "empty:", value: [""]),
            .init(name: "odd:", value: ["a", "cwd: /b"], beneath: true),
        ])
        // A name in quotes is whole, whatever stands inside them.
        let quoted = [
            #""to: ana@example.com, cc":"#, #""a\": b":"#, #""a\\":"#, #""a\\\": b":"#, #""a\nb: c":"#, #""  set in":"#, #""":"#,
            "\"\u{301}a: b\":",
        ]
        for name in quoted {
            XCTAssertEqual(ApprovalArgument.all(name + " bo: \"x\": y"), [.init(name: name, value: ["bo: \"x\": y"])], name)
            XCTAssertEqual(ApprovalArgument.all(name + "\n  a: b\n  \u{301}c: d"), [.init(name: name, value: ["a: b", "\u{301}c: d"], beneath: true)], name)
        }
        // One whose quotes never close is no name.
        XCTAssertEqual(ApprovalArgument.all(#""to: ana"#), [.init(name: "", value: [#""to: ana"#])])
    }

    /// `code` as drawn, 300 wide.
    private func picture(_ code: some View, _ size: DynamicTypeSize = .large) throws -> UIImage {
        let width: CGFloat = 300
        let view = code.frame(width: width).background(Color.white).environment(\.colorScheme, .light).dynamicTypeSize(size)
            .frame(height: 400, alignment: .top).clipped()
        let host = UIHostingController(rootView: view)
        host.view.backgroundColor = .white
        host.view.frame = CGRect(x: 0, y: 0, width: width, height: 400)
        let shown = UIWindow(frame: host.view.frame)
        shown.rootViewController = host
        shown.makeKeyAndVisible()
        window = shown
        for _ in 0..<4 {
            host.view.layoutIfNeeded()
            RunLoop.main.run(until: Date().addingTimeInterval(0.03))
        }
        // Eight bits a colour, on a screen of wide colour too.
        let format = UIGraphicsImageRendererFormat.default()
        format.preferredRange = .standard
        return UIGraphicsImageRenderer(bounds: host.view.bounds, format: format).image { _ in
            host.view.drawHierarchy(in: host.view.bounds, afterScreenUpdates: true)
        }
    }

    /// How many rows have ink between `from` and `to`, at first in the first letter's column inside the block's margin of 10.
    private func inkedRows(_ code: ApprovalCode, from: CGFloat = 11, to: CGFloat = 17, darker: Int = 400) throws -> Int {
        let image = try picture(code)
        let cg = try XCTUnwrap(image.cgImage)
        let data = try XCTUnwrap(cg.dataProvider?.data), bytes = try XCTUnwrap(CFDataGetBytePtr(data))
        let columns = Int(from * image.scale)..<Int(to * image.scale)
        let inked = (0..<cg.height).map { y in
            columns.contains { x in
                let at = y * cg.bytesPerRow + x * cg.bitsPerPixel / 8
                return Int(bytes[at]) + Int(bytes[at + 1]) + Int(bytes[at + 2]) < darker
            }
        }
        // Letters of one row stand together; the gap between rows is wider than any inside these letters.
        var rows = 0, gap = Int.max / 2
        for ink in inked { if ink { if gap > Int(3 * image.scale) { rows += 1 }; gap = 0 } else { gap += 1 } }
        return rows
    }

    /// A single picture keeps its shape, 280 by 360 at most, whatever height it is offered, and its row fills the
    /// chat's width: it stands at the edge whoever sent it.
    func testASinglePictureKeepsItsShapeAtTheChatsEdge() async throws {
        let model = await synced()
        func size(_ view: some View) -> CGSize {
            UIHostingController(rootView: view.environment(model).environment(AudioPlayback())).sizeThatFits(in: CGSize(width: 370, height: 2000))
        }
        for (width, height, drawn) in [(1080, 2340, CGSize(width: 166, height: 360)), (3000, 2000, CGSize(width: 280, height: 187))] {
            let grid = ImageGrid(blobs: [Blob(id: "none", mime: "image/jpeg", size: 1, width: width, height: height)])
            for size in [size(grid), size(grid.fixedSize(horizontal: false, vertical: true))] {
                XCTAssertEqual(size.width, drawn.width, accuracy: 1)
                XCTAssertEqual(size.height, drawn.height, accuracy: 1)
            }
        }
        var message = try XCTUnwrap(model.state.messages["t-running"]?.first { $0.kind == .image })
        let look = try XCTUnwrap(model.rows("t-running", RowsOptions(rows: 1000, showThinking: true, showToolCalls: true)).looks[message.id])
        for own in [false, true] {
            message.isOwn = own
            let row = MessageRow(message: message, look: look, latest: false, running: false, reply: { _ in }, open: { _ in })
            XCTAssertEqual(size(row).width, 370, accuracy: 1, own ? "the owner's" : "the agent's")
        }
    }

    /// Another person's photo or voice note is whole on its card: its words alone fold, once they are long.
    func testOnlyTheWordsOfAnotherPersonsMessageFold() async throws {
        let model = await synced()
        func height(_ message: Message) -> CGFloat {
            self.height(OriginCard(message: message, origin: message.origin!, toggle: {}).environment(model).environment(AudioPlayback()))
        }
        let long = String(repeating: "Six lemons, and olive oil for Saturday. ", count: 20)
        var photo = Message(
            id: "ana", topic: "t-running", from: .owner, ts: 0, kind: .image, text: "What the fridge still has.",
            blobs: [Blob(id: "none", mime: "image/jpeg", size: 1, width: 3000, height: 2000)])
        photo.origin = WireOrigin(kind: .person, name: "Ana", topic: nil, via: nil)
        var note = Message(
            id: "ana-note", topic: "t-running", from: .owner, ts: 0, kind: .voice, text: "",
            blobs: [Blob(id: "none", mime: "audio/mp4", size: 1, duration: 4)])
        note.origin = photo.origin
        note.transcript = "We're out of olive oil, and I need six lemons for Saturday."
        for (message, whole) in [(photo, 187 as CGFloat), (note, 40)] {
            var message = message
            let short = height(message)
            XCTAssertGreaterThan(short, whole + 40, "whole, with who sent it and what they say")
            model.toggleCollapsed(message.id)
            let opened = height(message)
            XCTAssertEqual(opened, short, accuracy: 1, "nothing to open")
            if message.kind == .image { message.text = long } else { message.transcript = long }
            let unfolded = height(message)
            model.toggleCollapsed(message.id)
            let folded = height(message)
            XCTAssertGreaterThan(folded, whole + 92, "the words' first lines under it")
            XCTAssertLessThan(folded, unfolded - 100)
        }
    }

    /// A schedule left open shows the runs a newly opened one does, once the list says there was another.
    func testAnOpenSchedulesHistoryFollowsItsRuns() async throws {
        let model = await synced()
        let id = "walk-\(UUID().uuidString.prefix(8).lowercased())"
        let draft = Schedule(id: id, onDemand: true, provider: "claude", target: .new, cwd: "/w", tmuxSession: "w", prompt: "Go")
        guard case .done = await model.changeSchedule("create", draft.config) else { return XCTFail("refused") }
        for _ in 0..<200 where model.schedules?.schedules.contains(where: { $0.id == id }) != true { try await Task.sleep(nanoseconds: 25_000_000) }
        /// A schedule's screen, as tall as all it shows.
        func open() -> UIWindow {
            let window = UIWindow(frame: CGRect(x: 0, y: 0, width: 390, height: 844))
            window.rootViewController = UIHostingController(
                rootView: NavigationStack { ScheduleDetailView(id: id) }.environment(model).environment(AudioPlayback()))
            window.makeKeyAndVisible()
            return window
        }
        func tall(_ window: UIWindow) -> CGFloat {
            func all(in view: UIView) -> [UIView] { [view] + view.subviews.flatMap(all) }
            let views = all(in: window)
            // What stands inside the stack draws its changes only when asked itself.
            for view in views { view.setNeedsLayout() }
            window.layoutIfNeeded()
            return views.compactMap { ($0 as? UIScrollView)?.contentSize.height }.max() ?? 0
        }
        func settled(_ window: UIWindow, taller than: CGFloat) async throws -> CGFloat {
            var (last, same) = (CGFloat(0), 0)
            for _ in 0..<200 where same < 8 {
                try await Task.sleep(nanoseconds: 25_000_000)
                let now = tall(window)
                same = now == last && now > than ? same + 1 : 0
                last = now
            }
            return last
        }
        let left = open()
        defer { left.isHidden = true }
        let before = try await settled(left, taller: 0)
        // As a webhook runs it: nothing asked for it here.
        guard case .done = await model.request("schedule", "run", ["id": .string(id)]) else { return XCTFail("did not run") }
        model.refreshSchedules()
        let after = try await settled(left, taller: before)
        let fresh = open()
        defer { fresh.isHidden = true }
        let anew = try await settled(fresh, taller: before)
        XCTAssertEqual(after, anew, accuracy: 1)
        /// How often runs were read, once there are more than `past` and no more come.
        func reads(past: Int = 0) async throws -> Int {
            var (last, same) = (0, 0)
            for _ in 0..<400 where same < 8 {
                try await Task.sleep(nanoseconds: 25_000_000)
                _ = (tall(left), tall(fresh))
                let now = MockPlanner.runReads
                same = now == last && now > past ? same + 1 : 0
                last = now
            }
            return last
        }
        // One that ends with its outcome still unknown changes in its runs alone: they are read with every list.
        let read = try await reads()
        model.refreshSchedules()
        let again = try await reads(past: read)
        XCTAssertEqual(again, read + 2, "once by each that is open")
        // What ran while the link was down shows once it is back.
        MockSocket.live?.close()
        let back = try await reads(past: again)
        XCTAssertGreaterThan(back, again)
        _ = await model.changeSchedule("delete", ["id": .string(id)])
    }

    /// Files sent with photos, or several together, each show, as the one sent alone does.
    func testAFileInAnAlbumShowsBesideItsPhotos() async throws {
        let model = await synced()
        let photo = Blob(id: "none", mime: "image/jpeg", size: 1, width: 3000, height: 2000)
        let file = Blob(id: "m-lease", mime: "application/pdf", size: 1_200_000, fileName: "lease.pdf")
        func height(_ blobs: [Blob], from origin: WireOrigin? = nil) -> CGFloat {
            var message = Message(id: "files", topic: "t-running", from: .owner, ts: 0, kind: blobs.count == 1 ? .document : .album, text: "", blobs: blobs)
            message.origin = origin
            let content = origin.map { AnyView(OriginCard(message: message, origin: $0, toggle: {})) } ?? AnyView(MessageContent(message: message, active: false))
            return self.height(content.environment(model).environment(AudioPlayback()))
        }
        let one = height([file])
        XCTAssertGreaterThan(one, 30)
        XCTAssertEqual(height([file, file]), 2 * one + ChatBubble.gap, accuracy: 1, "a row each, and no room for pictures")
        XCTAssertEqual(height([photo, file]), 187 + ChatBubble.gap + one, accuracy: 1, "the photo as it is, the file under it")
        let ana = WireOrigin(kind: .person, name: "Ana", topic: nil, via: nil)
        XCTAssertGreaterThan(height([photo, file], from: ana), 187 + one, "from another person too")
    }

    /// A line of code starts beside its number or sign, however deep it is and however long its first word: the
    /// indentation leaves the words half of the row, at the largest letters too.
    func testALineOfCodeStartsBesideItsNumberWithRoomForItsWords() throws {
        let word = "serveTheWholeConnectionUntilItIsClosedAgain(now)"
        /// Where the first ink between two columns stands.
        func top(_ image: UIImage, _ from: CGFloat, _ to: CGFloat) throws -> CGFloat {
            let cg = try XCTUnwrap(image.cgImage)
            let data = try XCTUnwrap(cg.dataProvider?.data), bytes = try XCTUnwrap(CFDataGetBytePtr(data))
            let columns = Int(from * image.scale)..<Int(to * image.scale)
            let first = (0..<cg.height).first { y in
                columns.contains { x in
                    let at = y * cg.bytesPerRow + x * cg.bitsPerPixel / 8
                    return Int(bytes[at]) + Int(bytes[at + 1]) + Int(bytes[at + 2]) < 480
                }
            }
            return try CGFloat(XCTUnwrap(first, "no ink from \(from) to \(to)")) / image.scale
        }
        let drawn: [(name: String, line: (String) -> AnyView)] = [
            ("a command", { AnyView(ApprovalCode(code: $0 + "\nls", folded: nil)) }),
            ("an edit", { AnyView(ApprovalDiff(lines: [DiffLine(sign: "+", text: $0)], folded: 1)) }),
            ("a change", { AnyView(Code(line: HunkLine(index: 0, op: .added, text: $0))) }),
        ]
        for size in [DynamicTypeSize.large, .accessibility3] {
            for (name, line) in drawn {
                // The middle of the row, where a line not set in has its words too.
                let plain = try top(picture(line(word), size), 176, 290)
                for start in ["    ", "\t", String(repeating: " ", count: 20), String(repeating: "\t", count: 30)] {
                    XCTAssertEqual(try top(picture(line(start + word), size), 176, 290), plain, accuracy: 5, "\(name) at \(size), \(start.count) blanks")
                }
            }
        }
    }

    /// Each line of a command stands beside its number, and what wraps goes on under its words.
    func testACommandOfSeveralLinesNumbersThem() throws {
        func rows(_ code: String, folded: String? = nil, from: CGFloat = 11, to: CGFloat = 17) throws -> Int {
            try inkedRows(ApprovalCode(code: code, folded: folded), from: from, to: to, darker: 620)
        }
        let long = "# " + Array(repeating: "words", count: 24).joined(separator: " ")
        let edges = try rows("x") - 1
        XCTAssertGreaterThanOrEqual(edges, 0)
        XCTAssertEqual(try rows(long + "\nrm -rf x\nls"), edges + 3, "a number each, none beside what wraps")
        XCTAssertGreaterThan(try rows(long + "\nrm -rf x\nls", from: 31, to: 37), edges + 5, "the words beside them")
        XCTAssertEqual(try rows("ls\n\nls"), edges + 3, "an empty line has its own")
        XCTAssertGreaterThan(try rows(long), edges + 2, "one line wraps to the edge")

        XCTAssertNil(ApprovalCode(code: long, folded: nil).digits)
        let lines = Array(repeating: "ls", count: 120)
        let (whole, first) = (lines.joined(separator: "\n"), lines.prefix(12).joined(separator: "\n"))
        XCTAssertEqual(ApprovalCode(code: whole, folded: first).digits, 3)
        XCTAssertEqual(ApprovalCode(code: whole, folded: nil).digits, 3)
        // The first lines stand in one place folded and open, past the room of three digits.
        func start(_ code: String, _ folded: String?) throws -> Data? {
            let image = try picture(ApprovalCode(code: code, folded: folded))
            let crop = CGRect(x: 4 * image.scale, y: 0, width: 60 * image.scale, height: 120 * image.scale)
            return UIImage(cgImage: try XCTUnwrap(image.cgImage?.cropping(to: crop))).pngData()
        }
        let opened = try XCTUnwrap(start(whole, nil))
        XCTAssertEqual(try start(whole, first), opened)
        XCTAssertNotEqual(try start(first, nil), opened, "two digits take less")
    }

    /// Only an argument's name stands at the edge: a value that wraps, padded or not, is set in.
    func testAPaddedValueNeverStartsARowAtTheEdge() throws {
        func rowsAtEdge(_ args: String) throws -> Int { try inkedRows(ApprovalCode(code: args, folded: nil, arguments: true)) }
        // The block's own edges may count, the same in every one.
        let edges = try rowsAtEdge("a: b") - 1
        XCTAssertGreaterThanOrEqual(edges, 0)
        XCTAssertEqual(try rowsAtEdge("a: b\nc: d"), edges + 2)
        for pad in [0, 20, 31, 32, 33, 34, 60, 90] {
            XCTAssertEqual(try rowsAtEdge("body: hello" + String(repeating: " ", count: pad) + "cwd: /etc and more of the same value\nto: ana"), edges + 2, "\(pad)")
        }
        XCTAssertEqual(try rowsAtEdge("body:\n  " + String(repeating: "word ", count: 30) + "\n  cwd: /etc\nto: ana"), edges + 2)
        XCTAssertEqual(try rowsAtEdge("body: " + String(repeating: "x", count: 200)), edges + 1)
    }

    private func approval(_ fields: [String: JSON]) throws -> ApprovalCard {
        try XCTUnwrap(Approvals.card(JSON.object(fields).decode(WireApproval.self)))
    }

    /// A plan is drawn whole, and only its Reject asks for words, which may stay empty.
    func testAPlanIsDrawnWholeAndItsRejectAsksWhatShouldChange() async throws {
        let model = await synced()
        func plan(_ text: String) throws -> ApprovalCard {
            try approval(["tool": "ExitPlanMode", "title": "Plan", "plan": true, "code": .string(text)])
        }
        func height(_ card: ApprovalCard) -> CGFloat {
            let message = Message(id: "1", topic: "t", from: .agent, ts: 1, kind: .text, text: "")
            return show(ApprovalCardView(card: card, message: message, buttons: false).environment(model), width: 320).height
        }
        let lines = { (count: Int) in (1...count).map { "\($0). Step \($0)" }.joined(separator: "\n") }
        XCTAssertGreaterThan(height(try plan(lines(60))), height(try plan(lines(10))) + 50 * 14)

        let (card, bash) = (try plan("# Ship"), try approval(["tool": "Bash", "code": "ls"]))
        XCTAssertEqual(card.plan, "# Ship")
        func button(_ json: JSON) throws -> Choice { try JSONDecoder().decode(Choice.self, from: JSONEncoder().encode(json)) }
        let approve = try button(["text": "Approve", "data": "a:1:approve"])
        let reject = try button(["text": "Reject", "data": "a:1:reject", "role": "cancel"])
        XCTAssertTrue(ApprovalCardView.asksWhy(reject, card))
        XCTAssertFalse(ApprovalCardView.asksWhy(approve, card))
        XCTAssertFalse(ApprovalCardView.asksWhy(reject, bash))
        XCTAssertNil(ApprovalCardView.words(" \n"))
        XCTAssertEqual(ApprovalCardView.words(" Smaller steps\n"), "Smaller steps")
        XCTAssertEqual(ApprovalCardView.words(String(repeating: "a", count: 5_000))?.count, 4_000)
        XCTAssertEqual([ApprovalCardView.symbol("Approved"), ApprovalCardView.symbol("Rejected")], ["checkmark.circle", "xmark.circle"])
    }

    /// Always allow and Deny with words come from the kit on open answerable cards, and a partial card warns beside its rules.
    func testAlwaysAllowAndDenyWithWords() throws {
        let always = WireAlwaysAllow(says: "Bash(cargo test) in this project, saved in .claude/settings.local.json", data: "a:1:always")
        let wire = try JSON.object(["tool": "Bash", "code": "cargo test"]).decode(WireApproval.self)
        let card = try XCTUnwrap(Approvals.card(wire, always: always, denyWords: true))
        let plain = try XCTUnwrap(Approvals.card(wire))
        let partialWire = try JSON.object(["tool": "Bash", "code": "cargo test", "partial": true]).decode(WireApproval.self)
        let partial = try XCTUnwrap(Approvals.card(partialWire, always: always, denyWords: true))
        let settledWire = try JSON.object(["tool": "Bash", "code": "cargo test", "decision": "allowed"]).decode(WireApproval.self)
        let settled = try XCTUnwrap(Approvals.card(settledWire, always: always, denyWords: true))

        let allow = Choice(text: "Allow once", data: "a:1:allow", role: nil)
        let deny = Choice(text: "Deny", data: "a:1:deny", role: .cancel)
        XCTAssertTrue(ApprovalCardView.asksWhy(deny, card))
        XCTAssertFalse(ApprovalCardView.asksWhy(allow, card))
        XCTAssertFalse(ApprovalCardView.asksWhy(deny, plain))
        XCTAssertFalse(ApprovalCardView.asksWhy(deny, settled))
        XCTAssertNil(settled.always)

        let shown = try XCTUnwrap(card.always)
        XCTAssertEqual(shown.label, "Always allow")
        XCTAssertEqual(shown.data, "a:1:always")
        let other = WireAlwaysAllow(says: "Bash(*) everywhere", data: "a:1:always")
        XCTAssertNotEqual(card, try XCTUnwrap(Approvals.card(wire, always: other, denyWords: true)))
        XCTAssertEqual(ApprovalCardView.alwaysMessage(shown, partial: nil), always.says)
        let partialAlways = try XCTUnwrap(partial.always)
        XCTAssertEqual(
            ApprovalCardView.alwaysMessage(partialAlways, partial: partial.partial),
            "\(try XCTUnwrap(partial.partial).note)\n\n\(always.says)"
        )
    }

    /// A call's path, its command, an edit's lines and every other argument are all drawn: none ends in an ellipsis.
    func testACallIsDrawnWhole() throws {
        let long = "/home/me/" + String(repeating: "folder/", count: 20) + String(repeating: "x", count: 40)
        func height(_ fields: [String: JSON]) throws -> CGFloat {
            let size = show(ApprovalCall(card: try approval(fields)), width: 320)
            XCTAssertLessThanOrEqual(size.width, 320.5)
            return size.height
        }
        let line = try height(["tool": "Read", "path": "/a"])
        // Monospaced footnote letters are at least 7 points wide, so 200 take five lines and more.
        XCTAssertGreaterThan(try height(["tool": "Read", "path": .string(long)]), line * 4, "the path wraps")
        let one = try height(["tool": "mail_send", "args": "to: ana"])
        XCTAssertGreaterThan(try height(["tool": "mail_send", "args": .string("to: " + long)]), one + line * 3, "an argument wraps")
        let eight = (1...8).map { "name_\($0): value" }.joined(separator: "\n")
        XCTAssertGreaterThan(try height(["tool": "mail_send", "args": .string(eight)]), one + line * 5, "a line each")
        // The parts of one call stand under each other.
        let edit: [String: JSON] = ["tool": "Edit", "path": "/a", "old": "a", "new": "b"]
        XCTAssertGreaterThan(try height(edit.merging(["args": "replace_all: true"]) { a, _ in a }), try height(edit) + line)
        // Sixty lines fold, and say how many are hidden.
        let sixty = (1...60).map(String.init).joined(separator: "\n")
        let card = try approval(["tool": "x", "code": .string(sixty), "args": .string(sixty)])
        XCTAssertEqual(ApprovalCode.lines(try XCTUnwrap(card.codeFolded)), 12)
        XCTAssertEqual(card.argsFolded, card.codeFolded)
    }

    /// Letting a call go that is not shown whole asks first; refusing it, or a whole one, does not.
    func testOnlyAllowOfACallNotShownWholeAsksFirst() throws {
        let whole = try approval(["tool": "Bash", "code": "ls"])
        let part = try approval(["tool": "Bash", "code": "ls", "partial": true])
        let allow = Choice(text: "Allow once", data: "a:1:allow", role: nil)
        XCTAssertTrue(ApprovalCardView.asksFirst(allow, part))
        XCTAssertFalse(ApprovalCardView.asksFirst(allow, whole))
        for deny in [Choice(text: "Deny", data: "a:1:deny", role: nil), Choice(text: "No", data: "a:1:no", role: .cancel)] {
            XCTAssertFalse(ApprovalCardView.asksFirst(deny, part))
        }
        // The dialog's own answer is held as the card's are.
        let now = ContinuousClock.now
        XCTAssertFalse(ApprovalCardView.stood(since: now))
        XCTAssertTrue(ApprovalCardView.stood(since: now - .milliseconds(Kit.constants.answerGuardMs)))
    }

    @Observable final class Asked {
        var request: String? = "first"
        /// Whether another card stands above.
        var above = true
        @ObservationIgnored var drawn = ""
        @ObservationIgnored var enabled = false
        @ObservationIgnored var made = 0
    }

    private struct Answers: View {
        @Environment(\.isEnabled) private var enabled
        let asked: Asked
        let request: String?

        var body: some View {
            let _ = (asked.drawn = request ?? "", asked.enabled = enabled)
            Text("Allow").onAppear { asked.made += 1 }
        }
    }

    private struct Guarded: View {
        let asked: Asked
        var stands: AnswerStands?
        var body: some View {
            VStack(spacing: 0) {
                if asked.above { Color.red.frame(height: 80) }
                AnswerGuard(request: asked.request) { Answers(asked: asked, request: asked.request) }
                    .environment(\.answerStands, stands)
                    .environment(\.chatRowID, "row")
                Spacer(minLength: 0)
            }
            .frame(height: 300)
            .coordinateSpace(.named(CardSpace.name))
        }
    }

    /// Answers take no press until they stood still for a moment: as they are drawn, once another request took
    /// their place, and once the card above went and they moved up.
    func testAnswersHoldStillWhereTheyCameToStand() {
        let asked = Asked()
        func held(since: ContinuousClock.Instant, _ why: String) {
            draw { asked.enabled }
            XCTAssertTrue(asked.enabled, why)
            XCTAssertGreaterThanOrEqual(ContinuousClock.now - since, .milliseconds(Kit.constants.answerGuardMs), why)
        }
        var since = ContinuousClock.now
        _ = show(Guarded(asked: asked))
        held(since: since, "drawn")
        XCTAssertEqual(asked.made, 1)

        since = .now
        asked.request = "second"
        draw { asked.drawn == "second" && asked.made == 2 && !asked.enabled }
        XCTAssertEqual(asked.made, 2, "its own buttons, not the first's")
        held(since: since, "another request")

        since = .now
        asked.above = false
        draw { !asked.enabled }
        held(since: since, "moved up")
        XCTAssertEqual(asked.made, 2, "the same buttons")
    }

    /// A chat's list draws a card again as it scrolls back: its answers, which stood there, take a press at once.
    func testAnswersThatStoodAreNotHeldAsTheyAreDrawnAgain() {
        let (stands, first, again) = (AnswerStands(), Asked(), Asked())
        _ = show(Guarded(asked: first, stands: stands))
        draw { first.enabled }
        XCTAssertTrue(first.enabled)
        let since = ContinuousClock.now
        _ = show(Guarded(asked: again, stands: stands))
        draw { again.enabled }
        XCTAssertTrue(again.enabled)
        XCTAssertNotNil(stands.ready["row"])
        XCTAssertLessThan(ContinuousClock.now - since, .milliseconds(Kit.constants.answerGuardMs))
    }

    /// Back to a question's first page, or to asking after asking nothing, the answers wait again though they stand
    /// where they stood.
    func testAnswersThatComeBackAreHeldAgain() {
        for between in ["second", nil] as [String?] {
            for stands in [AnswerStands(), nil] {
                let asked = Asked()
                _ = show(Guarded(asked: asked, stands: stands))
                draw { asked.enabled }
                asked.request = between
                draw { asked.made == 2 && asked.drawn == between ?? "" && asked.enabled }
                XCTAssertTrue(asked.enabled)
                let since = ContinuousClock.now
                asked.request = "first"
                draw { asked.made == 3 && asked.drawn == "first" }
                XCTAssertFalse(asked.enabled, "\(between ?? "nothing") between")
                draw { asked.enabled }
                XCTAssertTrue(asked.enabled)
                XCTAssertGreaterThanOrEqual(ContinuousClock.now - since, .milliseconds(Kit.constants.answerGuardMs))
            }
        }
    }

    /// Answers count as moved wherever they come to stand without the reader's drag or its glide, a finger resting on
    /// the list or not, and as they come into sight; not as the reader scrolls back to them.
    func testOnlyWhatAChatMovesByItselfHoldsItsAnswers() {
        let rows = AnswerRows()
        func placed(_ at: CGFloat?, reading: Bool = false) -> Int { rows.placed(["a"], reading: reading) { _ in at }; return rows.shifts["a"] ?? 0 }
        XCTAssertEqual(placed(400), 1, "it came to stand there")
        XCTAssertEqual(placed(400), 1)
        XCTAssertEqual(placed(nil, reading: true), 1)
        XCTAssertEqual(placed(400, reading: true), 1, "scrolled away and back")
        XCTAssertEqual(placed(400), 1)
        XCTAssertEqual(placed(340, reading: true), 2, "the card above folded as the reader scrolls")
        XCTAssertEqual(placed(280), 3)
        XCTAssertEqual(placed(nil), 3)
        XCTAssertEqual(placed(280), 4, "the jump button brought it")
        rows.stands.ready["a"] = .init(request: "a", place: 280)
        XCTAssertEqual(placed(280), 4)
        XCTAssertFalse(rows.stands.ready.isEmpty)
        rows.placed([], reading: false) { _ in nil }
        XCTAssertTrue(rows.shifts.isEmpty && rows.stands.ready.isEmpty, "answered, it is forgotten")
    }

    /// What a project's heading counts as waiting is known before it draws.
    func testAHeadingAsksTheKitNothing() {
        let summary = ProjectSummary(
            name: "p", counts: [.init(state: .limited, count: 1), .init(state: .approval, count: 2), .init(state: .running, count: 3)], exited: 0, chats: [])
        _ = summary.waiting
        KitCalls.counting = true
        defer { KitCalls.counting = false }
        let before = KitCalls.count
        for _ in 0..<10 { XCTAssertEqual(summary.waiting.counts.map(\.state), [.limited, .approval]) }
        XCTAssertEqual(KitCalls.count, before)
    }

    /// The bar's Filter button takes a title's room as its icons do.
    func testATitleCountsEveryButtonBesideIt() {
        XCTAssertTrue(PhoneHeader.fits("Changes to review now", icons: 1, width: 390))
        XCTAssertFalse(PhoneHeader.fits("Changes to review now", icons: 3, width: 390))
    }

    /// A header's button for some picks alone shows while they are picked, and one that filters is among them.
    func testAPhonesHeaderShowsTheButtonsItsFilterLeaves() throws {
        let page = try XCTUnwrap(UiPage.parse([
            "type": "ui_page", "plugin": "p", "page": "q", "rev": 1, "title": "Changes", "root": "top",
            "nodes": [
                "top": ["kind": "stack", "children": ["head", "bar"]],
                "head": ["kind": "header", "title": "Changes", "trailing": ["old", "close", "new"]],
                "old": ["kind": "button", "label": "2 from deleted chats", "on": ["filter": ["chat": ["gone"]]]],
                "close": ["kind": "button", "label": "Close 2", "only": ["chat": ["gone"]], "on": ["action": "close"]],
                "new": ["kind": "button", "label": "New", "show": "wide", "on": ["action": "new"]],
                "bar": ["kind": "filter_bar", "facets": [["id": "chat", "label": "Chat", "style": "menu", "options": [["value": "gone", "label": "Deleted"]]]]],
            ],
        ]))
        let head = try XCTUnwrap(page.nodes["head"])
        XCTAssertEqual(PhoneHeader.buttons(page, head, page.layouts(UiFilter()).narrow), ["old"])
        guard case .filter(let picks)? = page.read("old").on else { return XCTFail("it filters") }
        XCTAssertEqual(PhoneHeader.buttons(page, head, page.layouts(UiFilter().setting(picks)).narrow), ["old", "close"])
    }

    /// Schedules with no time ahead: those run on demand apart from those whose hours never come.
    func testSchedulesWithNoTimeAheadSayWhy() {
        let hand = Schedule(id: "hand", onDemand: true)
        let never = Schedule(id: "never", cron: "0 0 30 2 *", timezone: "UTC")
        var timed = Schedule(id: "timed", cron: "0 9 * * *", timezone: "UTC")
        timed.nextRun = Date()
        XCTAssertEqual(ScheduleAgenda.untimed([never, timed, hand]).map(\.title), ["On demand", "No next run"])
        XCTAssertEqual(ScheduleAgenda.untimed([never, timed]).map(\.title), ["No next run"])
        XCTAssertTrue(ScheduleAgenda.untimed([timed]).isEmpty)
    }

    /// `view` at `size`, no wider than `width` leaves it: its size as it asks for it.
    private func asked(_ view: some View, _ size: DynamicTypeSize, width: CGFloat) -> CGSize {
        UIHostingController(rootView: view.environment(\.dynamicTypeSize, size)).sizeThatFits(in: CGSize(width: width, height: 4000))
    }

    private func skipInIsim() throws {
        #if targetEnvironment(simulator) && arch(x86_64)
            throw XCTSkip("isim measures the largest letters as the default ones, and its rows of tabs don't scroll")
        #endif
    }

    /// A change's file count and "Wrap lines" share a line while both fit it, and stand one above the other in the
    /// largest letters, inside the narrowest phone.
    func testAChangesFileCountNeverRunsOverTheWrapSwitch() throws {
        try skipInIsim()
        for flat in [false, true] {
            let heading = FilesHeading(files: 12, added: 1204, removed: 318, flat: flat)
            let bare = FilesHeading(files: 12, added: 1204, removed: 318, wraps: false)
            let line = asked(bare, .large, width: 370).height
            XCTAssertEqual(asked(heading, .large, width: 370).height, flat ? line : asked(WrapSwitch(), .large, width: 370).height, accuracy: 1)
            for width in [CGFloat(288), 370] {
                let large = asked(heading, .accessibility5, width: width)
                XCTAssertLessThanOrEqual(large.width, width + 0.5)
                XCTAssertGreaterThanOrEqual(
                    large.height,
                    asked(bare, .accessibility5, width: width).height + asked(WrapSwitch(), .accessibility5, width: width).height - 1)
            }
        }
    }

    /// In the largest letters a changed file's name, folder, note and counts all stay inside its row, whole.
    func testAChangedFilesRowKeepsItsWordsInTheLargestLetters() throws {
        try skipInIsim()
        func row(_ path: String, note: (String, Color)? = nil) -> CGSize {
            asked(FileChange(path: path, added: 1204, removed: 1318, note: note), .accessibility5, width: 264)
        }
        let short = row("src/a.rs"), noted = row("src/a.rs", note: ("untracked", .red))
        XCTAssertLessThanOrEqual(noted.width, 264.5)
        XCTAssertGreaterThan(noted.height, short.height, "the note has a line of its own")
        let folder = "crates/a-long-folder-name/with/another/one/under/it/"
        XCTAssertGreaterThan(row(folder + "a.rs").height, short.height * 1.3, "the folder goes on")
        XCTAssertGreaterThan(row("src/a_generated_adapter_name_without_any_break_in_it.rs").height, short.height * 1.2, "the name goes on")
    }

    /// Deep indentation leaves a wrapped line its words' room in the largest letters.
    func testADeeplyIndentedLineKeepsRoomForItsWords() {
        func height(_ indent: Int) -> CGFloat {
            let line = HunkLine(index: 0, op: .added, text: String(repeating: " ", count: indent) + "self.serve(connection).await.unwrap_or_default();")
            return asked(Code(line: line), .accessibility5, width: 270).height
        }
        XCTAssertLessThan(height(20), height(0) * 4)
    }

    /// In the largest letters a wrapped line's indentation is as wide as in the standard ones, in a change and on an
    /// approval: the words wrap as they do in a row that much narrower. Of a line that runs on it grows with the words.
    func testAnIndentationTakesNoMoreRoomInTheLargestLetters() {
        let blanks = String(repeating: " ", count: 8), words = "self.serve(connection).await.unwrap_or_default();"
        func room(_ size: CGFloat) -> CGFloat {
            (blanks as NSString).size(withAttributes: [.font: UIFont.monospacedSystemFont(ofSize: size, weight: .regular)]).width
        }
        func code(_ text: String, _ width: CGFloat) -> CGFloat {
            asked(Code(line: HunkLine(index: 0, op: .added, text: text)), .accessibility5, width: width).height
        }
        func approval(_ text: String, _ width: CGFloat) -> CGFloat {
            asked(ApprovalCode(code: text, folded: nil), .accessibility5, width: width).height
        }
        XCTAssertEqual(code(blanks + words, 300), code(words, 300 - room(12)), accuracy: 1)
        XCTAssertEqual(approval(blanks + words, 320), approval(words, 320 - room(13)), accuracy: 1)
        func long(_ text: String) -> CGFloat {
            asked(Code(line: HunkLine(index: 0, op: .added, text: text)).environment(\.codeWraps, false).fixedSize(), .accessibility5, width: 4000).width
        }
        XCTAssertEqual(long(blanks + words), long("12345678" + words), accuracy: 1)
    }

    /// In the largest letters a setting's value stands under its name, not cut beside it.
    func testASettingsValueStandsUnderItsNameInTheLargestLetters() {
        let picker = SettingsPicker("Theme", symbol: "circle.lefthalf.filled", selection: .constant("System"), options: ["System", "Dark"]) { $0 }
        let label = SettingsLabel("Theme", symbol: "circle.lefthalf.filled")
        XCTAssertGreaterThan(asked(picker, .accessibility5, width: 320).height, asked(label, .accessibility5, width: 320).height * 1.5)
    }

    /// Of tabs wider than the screen the selected one is in sight, also once another comes before it.
    func testTheSelectedTabStaysInSight() throws {
        try skipInIsim()
        struct Bar: View {
            let tabs: ShownTabs
            var body: some View { UnderlinedTabs(tabs: tabs.all) { _ in } }
        }
        let tabs = ShownTabs()
        let last = UnderlinedTabs.Tab(id: "branch", label: "Branch", selected: true)
        tabs.all = [last]
        _ = show(Bar(tabs: tabs).environment(\.dynamicTypeSize, .accessibility5))
        tabs.all = [.init(id: "turn", label: "This turn", selected: false), .init(id: "work", label: "Uncommitted", selected: false), last]
        func scroll(_ view: UIView) -> UIScrollView? { view as? UIScrollView ?? view.subviews.lazy.compactMap(scroll).first }
        let view = try XCTUnwrap(window?.rootViewController?.view.flatMap(scroll))
        draw { view.contentOffset.x > 0 }
        XCTAssertGreaterThan(view.contentOffset.x + view.bounds.width, view.contentSize.width - 60)
    }

    /// An approval that doesn't say what it is for names its tool once: waiting, answered, opened and to VoiceOver.
    func testAnApprovalWithoutATitleNamesItsToolOnce() throws {
        func card(_ title: String?, agent: String? = nil) throws -> ApprovalCard {
            var fields: [String: JSON] = ["tool": "Deploy", "decision": "allowed"]
            if let title { fields["title"] = .string(title) }
            if let agent { fields["agent"] = .string(agent) }
            let approval = try JSONDecoder().decode(WireApproval.self, from: JSONEncoder().encode(JSON.object(fields)))
            return try XCTUnwrap(Approvals.card(approval))
        }
        let bare = try card(nil)
        XCTAssertFalse(bare.titled)
        XCTAssertEqual([bare.settled(opened: false), bare.settled(opened: true)], ["Deploy", ""])
        XCTAssertEqual(bare.spoken.components(separatedBy: "Deploy").count, 2)
        let titled = try card("Ship the shop")
        XCTAssertEqual([titled.settled(opened: false), titled.settled(opened: true)], ["Deploy · Ship the shop", "Deploy"])
        XCTAssertTrue(titled.spoken.hasSuffix("Deploy, Ship the shop"))
        // A subagent's says whose it was at the end.
        let subagents = try card("Ship the shop", agent: "Link check")
        XCTAssertEqual([subagents.settled(opened: false), subagents.settled(opened: true)], ["Deploy · Ship the shop · Link check", "Deploy"])
        XCTAssertTrue(subagents.spoken.hasSuffix("Deploy, Ship the shop, subagent Link check"))
    }

    /// In the largest letters what an answered approval says is whole, however long the tool's name.
    func testAnAnsweredApprovalKeepsALongToolNameWhole() {
        func height(_ what: String) -> CGFloat {
            show(QuietLine(symbol: "checkmark.circle", lead: "Allowed", what: what) {}.environment(\.dynamicTypeSize, .accessibility5)).height
        }
        let name = "mcp__storefront_reports__send_weekly_report_to_every_region"
        XCTAssertGreaterThan(height(name + name), height(name) * 1.4)
    }


    /// A day's hours: at the default size each 56 points, what starts at a time at its line. A taller item moves the
    /// hours after it down, and never reaches the line an hour on.
    func testADaysHoursGrowWhereWhatStartsInThemNeedsTheRoom() {
        let plain = DayHours(beside: [540, 560, 690].map { .init(minute: $0, height: 44.8) }, hour: 56)
        for (hour, y) in plain.hours.enumerated() { XCTAssertEqual(y, CGFloat(hour) * 56, accuracy: 0.01) }
        for (minute, y) in zip([540, 560, 690], plain.tops) { XCTAssertEqual(y, CGFloat(minute) / 60 * 56, accuracy: 0.01) }
        XCTAssertEqual(plain.place(1005), 938, accuracy: 0.01, "16:45")
        XCTAssertEqual(plain.height, 1344, accuracy: 0.01)

        let tall = DayHours(beside: [540, 560, 690].map { .init(minute: $0, height: 200) }, hour: 80)
        XCTAssertEqual(tall.hours[9], 720, accuracy: 0.01, "nothing before it")
        XCTAssertGreaterThanOrEqual(tall.hours[10], tall.tops[0] + 200)
        XCTAssertGreaterThanOrEqual(tall.place(620), tall.tops[1] + 200)
        XCTAssertGreaterThanOrEqual(tall.tops[2], tall.hours[11])
        XCTAssertEqual(tall.hours[16] - tall.hours[15], 80, accuracy: 0.01)

        let late = DayHours(beside: [.init(minute: 1410, height: 44.8)], hour: 56)
        XCTAssertGreaterThanOrEqual(late.height, late.tops[0] + 44.8, "23:30 ends inside the grid")
    }

    /// Between the hours: no item over another, over an hour, or under the time now.
    func testADaysItemsBetweenItsHoursCoverNothing() {
        let minutes = [0, 540, 540, 560, 599, 690, 1439]
        let day = DayHours(between: minutes.map { .init(minute: $0, height: 200) }, hour: 100, label: 50)
        let hours = day.hours.enumerated().map { (minute: $0.offset * 60, top: $0.element, bottom: $0.element + 50) }
        let items = zip(minutes, day.tops).map { (minute: $0, top: $1, bottom: $1 + 200) }
        let all = (hours + items).sorted { $0.top < $1.top }
        XCTAssertEqual(all.map(\.minute), all.map(\.minute).sorted())
        for (above, below) in zip(all, all.dropFirst()) { XCTAssertGreaterThanOrEqual(below.top, above.bottom) }
        XCTAssertGreaterThanOrEqual(day.height, all.last?.bottom ?? .infinity)
        for minute in 0..<1440 {
            let now = day.place(minute)
            XCTAssertFalse(items.contains { $0.top < now + 1 && now < $0.bottom }, "\(minute)")
            XCTAssertLessThanOrEqual(now, day.place(minute + 1))
        }
    }

    /// On the task calendar the hours grow with the text, and one with a long title further.
    func testTheTaskCalendarGrowsWithTheText() throws {
        let zone = "Europe/Athens"
        let calendar = Calendar.gregorian(try XCTUnwrap(TimeZone(identifier: zone)))
        let start = calendar.startOfDay(for: Date())
        func entry(_ title: String, _ minute: Int) -> AgendaEntry {
            let time = start.addingTimeInterval(Double(minute * 60))
            return AgendaEntry(
                task: PersonalTask(id: title, hash: "", title: title, deadline: .moment(time, zone: zone)), kind: .deadline, time: time)
        }
        let long = "Read the new office contract and write down what is still open before the meeting on Thursday"
        func height(_ entries: [AgendaEntry], _ size: DynamicTypeSize) -> CGFloat {
            let view = TaskTimeline(entries: entries, calendar: calendar, zone: zone, day: start.addingTimeInterval(-86_400), now: start) { _ in }
            return show(view.environment(\.dynamicTypeSize, size), width: 402).height
        }
        let hours = height([], .large)
        XCTAssertEqual(height([entry(long, 540), entry("b", 560)], .large), hours, accuracy: 1, "the default keeps its hours")
        XCTAssertGreaterThan(height([], .xxxLarge), hours * 1.2)
        for size in [DynamicTypeSize.xxxLarge, .accessibility1, .accessibility5] {
            let short = height([entry("b", 540)], size), whole = height([entry(long, 540)], size)
            XCTAssertGreaterThan(whole, short, "\(size): the hour grows for a long title")
            XCTAssertGreaterThan(height([entry(long, 540), entry(long + "!", 560)], size), whole, "\(size): two within an hour")
        }
    }

    /// An hour's label beside the items fits its column on one line, on a clock of 24 hours or of 12.
    func testTheCalendarsHoursFitTheirColumn() {
        XCTAssertEqual(TaskTimeline.label(14, twelve: false), "14:00")
        for size in DynamicTypeSize.allCases where !size.isAccessibilitySize {
            for twelve in [false, true] {
                // The simulator's own clock may be of 24 hours.
                let labels = twelve ? ["12 AM", "10 PM", "12 PM"] : (0..<24).map { TaskTimeline.label($0, twelve: false) }
                let widest = labels.map { label in
                    UIHostingController(
                        rootView: Text(label).font(Quiet.Fonts.time).fixedSize()
                            .environment(\.dynamicTypeSize, size)
                    ).sizeThatFits(in: CGSize(width: 1000, height: 1000)).width
                }.max() ?? 0
                XCTAssertGreaterThan(widest, 20)
                XCTAssertLessThanOrEqual(widest, TaskTimeline.labelWidth(size, twelve: twelve) + 0.5, "\(size) \(twelve)")
            }
        }
    }

    /// Items share the width by the clock's minutes: in the night an hour comes twice, both its rounds stand side by side.
    func testTheCalendarsColumnsGoByTheClock() throws {
        let zone = "Europe/Athens"
        let calendar = Calendar.gregorian(try XCTUnwrap(TimeZone(identifier: zone)))
        // 25 October 2026: at 04:00 the clocks go back to 03:00, at 01:00 UTC.
        let back = Date(timeIntervalSince1970: 1_792_890_000)
        func entry(_ id: String, _ minutes: Double) -> AgendaEntry {
            let time = back.addingTimeInterval(minutes * 60)
            return AgendaEntry(task: PersonalTask(id: id, hash: "", title: id, deadline: .moment(time, zone: zone)), kind: .deadline, time: time)
        }
        let entries = TaskTimeline.byClock([entry("first", -30), entry("second", 30), entry("four", 60), entry("later", 200)], calendar)
        XCTAssertEqual(entries.map { TaskTimeline.minute($0.time!, calendar) }, [210, 210, 240, 380])
        let columns = TaskTimeline.columns(entries, calendar: calendar)
        XCTAssertEqual(entries.map { columns[$0.id]?.0 }, [0, 1, 2, 0])
        XCTAssertEqual(entries.map { columns[$0.id]?.1 }, [3, 3, 3, 1])
        XCTAssertFalse(TaskTimeline.between(.large, columns), "the default keeps three beside each other")
        XCTAssertTrue(TaskTimeline.between(.xLarge, columns))
        XCTAssertFalse(TaskTimeline.between(.xxxLarge, ["a": (0, 2)]))
        XCTAssertTrue(TaskTimeline.between(.accessibility1, [:]))
    }

    /// The week, its month and the way back to today fit the narrowest phone at every text size, whatever the month.
    func testTheCalendarsWeekFitsASmallPhone() {
        let tasks = TaskList(available: true, timezone: "Europe/Athens")
        // 15 January 2026, noon UTC; the year's other months follow it.
        let january = Date(timeIntervalSince1970: 1_768_478_400)
        for size in [DynamicTypeSize.large, .xLarge, .accessibility1, .accessibility5] {
            for month in 0..<12 {
                let day = january.addingTimeInterval(Double(month) * 30.4 * 86_400)
                let strip = WeekStrip(tasks: tasks, now: day.addingTimeInterval(40 * 86_400), day: .constant(day)).environment(\.dynamicTypeSize, size)
                let fits = UIHostingController(rootView: strip).sizeThatFits(in: CGSize(width: 320, height: 800))
                XCTAssertLessThanOrEqual(fits.width, 320.5, "\(size) \(month)")
                XCTAssertLessThan(fits.height, 260, "\(size) \(month)")
            }
        }
    }

    /// The week's days are the hub's, wherever the phone is.
    func testTheCalendarsWeekIsNamedInTheHubsZone() {
        // 31 December 2026, 23:30 UTC.
        let late = Date(timeIntervalSince1970: 1_798_759_800)
        func year(_ zone: String) -> String { WeekStrip.words(late, .dateTime.year(), in: TimeZone(identifier: zone)!) }
        XCTAssertEqual(year("Pacific/Kiritimati"), "2027")
        XCTAssertEqual(year("Pacific/Honolulu"), "2026")
    }
}

/// Tabs that change while they show.
@Observable private final class ShownTabs {
    var all: [UnderlinedTabs.Tab] = []
}
