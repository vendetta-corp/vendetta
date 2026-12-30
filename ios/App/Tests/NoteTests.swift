import VendettaKit
import SwiftUI
import XCTest

@testable import Vendetta

/// Notes between the people of a shared chat against the mock's sharing world:
/// @ lists the chat's people first, a draft naming one is a note with the
/// warning, it goes as `notes add` and never as a prompt, and it shows as a note.
extension AppModelTests {
    func sharedModel() async throws -> AppModel {
        MockSharing.testing = true
        MockSharing.shared.world()
        MockSharing.notesSent = []
        addTeardownBlock { @MainActor in
            MockSharing.testing = false
            MockSharing.shared.world()
            MockSharing.notesSent = []
        }
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced && model.state.topics["t-grocery"] != nil }
        return model
    }

    func testAtInASharedChatListsItsPeopleFirst() async throws {
        let model = try await sharedModel()
        XCTAssertTrue(model.isSharedChat("t-grocery"), "this person shares groceries with Ana")
        XCTAssertTrue(model.isSharedChat("ts1"), "Ana shares recipes")
        XCTAssertFalse(model.isSharedChat("t-running"))
        func listed(_ topic: String, _ term: String = "") -> [String] {
            MentionList(
                model.mentionable(), first: model.people(of: topic).map(Mention.person), open: topic, chosen: MentionList.all, term: term
            ).rows.map(\.id)
        }
        XCTAssertFalse(listed("t-grocery").contains { $0.hasPrefix("person-") }, "none until asked")
        await model.refreshChatPeople("t-grocery")
        let rows = listed("t-grocery")
        XCTAssertEqual(rows.first, "person-ana")
        XCTAssertTrue(rows[1].hasPrefix("agent-"), "then what @ lists elsewhere")
        await model.refreshChatPeople("ts1")
        XCTAssertEqual(listed("ts1").prefix(2), ["person-ana", "person-mira"])
        XCTAssertEqual(listed("ts1", "mi").first, "person-mira")
        // A chat no one else sees asks nothing and lists no one.
        await model.refreshChatPeople("t-running")
        XCTAssertNil(model.chatPeople["t-running"])
        XCTAssertFalse(listed("t-running").contains { $0.hasPrefix("person-") })
    }

    func testADraftNamingAPersonIsANoteAndSaysOnlyPeopleSeeIt() async throws {
        let model = try await sharedModel()
        await model.refreshChatPeople("t-grocery")
        let note = try XCTUnwrap(model.noteDraft(topic: "t-grocery", text: "@Ana the oat milk is in", attachments: 0, replying: false))
        XCTAssertEqual(note.mentions, ["ana"])
        XCTAssertNil(note.blocked)
        XCTAssertEqual(Mention.noteWarning, "Only people see this; the agent won't.")
        XCTAssertNil(model.noteDraft(topic: "t-grocery", text: "Add oat milk", attachments: 0, replying: false), "a prompt")
        XCTAssertNil(model.noteDraft(topic: "t-grocery", text: "@Anastasia hi", attachments: 0, replying: false))
        XCTAssertNil(model.noteDraft(topic: "t-running", text: "@Ana hi", attachments: 0, replying: false), "not a shared chat")
        // A note carries no attachments or reply: it waits, saying why.
        XCTAssertNotNil(model.noteDraft(topic: "t-grocery", text: "@Ana look", attachments: 1, replying: false)?.blocked)
        XCTAssertNotNil(model.noteDraft(topic: "t-grocery", text: "@Ana look", attachments: 0, replying: true)?.blocked)
    }

    func testSendingANoteGoesAsNotesAddAndArrivesAsANote() async throws {
        let model = try await sharedModel()
        await model.refreshChatPeople("t-grocery")
        let prompt = MockSocket.prompts["t-grocery"]
        let text = "@Ana the oat milk is in"
        let note = try XCTUnwrap(model.noteDraft(topic: "t-grocery", text: text, attachments: 0, replying: false))
        let sent = await model.addNote(topic: "t-grocery", text: text, mentions: note.mentions)
        XCTAssertTrue(sent)
        XCTAssertEqual(MockSharing.notesSent, [["topic": "t-grocery", "text": .string(text), "mentions": ["ana"]]])
        XCTAssertEqual(MockSocket.prompts["t-grocery"], prompt, "nothing reached the agent")
        let arrived = await wait { model.state.messages["t-grocery"]?.contains { $0.note != nil } == true }
        XCTAssertTrue(arrived)
        let message = try XCTUnwrap(model.state.messages["t-grocery"]?.last { $0.note != nil })
        XCTAssertEqual(message.text, text)
        XCTAssertEqual(message.note?.heading, "You to Ana")
        XCTAssertFalse(message.isOwn, "not the owner's bubble")
        XCTAssertNil(message.delivery)
        XCTAssertFalse(message.offersSendAgain)
        XCTAssertFalse(message.mentionsMe)
        // Someone who no longer sees the chat: refused, with the worker's words.
        let refused = await model.addNote(topic: "t-grocery", text: "@Boris hi", mentions: ["boris"])
        XCTAssertFalse(refused)
        XCTAssertEqual(model.toast?.text, "Someone you named no longer sees this chat; nothing was sent.")
        XCTAssertEqual(model.toast?.isError, true)
    }

    func testANoteToMeShowsAsANoteCardWithItsHeading() async throws {
        let model = try await sharedModel()
        let note = try XCTUnwrap(model.state.messages["ts1"]?.first { $0.note != nil }, "the history note")
        XCTAssertEqual(note.note?.heading, "Ana to you")
        XCTAssertTrue(note.mentionsMe)
        XCTAssertFalse(note.isOwn)
        XCTAssertNil(note.delivery)
        XCTAssertNil(note.receipt)
        XCTAssertTrue(note.isHistory)
        // A note is a run of its own, apart from the owner's prompts around it.
        let prompt = try XCTUnwrap(model.state.messages["ts1"]?.first { $0.isOwn })
        let looks = model.rows("ts1", RowsOptions(rows: 1000, showThinking: true, showToolCalls: true)).looks
        let look = try XCTUnwrap(looks[note.id])
        XCTAssertTrue(look.first && look.last)
        // Drawn as the note card.
        let row = MessageRow(message: note, look: look, latest: false, running: false, reply: { _ in }, open: { _ in })
        let host = UIHostingController(rootView: row.environment(model))
        let window = UIWindow(frame: CGRect(x: 0, y: 0, width: 390, height: 300))
        window.rootViewController = host
        window.makeKeyAndVisible()
        host.view.layoutIfNeeded()
        XCTAssertGreaterThan(host.view.sizeThatFits(CGSize(width: 390, height: 1000)).height, 20)
        XCTAssertEqual(look.kind, .note)
        XCTAssertNotEqual(looks[prompt.id]?.kind, .note)
    }
}

/// A project shared with this person before any chat ran there: its header offers +, which starts
/// at the sharer's, while their Vendetta answers, as its group says; out of reach, none.
extension AppModelTests {
    private func sharedWorld(ana state: String) async throws -> AppModel {
        MockSharing.testing = true
        MockSharing.shared.world()
        MockSharing.shared.setLink("ana", state)
        addTeardownBlock { @MainActor in
            MockSharing.testing = false
            MockSharing.shared.world()
        }
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced && model.listing.groups["g-peer-ana-qa-hello"] != nil }
        return model
    }

    func testASharedProjectWithNoChatStartsAgentsWhileItsSharerAnswers() async throws {
        let model = try await sharedWorld(ana: "linked")
        let group = try XCTUnwrap(model.listing.groups["g-peer-ana-qa-hello"])
        XCTAssertFalse(model.state.topics.values.contains { $0.group == group.id }, "no chat ran there yet")
        XCTAssertTrue(group.startsAgents)
        XCTAssertEqual(group.shared, WireSharedFrom(by: "Ana", state: .linked))
    }

    func testASharedProjectOutOfReachOffersNoNewAgent() async throws {
        let model = try await sharedWorld(ana: "unreachable")
        let group = try XCTUnwrap(model.listing.groups["g-peer-ana-qa-hello"])
        XCTAssertFalse(group.startsAgents)
        XCTAssertEqual(group.shared?.state, .unreachable)
    }
}

/// A sandbox project with no chat yet is known by its record starting in its sandbox, so a new
/// agent there takes no login: its sandbox's Sharing grants them.
extension AppModelTests {
    func testASandboxProjectWithNoChatIsKnownByItsRecord() async throws {
        setenv("MUX_FLEET_PLACES", "1", 1)
        addTeardownBlock { unsetenv("MUX_FLEET_PLACES") }
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        await model.refreshProjects()
        XCTAssertFalse(model.isSandboxProject("shop"), "it starts on gpu-box")
        let shop = try XCTUnwrap(model.record("shop"))
        let set = await model.setProject(shop, defaultPlace: "shop")
        XCTAssertTrue(set)
        XCTAssertFalse(model.listing.groups.values.contains { $0.name == "shop" && $0.sandbox != nil }, "no chat says so")
        XCTAssertTrue(model.isSandboxProject("shop"))
    }
}

/// What @ lists: the open chat's project, every other in the bar, in a list held below the header.
extension AppModelTests {
    /// vendetta with a pinned agent, the owner's own order, and a team whose member runs in shop.
    private func mentioningModel() async -> AppModel {
        func row(_ topic: String, _ band: String = "live", depth: Int = 0) -> JSON {
            ["topic": .string(topic), "depth": .number(Double(depth)), "band": .string(band)]
        }
        MockList.fixed = [
            "master": "t-master",
            "sections": [
                ["id": "g-master", "title": "Chats", "rows": [row("t-coach")]],
                ["id": "g-shop", "title": "shop", "rows": [row("t-media"), row("t-tax")]],
                ["id": "g-mux", "title": "vendetta", "rows": [
                    row("t-notes", "pinned"), row("t-running"), row("t-lead"), row("t-tax", depth: 1), row("t-audit", depth: 1),
                    row("t-checklist"), row("t-docs", "exited"),
                ]],
            ],
        ]
        addTeardownBlock { @MainActor in MockList.fixed = nil }
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced && model.listing.list.sections.count == 3 }
        return model
    }

    func testAtStartsOnTheChatsProjectAndReachesEveryOther() async throws {
        let model = await mentioningModel()
        func listed(_ topic: String?, _ chosen: String? = nil, _ term: String = "", older: Bool = false) -> MentionList {
            MentionList(model.mentionable(), open: topic, chosen: chosen, term: term, older: older)
        }
        func agents(_ list: MentionList) -> Set<String> {
            Set(list.rows.compactMap { if case .chat(let chat) = $0.kind { chat.topic } else { nil } })
        }
        let start = listed("t-audit")
        XCTAssertEqual(start.menu.projects.first?.id, MentionList.all)
        XCTAssertEqual(start.menu.projects.dropFirst().first?.title, "vendetta", "its own project next to All")
        XCTAssertEqual(start.menu.chosen, start.menu.projects[1].id)
        XCTAssertFalse(agents(start).contains("t-audit"), "the chat written in")
        XCTAssertFalse(agents(start).contains("t-docs"), "ended")
        XCTAssertTrue(start.rows.contains { if case .older = $0.kind { true } else { false } })
        XCTAssertTrue(agents(listed("t-audit", older: true)).contains("t-docs"))
        // Every chat but the open one is under a chip of its project, and under All.
        let every = Set(model.listing.topics.values.filter { !$0.master || $0.id == "t-master" }.map(\.id)).subtracting(["t-audit"])
        XCTAssertEqual(agents(listed("t-audit", MentionList.all, older: true)), every)
        let reached = start.menu.projects.dropFirst().map { agents(listed("t-audit", $0.id, older: true)) }
        XCTAssertEqual(reached.reduce(into: Set()) { $0.formUnion($1) }, every)
        XCTAssertEqual(reached.map(\.count).reduce(0, +), every.count, "each once")
        // What is typed says how many match elsewhere.
        let typed = listed("t-audit", nil, "site intro")
        XCTAssertEqual(agents(typed), [])
        XCTAssertEqual(typed.rows.map(\.id), ["elsewhere"])
        XCTAssertEqual(agents(listed("t-audit", MentionList.all, "intro site")), ["t-media"])
        let master = try XCTUnwrap(model.mentionable().chats.first { $0.topic == "t-master" })
        XCTAssertEqual(master.title, "Master")
        XCTAssertEqual(model.mentionable().chats.first { $0.topic == "t-tax" }?.manager, "Checkout lead")
    }

    /// What stands between the title and a list keeps its place while a row fits; then the chat's bars give way, the
    /// message box's top edge, the bars under the title, the search, and the attachments. The list never has more
    /// than is left.
    func testAListAboveTheMessageBoxTakesTheRoomLeftUnderTheHeader() {
        let space = PickerSpace(), list = UUID()
        XCTAssertEqual(space.height(most: 220), 220, "not laid out yet")
        let parts: [(PickerSpace.Part, CGFloat)] = [(.bars, 60), (.strip, 40), (.titled, 50), (.search, 30), (.attached, 80)]
        for (part, height) in parts { space.measured(part, height) }
        /// The list's height with this much between the title and the message box, then what still stands.
        func room(_ room: CGFloat) -> [CGFloat] {
            space.place = CGRect(x: 0, y: 64, width: 375, height: room + 93)
            space.box = 64 + room
            return [space.height(most: 220)] + parts.filter { !space.givesWay($0.0) }.map(\.1)
        }
        space.opened(list)
        XCTAssertEqual(room(566), [220, 60, 40, 50, 30, 80])
        XCTAssertEqual(room(380), [120, 60, 40, 50, 30, 80])
        XCTAssertEqual(room(304), [44, 60, 40, 50, 30, 80])
        XCTAssertEqual(room(303), [103, 40, 50, 30, 80], "less than a row: the chat's bars go")
        XCTAssertEqual(room(244), [44, 40, 50, 30, 80])
        XCTAssertEqual(room(243), [83, 50, 30, 80], "then the message box's top edge")
        XCTAssertEqual(room(204), [44, 50, 30, 80])
        XCTAssertEqual(room(203), [93, 30, 80], "then those under the title")
        XCTAssertEqual(room(154), [44, 30, 80])
        XCTAssertEqual(room(153), [73, 80], "then the search")
        XCTAssertEqual(room(124), [44, 80])
        XCTAssertEqual(room(123), [123], "then the attachments")
        XCTAssertEqual(room(20), [20])
        XCTAssertEqual(room(-14), [0])
        // With room again they come back.
        XCTAssertEqual(room(380), [120, 60, 40, 50, 30, 80])
        // A list that closes after the next opened takes nothing from it.
        _ = room(303)
        space.closed(UUID())
        XCTAssertEqual(space.height(most: 220), 103)
        // Without one all of it stands, however long the message.
        space.closed(list)
        XCTAssertEqual(room(123).dropFirst(), [60, 40, 50, 30, 80])
    }

    /// With the keyboard up on a phone's side what is typed in stands, and the rest gives way to a row of the messages.
    func testOnAPhonesSideWhatIsTypedInStands() {
        let space = PickerSpace()
        func standing() -> [PickerSpace.Part] { PickerSpace.Part.allCases.filter { !space.givesWay($0) } }
        for (part, height) in [(.bars, 6), (.strip, 40), (.titled, 48), (.search, 52)] as [(PickerSpace.Part, CGFloat)] { space.measured(part, height) }
        // Upright.
        space.place = CGRect(x: 0, y: 116, width: 402, height: 424)
        space.box = 130
        XCTAssertEqual(standing(), PickerSpace.Part.allCases)
        space.searching = true
        XCTAssertFalse(space.boxGivesWay)
        XCTAssertEqual(standing(), PickerSpace.Part.allCases)
        space.searching = false
        // On its side the message box is 48 points of a hundred.
        space.place = CGRect(x: 62, y: 78, width: 750, height: 100)
        space.box = 130
        XCTAssertEqual(standing(), [.attached], "a message is typed in, the search open")
        space.measured(.attached, 38)
        XCTAssertEqual(standing(), [.attached], "its photo stands where it fits")
        space.measured(.attached, 76)
        XCTAssertEqual(standing(), [])
        space.measured(.attached, 38)
        // The search: all of the box makes room, with what stands in it.
        space.searching = true
        XCTAssertTrue(space.boxGivesWay)
        XCTAssertTrue(space.givesWay(.bars) && space.givesWay(.titled) && !space.givesWay(.search))
        space.measured(.titled, 0)
        XCTAssertFalse(space.givesWay(.titled), "a row is left")
        XCTAssertTrue(space.givesWay(.bars), "with 6 points less than one")
        space.measured(.titled, 48)
        // A voice note being recorded keeps the box, and the search what is typed in.
        space.recording = true
        XCTAssertFalse(space.boxGivesWay)
        XCTAssertEqual(standing(), [.search])
        space.recording = false
        // In a call, or a chat that can't go on, nothing is written: its place is the search's too.
        space.written = false
        XCTAssertTrue(space.boxGivesWay)
        XCTAssertTrue(space.givesWay(.bars) && space.givesWay(.titled) && !space.givesWay(.search))
        space.searching = false
        XCTAssertFalse(space.boxGivesWay)
        XCTAssertEqual(standing(), PickerSpace.Part.allCases)
    }

    /// With the keyboard up on a phone's side the message box is one row, its text as tall as leaves an open list one.
    func testAPhoneOnItsSideLeavesTheTextTheRoomThereIs() {
        let space = PickerSpace(), list = UUID()
        XCTAssertFalse(space.short, "not laid out yet")
        XCTAssertEqual(space.text, .infinity)
        space.place = CGRect(x: 0, y: 116, width: 402, height: 424)
        XCTAssertFalse(space.short)
        XCTAssertEqual(space.text, .infinity)
        space.place = CGRect(x: 62, y: 78, width: 750, height: 100)
        XCTAssertTrue(space.short)
        XCTAssertEqual(space.text, 88)
        space.opened(list)
        XCTAssertEqual(space.text, 44)
        space.closed(list)
        space.measured(.attached, 38)
        XCTAssertEqual(space.text, 50, "a photo stays in view over a long text")
        space.opened(list)
        XCTAssertEqual(space.text, 44)
    }

    /// What stands over a list, as a chat's bars and attachments do.
    @MainActor @Observable fileprivate final class Standing {
        var bars: CGFloat? = 100
        var attached: CGFloat? = 80
        var open = false
        /// How often the attachments went out of the way.
        var went = 0
    }

    private struct StandingView: View {
        let standing: Standing
        let space: PickerSpace

        var body: some View {
            VStack(spacing: 0) {
                Spacer(minLength: 0)
                VStack(spacing: 0) {
                    if let height = standing.bars { Color.gray.frame(height: height) }
                }
                .modifier(GivesWay(part: .bars, space: space))
                VStack(spacing: 0) {
                    // Scrolls sideways, as the attachments do.
                    if let height = standing.attached { ScrollView(.horizontal) { Color.gray.frame(width: 64, height: height) } }
                }
                .modifier(GivesWay(part: .attached, space: space) { standing.went += 1 })
                if standing.open {
                    ScrollView { Color.gray.frame(height: 600) }.modifier(PickerRoom(most: 220))
                }
            }
            .ignoresSafeArea()
            .environment(\.pickerSpace, space)
        }
    }

    /// A search in a chat, chosen in its menu so many times.
    @MainActor @Observable fileprivate final class ChosenSearch {
        var query = "retry"
        var times = 1
    }

    private struct ChosenSearchView: View {
        @Bindable var chosen: ChosenSearch
        let space: PickerSpace
        @State private var message = ""

        var body: some View {
            VStack(spacing: 0) {
                VStack(spacing: 0) {
                    FindBar(
                        query: $chosen.query, count: 1, index: 0, move: { _ in }, asked: chosen.times,
                        typing: { space.searching = $0 }, done: {})
                }
                .modifier(GivesWay(part: .search, space: space))
                TextField("Message", text: $message)
                Spacer(minLength: 0)
            }
        }
    }

    /// A swipe back moves a chat sideways with the finger: its message box and bars, laid out by its place, are not
    /// told of any step. They are of its top and its height.
    func testAChatMovedSidewaysKeepsItsPlace() async {
        let space = PickerSpace()
        let chat = UIHostingController(rootView: Color.gray.modifier(ChatPlace(space: space)))
        chat.safeAreaRegions = []
        let screen = UIViewController()
        let window = UIWindow(frame: CGRect(x: 0, y: 0, width: 375, height: 600))
        window.rootViewController = screen
        window.makeKeyAndVisible()
        defer { window.isHidden = true }
        screen.addChild(chat)
        screen.view.addSubview(chat.view)
        chat.didMove(toParent: screen)
        func moved(to frame: CGRect) async -> Bool {
            chat.view.frame = frame
            return await wait(5) {
                window.layoutIfNeeded()
                return abs(space.place.minY - frame.minY - Quiet.Metrics.hairline) < 0.01
                    && abs(space.place.height - frame.height + Quiet.Metrics.hairline) < 0.01
            }
        }
        let placed = await moved(to: CGRect(x: 0, y: 40, width: 375, height: 500))
        XCTAssertTrue(placed, "\(space.place)")
        let told = AppModelTests.Redraws { _ = space.place }
        for step in 1...20 {
            chat.view.frame.origin.x = CGFloat(step) * 15
            window.layoutIfNeeded()
            try? await Task.sleep(for: .milliseconds(5))
        }
        XCTAssertEqual(told.count, 0, "\(space.place)")
        let lowered = await moved(to: CGRect(x: 300, y: 80, width: 375, height: 300))
        XCTAssertTrue(lowered, "\(space.place)")
        let heard = await wait(5) { told.count > 0 }
        XCTAssertTrue(heard)
    }

    /// A part that changes, goes, or comes while it is out of the way leaves the next list the room it
    /// really has.
    func testAPartThatChangesOutOfTheWayLeavesTheNextListItsRoom() async {
        /// The next list's height in 260 points, after `change` under a list with 60 and then `close`.
        func next(bars: CGFloat? = 100, change: (Standing) -> Void, close: (Standing) -> Void = { _ in }) async -> CGFloat {
            let standing = Standing(), space = PickerSpace()
            standing.bars = bars
            let window = UIWindow(frame: CGRect(x: 0, y: 0, width: 375, height: 600))
            window.rootViewController = UIHostingController(rootView: StandingView(standing: standing, space: space))
            window.makeKeyAndVisible()
            defer { window.isHidden = true }
            func settle() {
                window.layoutIfNeeded()
                RunLoop.main.run(until: Date().addingTimeInterval(0.02))
            }
            func away() -> Bool { space.givesWay(.attached) && space.height(most: 220) == 60 }
            settle()
            space.box = 600
            space.place.origin.y = 540
            standing.open = true
            let hidden = await wait { settle(); return away() }
            XCTAssertTrue(hidden)
            change(standing)
            for _ in 0..<5 {
                settle()
                XCTAssertTrue(away(), "it came back with no room for it")
            }
            XCTAssertEqual(standing.went, 1, "said once, as it went")
            close(standing)
            standing.open = false
            space.place.origin.y = 340
            let back = await wait { settle(); return !space.givesWay(.attached) }
            XCTAssertTrue(back)
            standing.open = true
            _ = await wait { settle(); return space.height(most: 220) < 220 }
            return space.height(most: 220)
        }
        let same = await next(change: { _ in })
        XCTAssertEqual(same, 80)
        let changed = await next(change: { $0.bars = 30 })
        XCTAssertEqual(changed, 150)
        let gone = await next(change: { $0.bars = nil })
        XCTAssertEqual(gone, 180)
        let came = await next(bars: nil, change: { $0.bars = 100 })
        XCTAssertEqual(came, 80)
        let back = await next(change: { standing in standing.bars = nil; standing.bars = 100 })
        XCTAssertEqual(back, 80)
        let sent = await next(change: { _ in }, close: { $0.attached = nil })
        XCTAssertEqual(sent, 160)
    }

    /// "No chat matches." stands at its own height, a row over the bar, and takes no more than the room left; a
    /// sentence that names nothing shows no menu.
    func testTheMessageInPlaceOfAListTakesItsOwnHeight() async {
        let model = await mentioningModel()
        func height(_ term: String, room: CGFloat) async -> CGFloat {
            let space = PickerSpace()
            space.place.origin.y = 600 - room
            space.box = 600
            var shown: CGFloat = -1
            let window = UIWindow(frame: CGRect(x: 0, y: 0, width: 375, height: 600))
            window.rootViewController = UIHostingController(rootView: VStack(spacing: 0) {
                Spacer(minLength: 0)
                MentionPicker(term: term) { _ in }
                    .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { shown = $0 }
            }
            .ignoresSafeArea().environment(\.pickerSpace, space).environment(model))
            window.makeKeyAndVisible()
            defer { window.isHidden = true }
            for _ in 0..<5 {
                window.layoutIfNeeded()
                RunLoop.main.run(until: Date().addingTimeInterval(0.02))
            }
            return shown
        }
        let line = await height("zzz", room: 300)
        XCTAssertEqual(line, PickerSpace.row + 46, accuracy: 1)
        let held = await height("zzz", room: 50)
        XCTAssertEqual(held, 50)
        let sentence = await height("zzz yyy", room: 300)
        XCTAssertEqual(sentence, 0)
        let none = await height("zzz", room: 0)
        XCTAssertEqual(none, 0)
    }

    /// A chat with so much room between its title and its keyboard, or its window's end.
    @MainActor private final class RoomyChat {
        /// Where it stands.
        private final class Place { var rect = CGRect.zero }

        let window: UIWindow
        private let host: UIViewController
        private let stands = Place()
        var place: CGRect { stands.rect }

        /// In the app's scene: a window in none gets no keyboard, and a list opens only while the box is typed in.
        init(_ model: AppModel, _ topic: String = "t-running", width: CGFloat, room: CGFloat) throws {
            window = UIWindow(windowScene: try XCTUnwrap(UIApplication.shared.connectedScenes.lazy.compactMap { $0 as? UIWindowScene }.first))
            window.frame = CGRect(x: 0, y: 0, width: width, height: 800)
            host = UIHostingController(rootView: NavigationStack { [stands] in
                ChatView(topic: topic).onGeometryChange(for: CGRect.self) { $0.frame(in: .global) } action: { stands.rect = $0 }
            }
            .environment(model).environment(AudioPlayback()))
            window.rootViewController = host
            window.makeKeyAndVisible()
            for _ in 0..<50 where place.height <= 0 { settle() }
            give(room)
        }

        /// The insets and the bar over a chat are each phone's own.
        func give(_ room: CGFloat) {
            window.frame.size.height += room - place.height
            settle()
        }

        private func views(_ view: UIView) -> [UIView] { [view] + view.subviews.flatMap(views) }
        func settle() {
            host.view.layoutIfNeeded()
            RunLoop.main.run(until: Date().addingTimeInterval(0.02))
        }
        /// Its box keeps the draft as it goes.
        func close() {
            window.rootViewController = nil
            RunLoop.main.run(until: Date().addingTimeInterval(0.02))
            window.isHidden = true
        }
        var field: PastingTextView? { views(window).lazy.compactMap { $0 as? PastingTextView }.first }
        /// The field of the search in the chat.
        var search: UITextField? { views(window).lazy.compactMap { $0 as? UITextField }.first }
        /// How much of the messages shows, between the header and what stands below them.
        var messages: CGFloat {
            views(window).lazy.compactMap { $0 as? ChatCollectionView }.first
                .map { $0.bounds.height - $0.contentInset.top - $0.contentInset.bottom } ?? 0
        }
        var list: UIScrollView? {
            views(window).lazy.compactMap { $0 as? UIScrollView }
                .first { !($0 is UITextView) && !($0 is UICollectionView) && $0.contentSize.height >= 3 * 44 }
        }
        /// Where the list shows, in the window.
        var frame: CGRect { list.map { $0.convert($0.bounds, to: window) } ?? .null }
        /// Where the attachments show, in the window.
        var tray: CGRect {
            views(window).lazy.compactMap { $0 as? UIScrollView }
                .first { !($0 is UITextView) && !($0 is UICollectionView) && (30...80).contains($0.contentSize.height) }
                .map { $0.convert($0.bounds, to: window) } ?? .null
        }
        /// The chat's messages start below the header: its bar and the pinned page's.
        var header: CGFloat {
            views(window).lazy.compactMap { $0 as? ChatCollectionView }.first
                .map { $0.convert(CGPoint(x: 0, y: $0.bounds.minY), to: window).y + $0.contentInset.top } ?? 0
        }
        /// The list under the title and over the text, with a row or more showing.
        var fits: Bool { list != nil && frame.minY >= place.minY - 0.5 && frame.height >= PickerSpace.row && frame.maxY <= box.minY }
        /// Where the text is written, in the window.
        var box: CGRect { field.map { $0.convert($0.bounds, to: window) } ?? .null }
        /// The search is typed in, over a row of the messages.
        var searches: Bool { search?.isFirstResponder == true && header >= place.minY + PickerSpace.row && messages >= PickerSpace.row }
        /// The message is typed in, under a row of the messages and nothing else.
        var writes: Bool { field?.isFirstResponder == true && header < place.minY + 2 && messages >= PickerSpace.row && box.maxY <= place.maxY }
        var looks: String {
            "the chat has \(place.minY)...\(place.maxY), its list \(frame.minY)...\(frame.maxY), its attachments \(tray.minY)...\(tray.maxY), "
                + "its text \(box.minY)...\(box.maxY), its messages \(messages) from \(header)"
        }
    }

    /// The chat opened in a room, with `draft` in its box, laid out as `fits` says.
    private func roomyChat(
        _ shared: AppModel? = nil, _ topic: String = "t-running", width: CGFloat, room: CGFloat, draft: String = "@", photo: Bool = false,
        fits: @escaping (RoomyChat) -> Bool = \.fits
    ) async throws -> RoomyChat {
        let own = await mentioningModel()
        let model = shared ?? own
        model.setDraft(draft, for: topic)
        if photo {
            let image = UIGraphicsImageRenderer(size: CGSize(width: 40, height: 40)).image { $0.fill(CGRect(x: 0, y: 0, width: 40, height: 40)) }
            model.setDraftAttachments([try PhotoPreparation.jpeg(from: image)], for: topic)
        }
        let chat = try RoomyChat(model, topic, width: width, room: room)
        addTeardownBlock { @MainActor in
            chat.close()
            // The app keeps drafts: the next test to open this chat would find it.
            model.setDraft("", for: topic)
            model.setDraftAttachments([], for: topic)
        }
        _ = await wait { chat.settle(); return chat.field != nil }
        try XCTUnwrap(chat.field).becomeFirstResponder()
        let settled = await wait { chat.settle(); return fits(chat) }
        XCTAssertTrue(settled, chat.looks)
        XCTAssertEqual(chat.place.height, room, accuracy: 0.5)
        return chat
    }

    func testTheMentionListOpensAtItsFirstRowBelowTheHeader() async throws {
        let chat = try await roomyChat(width: 375, room: 290)
        let list = try XCTUnwrap(chat.list)
        XCTAssertGreaterThanOrEqual(chat.frame.minY, chat.header)
        XCTAssertEqual(list.contentOffset.y, -list.adjustedContentInset.top, accuracy: 0.5)
    }

    /// On its side a phone leaves about 100 points between the title and its keyboard.
    func testTheMentionListStaysBelowTheHeaderOnItsSide() async throws {
        _ = try await roomyChat(width: 852, room: 100)
    }

    func testTheMentionListStaysBelowTheHeaderOnItsSideWithAPhotoAttached() async throws {
        _ = try await roomyChat(width: 852, room: 100, photo: true)
    }

    /// The message box is one row there, and the messages have a row over it, the pinned pages' bar out of their way.
    func testAChatOnItsSideShowsItsMessagesAndWhatIsTyped() async throws {
        _ = try await roomyChat(width: 852, room: 100, draft: "On its side") { chat in
            chat.header > 0 && chat.header < chat.place.minY + 2 && chat.box.minY - chat.header >= PickerSpace.row
                && chat.box.maxY <= chat.place.maxY
        }
    }

    /// A message that only people see says so beside its text there: its photo keeps its place under the title.
    func testANoteOnItsSideTakesNoRoomFromWhatIsAttached() async throws {
        let model = try await sharedModel()
        await model.refreshChatPeople("t-grocery")
        XCTAssertNotNil(model.noteDraft(topic: "t-grocery", text: "@Ana look", attachments: 1, replying: false)?.blocked)
        _ = try await roomyChat(model, "t-grocery", width: 852, room: 100, draft: "@Ana look", photo: true) { chat in
            chat.tray.minY >= chat.place.minY && chat.tray.maxY <= chat.box.minY && chat.box.maxY <= chat.place.maxY
        }
    }

    /// Beside the text what keeps a note from going is whole at any text size: two lines, in one row.
    func testWhatKeepsANoteFromGoingIsWholeBesideTheText() async throws {
        let model = try await sharedModel()
        await model.refreshChatPeople("t-grocery")
        XCTAssertEqual(NoteWarning.besideSize, .xxLarge)
        let font = UIFont.preferredFont(
            forTextStyle: .footnote, compatibleWith: UITraitCollection(preferredContentSizeCategory: .extraExtraLarge))
        for (attachments, replying) in [(1, false), (0, true)] {
            let note = model.noteDraft(topic: "t-grocery", text: "@Ana look", attachments: attachments, replying: replying)
            let blocked = try XCTUnwrap(note?.blocked)
            let text = (blocked as NSString).boundingRect(
                with: CGSize(width: NoteWarning.besideWidth, height: .greatestFiniteMagnitude), options: .usesLineFragmentOrigin,
                attributes: [.font: font], context: nil)
            XCTAssertLessThan(text.height, 2.5 * font.lineHeight, blocked)
            for size in [DynamicTypeSize.large, .accessibility5] {
                let host = UIHostingController(rootView: NoteWarning(blocked: blocked, beside: true).environment(\.dynamicTypeSize, size))
                XCTAssertEqual(host.sizeThatFits(in: CGSize(width: 600, height: 600)).height, PickerSpace.row, accuracy: 1, "\(size)")
            }
        }
    }

    /// A chat on its side with its search open and typed in.
    private func searched(_ model: AppModel, _ topic: String = "t-running") async throws -> RoomyChat {
        setenv("MUX_CHAT_FIND", "retry", 1)
        addTeardownBlock { unsetenv("MUX_CHAT_FIND") }
        let chat = try RoomyChat(model, topic, width: 852, room: 100)
        addTeardownBlock { @MainActor in chat.close() }
        let found = await wait { chat.settle(); return chat.searches }
        XCTAssertTrue(found, "\(topic): \(chat.looks)")
        XCTAssertEqual(chat.place.height, 100, accuracy: 0.5)
        return chat
    }

    /// The search and the message box make room for each other there: the one typed in stands, with a row of the messages.
    func testOnItsSideWhatIsTypedInHasTheRoom() async throws {
        let chat = try await searched(mentioningModel())
        try XCTUnwrap(chat.field).becomeFirstResponder()
        let written = await wait { chat.settle(); return chat.writes }
        XCTAssertTrue(written, chat.looks)
        try XCTUnwrap(chat.search).becomeFirstResponder()
        let again = await wait { chat.settle(); return chat.searches }
        XCTAssertTrue(again, chat.looks)
    }

    /// Chosen again in the menu, an open search is typed in again with what it had, from out of the way too.
    func testASearchChosenAgainIsTypedInFromOutOfTheWay() async throws {
        let chosen = ChosenSearch(), space = PickerSpace()
        space.place = CGRect(x: 0, y: 0, width: 800, height: 100)
        space.box = 52
        let window = UIWindow(windowScene: try XCTUnwrap(UIApplication.shared.connectedScenes.lazy.compactMap { $0 as? UIWindowScene }.first))
        window.rootViewController = UIHostingController(rootView: ChosenSearchView(chosen: chosen, space: space))
        window.makeKeyAndVisible()
        addTeardownBlock { @MainActor in window.isHidden = true }
        func fields(_ view: UIView) -> [UITextField] { [view as? UITextField].compactMap { $0 } + view.subviews.flatMap(fields) }
        func field(_ placeholder: String) -> UITextField? { fields(window).first { $0.placeholder == placeholder } }
        func settle() {
            window.layoutIfNeeded()
            RunLoop.main.run(until: Date().addingTimeInterval(0.02))
        }
        let opened = await wait { settle(); return field("Search in chat")?.isFirstResponder == true && space.searching }
        XCTAssertTrue(opened)
        try XCTUnwrap(field("Message")).becomeFirstResponder()
        let away = await wait { settle(); return !space.searching && space.givesWay(.search) }
        XCTAssertTrue(away)
        chosen.times += 1
        let back = await wait { settle(); return field("Search in chat")?.isFirstResponder == true && !space.givesWay(.search) }
        XCTAssertTrue(back)
        XCTAssertEqual(chosen.query, "retry")
    }

    /// So does what stands in the message box's place: voice mode, or why a chat can't go on.
    func testOnItsSideASearchHasTheRoomOfWhatStandsInTheMessageBoxsPlace() async throws {
        MockSocket.ended = ["t-docs"]
        addTeardownBlock { MockSocket.ended = [] }
        let model = await mentioningModel()
        XCTAssertNotNil(model.state.topics["t-docs"]?.ended)
        let ended = try await searched(model, "t-docs")
        XCTAssertNil(ended.field)
        ended.close()
        model.startVoiceMode(topic: "t-running", input: FakeVoiceInput())
        addTeardownBlock { @MainActor in model.endVoiceMode() }
        let talking = try await searched(model)
        XCTAssertNil(talking.field)
    }

    /// With no room at all it isn't there, rather than beneath the title, and is back with it.
    func testTheMentionListIsNotThereWithNoRoom() async throws {
        let chat = try await roomyChat(width: 852, room: 100)
        chat.give(40)
        let gone = await wait { chat.settle(); return chat.list == nil }
        XCTAssertTrue(gone, chat.looks)
        chat.give(100)
        let back = await wait { chat.settle(); return chat.fits }
        XCTAssertTrue(back, chat.looks)
    }

    /// Another word's list opens at its first match, wherever the last one was scrolled.
    func testAnotherWordsMentionsOpenAtTheirFirstRow() async throws {
        let chat = try await roomyChat(width: 375, room: 290)
        let every = try XCTUnwrap(chat.list)
        let tall = every.contentSize.height
        every.contentOffset.y = 40
        chat.settle()
        XCTAssertEqual(try XCTUnwrap(chat.list).contentOffset.y, 40, accuracy: 0.5)
        try XCTUnwrap(chat.field).insertText("rele")
        let narrowed = await wait { chat.settle(); return chat.list.map { $0.contentSize.height < tall } ?? false }
        XCTAssertTrue(narrowed)
        let list = try XCTUnwrap(chat.list)
        XCTAssertGreaterThan(list.contentSize.height - list.bounds.height, 40, "it could still be scrolled as far")
        XCTAssertEqual(list.contentOffset.y, -list.adjustedContentInset.top, accuracy: 0.5)
    }
}
