import SwiftUI
import VendettaKit
import XCTest

@testable import Vendetta

/// A link, a push or anything else that opens a chat closes the sheets, dialogs and pictures over the
/// app's screen; a form among them keeps what was typed.
@MainActor
final class CoversTests: XCTestCase {
    private var window: UIWindow?
    private var models: [AppModel] = []

    override func tearDown() async throws {
        [AppModel.draftsKey, AppModel.draftAttachedKey, AppModel.newAgentDraftKey].forEach(UserDefaults.standard.removeObject)
        // What they still close or open would be the next test's.
        for model in models {
            model.coverings += 1
            model.shared = nil
        }
        models = []
        window?.rootViewController?.dismiss(animated: false, completion: nil)
        window?.isHidden = true
        window = nil
    }

    private func synced() async -> AppModel {
        let model = unconnected()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        return model
    }

    private func unconnected() -> AppModel {
        let base = FileManager.default.temporaryDirectory.appendingPathComponent("covers-\(UUID().uuidString)")
        let model = AppModel(
            factory: MockServer(),
            keychain: MemoryCredentialStore(StoredCredentials(server: URL(string: "wss://mock.invalid/v1")!, token: MockServer.token, device: "mock-device")),
            persistence: StatePersistence(url: base.appendingPathComponent("state.json")),
            blobs: BlobCache(directory: base.appendingPathComponent("blobs"), kept: base.appendingPathComponent("kept")))
        models.append(model)
        return model
    }

    #if targetEnvironment(simulator) && arch(x86_64)
        private static let isim = true
    #else
        private static let isim = false
    #endif

    /// `done` in time; where isim cannot say it, the test is skipped there alone.
    private func wait(orSkipOnIsim why: String, _ done: () -> Bool) async throws {
        if await wait(Self.isim ? 3 : 30, done) { return }
        if Self.isim { throw XCTSkip(why) }
        XCTFail("Not within 30 s")
        throw CancellationError()
    }

    private func wait(_ seconds: Double = 30, _ done: () -> Bool) async -> Bool {
        let end = Date().addingTimeInterval(seconds)
        while !done() {
            guard Date() < end else { return false }
            window?.layoutIfNeeded()
            try? await Task.sleep(for: .milliseconds(20))
        }
        return true
    }

    private func show(_ view: some View, _ model: AppModel) throws {
        let scene = try XCTUnwrap(UIApplication.shared.connectedScenes.lazy.compactMap { $0 as? UIWindowScene }.first)
        let shown = UIWindow(windowScene: scene)
        shown.rootViewController = UIHostingController(rootView: AnyView(view.environment(model).environment(AudioPlayback())))
        shown.makeKeyAndVisible()
        window = shown
    }

    private var cover: UIViewController? { window?.rootViewController?.presentedViewController }

    /// The first field of what stands over the screen that takes text, other than a search.
    private var field: (any UIView & UITextInput)? {
        func find(_ view: UIView) -> (any UIView & UITextInput)? {
            if let field = view as? UITextField, !(field is UISearchTextField) { return field }
            if let field = view as? UITextView, field.isEditable { return field }
            return view.subviews.lazy.compactMap(find).first
        }
        return UIApplication.shared.covers.last.flatMap { find($0.view) }
    }

    private var words: String? {
        (field as? UITextField)?.text ?? (field as? UITextView)?.text
    }

    private static let track = Subtitle(id: "v-sub", fileName: "v.srt", role: .narration, label: "Narration", cues: 3)

    private static func question() throws -> UiAsking {
        let ask = JSON.object([
            "title": "Answer", "fields": .array([.object(["id": "why", "label": "Why", "max": 200])]),
        ])
        return UiAsking(ask: try XCTUnwrap(UiAsk(kit: ask)), item: nil)
    }

    private func type(_ text: String, after: String = "") async throws {
        let ready = await wait { self.field?.window != nil }
        XCTAssertTrue(ready)
        let field = try XCTUnwrap(field)
        field.becomeFirstResponder()
        field.insertText(text)
        let typed = await wait { self.words == after + text }
        XCTAssertTrue(typed)
    }

    /// A sheet's state goes back to closed as UIKit closes it, which isim does not do: there it comes up again.
    private func needsStateReset(_ nest: Nest) async throws {
        nest.first = true
        _ = await wait(Self.isim ? 3 : 30) { self.cover != nil && self.cover?.isBeingPresented == false }
        window?.rootViewController?.dismiss(animated: true, completion: nil)
        try await wait(orSkipOnIsim: "isim leaves the state of a sheet UIKit closed") { !nest.first }
        _ = await wait { self.cover == nil }
    }

    /// Each sheet and screen the app's root opens.
    func testALinkClosesWhatStandsOverTheChats() async throws {
        let model = await synced()
        try show(RootView(), model)
        let asks: [(String, () -> Void, () -> Bool)] = [
            ("search", { model.openSearch() }, { model.searchOpen }),
            ("terminal", { model.inspect(topic: "t-lead") }, { model.inspection != nil }),
            ("new agent", { model.newAgentAsk = NewAgentAsk(project: nil, draft: nil) }, { model.newAgentAsk != nil }),
            ("forward", { model.forwardAsk = ForwardAsk(draft: "Hello") }, { model.forwardAsk != nil }),
        ]
        for (index, (name, open, stands)) in asks.enumerated() {
            open()
            let up = await wait { self.cover != nil }
            XCTAssertTrue(up, name)
            let topic = index.isMultiple(of: 2) ? "t-coach" : "t-lead"
            model.openLink(.topic(topic))
            XCTAssertEqual(model.path, [.topic(topic)], name)
            let closed = await wait { self.cover == nil }
            XCTAssertTrue(closed, name)
            XCTAssertFalse(stands(), name)
        }
    }

    /// A sheet a view opens from its own state closes too, with what stands on it, and can open again.
    func testALinkClosesASheetOnASheet() async throws {
        let model = await synced()
        let nest = Nest()
        try show(NestView(nest: nest), model)
        try await needsStateReset(nest)
        for _ in 0..<2 {
            nest.first = true
            let first = await wait { self.cover != nil }
            XCTAssertTrue(first)
            nest.second = true
            let second = await wait { self.cover?.presentedViewController != nil }
            XCTAssertTrue(second)
            model.show(.topic("t-coach"))
            let closed = await wait { self.cover == nil && !nest.first && !nest.second }
            XCTAssertTrue(closed)
        }
    }

    /// Tapped as a sheet still comes up, it closes that one as well.
    func testALinkClosesASheetStillComingUp() async throws {
        let model = await synced()
        let nest = Nest()
        try show(NestView(nest: nest), model)
        try await needsStateReset(nest)
        nest.first = true
        let coming = await wait { self.cover != nil }
        XCTAssertTrue(coming)
        model.show(.topic("t-coach"))
        let closed = await wait { self.cover == nil && !nest.first }
        XCTAssertTrue(closed)
    }

    /// A link in a sheet to a reply of the chat beneath it shows that chat.
    func testAReferenceToTheChatBeneathClosesTheSheet() async throws {
        let model = await synced()
        let refs = try XCTUnwrap(model.state.messages["t-lead"]?.first { $0.refs != nil && $0.from == .agent }?.refs)
        let nest = Nest()
        try show(NestView(nest: nest), model)
        try await needsStateReset(nest)
        model.show(.topic("t-running"))
        nest.first = true
        let up = await wait { self.cover != nil }
        XCTAssertTrue(up)
        await model.openReference(try XCTUnwrap(Reference(link: refs[0].link)), refs: refs, from: "t-running")
        let closed = await wait { self.cover == nil }
        XCTAssertTrue(closed)
        XCTAssertEqual(model.path, [.topic("t-running")])
        XCTAssertEqual(model.referenceTarget?.topic, "t-running")
    }

    /// What a page or a link opens over the screen comes up in place of a sheet that stands there.
    func testALinkToASheetOpensItInPlaceOfAnother() async throws {
        let model = await synced()
        let nest = Nest()
        try show(NestView(nest: nest), model)
        try await needsStateReset(nest)
        try show(RootView(), model)
        model.openSearch()
        let up = await wait { self.cover != nil }
        XCTAssertTrue(up)
        let search = cover
        model.follow(.navigate("new_agent", ["draft": "From a page"]), plugin: "dashboard")
        let opened = await wait { self.cover != nil && self.cover !== search && self.words == "From a page" }
        XCTAssertTrue(opened)
        XCTAssertFalse(model.searchOpen)
        model.closeCovers { model.openSearch("lead") }
        let searching = await wait { self.words == "lead" }
        XCTAssertTrue(searching)
    }

    /// The owner opened a sheet while a tapped push waited for its chat: it stays.
    func testAPushWaitingForItsChatLeavesASheetOpenedMeanwhile() async throws {
        let model = await synced()
        let nest = Nest()
        try show(NestView(nest: nest), model)
        for before in [false, true] {
            model.path = []
            nest.first = before
            if before {
                let up = await wait { self.cover != nil }
                XCTAssertTrue(up)
            }
            model.openPush(["topic": "t-later", "message": "1"])
            nest.first = true
            let up = await wait { self.cover != nil }
            XCTAssertTrue(up)
            let from = try XCTUnwrap(model.pendingPush?.from)
            XCTAssertEqual(model.stayed(from), before)
            nest.first = false
            let down = await wait { self.cover == nil }
            XCTAssertTrue(down)
            XCTAssertTrue(model.stayed(from))
        }
        model.pendingPush?.expiry.cancel()
        model.pendingPush = nil
    }

    /// Closing one of two sheets that stood as a push was tapped is not going elsewhere: its chat still opens.
    func testAPushStillOpensAfterTheOwnerClosedASheetThatStoodThen() async throws {
        let model = await synced()
        try show(Text("Screen"), model)
        let screen = try XCTUnwrap(window?.rootViewController)
        let (lower, upper) = (UIViewController(), UIViewController())
        screen.present(lower, animated: false, completion: nil)
        lower.present(upper, animated: false, completion: nil)
        let up = await wait { lower.presentedViewController === upper }
        XCTAssertTrue(up)
        model.openPush(["topic": "t-later", "message": "1"])
        lower.dismiss(animated: false, completion: nil)
        let one = await wait { lower.presentedViewController == nil }
        XCTAssertTrue(one)
        XCTAssertTrue(model.stayed(try XCTUnwrap(model.pendingPush?.from)))
        model.pendingPush = (PushTarget(topic: "t-coach", fleetKey: nil), try XCTUnwrap(model.pendingPush?.from), Task {})
        model.openPendingPush()
        XCTAssertEqual(model.path, [.topic("t-coach")])
        let closed = await wait { self.cover == nil }
        XCTAssertTrue(closed)
    }

    /// A new agent's chat, listed only later, opens unless the owner went elsewhere or opened a sheet meanwhile.
    func testANewAgentsChatLeavesTheOwnerWhoWentElsewhere() async throws {
        let model = await synced()
        try show(Text("Screen"), model)
        let screen = try XCTUnwrap(window?.rootViewController)
        for leaves in ["stays", "screen", "sheet"] {
            model.path = []
            model.opening = ("t-coach", model.here())
            if leaves == "screen" { model.path = [.settings] }
            if leaves == "sheet" { screen.present(UIViewController(), animated: false, completion: nil) }
            model.openCreated()
            XCTAssertNil(model.opening, leaves)
            XCTAssertEqual(model.path, leaves == "stays" ? [.topic("t-coach")] : leaves == "screen" ? [.settings] : [], leaves)
            XCTAssertEqual(cover != nil, leaves == "sheet", leaves)
            screen.dismiss(animated: false, completion: nil)
        }
    }

    /// Command mode, talking to the Master and a page's way home close what stands there; so do alerts and pictures close.
    func testWhateverALinkOpensClosesWhatStandsThere() async throws {
        let model = await synced()
        try show(Text("Screen"), model)
        let screen = try XCTUnwrap(window?.rootViewController)
        let picture = UIViewController()
        picture.modalPresentationStyle = .fullScreen
        let covers = [
            UIAlertController(title: "Alert", message: nil, preferredStyle: .alert),
            UIAlertController(title: "Dialog", message: nil, preferredStyle: .actionSheet), picture, UIViewController(),
        ]
        covers[1].popoverPresentationController?.sourceView = screen.view
        let links: [() -> Void] = [
            { model.show(.topic("t-coach")) }, { model.openCommand() }, { model.openVoice(topic: nil) },
            { model.follow(.navigate("home", [:]), plugin: "dashboard") },
        ]
        // Nothing listens: only what closes is looked at.
        model.offersKnown = false
        for (index, open) in links.enumerated() {
            screen.present(covers[index], animated: false, completion: nil)
            let up = await wait { self.cover != nil }
            XCTAssertTrue(up, "\(index)")
            open()
            let closed = await wait { self.cover == nil }
            XCTAssertTrue(closed, "\(index)")
        }
        model.forgetAsked()
    }

    /// Of two links opened one after the other, the later one's screen shows.
    func testOnlyTheLaterOfTwoLinksOpens() async throws {
        let model = await synced()
        try show(Text("Screen"), model)
        let screen = try XCTUnwrap(window?.rootViewController)
        var opened: [String] = []
        screen.present(UIViewController(), animated: true, completion: nil)
        model.closeCovers { opened.append("first") }
        model.closeCovers { opened.append("second") }
        try await wait(orSkipOnIsim: "isim does not say a sheet stands") { !opened.isEmpty }
        try? await Task.sleep(for: .milliseconds(200))
        XCTAssertEqual(opened, ["second"])
    }

    /// A form the owner sent or cancelled keeps nothing as a link comes while it goes.
    func testACancelledFormKeepsNothing() async throws {
        let model = await synced()
        let nest = Nest()
        nest.form = AnyView(TaskEditor(target: .new(nil), zone: "UTC").environment(model))
        try show(NestView(nest: nest), model)
        nest.first = true
        try await type("x1")
        nest.first = false
        try await wait(orSkipOnIsim: "isim does not say a sheet is closing") { self.cover?.isBeingDismissed == true }
        model.show(.topic("t-coach"))
        let closed = await wait { self.cover == nil }
        XCTAssertTrue(closed)
        nest.first = true
        let again = await wait { self.field?.window != nil }
        XCTAssertTrue(again)
        try? await Task.sleep(for: .milliseconds(200))
        XCTAssertEqual(words ?? "", "")
    }

    /// What was typed for an agent not started stays when the form is closed by hand, and after the app ends.
    func testANewAgentsWordsStayUntilItStarts() async throws {
        func open(_ model: AppModel) throws -> Nest {
            let nest = Nest()
            nest.form = AnyView(NewChatScreen().environment(model))
            try show(NestView(nest: nest), model)
            nest.first = true
            return nest
        }
        let model = await synced()
        let nest = try open(model)
        try await type("Plan the trip")
        nest.first = false
        let closed = await wait { self.cover == nil }
        XCTAssertTrue(closed)
        nest.first = true
        let back = await wait { self.words == "Plan the trip" }
        XCTAssertTrue(back, "opened again")
        window?.isHidden = true
        let next = await synced()
        _ = try open(next)
        let kept = await wait { self.words == "Plan the trip" }
        XCTAssertTrue(kept, "after a relaunch")
        window?.isHidden = true
        _ = next.forms.send(FormDrafts.newAgent)
        _ = try open(next)
        let up = await wait { self.field?.window != nil }
        XCTAssertTrue(up)
        try? await Task.sleep(for: .milliseconds(200))
        XCTAssertEqual(words ?? "", "", "one on its way is offered to no other form")
    }

    /// A page's words come before what was typed, and are no draft themselves.
    func testAPagesWordsJoinAKeptDraft() async throws {
        XCTAssertEqual(NewChatScreen.opening(nil, kept: "left"), "left")
        XCTAssertEqual(NewChatScreen.opening("Page: ", kept: " "), "Page: ")
        XCTAssertEqual(NewChatScreen.opening("Page: ", kept: "left"), "Page: left")
        XCTAssertEqual(NewChatScreen.opening("Page: ", kept: "Page: left"), "Page: left")
        let model = await synced()
        let nest = Nest()
        nest.form = AnyView(NewChatScreen(draft: "Page: ").environment(model))
        try show(NestView(nest: nest), model)
        try await needsStateReset(nest)
        for typed in ["", "x1"] {
            nest.first = true
            let up = await wait { self.words == "Page: " }
            XCTAssertTrue(up, typed)
            if !typed.isEmpty { try await type(typed, after: "Page: ") }
            model.show(.topic("t-coach"))
            let closed = await wait { self.cover == nil && !nest.first }
            XCTAssertTrue(closed, typed)
        }
        nest.form = AnyView(NewChatScreen().environment(model))
        nest.first = true
        let back = await wait { self.words == "Page: x1" }
        XCTAssertTrue(back)
    }

    /// A form a link left standing holds its words itself: none come back to another.
    func testAFormThatStaysGivesNothingBack() {
        let forms = FormDrafts()
        let (stays, went) = (UUID(), UUID())
        forms.opened(stays, "note") { "half" }
        forms.opened(went, "task") { "Buy milk" }
        forms.keep()
        forms.closed(went)
        forms.letStanding()
        XCTAssertNil(forms.take("note", as: String.self))
        XCTAssertEqual(forms.take("task"), "Buy milk")
    }

    /// A form its owner closed while it was sent has it all again when that is refused, once.
    func testAFormClosedWhileItIsSentIsBackAfterARefusal() {
        for link in [false, true] {
            let forms = FormDrafts()
            let first = UUID()
            var closing = false
            forms.opened(first, "new agent", closing: { closing }) { "one" }
            let going = forms.send("new agent")
            if link { forms.keep() }
            closing = true
            XCTAssertFalse(forms.stands(going))
            forms.closed(first)
            forms.giveBack("one", of: going, for: "new agent")
            forms.settle(going, taken: false)
            XCTAssertEqual(forms.take("new agent"), "one")
            XCTAssertNil(forms.take("new agent", as: String.self))
        }
    }

    /// What another app shared opens its form though a link came while one was closing.
    func testWhatWasSharedOpensAfterALinkThatCameMeanwhile() async throws {
        let model = await synced()
        try show(RootView(), model)
        model.openSearch()
        _ = await wait(Self.isim ? 3 : 30) { self.cover?.isBeingPresented == false }
        XCTAssertNotNil(cover)
        model.shared = [Self.file("plan.txt")]
        model.openShared()
        model.show(.topic("t-coach"))
        let taken = await wait { model.newAgentAsk != nil && model.shared == nil }
        XCTAssertTrue(taken)
        XCTAssertEqual(model.path, [.topic("t-coach")])
    }

    /// What was shared waits while a link's own screen stands, and opens its form once that closes.
    func testWhatWasSharedOpensOnceALinksScreenCloses() async throws {
        let model = await synced()
        try show(RootView(), model)
        model.openSearch()
        try await wait(orSkipOnIsim: "isim does not say a sheet stands") { self.cover?.isBeingPresented == false }
        model.shared = [Self.file("plan.txt")]
        model.openShared()
        // The link's turn, as the search closes for the form.
        model.closeCovers { model.openSearch() }
        let stood = await wait { !model.forms.moving && model.searchOpen && self.cover?.isBeingPresented == false }
        XCTAssertTrue(stood)
        XCTAssertTrue(model.searchOpen)
        XCTAssertNotNil(model.shared)
        model.searchOpen = false
        let taken = await wait { model.newAgentAsk != nil && model.shared == nil }
        XCTAssertTrue(taken)
    }

    /// However slowly a sheet closes, and whether the form for what was shared is asked for before or after a link:
    /// the link's screen stands once it is gone, and then the form with its files.
    func testALinksScreenOutlastsASheetThatClosesSlowly() async throws {
        for formFirst in [true, false] {
            let model = await synced()
            try show(RootView(), model)
            model.openSearch()
            try await wait(orSkipOnIsim: "isim does not say a sheet stands") { self.cover?.isBeingPresented == false }
            let closing = try XCTUnwrap(cover)
            window?.layer.speed = 0.08
            if formFirst { model.shared = [Self.file("plan.txt")] }
            model.closeCovers { model.openSearch() }
            if !formFirst { model.shared = [Self.file("plan.txt")] }
            let gone = await wait { closing.presentingViewController == nil }
            XCTAssertTrue(gone)
            window?.layer.speed = 1
            let stood = await wait { model.searchOpen && self.cover?.isBeingPresented == false && self.cover !== closing }
            XCTAssertTrue(stood)
            XCTAssertNotNil(model.shared)
            model.searchOpen = false
            let taken = await wait { model.shared == nil && self.cover?.isBeingPresented == false }
            XCTAssertTrue(taken)
            XCTAssertNotNil(model.newAgentAsk)
            XCTAssertTrue(model.forms.takes(FormDrafts.newAgent))
            try await tearDown()
        }
    }

    /// A link that comes while the form for what was shared comes up closes it, and its files are kept.
    func testALinkKeepsTheFilesOfAFormStillComingUp() async throws {
        let model = await synced()
        try show(RootView(), model)
        model.shared = [Self.file("plan.txt")]
        model.openShared()
        let coming = await wait { self.cover != nil }
        XCTAssertTrue(coming)
        model.show(.topic("t-coach"))
        let settled = await wait { !model.forms.moving && (self.cover == nil || model.newAgentAsk != nil) }
        XCTAssertTrue(settled)
        XCTAssertEqual(model.path, [.topic("t-coach")])
        if model.newAgentAsk == nil { XCTAssertTrue(model.shared != nil || model.forms.take(FormDrafts.newAgent, as: Any.self) != nil) }
    }

    /// A full form leaves what is shared next whole, its words and project with it.
    func testAFullFormLeavesASharesWordsAndProjectWithItsFiles() async throws {
        let model = await synced()
        try show(NewChatScreen(), model)
        model.shared = (0..<10).map { Self.file("\($0).txt") }
        let full = await wait { model.shared == nil }
        XCTAssertTrue(full)
        (model.sharedCaption, model.sharedProject) = ("Read this", "shop")
        model.shared = [Self.file("plan.txt")]
        let said = await wait { model.toast != nil }
        XCTAssertTrue(said)
        XCTAssertEqual(model.shared?.count, 1)
        XCTAssertEqual(model.sharedCaption, "Read this")
        XCTAssertEqual(model.sharedProject, "shop")
    }

    /// A form opened as the app starts, by a share say, has its projects once connected.
    func testAFormOpenedBeforeTheConnectionReadsItsProjects() async throws {
        let model = unconnected()
        try show(NewChatScreen(), model)
        let refused = await wait { model.projectsError != nil }
        XCTAssertTrue(refused)
        model.start()
        let read = await wait { model.projectsLoaded }
        XCTAssertTrue(read)
    }

    private static func file(_ name: String) -> OutgoingAttachment {
        OutgoingAttachment(kind: .document, mime: "text/plain", data: Data("Plan".utf8), fileName: name)
    }

    /// A request written for a project stays with it in a form that names no other, and with its team.
    func testAKeptRequestGoesToItsProject() {
        XCTAssertTrue(NewChatScreen.resumes(["shop", nil, nil], in: ["shop", nil, nil], paged: true))
        XCTAssertTrue(NewChatScreen.resumes(["shop", nil, "lead"], in: [nil, nil, nil], paged: false))
        XCTAssertFalse(NewChatScreen.resumes(["shop", nil, nil], in: ["shop", nil, "lead"], paged: false))
        XCTAssertFalse(NewChatScreen.resumes(["shop", nil, nil], in: [nil, nil, nil], paged: true))
    }

    /// A kept request joins its manager's team only while the manager is there.
    func testAKeptRequestLeavesATeamWhoseManagerIsGone() async throws {
        let model = await synced()
        let topics = model.listing.topics.values
        let running = try XCTUnwrap(topics.first { $0.state != .exited }).id
        let exited = try XCTUnwrap(topics.first { $0.state == .exited }).id
        XCTAssertEqual(NewChatScreen.standing(running, in: model.listing), running)
        XCTAssertNil(NewChatScreen.standing(exited, in: model.listing))
        XCTAssertNil(NewChatScreen.standing("gone", in: model.listing))
        XCTAssertNil(NewChatScreen.standing(nil, in: model.listing))
    }

    /// A form opened anew while the first is still being sent is a form of its own.
    func testAFormOpenedWhileAnotherIsSentKeepsItsOwn() {
        let forms = FormDrafts()
        let (first, second) = (UUID(), UUID())
        forms.opened(first, "new agent") { "one" }
        let going = forms.send("new agent")
        forms.keep()
        forms.closed(first)
        XCTAssertFalse(forms.stands(going))
        forms.opened(second, "new agent") { "two" }
        forms.settle(going, taken: true)
        XCTAssertNil(forms.take("new agent", as: String.self))
        forms.keep()
        XCTAssertEqual(forms.take("new agent"), "two")
    }

    /// Where the owner was moves along with the app's own moves, whatever waits on it.
    func testWhatWaitsOutlastsTheAppsOwnMoves() async throws {
        let model = await synced()
        try show(Text("Screen"), model)
        let from = model.here()
        model.movingScreens { model.path = [.topic("t-lead")] }
        XCTAssertTrue(model.stayed(from))
        model.path = [.settings]
        XCTAssertFalse(model.stayed(from))
        let refs = try XCTUnwrap(model.state.messages["t-lead"]?.first { $0.refs != nil && $0.from == .agent }?.refs)
        // Not known by this message: asked of the server, as the owner goes elsewhere.
        model.path = [.topic("t-lead")]
        let waiting = model.tapped.allObjects.count
        async let opened: Void = model.openReference(try XCTUnwrap(Reference(link: refs[0].link)), from: "t-lead")
        for _ in 0..<1000 where model.tapped.allObjects.count == waiting { await Task.yield() }
        model.path = [.settings]
        try await opened
        XCTAssertEqual(model.path, [.settings])
    }

    /// A quick voice note a link closed waits unsent in its chat.
    func testAVoiceNoteALinkClosedWaitsInItsChat() async throws {
        VoiceRecorder.scripted = true
        defer { VoiceRecorder.scripted = false }
        let model = await synced()
        // Whatever plays pauses as the recorder starts.
        let playing = NSObject()
        var recording = false
        SoundFocus.claim(playing) { recording = true }
        defer { SoundFocus.release(playing) }
        try show(Text("Screen").sheet(isPresented: .constant(true)) { QuickVoiceNote(topic: "t-coach", title: "Coach").environment(model) }, model)
        let started = await wait { self.cover != nil && recording }
        XCTAssertTrue(started)
        model.show(.topic("t-lead"))
        let note = model.state.messages["t-coach"]?.last
        XCTAssertEqual(note?.kind, .voice)
        XCTAssertEqual(note?.delivery, .failed)
    }

    /// The photo editor has its drawing and a text being typed again, and keeps them again.
    func testThePhotoEditorKeepsItsDrawing() async throws {
        let model = await synced()
        let nest = Nest()
        try show(NestView(nest: nest), model)
        try await needsStateReset(nest)
        let image = UIGraphicsImageRenderer(size: CGSize(width: 40, height: 40)).image { $0.fill(CGRect(x: 0, y: 0, width: 40, height: 40)) }
        let edit = PhotoEditState(base: image, shapes: [])
        model.forms.keep(
            PhotoEditor.Draft(edit: edit, history: [edit], undone: [], typing: MarkPoint(0.5, 0.5), typed: "Here"),
            for: PhotoEditor.draftName("p"))
        nest.form = AnyView(PhotoEditor(image: image, photo: "p") { _ in }.environment(model))
        nest.first = true
        let up = await wait { self.words == "Here" }
        XCTAssertTrue(up)
        model.show(.topic("t-coach"))
        let closed = await wait { self.cover == nil }
        XCTAssertTrue(closed)
        let kept = model.forms.take(PhotoEditor.draftName("p"), as: PhotoEditor.Draft.self)
        XCTAssertEqual(kept?.typed, "Here")
        XCTAssertEqual(kept?.history.count, 1)
    }

    /// A link's address half typed is there when it is asked for again.
    func testALinksAddressIsKept() async throws {
        let model = await synced()
        try show(Text("Screen"), model)
        let text = PastingTextView()
        text.frame = CGRect(x: 0, y: 0, width: 200, height: 40)
        window?.rootViewController?.view.addSubview(text)
        defer { PastingTextView.typedAddress = nil }
        text.askLink()
        try await type("example.org", after: words ?? "")
        model.show(.topic("t-coach"))
        let closed = await wait { self.cover == nil }
        XCTAssertTrue(closed)
        text.askLink()
        let back = await wait { self.words?.hasSuffix("example.org") == true }
        XCTAssertTrue(back)
    }

    /// Every form that takes words has them again when opened after a link closed it, and not after Cancel: only a
    /// new agent's stay until it starts.
    func testAFormALinkClosedKeepsWhatWasTyped() async throws {
        let model = await synced()
        let probe = Nest()
        try show(NestView(nest: probe), model)
        try await needsStateReset(probe)
        await model.refreshProjects()
        let project = try XCTUnwrap(model.projects.first { !$0.isChats })
        let forms: [(String, AnyView)] = [
            ("agent", AnyView(NewChatScreen())),
            ("schedule", AnyView(ScheduleEditor(original: nil))),
            ("task", AnyView(TaskEditor(target: .new(nil), zone: "UTC"))),
            ("project's task", AnyView(TaskEditor(target: .new("vendetta"), zone: "UTC"))),
            ("project's schedule", AnyView(ScheduleEditor(original: nil, project: "vendetta"))),
            ("cue", AnyView(CueEditSheet(editing: CueEditing(video: "v", kind: .add, track: Self.track), cues: [], done: { _ in }, cancel: {}))),
            ("rename", AnyView(Asks { RenameAlert(topic: "t-coach", title: "Coach", isPresented: $0) })),
            ("queued", AnyView(AsksQueued(card: QueuedCard(id: "q1", text: "Then deploy", waits: .queue, actions: [.edit])))),
            ("model", AnyView(AsksModel())),
            ("page's question", AnyView(UiAskSheet(node: ["p", "n"], shown: try Self.question(), close: {}, choose: { _, _, _ in }))),
            ("manager", AnyView(NewAgentSheet(manager: true))),
            ("project", AnyView(ProjectSettingsSheet(project: project))),
        ]
        for (name, form) in forms {
            let nest = Nest()
            nest.form = AnyView(form.environment(model))
            try show(NestView(nest: nest), model)
            nest.first = true
            let up = await wait { self.field?.window != nil }
            XCTAssertTrue(up, name)
            let empty = words ?? ""
            try await type("x1", after: empty)
            model.show(.topic("t-coach"))
            let closed = await wait { self.cover == nil && !nest.first }
            XCTAssertTrue(closed, name)
            nest.first = true
            let back = await wait { self.words == empty + "x1" }
            XCTAssertTrue(back, name)
            nest.first = false
            let down = await wait { self.cover == nil }
            XCTAssertTrue(down, name)
            nest.first = true
            let again = await wait { self.field?.window != nil }
            XCTAssertTrue(again, name)
            try? await Task.sleep(for: .milliseconds(200))
            XCTAssertEqual(words ?? "", name == "agent" ? "x1" : empty, name)
            nest.first = false
            let over = await wait { self.cover == nil }
            XCTAssertTrue(over, name)
            window?.isHidden = true
        }
    }

    /// A draft goes back once, to its own form, and not after the form was sent.
    func testADraftGoesBackOnceToItsForm() {
        let forms = FormDrafts()
        let (a, b) = (UUID(), UUID())
        forms.opened(a, "a") { "one" }
        forms.opened(b, "b") { nil }
        forms.keep()
        XCTAssertNil(forms.take("b", as: String.self))
        XCTAssertEqual(forms.take("a"), "one")
        XCTAssertNil(forms.take("a", as: String.self))
        forms.keep()
        // Closed by a link while it is sent: given to no other form until it is refused, or not at all.
        let going = forms.send("a")
        forms.keep()
        XCTAssertNil(forms.take("a", as: String.self))
        forms.settle(going, taken: false)
        XCTAssertEqual(forms.take("a"), "one")
        forms.settle(forms.send("a"), taken: true)
        XCTAssertNil(forms.take("a", as: String.self))
        // Sent, it goes from the screen and keeps nothing more, though it is drawn again meanwhile.
        forms.opened(a, "a") { "one" }
        forms.keep()
        XCTAssertNil(forms.take("a", as: String.self))
        var closing = false
        forms.opened(b, "b", closing: { closing }) { "two" }
        forms.keep()
        XCTAssertEqual(forms.take("b"), "two")
        closing = true
        forms.keep()
        XCTAssertNil(forms.take("b", as: String.self))
        forms.closed(a)
        forms.keep()
        XCTAssertNil(forms.take("a", as: String.self))
    }
}

@MainActor @Observable
private final class Nest {
    var first = false
    var second = false
    var form = AnyView(Text("First"))
}

private struct NestView: View {
    @Bindable var nest: Nest

    var body: some View {
        Text("Screen").sheet(isPresented: $nest.first) {
            nest.form.sheet(isPresented: $nest.second) { Text("Second") }
        }
    }
}

/// A sheet whose question an alert asks at once.
private struct Asks<Ask: ViewModifier>: View {
    let ask: (Binding<Bool>) -> Ask
    @State private var shown = false

    var body: some View { Text("Asks").modifier(ask($shown)).onAppear { shown = true } }
}

private struct AsksModel: View {
    @State private var typed = TypedModel()

    var body: some View {
        Asks { TypesModel(title: "Other model", harness: "Claude", typed: $typed, isPresented: $0) { _ in } }
    }
}

private struct AsksQueued: View {
    let card: QueuedCard
    @State private var editing: QueuedCard?

    var body: some View {
        Text("Asks").modifier(EditsQueued(topic: "t-coach", editing: $editing)).onAppear { editing = card }
    }
}
