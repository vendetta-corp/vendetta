import AVFoundation
import MuxscopeKit
import Observation
import SwiftUI
import UIKit
import UniformTypeIdentifiers
import XCTest

@testable import Muxscope

/// Every async test also throws: isim's XCTest retains an error argument from
/// each async test's completion, which a non-throwing test never passes, so
/// the run crashed now and then on whatever that register held.
@MainActor
final class AppModelTests: XCTestCase {
    var directory: URL!

    override func setUp() {
        directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
    }

    override func tearDown() {
        try? FileManager.default.removeItem(at: directory)
    }

    func model(paired: Bool = true, paths: PathSource? = nil) -> AppModel {
        AppModel(
            factory: MockServer(),
            keychain: MemoryCredentialStore(
                paired ? StoredCredentials(server: URL(string: "wss://mock.invalid/v1")!, token: MockServer.token, device: "d") : nil),
            persistence: StatePersistence(url: directory.appendingPathComponent("state.json")),
            blobs: BlobCache(directory: directory.appendingPathComponent("blobs"), kept: directory.appendingPathComponent("kept")),
            paths: paths)
    }

    /// A network the test changes by hand.
    @MainActor
    final class FakePaths: PathSource {
        var changed: (@MainActor (NetworkPath) -> Void)?
        func start(_ changed: @escaping @MainActor (NetworkPath) -> Void) { self.changed = changed }
    }

    /// The network coming back or moving to another interface replaces the
    /// link at once; the first report and a lost network do not.
    func testANetworkChangeReconnectsAtOnce() async throws {
        let paths = FakePaths()
        let model = model(paths: paths)
        model.start()
        _ = await wait { model.isOnline && model.synced }
        let wifi = NetworkPath(satisfied: true, interfaces: ["en0", "utun3"])
        paths.changed?(wifi)
        let first = try XCTUnwrap(MockSocket.live)
        try await Task.sleep(nanoseconds: 300_000_000)
        XCTAssertTrue(MockSocket.live === first, "the first report only says how things are")
        paths.changed?(NetworkPath(satisfied: false, interfaces: []))
        try await Task.sleep(nanoseconds: 300_000_000)
        XCTAssertTrue(MockSocket.live === first, "nothing to reconnect over")
        paths.changed?(NetworkPath(satisfied: true, interfaces: ["pdp_ip0", "utun3"]))
        let replaced = await wait { MockSocket.live !== first && model.isOnline }
        XCTAssertTrue(replaced, "back on another interface: a fresh link at once")
    }

    func wait(_ timeout: TimeInterval = 5, _ check: @escaping () -> Bool) async -> Bool {
        let deadline = Date().addingTimeInterval(timeout)
        while Date() < deadline {
            if check() { return true }
            try? await Task.sleep(nanoseconds: 20_000_000)
        }
        return check()
    }

    func testConnectsAndLoadsTheTree() async throws {
        let model = model()
        model.start()
        let online = await wait { model.isOnline }
        XCTAssertTrue(online)
        let tree = model.state.tree()
        XCTAssertEqual(tree.master?.id, "t-master")
        XCTAssertEqual(Set(tree.sections.map(\.title)), ["muxscope", "shop", "peak-coach", "groceries", "legacy"])
        // An agent in a project machine names it; local agents have none.
        XCTAssertEqual(model.state.topics["t-grocery"]?.machine, WireAgentMachine(name: "groceries", state: .running))
        XCTAssertNil(model.state.topics["t-running"]?.machine)
        // A running chat carries the tool calls in flight, newest current.
        let running = model.state.topics["t-running"]?.currentTool
        XCTAssertEqual(running?.call, ToolCall(name: "Bash", detail: "cargo test -p scheduler retry -- --test-threads=1"))
        XCTAssertEqual(running?.others, 1)
        // One thinking after a call keeps it, done.
        XCTAssertEqual(model.state.topics["t-thinking"]?.currentTool?.call, ToolCall(name: "Read", detail: "src/cart/totals.ts", done: true))
        XCTAssertNil(model.state.topics["t-master"]?.currentTool)
    }

    func testASendRefusedForAStoppedMachineSaysWhyAndIsNotSentAgain() async throws {
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        model.send(text: "Restock coffee", topic: "t-pantry")
        let refused = await wait {
            model.state.messages["t-pantry"]?.contains { $0.text == "Restock coffee" && $0.delivery == .failed } == true
        }
        XCTAssertTrue(refused)
        let message = try XCTUnwrap(model.state.messages["t-pantry"]?.last { $0.text == "Restock coffee" })
        XCTAssertEqual(message.refusal, .stopped)
        XCTAssertEqual(message.error, MockSocket.machineStopped)
        XCTAssertFalse(message.offersSendAgain)
        model.resend(message)
        XCTAssertEqual(model.state.messages["t-pantry"]?.filter { $0.text == "Restock coffee" }.count, 1)
    }

    func testSendingConfirmsDeliveryAndShowsTheReply() async throws {
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        model.send(text: "hello", topic: "t-running")
        let accepted = await wait {
            model.state.messages["t-running"]?.contains { $0.from == .owner && $0.text == "hello" && $0.delivery == .accepted } == true
        }
        XCTAssertTrue(accepted)
        let replied = await wait { model.state.messages["t-running"]?.contains { $0.text == "Got it: **hello**" } == true }
        XCTAssertTrue(replied)
        XCTAssertEqual(model.state.messages["t-running"]?.filter { $0.text == "hello" }.count, 1)
    }

    /// An edit in one chat, as a streaming reply or a prompt's receipt,
    /// changes that chat's feed and nothing other chats or the lists read, so
    /// only the views showing it redraw.
    func testAnEditChangesOnlyItsChatsFeed() async throws {
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        model.send(text: "hello", topic: "t-running")
        let replied = await wait { model.state.messages["t-running"]?.contains { $0.text == "Got it: **hello**" } == true }
        XCTAssertTrue(replied)
        let running = model.feed("t-running")
        XCTAssertEqual(running.messages, model.state.messages["t-running"])
        let summary = ChatSummary(model.state, topic: "t-running")
        XCTAssertEqual(running.latest, summary.latest)
        XCTAssertEqual(running.topic?.id, summary.topic?.id)
        XCTAssertEqual(running.unread, summary.unread)
        XCTAssertEqual(model.listing, Listing(model.state))
        final class Changed: @unchecked Sendable { var names: Set<String> = [] }
        let changed = Changed()
        func watch(_ name: String, _ read: @escaping () -> Void) {
            withObservationTracking(read) { changed.names.insert(name) }
        }
        watch("running") { _ = running.messages }
        for (name, feed) in [("master", model.feed("t-master")), ("root", model.feed(nil))] {
            watch(name) {
                _ = feed.messages
                _ = feed.topic
                _ = feed.latest
                _ = feed.unread
                _ = feed.queued
            }
        }
        watch("listing") { _ = model.listing }
        watch("synced") { _ = model.synced }
        // The prompt's receipt arrives as an edit, 1.5 s after it was sent.
        let read = await wait {
            model.state.messages["t-running"]?.contains { $0.text == "hello" && $0.receipt == .read } == true
        }
        XCTAssertTrue(read)
        XCTAssertEqual(changed.names, ["running"])
        XCTAssertEqual(model.unreadCount, model.state.totalUnread)
        model.markRead("t-question")
        XCTAssertEqual(model.unreadCount, model.state.totalUnread)
        XCTAssertEqual(running.messages, model.state.messages["t-running"])
        XCTAssertEqual(model.listing, Listing(model.state))
    }

    /// Counts the updates that would redraw a view reading what `read`
    /// reads, as SwiftUI tracks a body: once per change, then again.
    @MainActor
    final class Redraws {
        private(set) var count = 0
        private let read: @MainActor () -> Void

        init(_ read: @escaping @MainActor () -> Void) {
            self.read = read
            watch()
        }

        private func watch() {
            withObservationTracking(read) {
                Task { @MainActor [weak self] in
                    self?.count += 1
                    self?.watch()
                }
            }
        }
    }

    /// A working agent's turn redraws its own chat and row, not the chat
    /// list, other rows, or other chats; every view that read the whole
    /// state used to redraw on each of its updates.
    func testAStreamingTurnRedrawsOnlyItsOwnChat() async throws {
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        let running = model.feed("t-running"), master = model.feed("t-master")
        let state = Redraws { _ = model.state }
        let list = Redraws {
            _ = model.listing
            _ = model.synced
        }
        let runningRow = Redraws {
            _ = running.latest
            _ = running.unread
        }
        let masterRow = Redraws {
            _ = master.latest
            _ = master.unread
        }
        func chat(_ feed: ChatFeed) -> Redraws {
            Redraws {
                _ = feed.messages
                _ = feed.topic
                _ = feed.unread
                _ = feed.queued
                _ = model.synced
            }
        }
        let runningChat = chat(running), masterChat = chat(master)
        let toolLine = Redraws { _ = running.currentTool }
        let updates = 20
        await MockSocket.live?.streamTurn(in: "t-running", updates: updates)
        let streamed = await wait {
            model.state.messages["t-running"]?.last?.responses?.count == updates
                && model.state.topics["t-running"]?.tools.first?.detail == "cargo test step \(updates - 1)"
        }
        XCTAssertTrue(streamed)
        try? await Task.sleep(nanoseconds: 200_000_000)
        print("redraws over \(updates) updates: state \(state.count), list \(list.count), row \(runningRow.count), other row \(masterRow.count), chat \(runningChat.count), other chat \(masterChat.count), tool line \(toolLine.count)")
        XCTAssertEqual(state.count, 2 * updates)
        // The new turn's first update moves its chat up the list; nothing else does.
        XCTAssertLessThanOrEqual(list.count, 1)
        XCTAssertEqual(masterRow.count, 0)
        XCTAssertEqual(masterChat.count, 0)
        // Each edit changes the row's preview and the chat; tool calls change
        // only the working bar, which reads them.
        XCTAssertLessThanOrEqual(runningRow.count, updates)
        XCTAssertGreaterThan(runningRow.count, 0)
        XCTAssertLessThanOrEqual(runningChat.count, updates + 1)
        XCTAssertGreaterThan(runningChat.count, 0)
        XCTAssertLessThanOrEqual(toolLine.count, 2 * updates)
        XCTAssertEqual(running.messages, model.state.messages["t-running"])
        XCTAssertEqual(model.unreadCount, model.state.totalUnread)
        var topic = model.state.topics["t-running"]
        XCTAssertEqual(running.tools, topic?.tools)
        XCTAssertEqual(running.currentTool?.call, topic?.currentTool?.call)
        topic?.tools = []
        XCTAssertEqual(running.topic, topic)
        XCTAssertEqual(model.listing, Listing(model.state))
    }

    /// Keeping a chat or a history entry goes through the worker; the chat's
    /// topic event and the next history read bring it, and a kept stopped
    /// conversation no longer counts down to its deletion.
    func testKeepingAChatOrAHistoryEntryGoesThroughTheWorker() async throws {
        let seeded = MockSocket.kept
        defer { MockSocket.kept = seeded }
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        // The stopped chat counts down; the live ones and the Master do not.
        let docs = try XCTUnwrap(model.state.topics["t-docs"])
        XCTAssertFalse(docs.kept)
        XCTAssertEqual(deletesIn(docs.deletesMs), "Deletes in 1d")
        XCTAssertNil(model.state.topics["t-running"]?.deletesMs)
        XCTAssertNil(model.state.topics["t-master"]?.deletesMs)
        XCTAssertTrue(ChatAction.menu(for: docs, interrupt: false, pinned: false).joined().contains(.keep))
        XCTAssertFalse(ChatAction.menu(for: model.state.topics["t-master"]!, interrupt: false, pinned: false).joined().contains(.keep))

        await model.setKept(topic: "t-docs", true)
        let kept = await wait { model.state.topics["t-docs"]?.kept == true }
        XCTAssertTrue(kept)
        XCTAssertNil(model.state.topics["t-docs"]?.deletesMs)
        XCTAssertEqual(model.feed("t-docs").topic?.kept, true)
        XCTAssertEqual(model.listing.topics["t-docs"]?.kept, true)
        XCTAssertEqual(model.toast?.text, "Keeping Docs pass")
        XCTAssertTrue(model.keeping.isEmpty)

        // History: the coach is kept already; an entry without a chat keeps by its key.
        await model.refreshHistory()
        let coach = try XCTUnwrap(model.history.first { $0.conversationKey == "conv-coach" })
        XCTAssertTrue(coach.kept)
        XCTAssertNil(coach.deletesMs)
        let tesla = try XCTUnwrap(model.history.first { $0.conversationKey == "conv-tesla" })
        XCTAssertEqual(deletesIn(model.shown(tesla).deletesMs), "Deletes soon")
        await model.setKept(tesla, true)
        XCTAssertEqual(model.toast?.text, "Keeping Tesla news research")
        XCTAssertTrue(MockSocket.kept.contains("conv-tesla"))
        let reread = await wait { model.history.first { $0.conversationKey == "conv-tesla" }?.kept == true }
        XCTAssertTrue(reread)
        await model.setKept(coach, false)
        let unkept = await wait { model.history.first { $0.conversationKey == "conv-coach" }?.deletesMs != nil }
        XCTAssertTrue(unkept)
        XCTAssertEqual(model.toast?.text, "No longer keeping Personal coach")
        // An entry with a chat here keeps through its chat, and shows its chat's newer state.
        let docsEntry = try XCTUnwrap(model.history.first { $0.topic == "t-docs" })
        XCTAssertTrue(model.shown(docsEntry).kept)
        await model.setKept(docsEntry, false)
        let back = await wait { model.state.topics["t-docs"]?.deletesMs != nil }
        XCTAssertTrue(back)
        XCTAssertFalse(model.shown(docsEntry).kept)
    }

    /// Prompts the owner did not send arrive with their sender, are never the
    /// owner's to track, and start their own run.
    func testPromptsSomeoneElseSentCarryTheirSender() async throws {
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        let update = try XCTUnwrap(model.state.messages["t-lead"]?.first { $0.origin != nil })
        XCTAssertEqual(update.origin?.title, "Team update")
        XCTAssertEqual(update.format, .markdown)
        XCTAssertNil(update.delivery)
        XCTAssertNil(update.receipt)
        XCTAssertFalse(update.isOwn)
        let brief = try XCTUnwrap(model.state.messages["t-running"]?.first { $0.origin != nil })
        XCTAssertTrue(brief.origin!.label == ("From", "Release lead"))
        XCTAssertEqual(brief.origin?.topic, "t-lead")
        XCTAssertEqual(model.state.messages["t-coach"]?.first { $0.origin != nil }?.origin?.title, "Schedule morning-training")
        XCTAssertEqual(model.state.messages[ChatState.rootKey]?.first { $0.origin != nil }?.origin?.title, "Dictation")
        // The owner's own prompt right after is its own run.
        model.send(text: "Hold off until the tests are green", topic: "t-lead")
        let mine = try XCTUnwrap(model.state.messages["t-lead"]?.last { $0.isOwn })
        XCTAssertFalse(ChatView.sameRun(update, mine))
        // Resend shows only for the owner's dropped prompts; this one never has a receipt.
        XCTAssertNil(model.state.messages["t-lead"]?.first { $0.id == update.id }?.receipt)
    }

    /// A turn streams as `progress` events on the revision before; one lost on
    /// the way makes the app ask for the message once, hold the next events,
    /// and end where the server is, touching no other chat's feed.
    func testAStreamedTurnRecoversALostUpdateWithOneRequest() async throws {
        defer { MockSocket.copyRequests = [] }
        MockSocket.copyRequests = []
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        let master = Redraws {
            _ = model.feed("t-master").messages
            _ = model.feed("t-master").latest
        }
        let list = Redraws { _ = model.listing }
        let updates = 12
        await MockSocket.live?.streamTurn(in: "t-running", updates: updates, missing: 5)
        let caught = await wait {
            model.state.messages["t-running"]?.last { $0.format == .progress && $0.revision > 0 }?.responses?.count == updates
        }
        XCTAssertTrue(caught)
        let turn = try XCTUnwrap(model.state.messages["t-running"]?.last { $0.format == .progress && $0.revision > 0 })
        // Where the server is: its revision, whatever clock value that is.
        XCTAssertEqual(turn.revision, MockSocket.copies[turn.id]?["rev"].number.map { UInt64($0) })
        XCTAssertEqual(turn.responses?.count, updates)
        XCTAssertEqual(turn.same?.count, updates)
        XCTAssertEqual(MockSocket.copyRequests, [turn.id])
        XCTAssertEqual(model.state.awaitingCopies, 0)
        XCTAssertEqual(model.feed("t-running").messages, model.state.messages["t-running"])
        try? await Task.sleep(nanoseconds: 100_000_000)
        XCTAssertEqual(master.count, 0)
        XCTAssertLessThanOrEqual(list.count, 1)
    }

    func testOfflineSendsFailAndAreNeverRetriedAutomatically() async throws {
        let model = model()
        model.send(text: "while offline", topic: "t-running")
        let failed = await wait { model.state.messages["t-running"]?.last?.delivery == .failed }
        XCTAssertTrue(failed)
        model.start()
        _ = await wait { model.isOnline && model.synced }
        try? await Task.sleep(nanoseconds: 300_000_000)
        XCTAssertEqual(model.state.messages["t-running"]?.filter { $0.text == "while offline" }.count, 1)
        XCTAssertEqual(model.state.messages["t-running"]?.first { $0.text == "while offline" }?.delivery, .failed)
    }

    func testMutingGoesThroughTheWorkerAndLeavesTheBadge() async throws {
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        // Release lead started Fix flaky tests, so it started muted: its unread
        // stays in the list but not on the badge.
        XCTAssertEqual(model.state.topics["t-running"]?.muted, true)
        XCTAssertGreaterThan(model.state.unread("t-running"), 0)
        let unmutedUnread = model.state.topics.values.filter { !$0.muted }.reduce(0) { $0 + model.state.unread($1.id) }
        XCTAssertEqual(model.state.totalUnread, unmutedUnread)
        await model.setMuted(topic: "t-running", false)
        let unmuted = await wait { model.state.topics["t-running"]?.muted == false }
        XCTAssertTrue(unmuted)
        XCTAssertEqual(model.state.totalUnread, unmutedUnread + model.state.unread("t-running"))
        XCTAssertTrue(model.muting.isEmpty)
        await model.setMuted(topic: "t-coach", true)
        let muted = await wait { model.state.topics["t-coach"]?.muted == true }
        XCTAssertTrue(muted)
        await model.setMuted(topic: "t-coach", false)
        await model.setMuted(topic: "t-running", true)
    }

    func testAReferenceOpensItsChatAndTheReplyItNames() async throws {
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        let lead = try XCTUnwrap(model.state.messages["t-lead"]?.first { $0.refs != nil && $0.from == .agent })
        let refs = try XCTUnwrap(lead.refs)
        XCTAssertEqual(refs.count, 3)
        // A reply in a chat the message names: opened over the chat it was tapped in.
        model.show(.topic("t-lead"))
        await model.openReference(try XCTUnwrap(Reference(link: refs[0].link)), refs: refs, from: "t-lead")
        XCTAssertEqual(model.path, [.topic("t-lead"), .topic("t-running")])
        let findings = try XCTUnwrap(model.state.messages["t-running"]?.first { $0.anchor == MockSocket.findingsAnchor })
        XCTAssertEqual(model.referenceTarget?.message, findings.id)
        XCTAssertEqual(model.referenceTarget?.topic, "t-running")
        // A chat only history names, by its conversation's hash.
        await model.openReference(try XCTUnwrap(Reference(link: refs[1].link)), refs: refs, from: "t-running")
        XCTAssertEqual(model.path.last, .topic("t-docs"))
        XCTAssertNil(model.referenceTarget?.message)
        // A reply no longer held opens its chat at the end, and says so.
        model.toast = nil
        model.show(.topic("t-lead"))
        await model.openReference(try XCTUnwrap(Reference(link: refs[2].link)), refs: refs, from: "t-lead")
        XCTAssertEqual(model.path.last, .topic("t-running"))
        XCTAssertNil(model.referenceTarget?.message)
        XCTAssertEqual(model.toast?.isError, true)
        // Already open, the chat stays as it is and scrolls to the reply.
        await model.openReference(try XCTUnwrap(Reference(link: refs[0].link)), refs: refs, from: "t-running")
        XCTAssertEqual(model.path, [.topic("t-lead"), .topic("t-running")])
        XCTAssertEqual(model.referenceTarget?.message, findings.id)
        // From outside the app, the same link opens the chat in place of what shows.
        model.show(.topic("t-coach"))
        await model.openReference(try XCTUnwrap(Reference(link: refs[0].link)))
        XCTAssertEqual(model.path, [.topic("t-running")])
        XCTAssertEqual(model.referenceTarget?.message, findings.id)
        // A conversation no one knows opens nothing.
        model.toast = nil
        await model.openReference(try XCTUnwrap(Reference(hash: String(repeating: "ab", count: 16))))
        XCTAssertEqual(model.path, [.topic("t-running")])
        XCTAssertEqual(model.toast?.text, "That conversation is no longer in Muxscope's history")
    }

    func voiceNote() -> OutgoingAttachment {
        OutgoingAttachment(
            kind: .voice, mime: "audio/mp4", data: Data(repeating: 7, count: 2048), fileName: "voice-note.m4a", duration: 3)
    }

    /// A refused voice note stays outside the caches, through a relaunch and
    /// a cleared cache, so Send again finds it; an accepted one, once its
    /// transcript lands, moves to the caches.
    /// Voice notes run to the limit Muxscope last said, kept across launches.
    func testTheVoiceLimitIsTheServersLastWord() async throws {
        let first = model()
        XCTAssertEqual(first.voiceLimit, 300, "before Muxscope says")
        first.start()
        let said = await wait { first.voiceLimit == 900 }
        XCTAssertTrue(said)
        XCTAssertTrue(first.listing.transcription)
        first.flush()
        XCTAssertEqual(model().voiceLimit, 900, "kept for the next launch")
    }

    func testARefusedVoiceNoteIsKeptUntilAcceptedAndSendsAgainAfterARelaunch() async throws {
        let first = model()
        first.start()
        _ = await wait { first.isOnline }
        // Deploy waits on approval: the mock refuses its voice notes, as the router does.
        first.send(text: "", topic: "t-approval", attachments: [voiceNote()])
        let refused = await wait {
            first.state.messages["t-approval"]?.last { $0.kind == .voice }?.delivery == .rejected
        }
        XCTAssertTrue(refused)
        // Why follows in a second outcome, on the message and not as a notice.
        let explained = await wait {
            first.state.messages["t-approval"]?.last { $0.kind == .voice }?.reason?.contains("waiting on an approval") == true
        }
        XCTAssertTrue(explained)
        XCTAssertFalse(first.state.messages["t-approval"]?.contains { $0.from == .agent && $0.text.contains("not submitted") } ?? true)
        let note = try XCTUnwrap(first.state.messages["t-approval"]?.last { $0.kind == .voice })
        let blob = try XCTUnwrap(note.blobs.first?.id)
        XCTAssertFalse(blob.hasPrefix("local-"))
        XCTAssertTrue(first.blobs.isKept(blob), "kept until accepted")
        first.send(text: "", topic: "t-running", attachments: [voiceNote()])
        let accepted = await wait {
            first.state.messages["t-running"]?.last { $0.kind == .voice && $0.from == .owner }?.transcript != nil
        }
        XCTAssertTrue(accepted)
        let heard = try XCTUnwrap(first.state.messages["t-running"]?.last { $0.kind == .voice && $0.from == .owner }?.blobs.first?.id)
        XCTAssertNotNil(first.blobs.url(heard), "still on this device to play")
        XCTAssertFalse(first.blobs.isKept(heard), "accepted, so in the caches")
        first.flush()
        try FileManager.default.removeItem(at: directory.appendingPathComponent("blobs"))
        let second = model()
        let kept = try XCTUnwrap(second.state.messages["t-approval"]?.last { $0.kind == .voice })
        XCTAssertEqual(kept.delivery, .rejected)
        second.start()
        _ = await wait { second.isOnline }
        second.toast = nil
        second.resend(kept)
        let again = await wait {
            (second.state.messages["t-approval"]?.filter { $0.kind == .voice && $0.from == .owner }.count ?? 0) >= 2
        }
        XCTAssertTrue(again, "sent again from the kept copy")
        XCTAssertNil(second.toast)
    }

    func testAFailedVoiceNoteSurvivesARelaunchAndAClearedCacheAndSendsAgain() async throws {
        let first = model()
        first.send(text: "", topic: "t-running", attachments: [voiceNote()])
        let failed = await wait { first.state.messages["t-running"]?.last?.delivery == .failed }
        XCTAssertTrue(failed)
        first.flush()
        // The system clears the caches while the app is gone.
        try FileManager.default.removeItem(at: directory.appendingPathComponent("blobs"))
        let second = model()
        let note = try XCTUnwrap(second.state.messages["t-running"]?.last)
        XCTAssertEqual(note.kind, .voice)
        XCTAssertEqual(note.delivery, .failed)
        let local = try XCTUnwrap(note.blobs.first?.id)
        XCTAssertNotNil(second.blobs.url(local), "its audio is kept until sent or discarded")
        second.start()
        _ = await wait { second.isOnline }
        second.resend(note)
        let sent = await wait {
            second.state.messages["t-running"]?.contains { $0.kind == .voice && $0.from == .owner && $0.delivery == .accepted } == true
        }
        XCTAssertTrue(sent)
        let voices = second.state.messages["t-running"]?.filter { $0.from == .owner && $0.kind == .voice && $0.history != true } ?? []
        XCTAssertEqual(voices.count, 1, "sent once, the failed copy replaced")
        let blob = try XCTUnwrap(voices.first?.blobs.first?.id)
        XCTAssertEqual(try Data(contentsOf: XCTUnwrap(second.blobs.url(blob))), voiceNote().data, "shown from this device's copy")
        XCTAssertNil(second.blobs.url(local), "the kept copy goes once Muxscope has it")
        let kept = try FileManager.default.contentsOfDirectory(atPath: directory.appendingPathComponent("kept").path)
        XCTAssertEqual(kept, [])
    }

    func testDiscardingAFailedVoiceNoteLetsGoOfItsAudio() async throws {
        let model = model()
        model.send(text: "", topic: "t-running", attachments: [voiceNote()])
        _ = await wait { model.state.messages["t-running"]?.last?.delivery == .failed }
        let note = try XCTUnwrap(model.state.messages["t-running"]?.last)
        let local = try XCTUnwrap(note.blobs.first?.id)
        XCTAssertNotNil(model.blobs.url(local))
        model.discard(note)
        XCTAssertNil(model.blobs.url(local))
        XCTAssertFalse(model.state.messages["t-running"]?.contains { $0.clientId == note.clientId } ?? false)
    }

    func testASendTheAppEndedBeforeMuxscopeAnsweredWaitsAsUnconfirmed() throws {
        var saved = ChatState()
        saved.epoch = "mock"
        saved.addOutgoing(clientId: "c-cut", topic: "t-running", text: "Ship it")
        StatePersistence(url: directory.appendingPathComponent("state.json")).saveNow(saved)
        let model = model()
        let message = try XCTUnwrap(model.state.sent(clientId: "c-cut", in: "t-running"))
        XCTAssertEqual(message.delivery, .failed)
        XCTAssertEqual(message.error, ChatState.unconfirmed)
    }

    func testASchedulePromptsTheSameAgentOnDemandAndOpensIt() async throws {
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        model.refreshSchedules()
        _ = await wait { model.schedules != nil }
        // The mock's own: a webhook run replaced a deleted agent with Fix flaky tests.
        let watch = try XCTUnwrap(model.schedules?.schedules.first { $0.id == "flake-watch" })
        XCTAssertTrue(watch.onDemand)
        XCTAssertEqual(watch.target, .reuse)
        XCTAssertNil(watch.nextRun)
        XCTAssertEqual(watch.conversation?.conversationKey, "conv-running")
        await model.refreshHistory()
        XCTAssertEqual(model.history.first { $0.conversationKey == watch.conversation?.conversationKey }?.topic, "t-running")
        guard case .done(let history) = await model.request("schedule", "history", ["id": "flake-watch"]) else {
            return XCTFail("no history")
        }
        let runs = ScheduleRun.list(history)
        XCTAssertEqual(runs.last?.webhook, "ci-failed")
        XCTAssertEqual(runs.last?.replaced?.reason, "deleted")
        // A new one saves as the scheduler takes it: on demand, the same agent.
        var draft = Schedule(id: "standup", onDemand: true, provider: "omp", target: .reuse, cwd: "/w", tmuxSession: "w", prompt: "Go")
        guard case .done = await model.changeSchedule("create", draft.config) else { return XCTFail("refused") }
        _ = await wait { model.schedules?.schedules.contains { $0.id == "standup" } == true }
        let standup = try XCTUnwrap(model.schedules?.schedules.first { $0.id == "standup" })
        XCTAssertTrue(standup.onDemand)
        XCTAssertEqual(standup.target, .reuse)
        XCTAssertNil(standup.conversation, "no agent before its first run")
        // The scheduler refuses the same agent with a provider that cannot resume.
        draft.id = "other"
        draft.provider = "opencode"
        guard case .failed = await model.changeSchedule("create", draft.config) else { return XCTFail("accepted") }
        _ = await model.changeSchedule("delete", ["id": "standup"])
    }

    func testAPromptsReceiptGoesFromWaitingToReadAndADroppedOneResendsAsNew() async throws {
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        // The mock's Cart totals: one read, one dropped, one waiting behind the running turn.
        let cart = model.state.messages["t-thinking"]?.filter { $0.from == .owner } ?? []
        XCTAssertEqual(cart.map(\.receipt), [.read, .dropped, .waiting])
        model.send(text: "Rerun the totals", topic: "t-coach")
        let waiting = await wait { model.state.messages["t-coach"]?.last { $0.from == .owner }?.receipt == .waiting }
        XCTAssertTrue(waiting)
        let read = await wait { model.state.messages["t-coach"]?.last { $0.from == .owner }?.receipt == .read }
        XCTAssertTrue(read)
        // Slash commands are untracked.
        model.send(text: "/status", topic: "t-running")
        _ = await wait { model.state.messages["t-running"]?.contains { $0.text == "/status" && $0.delivery == .accepted } == true }
        XCTAssertNil(model.state.messages["t-running"]?.last { $0.text == "/status" }?.receipt)
        // A dropped prompt resends its text as a new message; the dropped one stays.
        model.send(text: "drop this one", topic: "t-running")
        let dropped = await wait { model.state.messages["t-running"]?.last { $0.from == .owner }?.receipt == .dropped }
        XCTAssertTrue(dropped)
        let note = try XCTUnwrap(model.state.messages["t-running"]?.last { $0.from == .owner })
        XCTAssertTrue(model.canResend(note))
        model.resendDropped(note)
        let again = await wait {
            model.state.messages["t-running"]?.filter { $0.from == .owner && $0.text == "drop this one" }.count == 2
        }
        XCTAssertTrue(again)
        XCTAssertEqual(model.state.find("t-running", id: note.id)?.receipt, .dropped)
        // Not while a question waits, where Muxscope would refuse it.
        var asked = note
        asked.topic = "t-approval"
        XCTAssertFalse(model.canResend(asked))
    }

    func testPressingAChoiceSendsThatExactButton() async throws {
        defer { MockSocket.asked = MockSocket.Asked() }
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        let message = try XCTUnwrap(model.state.messages["t-question"]?.first { $0.format == .question })
        let card = try XCTUnwrap(QuestionCard(message: message))
        model.press(card.options[0].button, on: message)
        // The router took SQLite: the second question's page follows.
        let next = await wait { self.menus(model).count == 2 }
        XCTAssertTrue(next)
        XCTAssertEqual(model.toast?.text, "Question updated.")
        XCTAssertEqual(menus(model).last.flatMap(QuestionCard.init(message:))?.step, 2)
    }

    /// The question's menus in Refactor's chat, oldest first.
    func menus(_ model: AppModel) -> [Message] {
        (model.state.messages["t-question"] ?? []).filter { $0.format == .question }
    }

    func testAnAnsweredQuestionIsResolvedMenusAndAnAnswerCard() async throws {
        defer { MockSocket.asked = MockSocket.Asked() }
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        func current() throws -> (Message, QuestionCard) {
            let menu = try XCTUnwrap(menus(model).last)
            return (menu, try XCTUnwrap(QuestionCard(message: menu)))
        }
        func press(_ text: String) throws {
            let (menu, card) = try current()
            model.press(try XCTUnwrap(card.actions.first { $0.text == text }), on: menu)
        }
        // A custom answer to the first question, typed in reply to the router's prompt.
        try press("Other / custom")
        let prompted = await wait { model.state.messages["t-question"]?.last?.replyPrompt == true }
        XCTAssertTrue(prompted)
        let prompt = try XCTUnwrap(model.state.messages["t-question"]?.last)
        model.send(text: "Redis", topic: "t-question", replyTo: prompt.id)
        _ = await wait { (try? current().1.step) == 2 }
        // Two metrics on the second, then Done and Submit on the review.
        let (second, metrics) = try current()
        model.press(metrics.options[0].button, on: second)
        model.press(metrics.options[2].button, on: second)
        _ = await wait { MockSocket.asked.metrics.count == 2 }
        try press("Done")
        _ = await wait { (try? current().1.review) == true }
        try press("Submit")
        let receipt = await wait { model.state.messages["t-question"]?.last?.answered != nil }
        XCTAssertTrue(receipt)
        // Every menu stays, resolved, and folds into one thread before the answer.
        let messages = model.state.messages["t-question"] ?? []
        XCTAssertTrue(menus(model).allSatisfy { $0.isResolvedQuestion && $0.question?.resolved == true && $0.buttons.isEmpty })
        let (shown, threads) = QuestionThread.fold(messages)
        let thread = try XCTUnwrap(threads[try XCTUnwrap(messages.last).id])
        XCTAssertEqual(thread.menus.map(\.id), menus(model).map(\.id))
        XCTAssertEqual(thread.menus.count, 3, "both pages and the review")
        XCTAssertEqual(thread.receipt?.id, messages.last?.id)
        XCTAssertEqual(thread.replies.map(\.id), [prompt.id, try XCTUnwrap(messages.first { $0.text == "Redis" }).id])
        XCTAssertEqual(thread.ending, .answered)
        XCTAssertEqual(thread.titles, ["Backend", "Metrics"])
        XCTAssertFalse(shown.contains { $0.text == "Redis" })
        let answer = try XCTUnwrap(messages.last?.answered)
        XCTAssertEqual(AnsweredQuestion.list(answer).map(\.custom), ["Redis", nil])
        XCTAssertEqual(AnsweredQuestion.list(answer).map(\.choices), [[], ["Hit rate", "Size on disk"]])
        XCTAssertEqual(model.state.topics["t-question"]?.state, .running)
    }

    func testACancelledQuestionSaysSo() async throws {
        defer { MockSocket.asked = MockSocket.Asked() }
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        let menu = try XCTUnwrap(menus(model).last)
        let card = try XCTUnwrap(QuestionCard(message: menu))
        model.press(try XCTUnwrap(card.actions.first { $0.text == "Cancel" }), on: menu)
        let cancelled = await wait { model.state.messages["t-question"]?.last?.answered?.cancelled == true }
        XCTAssertTrue(cancelled)
        XCTAssertNil(QuestionCard(message: try XCTUnwrap(model.state.find("t-question", id: menu.id))))
        let receipt = try XCTUnwrap(model.state.messages["t-question"]?.last)
        XCTAssertEqual(QuestionThread.fold(model.state.messages["t-question"] ?? []).threads[receipt.id]?.ending, .cancelled)
    }

    func testAStartedAgentsChatOpensOnceItAppears() async throws {
        defer {
            MockSocket.created = []
            MockSocket.newGroups = [:]
        }
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        let project = ProjectSession(name: "shop", cwd: "/home/me/projects/shop")
        model.path = [.project("shop")]
        let started = await model.startAgent(in: project, provider: nil)
        XCTAssertTrue(started)
        // Over the project it was started from, so going back returns there.
        let opened = await wait {
            if case .topic(let id?) = model.path.last { return id.hasPrefix("t-new-") }
            return false
        }
        XCTAssertTrue(opened)
        XCTAssertEqual(model.path.first, .project("shop"))
        XCTAssertTrue(model.startingAgents(in: "shop").isEmpty)
        // A chat opened meanwhile: the next new one only joins the list.
        let next = Task { await model.startAgent(in: project, provider: "codex") }
        _ = await wait { model.launches.all.count == 2 }
        model.path = [.topic("t-master")]
        _ = await next.value
        let arrived = await wait { model.state.topics.keys.filter { $0.hasPrefix("t-new-") }.count == 2 }
        XCTAssertTrue(arrived)
        try? await Task.sleep(nanoseconds: 200_000_000)
        XCTAssertEqual(model.path, [.topic("t-master")])
        XCTAssertTrue(model.startingAgents(in: "shop").isEmpty)
    }

    func testNewAgentsGetOptionsAndProjectsInTheServersOrderAndRunOnTheChoices() async throws {
        defer {
            MockSocket.created = []
            MockSocket.newGroups = [:]
            MockSocket.lastCreate = nil
        }
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        await model.refreshProjects()
        XCTAssertEqual(model.projects.map(\.name), MockSocket.sessions.map(\.name), "most recently used first, as the server sends them")
        let options = try XCTUnwrap(model.launchOptions)
        XCTAssertEqual(options.choices(for: "")?.provider, "claude")
        XCTAssertEqual(options.choices(for: "opencode")?.efforts, [])
        let project = ProjectSession(name: "shop", cwd: "/home/me/projects/shop")
        let started = await model.startAgent(in: project, provider: "codex", pick: LaunchPick(model: "gpt-5.5", effort: "high"))
        XCTAssertTrue(started)
        XCTAssertEqual(MockSocket.lastCreate?["model"].string, "gpt-5.5")
        XCTAssertEqual(MockSocket.lastCreate?["effort"].string, "high")
        // Left out, the provider's own; an effort the provider lacks is refused.
        _ = await model.startAgent(in: project, provider: nil)
        XCTAssertNil(MockSocket.lastCreate?["model"].string)
        XCTAssertNil(MockSocket.lastCreate?["effort"].string)
        let refused = await model.startAgent(in: project, provider: "opencode", pick: LaunchPick(effort: "high"))
        XCTAssertFalse(refused)
        XCTAssertEqual(model.toast?.isError, true)
        // A manager runs on its choices too.
        _ = await model.startAgent(in: project, provider: nil, pick: LaunchPick(model: "opus"), manager: true)
        XCTAssertEqual(MockSocket.lastCreate?["manager"], true)
        XCTAssertEqual(MockSocket.lastCreate?["model"].string, "opus")
    }

    func testPairingStoresTheIssuedToken() async throws {
        let model = model(paired: false)
        XCTAssertFalse(model.hasCredentials)
        model.pair(try XCTUnwrap(PairingLink(server: "mock.invalid", code: MockServer.code)), deviceName: "Test")
        let paired = await wait { model.hasCredentials && model.isOnline }
        XCTAssertTrue(paired)
        let bad = self.model(paired: false)
        bad.pair(try XCTUnwrap(PairingLink(server: "mock.invalid", code: "ZZZZZZZZZZZZZZZZZZZZ")), deviceName: "Test")
        let refused = await wait { bad.pairingError != nil }
        XCTAssertTrue(refused)
        XCTAssertFalse(bad.hasCredentials)
    }

    func testPhotosDownloadThroughTheBlobCache() async throws {
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        let url = await model.blobURL("b-chart")
        XCTAssertNotNil(url.flatMap { UIImage(contentsOfFile: $0.path) })
        XCTAssertNotNil(model.blobs.url("b-chart"))
    }

    func testTasksLoad() async throws {
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        model.refreshTasks()
        let loaded = await wait { model.tasks != nil }
        XCTAssertTrue(loaded)
        XCTAssertEqual(model.tasks?.tasks.first?.title, "Renew passport")
        XCTAssertEqual(model.tasks?.tasks.first?.overdue(at: Date()), true)
    }

    func testUnpairClearsCredentialsAndHistory() async throws {
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        model.unpair()
        XCTAssertFalse(model.hasCredentials)
        XCTAssertTrue(model.state.topics.isEmpty)
    }

    func testPagesPinToTheirChat() async throws {
        let saved = MockSocket.pins
        defer { MockSocket.pins = saved }
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        XCTAssertEqual(model.state.topics["t-coach"]?.pins.map(\.title), ["Training log", "Rest timer"])
        XCTAssertEqual(model.state.topics["t-running"]?.pins.map(\.title), ["Retry race"])
        let retry = PageRef(blob: "page-retry", title: "Retry race", page: nil)
        let pinned = await model.pin(retry, topic: "t-coach")
        XCTAssertTrue(pinned)
        let shown = await wait { model.state.topics["t-coach"]?.pins.count == 3 }
        XCTAssertTrue(shown)
        // Pinning again does nothing.
        _ = await model.pin(retry, topic: "t-coach")
        XCTAssertEqual(model.state.topics["t-coach"]?.pins.map(\.title), ["Training log", "Rest timer", "Retry race"])
        let rest = try XCTUnwrap(model.state.topics["t-coach"]?.pins[1])
        let unpinned = await model.unpin(rest, topic: "t-coach")
        XCTAssertTrue(unpinned)
        let gone = await wait { model.state.topics["t-coach"]?.pins.map(\.title) == ["Training log", "Retry race"] }
        XCTAssertTrue(gone)
        XCTAssertTrue(model.pinning.isEmpty)
    }

    func testAPageSavesAndLoadsItsState() async throws {
        let saved = MockSocket.pageState
        defer { MockSocket.pageState = saved }
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        let bridge = PageBridge(
            model: model, topic: "t-coach", page: PageRef(blob: "page-training", title: "Training log", page: "2026-10-31-training-log"))
        let stored = await bridge.receive(["muxscope": "save", "id": "1", "value": #"{"sets":[{"kg":62.5,"reps":8}]}"#])
        XCTAssertEqual(stored, PageBridge.Answer(id: "1", ok: true))
        let loaded = await bridge.receive(["muxscope": "load", "id": "2"])
        XCTAssertEqual(loaded, PageBridge.Answer(id: "2", ok: true, value: ["sets": [["kg": .number(62.5), "reps": 8]]]))
        // Neither a value too large nor one that is not JSON reaches the server.
        let large = await bridge.receive(["muxscope": "save", "id": "3", "value": "\"" + String(repeating: "x", count: 300_000) + "\""])
        XCTAssertEqual(large?.ok, false)
        let broken = await bridge.receive(["muxscope": "save", "id": "4", "value": "{"])
        XCTAssertEqual(broken?.ok, false)
        let again = await bridge.receive(["muxscope": "load", "id": "5"])
        XCTAssertEqual(again?.value, ["sets": [["kg": .number(62.5), "reps": 8]]])
    }

    func testAPageSendsOnlyRightAfterATapAndItsAlertArrivesLive() async throws {
        // Silent: tests make no sound.
        let sounds = UserDefaults.standard.object(forKey: AlertPlayer.soundsKey)
        UserDefaults.standard.set(false, forKey: AlertPlayer.soundsKey)
        defer { UserDefaults.standard.set(sounds, forKey: AlertPlayer.soundsKey) }
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        // Alerts in a snapshot are history: no notice, no sound.
        XCTAssertNotNil(model.state.messages["t-coach"]?.first { $0.alert == .alarm })
        XCTAssertNil(model.alertNotice)
        let bridge = PageBridge(
            model: model, topic: "t-coach", page: PageRef(blob: "page-training", title: "Training log", page: "2026-10-31-training-log"))
        var sent: [String] = []
        bridge.onSent = { sent.append($0) }
        let untapped = await bridge.receive(["muxscope": "send", "id": "1", "text": "Dips: 12, 10"])
        XCTAssertEqual(untapped?.ok, false)
        bridge.gesture(at: Date().addingTimeInterval(-6))
        let late = await bridge.receive(["muxscope": "send", "id": "2", "text": "Dips: 12, 10"])
        XCTAssertEqual(late?.ok, false)
        XCTAssertEqual(sent, [])
        XCTAssertFalse(model.state.messages["t-coach"]?.contains { $0.text == "Dips: 12, 10" } ?? true)

        bridge.gesture()
        let accepted = await bridge.receive(["muxscope": "send", "id": "3", "text": "Dips: 12, 10"])
        XCTAssertEqual(accepted, PageBridge.Answer(id: "3", ok: true))
        XCTAssertEqual(sent.count, 1)
        let message = try XCTUnwrap(model.state.sent(clientId: sent[0], in: "t-coach"))
        XCTAssertEqual(message.text, "Dips: 12, 10")
        XCTAssertEqual(message.page, "Training log")
        XCTAssertFalse(message.id.hasPrefix("local-"))

        // The older reply handler sends too, and answers nothing.
        bridge.gesture()
        let reply = await bridge.receive(["reply": "Starting my next set"])
        XCTAssertNil(reply)
        let replied = await wait {
            model.state.messages["t-coach"]?.contains { $0.from == .owner && $0.text == "Starting my next set" && $0.page == "Training log" } == true
        }
        XCTAssertTrue(replied)

        // The agent answers, then its alert arrives live and shows over the chat list.
        let answered = await wait(8) {
            PageReply(model.state.replies(after: message.id, in: "t-coach")).isReply
        }
        XCTAssertTrue(answered)
        let alerted = await wait(12) { model.alertNotice?.message.text == "Rest is over: start your next set." }
        XCTAssertTrue(alerted)
        XCTAssertEqual(model.alertNotice?.message.alert, .alarm)
        XCTAssertEqual(model.alertNotice?.chat, "Training coach")
        // The second message's alert too, so nothing arrives during later tests.
        let both = await wait(8) {
            model.state.messages["t-coach"]?.filter { !$0.isHistory && $0.text == "Rest is over: start your next set." }.count == 2
        }
        XCTAssertTrue(both)
    }

    /// The mock's running timer, due that many seconds after the next snapshot.
    func freshTimer(_ seconds: Double) -> () -> Void {
        let saved = (MockSocket.timerSeconds, MockSocket.timerEnds, MockSocket.timerState)
        let sounds = UserDefaults.standard.object(forKey: AlertPlayer.soundsKey)
        UserDefaults.standard.set(false, forKey: AlertPlayer.soundsKey)
        (MockSocket.timerSeconds, MockSocket.timerEnds, MockSocket.timerState) = (seconds, nil, "running")
        return {
            (MockSocket.timerSeconds, MockSocket.timerEnds, MockSocket.timerState) = saved
            UserDefaults.standard.set(sounds, forKey: AlertPlayer.soundsKey)
        }
    }

    func testATimerRingsWhenDueAndOnlyThen() async throws {
        // Long enough to be still running once connected on a loaded simulator.
        let restore = freshTimer(5)
        defer { restore() }
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        XCTAssertEqual(model.state.messages["t-coach"]?.compactMap(\.timer).map(\.state), [.cancelled, .done, .running])
        // The one that rang before is history.
        XCTAssertNil(model.alertNotice)
        let rang = await wait(12) { model.alertNotice?.message.text == "Rest before the last set" }
        XCTAssertTrue(rang)
        XCTAssertEqual(model.alertNotice?.message.timer?.state, .done)
        XCTAssertEqual(model.alertNotice?.message.alert, .alarm)
    }

    func testCancellingATimerStopsItQuietly() async throws {
        let restore = freshTimer(60)
        defer { restore() }
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        let timer = try XCTUnwrap(model.state.messages["t-coach"]?.last { $0.timer?.state == .running }?.timer)
        await model.cancelTimer(timer.id)
        let cancelled = await wait {
            model.state.messages["t-coach"]?.contains { $0.timer?.id == timer.id && $0.timer?.state == .cancelled } == true
        }
        XCTAssertTrue(cancelled)
        XCTAssertTrue(model.cancellingTimers.isEmpty)
        XCTAssertNil(model.alertNotice)
        // Once it ended, another cancel is refused and changes nothing.
        await model.cancelTimer(timer.id)
        XCTAssertEqual(model.toast?.text, "That timer has already ended")
    }

    func testInterruptEndsOnlyARunningTurnWithOneRequest() async throws {
        defer { MockSocket.interrupted = [] }
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        await model.interrupt(topic: "t-master")
        XCTAssertEqual(model.toast?.text, "The agent isn't working on a turn. Nothing was interrupted.")
        model.toast = nil
        let count = model.state.messages["t-running"]?.count
        // While the first is in flight its item is disabled, and another tap sends nothing.
        let first = Task { await model.interrupt(topic: "t-running") }
        await Task.yield()
        XCTAssertTrue(model.interrupting.contains("t-running"))
        await model.interrupt(topic: "t-running")
        XCTAssertTrue(model.interrupting.contains("t-running"))
        await first.value
        let ready = await wait { model.state.topics["t-running"]?.state == .idle }
        XCTAssertTrue(ready)
        XCTAssertNil(model.toast)
        XCTAssertTrue(model.interrupting.isEmpty)
        XCTAssertEqual(model.state.messages["t-running"]?.count, count)
    }

    func testTeamsNestAndChangeThroughTheWorker() async throws {
        let seeded = MockSocket.teams
        defer {
            MockSocket.teams = seeded
            MockSocket.created = []
            MockSocket.newGroups = [:]
        }
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        // Release lead in muxscope leads Fix flaky tests there and Deploy in shop.
        let lead = try XCTUnwrap(model.state.tree().sections.flatMap(\.rows).first { $0.id == "t-lead" })
        XCTAssertTrue(lead.topic.manager)
        XCTAssertEqual(Set(lead.members.map(\.id)), ["t-running", "t-approval", "t-checklist"])
        XCTAssertFalse(model.state.tree().sections.flatMap(\.rows).contains { $0.id == "t-approval" })
        // Adding Refactor to the team: its chat follows.
        let added = await model.assign(["t-question"], to: "t-lead")
        XCTAssertTrue(added)
        let joined = await wait { model.state.topics["t-question"]?.managedBy == "t-lead" }
        XCTAssertTrue(joined)
        // A manager cannot join a team beneath it: refused, and nothing changes.
        let refused = await model.assign(["t-lead"], to: "t-running")
        XCTAssertFalse(refused)
        XCTAssertEqual(model.toast?.isError, true)
        XCTAssertNil(model.state.topics["t-lead"]?.managedBy)
        // A member leaves; then the team ends and the rest are free.
        let left = await model.release(["t-question"])
        XCTAssertTrue(left)
        let free = await wait { model.state.topics["t-question"]?.managedBy == nil }
        XCTAssertTrue(free)
        let ended = await model.release(["t-lead"])
        XCTAssertTrue(ended)
        let dissolved = await wait {
            model.state.topics["t-lead"]?.manager == false && model.state.topics.values.allSatisfy { $0.managedBy != "t-lead" }
        }
        XCTAssertTrue(dissolved)
        // A new manager starts showing as starting, then leads the agents it was given.
        let project = ProjectSession(name: "shop", cwd: "/home/me/projects/shop")
        let launch = Task {
            await model.startAgent(in: project, provider: nil, manager: true, members: ["t-thinking"], task: "nobrief")
        }
        let pending = await wait { model.startingAgents(in: "shop").first?.manager == true }
        XCTAssertTrue(pending)
        let started = await launch.value
        XCTAssertTrue(started)
        XCTAssertEqual(model.toast?.isWarning, true, "an unbriefed manager is a warning")
        let manager = try XCTUnwrap(model.state.topics.values.first { $0.manager && $0.id.hasPrefix("t-new-") })
        XCTAssertEqual(model.state.topics["t-thinking"]?.managedBy, manager.id)
        XCTAssertTrue(model.startingAgents(in: "shop").isEmpty, "its chat replaced the placeholder")
    }

    func testThreeLevelTeamsNestAndASubManagerLeavesKeepingItsOwn() async throws {
        let seeded = MockSocket.teams
        defer { MockSocket.teams = seeded }
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        // Storefront lead > Checkout lead > Payment retries and Tax rules.
        let shop = try XCTUnwrap(model.state.tree().sections.first { $0.title == "shop" })
        let store = try XCTUnwrap(shop.rows.first { $0.id == "t-store" })
        XCTAssertEqual(store.team.map(\.id), ["t-checkout", "t-banner"])
        XCTAssertEqual(Set(store.team[0].team.map(\.id)), ["t-payments", "t-tax"])
        XCTAssertEqual(store.lines(folded: FoldedTeams(), searching: false).map(\.depth), [0, 1, 2, 2, 1])
        XCTAssertEqual(store.lines(folded: FoldedTeams("t-checkout"), searching: false).map(\.id), ["t-store", "t-checkout", "t-banner"])
        // A sub-manager released leaves its team and keeps its own.
        let left = await model.release(["t-checkout"])
        XCTAssertTrue(left)
        let moved = await wait {
            model.state.topics["t-checkout"]?.managedBy == nil && model.state.topics["t-checkout"]?.manager == true
        }
        XCTAssertTrue(moved)
        XCTAssertEqual(model.state.topics["t-tax"]?.managedBy, "t-checkout")
        // And joins again: a manager may be another's member.
        let joined = await model.assign(["t-checkout"], to: "t-store")
        XCTAssertTrue(joined)
        let back = await wait { model.state.topics["t-checkout"]?.managedBy == "t-store" }
        XCTAssertTrue(back)
    }

    /// Project files arrive on connecting and follow each decision: a trust of a
    /// file edited since it was shown is refused and the files read again; then
    /// trusting, approving, and starting each change what the app shows.
    func testProjectFilesTrustApproveAndStart() async throws {
        let seeded = MockSocket.projectFiles
        defer { MockSocket.projectFiles = seeded }
        let model = model()
        model.start()
        let listed = await wait { model.projectFiles.files.count == 4 }
        XCTAssertTrue(listed)
        XCTAssertEqual(model.state.topics["t-store"]?.declared?.id, "lead")
        // Shop's lead heads its declared team: a paused, a failed, and an approval-waiting agent with no chat.
        let section = model.projectFiles.placing(
            model.listing.tree(project: "shop").sections.first { $0.title == "shop" }, project: "shop")
        let store = try XCTUnwrap(section?.rows.first { $0.id == "t-store" })
        XCTAssertEqual(store.team.filter(\.topic.isPlaceholder).map(\.topic.title), ["Search index", "Image resizer", "Review moderation"])
        // The blog's file is edited after the app read it.
        let shown = try XCTUnwrap(model.projectFiles.files(in: "blog").first)
        if case .object(var blog) = MockSocket.projectFiles[1] {
            blog["hash"] = "blog-2"
            MockSocket.projectFiles[1] = .object(blog)
        }
        await model.trust(shown)
        XCTAssertEqual(model.toast?.text, ProjectFile.changedMessage)
        XCTAssertEqual(model.projectFiles.files(in: "blog").first?.hash, "blog-2", "read again")
        XCTAssertEqual(model.projectFiles.files(in: "blog").first?.state, .untrusted)
        await model.trust(try XCTUnwrap(model.projectFiles.files(in: "blog").first))
        XCTAssertEqual(model.projectFiles.files(in: "blog").first?.state, .trusted)
        let shop = try XCTUnwrap(model.projectFiles.files(in: "shop").first)
        XCTAssertEqual(shop.runLine(shop.pending[0]), "claude · sonnet · low · in Storefront lead's team")
        await model.approve(try XCTUnwrap(shop.pending.first { $0.id == "reviews" }), in: shop)
        // An untrusted file that doesn't check offers no Trust, and the worker refuses one.
        let broken = try XCTUnwrap(model.projectFiles.files(in: "notes").first)
        XCTAssertFalse(broken.canTrust)
        await model.trust(broken)
        XCTAssertEqual(model.toast?.text.hasPrefix("/home/me/notes's muxscope.toml doesn't check"), true)
        // An invalid file's folder is trusted: Untrust, never Trust.
        let invalid = try XCTUnwrap(model.projectFiles.files(in: "xdealer").first)
        XCTAssertTrue(invalid.canUntrust)
        XCTAssertFalse(invalid.canTrust)
        await model.startDeclared(folder: shop.folder, id: "images")
        let after = try XCTUnwrap(model.projectFiles.files(in: "shop").first)
        XCTAssertEqual(after.pending.map(\.id), ["weekly-digest"])
        XCTAssertEqual(after.agents.map(\.state), [.running, .paused, .starting, .starting])
        // A file's schedule is read-only: the worker refuses deleting it.
        model.refreshSchedules()
        let loaded = await wait { model.schedules?.schedules.contains { $0.readOnly } == true }
        XCTAssertTrue(loaded)
        XCTAssertEqual(model.schedules?.schedules.filter(\.readOnly).map(\.file?.id), ["nightly-review", "restock"])
    }

    /// A reconnect that resumes gets a `welcome` and the missed events, no
    /// snapshot; project files, pushed only as they change, are read again.
    func testAResumedConnectionReadsProjectFilesAgain() async throws {
        let seeded = MockSocket.projectFiles
        let welcomes = MockSocket.welcomes
        defer {
            MockSocket.projectFiles = seeded
            MockSocket.resumes = false
        }
        let paths = FakePaths()
        let model = model(paths: paths)
        model.start()
        let listed = await wait { model.isOnline && model.projectFiles.files.count == 4 }
        XCTAssertTrue(listed)
        paths.changed?(NetworkPath(satisfied: true, interfaces: ["en0"]))
        // Changed while away, with no event the app hears.
        MockSocket.projectFiles = Array(seeded.prefix(2))
        MockSocket.resumes = true
        let first = try XCTUnwrap(MockSocket.live)
        paths.changed?(NetworkPath(satisfied: true, interfaces: ["pdp_ip0"]))
        let reread = await wait { MockSocket.live !== first && model.isOnline && model.projectFiles.files.count == 2 }
        XCTAssertTrue(reread, "read again on a connection that came online with a welcome")
        XCTAssertEqual(MockSocket.welcomes, welcomes + 1, "resumed, not resynced")
    }

    func testANewManagersTeamModelAndEffortGoWithItsCreateOnlyWhenChosen() async throws {
        let seeded = (MockSocket.teams, MockSocket.teamChoices)
        defer {
            (MockSocket.teams, MockSocket.teamChoices) = seeded
            MockSocket.created = []
            MockSocket.newGroups = [:]
            MockSocket.lastCreate = nil
        }
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        await model.refreshProjects()
        let project = ProjectSession(name: "shop", cwd: "/home/me/projects/shop")
        // The default provider's team: only the part chosen goes.
        let started = await model.startAgent(in: project, provider: nil, manager: true, team: LaunchPick(effort: "max"))
        XCTAssertTrue(started)
        XCTAssertEqual(MockSocket.lastCreate?["team"], ["claude": ["effort": "max"]])
        let manager = try XCTUnwrap(MockSocket.created.last?.id)
        let saved = await model.teamChoices(topic: manager)
        XCTAssertEqual(try saved.get()["claude"], LaunchPick(effort: "max"), "the new manager keeps its team's choice")
        // Both default: no team at all.
        _ = await model.startAgent(in: project, provider: "codex", manager: true)
        XCTAssertEqual(MockSocket.lastCreate?["manager"], true)
        XCTAssertEqual(MockSocket.lastCreate?["team"], .null)
        // The provider chosen names the team's choice.
        _ = await model.startAgent(in: project, provider: "codex", manager: true, team: LaunchPick(model: "gpt-5.5", effort: "high"))
        XCTAssertEqual(MockSocket.lastCreate?["team"], ["codex": ["model": "gpt-5.5", "effort": "high"]])
        // An agent has no team.
        _ = await model.startAgent(in: project, provider: nil, team: LaunchPick(effort: "max"))
        XCTAssertEqual(MockSocket.lastCreate?["manager"], .null)
        XCTAssertEqual(MockSocket.lastCreate?["team"], .null)
    }

    func testAManagersTeamChoicesChangeOneProviderAtATimeAndARefusalChangesNothing() async throws {
        let seeded = MockSocket.teamChoices
        defer { MockSocket.teamChoices = seeded }
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        await model.refreshLaunchOptions()
        // Release lead runs Claude agents on opus; the rest are the config's.
        let loaded = try await model.teamChoices(topic: "t-lead").get()
        XCTAssertEqual(loaded, TeamChoices(["claude": LaunchPick(model: "opus")]))
        // A change sends the whole pair and brings back every choice.
        let (changed, _) = await model.setTeamChoice(topic: "t-lead", provider: "claude", LaunchPick(model: "opus", effort: "max"))
        XCTAssertEqual(changed?["claude"], LaunchPick(model: "opus", effort: "max"))
        XCTAssertEqual(model.toast?.isError, false)
        XCTAssertEqual(model.toast?.text, "Release lead's Claude agents run on opus, max effort")
        let codex = await model.setTeamChoice(topic: "t-lead", provider: "codex", LaunchPick(effort: "high"))
        XCTAssertEqual(codex.0, TeamChoices(["claude": LaunchPick(model: "opus", effort: "max"), "codex": LaunchPick(effort: "high")]))
        XCTAssertEqual(model.toast?.text, "Release lead's Codex agents run on its default model, high effort")
        // Refused: the message shows, and nothing changed.
        let refused = await model.setTeamChoice(topic: "t-lead", provider: "claude", LaunchPick(model: "unknown-model"))
        XCTAssertNil(refused.0)
        XCTAssertFalse(refused.uncertain)
        XCTAssertEqual(model.toast?.isError, true)
        XCTAssertEqual(model.toast?.text, "claude has no model unknown-model")
        let after = try await model.teamChoices(topic: "t-lead").get()
        XCTAssertEqual(after["claude"], LaunchPick(model: "opus", effort: "max"))
        // Back to default leaves the provider to the config.
        let cleared = await model.setTeamChoice(topic: "t-lead", provider: "claude", LaunchPick())
        XCTAssertEqual(cleared.0, TeamChoices(["codex": LaunchPick(effort: "high")]))
        XCTAssertEqual(model.toast?.text, "Release lead's Claude agents run on sonnet (default), high effort (default)")
        // Only a manager has a team.
        let none = await model.teamChoices(topic: "t-question")
        guard case .failure(let failure) = none else { return XCTFail("a chat that manages no team has no choices") }
        XCTAssertEqual(failure.message, "That agent manages no team")
    }

    func testTheCanvasShowsDropsAtOnceSavesThemAndTidies() async throws {
        defer { MockSocket.placed = [:] }
        MockSocket.placed = [:]
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        await model.refreshCanvas()
        let canvas = try XCTUnwrap(model.canvas)
        // Every live agent, the Master's frame first, a launched agent's line, one outside tmux with its peek, and one without a chat.
        XCTAssertEqual(canvas.frames.first?.project, "muxscope-master")
        XCTAssertTrue(Board.edges(canvas.windows).contains(CanvasEdge(parent: "conv-t-master", child: "conv-t-running")))
        let coach = try XCTUnwrap(canvas.windows.first { $0.topic == "t-coach" })
        XCTAssertFalse(coach.terminal)
        XCTAssertFalse(coach.peek?.isEmpty ?? true)
        XCTAssertTrue(canvas.windows.contains { $0.topic == nil && $0.terminal })
        // A tree: the Master's project on top, centered over the others in one row 10 rows down, each its own color.
        let top = try XCTUnwrap(canvas.frames.first)
        let row = canvas.frames.dropFirst()
        XCTAssertNil(top.parent)
        XCTAssertTrue(row.allSatisfy { $0.parent == "muxscope-master" && $0.y == top.y + Int32(top.h) + 10 })
        XCTAssertEqual(Set(canvas.frames.map(\.color)).count, canvas.frames.count)
        XCTAssertEqual(Board.treeLines(canvas.frames).count, row.count)
        let left = try XCTUnwrap(row.first), right = try XCTUnwrap(row.last)
        XCTAssertEqual(Double(top.x) + Double(top.w) / 2, (Double(left.x) + Double(right.x) + Double(right.w)) / 2, accuracy: 1)
        // In a frame, a window sits above the one it launched, centered over it.
        let deploy = try XCTUnwrap(canvas.windows.first { $0.topic == "t-approval" })
        let cart = try XCTUnwrap(canvas.windows.first { $0.topic == "t-thinking" })
        XCTAssertEqual(cart.y, deploy.y + 24 + 3)
        XCTAssertEqual(cart.x, deploy.x)
        let master = try XCTUnwrap(canvas.windows.first { $0.key == "conv-t-master" })
        // A drop shows at once, before the server answers, and its frame follows.
        let saved = model.moveWindows([WireCanvasMove(key: master.key, x: master.x, y: master.y - 40)])
        XCTAssertEqual(model.shownCanvas?.windows.first { $0.key == master.key }?.y, master.y - 40)
        XCTAssertEqual(model.shownCanvas?.frames.first { $0.project == "muxscope-master" }?.y, master.y - 43)
        let ok = await saved.value
        XCTAssertTrue(ok)
        XCTAssertEqual(model.canvas?.windows.first { $0.key == master.key }?.y, master.y - 40)
        XCTAssertEqual(model.shownCanvas, model.canvas)
        // Tidy lays it out again for every app.
        let tidied = await model.tidyCanvas()
        XCTAssertTrue(tidied)
        XCTAssertEqual(model.canvas?.windows.first { $0.key == master.key }?.y, master.y)
        XCTAssertNil(model.toast)
    }

    func testAScheduleNoteLeadsToTheAgentItStartedOpensItsScheduleAndMovesLikeAWindow() async throws {
        defer { MockSocket.placed = [:] }
        MockSocket.placed = [:]
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        await model.refreshCanvas()
        let canvas = try XCTUnwrap(model.canvas)
        let note = try XCTUnwrap(canvas.notes.first)
        XCTAssertEqual(note.kind, .schedule)
        XCTAssertEqual(note.id, "weekly-report")
        XCTAssertEqual(note.title, "weekly-report")
        XCTAssertEqual(note.detail, "Summarize last week's commits")
        XCTAssertEqual([note.w, note.h], [80, 6])
        // A line from it to the agent it started, in its frame, above it.
        XCTAssertTrue(Board.edges(canvas.windows, notes: canvas.notes).contains(CanvasEdge(parent: note.key, child: "conv-docs")))
        let frame = try XCTUnwrap(canvas.frames.first { $0.project == "muxscope" })
        XCTAssertTrue(frame.cells.contains(note.cells))
        let docs = try XCTUnwrap(canvas.windows.first { $0.key == "conv-docs" })
        XCTAssertGreaterThanOrEqual(docs.y, note.y + 6 + 3)
        // A touch on it is on the note, which opens its schedule.
        let camera = CanvasCamera(x: 0, y: 0, zoom: 0.5)
        let point = camera.toScreen(note.cells.points).mid
        XCTAssertEqual(CanvasLayout.hit(point, canvas: canvas, camera: camera, labels: []), .note(note.key))
        XCTAssertEqual(Route(path: "schedule/\(note.id)"), .schedule("weekly-report"))
        // Dropped, it shows there at once with its frame around it, and is saved like a window.
        let saved = model.moveWindows([WireCanvasMove(key: note.key, x: note.x, y: note.y - 5)])
        XCTAssertEqual(model.shownCanvas?.notes.first?.y, note.y - 5)
        XCTAssertEqual(model.shownCanvas?.frames.first { $0.project == "muxscope" }?.y, note.y - 8)
        let ok = await saved.value
        XCTAssertTrue(ok)
        XCTAssertEqual(model.canvas?.notes.first?.y, note.y - 5)
        XCTAssertEqual(model.shownCanvas, model.canvas)
    }

    func testAnEndedAgentThatStartedALiveOneStaysOnTheBoardWithItsChatAndResume() async throws {
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        await model.refreshCanvas()
        let canvas = try XCTUnwrap(model.canvas)
        let docs = try XCTUnwrap(canvas.windows.first { $0.key == "conv-docs" })
        XCTAssertEqual(docs.exited, true)
        XCTAssertEqual(docs.state, .exited)
        XCTAssertFalse(docs.terminal)
        // Its chain is whole: the weekly report started it, and it started Refactor.
        let edges = Board.edges(canvas.windows, notes: canvas.notes)
        XCTAssertTrue(edges.contains(CanvasEdge(parent: "note:weekly-report:muxscope", child: "conv-docs")))
        XCTAssertTrue(edges.contains(CanvasEdge(parent: "conv-docs", child: "conv-t-question")))
        // Ended agents that started nothing on the board stay off it, and no ended one has a screen to read.
        XCTAssertFalse(canvas.windows.contains { $0.key == "conv-coach" || $0.key == "conv-tesla" })
        let everything = CanvasCamera(x: 0, y: 0, zoom: 0.01)
        XCTAssertFalse(Board.pollOrder(canvas.windows, camera: everything, viewport: CanvasSize(w: 1000, h: 1000)).contains("t-docs"))
        // In Chat view it shows its last exchange.
        let glance = ChatGlance(messages: model.state.messages["t-docs"] ?? [], showThinking: true, running: false)
        XCTAssertEqual(glance.owner?.text, "Go through the docs and fix anything out of date.")
        XCTAssertTrue(glance.agent?.text.contains("Refactor") ?? false)
        // It offers its chat, and Resume once history has its conversation.
        XCTAssertEqual(model.endedChoices(docs).chat, "t-docs")
        XCTAssertNil(model.endedChoices(docs).resume)
        _ = await model.refreshHistory()
        XCTAssertEqual(model.endedChoices(docs).resume?.id, "h-6")
    }

    func testShowingEveryEndedAgentIsSaidWithEachReadMoveAndTidy() async throws {
        defer {
            MockSocket.placed = [:]
            UserDefaults.standard.removeObject(forKey: AppModel.canvasExitedKey)
        }
        MockSocket.placed = [:]
        UserDefaults.standard.removeObject(forKey: AppModel.canvasExitedKey)
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        // Off at first: only the ended agents that started live ones.
        XCTAssertFalse(model.canvasExited)
        await model.refreshCanvas()
        XCTAssertEqual(MockSocket.exitedSent["canvas"], false)
        XCTAssertEqual(model.canvas?.windows.filter { $0.exited == true }.map(\.key), ["conv-docs"])
        // On, every recent ended one, a project of its own among them, and kept on this device.
        await model.setCanvasExited(true)
        XCTAssertTrue(model.canvasExited)
        XCTAssertTrue(UserDefaults.standard.bool(forKey: AppModel.canvasExitedKey))
        XCTAssertEqual(MockSocket.exitedSent["canvas"], true)
        let canvas = try XCTUnwrap(model.canvas)
        XCTAssertEqual(Set(canvas.windows.filter { $0.exited == true }.map(\.key)), ["conv-docs", "conv-coach", "conv-tesla", "conv-t-pantry"])
        let tesla = try XCTUnwrap(canvas.windows.first { $0.key == "conv-tesla" })
        XCTAssertEqual(tesla.project, "xdealer")
        XCTAssertNil(tesla.topic)
        XCTAssertFalse(tesla.peek?.isEmpty ?? true)
        XCTAssertTrue(canvas.frames.contains { $0.project == "xdealer" && $0.state == .unknown })
        // The same with a move, which an ended window takes too, and with a tidy.
        let moved = await model.moveWindows([WireCanvasMove(key: tesla.key, x: tesla.x, y: tesla.y + 2)]).value
        XCTAssertTrue(moved)
        XCTAssertEqual(MockSocket.exitedSent["canvas_move"], true)
        XCTAssertEqual(model.canvas?.windows.first { $0.key == tesla.key }?.y, tesla.y + 2)
        let tidied = await model.tidyCanvas()
        XCTAssertTrue(tidied)
        XCTAssertEqual(MockSocket.exitedSent["canvas_tidy"], true)
        // Off again, they leave.
        await model.setCanvasExited(false)
        XCTAssertEqual(MockSocket.exitedSent["canvas"], false)
        XCTAssertFalse(model.canvas?.windows.contains { $0.key == "conv-tesla" } ?? true)
        _ = await model.tidyCanvas()
        XCTAssertEqual(MockSocket.exitedSent["canvas_tidy"], false)
    }

    func testScreensKeepTheirLinesWhileUnchangedAndSayWhyWhenThereIsNone() async throws {
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        await model.readScreens(["t-master", "t-coach"])
        let master = model.screens.slot("t-master")
        let first = try XCTUnwrap(master.screen)
        XCTAssertEqual(first.cols, 100)
        XCTAssertEqual(first.lines?.count, 30)
        XCTAssertNotNil(first.hash)
        XCTAssertEqual(model.screens.slot("t-coach").screen?.unavailable, "no_terminal")
        // Read again with its hash, an unchanged screen comes back without lines and stays shown.
        XCTAssertEqual(model.screens.request(["t-master"]), ["topics": [["topic": "t-master", "hash": .string(first.hash ?? "")]]])
        await model.readScreens(["t-master"])
        XCTAssertEqual(master.screen, first)
        // Each row is styled once for the theme, its backgrounds by column.
        XCTAssertEqual(master.rows(dark: true).count, 30)
        XCTAssertTrue(master.rows(dark: false).contains { !$0.fills.isEmpty })
        XCTAssertTrue(master.rows(dark: false).contains { !$0.bars.isEmpty })
        XCTAssertEqual(master.text(dark: true).count, 30)
        XCTAssertTrue(master.text(dark: true).contains { String($0.characters).contains("accept edits") })
        // A chat that leaves the board forgets its screen.
        model.screens.keep(["t-coach"])
        XCTAssertNil(master.screen)
    }

    func testALongPressedWindowsMenuIsItsChatMenuWithInterruptFirst() throws {
        func titles(_ menu: UIMenu) -> [[String]] {
            menu.children.compactMap { $0 as? UIMenu }.map { $0.children.compactMap { ($0 as? UIAction)?.title } }
        }
        func action(_ menu: UIMenu, _ title: String) -> UIAction? {
            menu.children.compactMap { $0 as? UIMenu }.flatMap(\.children).compactMap { $0 as? UIAction }.first { $0.title == title }
        }
        let running = Topic(id: "t-running", title: "Fix flaky tests", state: .running)
        let menu = ChatAction.uiMenu(for: running, title: "Fix flaky tests", interrupt: true, pinned: false, interrupting: false) { _ in }
        XCTAssertEqual(menu.title, "Fix flaky tests")
        XCTAssertEqual(
            titles(menu),
            [["Interrupt"], ["Send Voice Note", "Pin", "Mute", "Keep", "Check Status", "View Terminal", "Rename…", "Change Picture…", "Stop Agent", "Delete Agent…"]])
        XCTAssertFalse(try XCTUnwrap(action(menu, "Interrupt")).attributes.contains(.disabled))
        XCTAssertTrue(try XCTUnwrap(action(menu, "Stop Agent")).attributes.contains(.destructive))
        XCTAssertTrue(try XCTUnwrap(action(menu, "Delete Agent…")).attributes.contains(.destructive))
        XCTAssertFalse(try XCTUnwrap(action(menu, "Pin")).attributes.contains(.destructive))
        // While its interrupt is out, a second one can't be chosen.
        let busy = ChatAction.uiMenu(for: running, title: "Fix flaky tests", interrupt: true, pinned: false, interrupting: true) { _ in }
        XCTAssertTrue(try XCTUnwrap(action(busy, "Interrupt")).attributes.contains(.disabled))
        // An idle Master: nothing to interrupt, unpin, and no rename or delete.
        let master = Topic(id: "t-master", title: "Master", state: .idle, master: true)
        let idle = ChatAction.uiMenu(for: master, title: "Master", interrupt: true, pinned: true, interrupting: false) { _ in }
        XCTAssertEqual(titles(idle), [["Interrupt"], ["Send Voice Note", "Unpin", "Mute", "Check Status", "View Terminal", "Change Picture…", "Stop Agent"]])
        XCTAssertTrue(try XCTUnwrap(action(idle, "Interrupt")).attributes.contains(.disabled))
        // A board window's menu opens the chat or records a voice note first, then the rest, each once.
        let board = ChatAction.uiMenu(for: running, title: "Fix flaky tests", interrupt: true, pinned: false, interrupting: false, open: true) { _ in }
        XCTAssertEqual(
            titles(board),
            [["Open Chat", "Send Voice Note"], ["Interrupt"],
             ["Pin", "Mute", "Keep", "Check Status", "View Terminal", "Rename…", "Change Picture…", "Stop Agent", "Delete Agent…"]])
        var muted = running
        muted.muted = true
        XCTAssertNotNil(action(ChatAction.uiMenu(for: muted, title: "Fix flaky tests", interrupt: false, pinned: false, interrupting: false) { _ in }, "Unmute"))
    }

    func testAPressAWindowsMenuWaitsOnNeverKeepsTheBoardFromPanningOrPinching() throws {
        let handler = BoardTouches.Handler(
            touched: { false }, panBegan: { _ in }, panMoved: { _, _ in }, panEnded: { _, _, _ in }, pinchBegan: { _ in },
            pinchMoved: { _, _ in }, pinchEnded: {}, tapped: { _ in }, doubleTapped: { _ in }, twoFingerTapped: { _ in },
            menu: { _ in nil }, actions: { _ in nil })
        let view = BoardTouches.TouchView(handler: handler)
        view.frame = CGRect(x: 0, y: 0, width: 400, height: 800)
        view.layoutIfNeeded()
        let own = (view.gestureRecognizers ?? []).filter { $0.delegate === view }
        let pan = try XCTUnwrap(own.first { $0 is UIPanGestureRecognizer })
        let pinch = try XCTUnwrap(own.first { $0 is UIPinchGestureRecognizer })
        let tap = try XCTUnwrap(own.first { ($0 as? UITapGestureRecognizer)?.numberOfTouchesRequired == 1 })
        // The board's recognizers on the touch view, the menu's press on the view it
        // holds over the whole board, which every touch lands on, as a list holds its rows.
        XCTAssertEqual(Set(own.map(ObjectIdentifier.init)), Set(view.own.map(ObjectIdentifier.init)))
        XCTAssertTrue(view.presses.interactions.contains { $0 is UIContextMenuInteraction })
        XCTAssertFalse(view.interactions.contains { $0 is UIContextMenuInteraction })
        XCTAssertEqual(view.presses.frame, view.bounds)
        XCTAssertTrue(view.hitTest(CGPoint(x: 200, y: 400), with: nil) === view.presses)
        XCTAssertNil(view.hitTest(CGPoint(x: 500, y: 400), with: nil))
        // A stand-in for the press a window's menu waits on, where UIKit puts it.
        let press = UILongPressGestureRecognizer()
        view.presses.addGestureRecognizer(press)
        XCTAssertTrue(view.gestureRecognizer(pan, shouldRecognizeSimultaneouslyWith: press))
        XCTAssertTrue(view.gestureRecognizer(pinch, shouldRecognizeSimultaneouslyWith: press))
        // A tap still gives way to the menu, and the board's own gestures still go together.
        XCTAssertFalse(view.gestureRecognizer(tap, shouldRecognizeSimultaneouslyWith: press))
        XCTAssertTrue(view.gestureRecognizer(pan, shouldRecognizeSimultaneouslyWith: tap))
        XCTAssertTrue(view.gestureRecognizer(tap, shouldRecognizeSimultaneouslyWith: pinch))
        // Nothing on or under the board makes the pan wait.
        XCTAssertFalse(view.gestureRecognizer(pan, shouldBeRequiredToFailBy: press))
    }

    func testAWindowsChatShowsTheOwnersAndTheAgentsNewestAndScreensAreReadOnlyForTerminals() async throws {
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        let messages = { (topic: String) in model.state.messages[topic] ?? [] }
        // The owner's voice note, then the question it led to.
        let refactor = ChatGlance(messages: messages("t-question"), showThinking: true, running: false)
        XCTAssertEqual(refactor.owner?.kind, .voice)
        XCTAssertEqual(refactor.agent?.format, .question)
        // A running turn: its newest response, and its status for the working line.
        let flaky = ChatGlance(messages: messages("t-running"), showThinking: true, running: true)
        XCTAssertEqual(flaky.owner?.text, "Run the suite and fix flakes")
        XCTAssertTrue(flaky.agent?.text.hasPrefix("It fails about one run in five") ?? false)
        XCTAssertNotNil(flaky.status)
        XCTAssertNotNil(model.state.topics["t-running"]?.currentTool)
        // Thinking shows or not as this device's chats show it.
        let cart = ChatGlance(messages: messages("t-thinking"), showThinking: true, running: true)
        XCTAssertEqual(cart.agent?.isThinking, true)
        let plain = ChatGlance(messages: messages("t-thinking"), showThinking: false, running: true)
        XCTAssertEqual(plain.agent?.text, "Checking how the totals are rounded.")
        // A finished reply with nothing from the owner.
        let master = ChatGlance(messages: messages("t-master"), showThinking: true, running: false)
        XCTAssertNil(master.owner)
        XCTAssertTrue(master.agent?.isFinal ?? false)
        // Chats by default; screens are read only for terminals.
        let defaults = try XCTUnwrap(UserDefaults(suiteName: "canvas-\(UUID().uuidString)"))
        XCTAssertEqual(CanvasMode.stored(in: defaults), .chat)
        XCTAssertFalse(CanvasMode.stored(in: defaults).readsScreens)
        defaults.set(CanvasMode.terminal.rawValue, forKey: CanvasMode.key)
        XCTAssertTrue(CanvasMode.stored(in: defaults).readsScreens)
    }

    func testChatWindowsSendTheirHeightsAndTheBoardMakesRoom() async throws {
        defer {
            MockSocket.heights = [:]
            MockSocket.placed = [:]
        }
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        await model.refreshCanvas()
        XCTAssertTrue(MockSocket.sizesSent.isEmpty)
        let reads = MockSocket.canvasReads
        // Heights wait a moment to settle before they go.
        model.proposeCanvasRows(["conv-t-master": 40, "conv-t-running": 24])
        XCTAssertEqual(MockSocket.canvasReads, reads)
        let reread = await wait(3) { MockSocket.canvasReads > reads && model.canvas?.windows.first { $0.key == "conv-t-master" }?.h == 40 }
        XCTAssertTrue(reread)
        // Only heights other than a terminal's.
        XCTAssertEqual(MockSocket.sizesSent, [["key": "conv-t-master", "h": 40]])
        // The same heights go with a move.
        MockSocket.sizesSent = []
        let moved = await model.moveWindows([WireCanvasMove(key: "conv-t-running", x: 0, y: 300)]).value
        XCTAssertTrue(moved)
        XCTAssertEqual(MockSocket.sizesSent, [["key": "conv-t-master", "h": 40]])
        // Unchanged heights read nothing again.
        let settled = MockSocket.canvasReads
        model.proposeCanvasRows(["conv-t-master": 40])
        try await Task.sleep(nanoseconds: 700_000_000)
        XCTAssertEqual(MockSocket.canvasReads, settled)
        // Never two windows of a project, or two frames, on each other.
        let canvas = try XCTUnwrap(model.canvas)
        func overlap(_ a: CanvasRect, _ b: CanvasRect) -> Bool { a.intersects(b) }
        for (i, a) in canvas.windows.enumerated() {
            for b in canvas.windows[(i + 1)...] where a.project == b.project {
                XCTAssertFalse(overlap(a.cells, b.cells), "\(a.key) on \(b.key)")
            }
        }
        for (i, a) in canvas.frames.enumerated() {
            for b in canvas.frames[(i + 1)...] { XCTAssertFalse(overlap(a.cells, b.cells), "\(a.project) on \(b.project)") }
        }
        // Terminals again: no sizes, every window 24.
        model.proposeCanvasRows([:])
        let terminals = await wait(3) { model.canvas?.windows.allSatisfy { $0.h == 24 } == true }
        XCTAssertTrue(terminals)
        XCTAssertTrue(MockSocket.sizesSent.isEmpty)
    }

    func testAProjectTakesTheColorChosenForIt() async throws {
        defer { MockSocket.projectColors = [:] }
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        await model.refreshCanvas()
        let shop = try XCTUnwrap(model.canvas?.frames.first { $0.project == "shop" })
        let other: UInt32 = shop.color == 7 ? 8 : 7
        let changed = await model.setProjectColor("shop", color: other)
        XCTAssertTrue(changed)
        XCTAssertEqual(model.canvas?.frames.first { $0.project == "shop" }?.color, other)
        // Only for a project on the board, and only one of the 12.
        _ = await model.setProjectColor("gone", color: 3)
        XCTAssertNil(MockSocket.projectColors["gone"])
        let refused = await model.setProjectColor("shop", color: 12)
        XCTAssertFalse(refused)
        XCTAssertNotNil(model.toast)
    }

    func testAChatWindowMeasuresItsWholeExchangeInRows() async throws {
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        func rows(_ topic: String) -> Int {
            let content = GlanceContent.offscreen(topic: topic, model: model, playback: AudioPlayback(), typeSize: .large)
            return CanvasLayout.rows(content: RasterCache.height(of: content, width: CanvasLayout.readingWidth))
        }
        let master = rows("t-master")
        let refactor = rows("t-question")
        XCTAssertGreaterThanOrEqual(master, CanvasLayout.leastRows)
        // A voice note and a question card take more room than a one-line reply.
        XCTAssertGreaterThan(refactor, master)
        // A long reply makes its window taller still.
        model.send(text: String(repeating: "Find out why the scheduler retries twice. ", count: 30), topic: "t-master")
        _ = await wait { (model.state.messages["t-master"]?.count ?? 0) > 1 }
        XCTAssertGreaterThan(rows("t-master"), master)
    }

    func testAWindowsExchangeHasNothingThatTakesATouchFromTheBoard() {
        let model = model()
        let message = Message(
            id: "m", topic: "t-master", from: .agent, ts: 1,
            text: "See [the docs](https://example.com) and https://example.org.\n\n```swift\nlet x = 1\n```\n\n| a | b |\n|---|---|\n| 1 | 2 |",
            format: .markdown)
        // UIKit views a touch would land on: link text and sideways scrolling.
        func takers(shown: Bool) -> [UIView] {
            let content = GlanceMessage(message: message, running: false)
                .environment(\.staticMessages, shown).environment(model).environment(AudioPlayback())
            let host = UIHostingController(rootView: content)
            let window = UIWindow(frame: CGRect(x: 0, y: 0, width: 360, height: 800))
            window.rootViewController = host
            window.isHidden = false
            host.view.layoutIfNeeded()
            func all(_ view: UIView) -> [UIView] { [view] + view.subviews.flatMap(all) }
            defer { window.isHidden = true }
            return all(host.view).filter { $0 is UITextView || $0 is UIScrollView }
        }
        XCTAssertFalse(takers(shown: false).isEmpty, "the chat's own text and blocks are UIKit views")
        XCTAssertEqual(takers(shown: true).count, 0)
    }

    /// The board as the app draws it, in a window of a phone's size, and its
    /// touch view once laid out; opened `opening`, or long enough ago to show at once.
    func board(
        _ model: AppModel, opening: BoardOpening = BoardOpening(reads: -1, at: 0)
    ) async throws -> (window: UIWindow, touches: BoardTouches.TouchView) {
        let canvas = try XCTUnwrap(model.shownCanvas)
        let host = UIHostingController(
            rootView: BoardSurface(canvas: canvas, opening: opening).environment(model).environment(AudioPlayback()))
        let window = UIWindow(frame: CGRect(x: 0, y: 0, width: 402, height: 874))
        window.rootViewController = host
        window.isHidden = false
        func all(_ view: UIView) -> [UIView] { [view] + view.subviews.flatMap(all) }
        var touches: BoardTouches.TouchView?
        _ = await wait {
            host.view.layoutIfNeeded()
            touches = all(host.view).lazy.compactMap { $0 as? BoardTouches.TouchView }.first { $0.bounds.width > 0 }
            return touches != nil
        }
        return (window, try XCTUnwrap(touches))
    }

    /// Whether the board takes a touch in the middle of its touch view: once shown, never before.
    func shown(_ window: UIWindow, _ touches: BoardTouches.TouchView) -> Bool {
        // What SwiftUI changed, laid out: a test's awaits don't turn the run loop.
        window.rootViewController?.view.layoutIfNeeded()
        let hit = window.hitTest(touches.convert(CGPoint(x: touches.bounds.midX, y: touches.bounds.midY), to: window), with: nil)
        return hit === touches.presses || hit === touches.actions
    }

    func testABoardJustOpenedWaitsForTheCanvasLaidOutWithItsChatsHeights() async throws {
        defer { MockSocket.heights = [:] }
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        let opened = model.canvasReads
        let rows = ["conv-t-master": 40]
        func load(measuring: Bool = false) -> BoardLoad {
            BoardLoad(
                read: model.canvasReads > opened, failed: model.canvasError != nil, measuring: measuring,
                sizes: WireCanvasSize.list(rows), laidOut: model.canvasLaidOut)
        }
        // Nothing read since it opened.
        XCTAssertFalse(load().ready)
        await model.refreshCanvas()
        XCTAssertEqual(model.canvasReads, opened + 1)
        // Read, laid out with no heights: every window a terminal's.
        XCTAssertEqual(model.canvasLaidOut, [])
        XCTAssertFalse(load(measuring: true).ready)
        XCTAssertFalse(load().ready)
        // The heights its chats make go, and the canvas laid out with them comes back.
        model.proposeCanvasRows(rows)
        let laidOut = await wait(3) { load().ready }
        XCTAssertTrue(laidOut)
        XCTAssertEqual(model.canvas?.windows.first { $0.key == "conv-t-master" }?.h, 40)
        XCTAssertEqual(model.canvasReads, opened + 2)
    }

    func testTheBoardShowsOnceItsWindowsAreAsTallAsTheirChats() async throws {
        defer { MockSocket.heights = [:] }
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        // A canvas read before the board opened, every window a terminal's height.
        await model.refreshCanvas()
        XCTAssertEqual(model.canvasLaidOut, [])
        let opened = ProcessInfo.processInfo.systemUptime
        let (window, touches) = try await board(model, opening: BoardOpening(reads: model.canvasReads, at: opened))
        defer { window.isHidden = true }
        // Unseen, and untouchable, while its chats are measured and the canvas is laid out again with them.
        XCTAssertFalse(shown(window, touches))
        let showed = await wait(BoardLoad.mostWait + 1) { self.shown(window, touches) }
        XCTAssertTrue(showed)
        let waited = ProcessInfo.processInfo.systemUptime - opened
        XCTAssertLessThan(waited, BoardLoad.mostWait - 0.2, "the board waited it out instead of showing once laid out")
        // It showed laid out with its chats' heights: the canvas it has was read with them.
        let laidOut = try XCTUnwrap(model.canvasLaidOut)
        XCTAssertFalse(laidOut.isEmpty)
        for size in laidOut {
            XCTAssertEqual(model.canvas?.windows.first { $0.key == size.key }?.h, size.h, size.key)
        }
    }

    func testABoardShowsWhatItHasOnceItHasWaitedLongEnough() async throws {
        defer { MockSocket.heights = [:] }
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        await model.refreshCanvas()
        // Opened a while ago, and no read it waits for ever comes back: it shows once the wait is over.
        let opened = ProcessInfo.processInfo.systemUptime - (BoardLoad.mostWait - 1.5)
        let (window, touches) = try await board(model, opening: BoardOpening(reads: model.canvasReads + 100, at: opened))
        defer { window.isHidden = true }
        XCTAssertFalse(shown(window, touches))
        let showed = await wait(3) { self.shown(window, touches) }
        XCTAssertTrue(showed)
        XCTAssertGreaterThanOrEqual(ProcessInfo.processInfo.systemUptime - opened, BoardLoad.mostWait - 0.05)
    }

    func testEveryTouchOnTheBoardIsTheBoardsWhateverAWindowShows() async throws {
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        await model.refreshCanvas()
        let (window, touches) = try await board(model)
        defer { window.isHidden = true }
        let open = await wait { self.shown(window, touches) }
        XCTAssertTrue(open)
        // Wherever a finger lands on the board, over a window's chat as anywhere,
        // the touch is the board's touch view's, where its pan, pinch, taps, and
        // windows' menus read it; its controls (the minimap, top right, and the
        // toolbar, at the bottom) keep their own.
        let area = touches.convert(touches.bounds, to: window)
        let windows = Set(model.shownCanvas?.windows.map(\.key) ?? [])
        var onWindows = 0
        var menus: [String: UIMenu] = [:]
        // Each window's top right, as near as the samples found it.
        var corners: [String: CGPoint] = [:]
        for x in stride(from: area.minX + 4, to: area.maxX, by: 12) {
            for y in stride(from: area.minY + 4, to: area.maxY - 80, by: 12) {
                if x > area.maxX - 160, y < area.minY + 110 { continue }
                let point = CGPoint(x: x, y: y)
                let local = touches.convert(point, from: window)
                if let menu = touches.handler.menu(local), windows.contains(menu.key) {
                    onWindows += 1
                    menus[menu.key] = menu.menu
                    corners[menu.key] = CGPoint(x: max(corners[menu.key]?.x ?? 0, local.x), y: min(corners[menu.key]?.y ?? .infinity, local.y))
                }
                let hit = try XCTUnwrap(window.hitTest(point, with: nil), "nothing at \(point)")
                // A window's ⋯ is the button that opens its menu.
                let ours = touches.handler.actions(local) == nil ? touches.presses : touches.actions
                XCTAssertTrue(hit === ours, "\(type(of: hit)) took the touch at \(point)")
            }
        }
        XCTAssertGreaterThan(onWindows, 20, "the board shows windows with menus")
        // An ended conversation's window keeps its own: its chat and Resume.
        let canvas = try XCTUnwrap(model.shownCanvas)
        let ended = try XCTUnwrap(canvas.windows.first { $0.exited == true && model.endedChoices($0).chat != nil })
        let endedTitles = try XCTUnwrap(menus[ended.key]).children.map(\.title)
        XCTAssertEqual(endedTitles.first, "Open Chat")
        XCTAssertTrue(Set(endedTitles).isSubset(of: ["Open Chat", "Resume"]), "\(endedTitles)")
        // A window's ⋯ opens the same menu as holding the window, at once.
        let running = try XCTUnwrap(canvas.windows.first { $0.topic == "t-running" })
        let corner = try XCTUnwrap(corners[running.key])
        var dots: CGPoint?
        for x in stride(from: corner.x + 12, to: corner.x - 24, by: -1) where dots == nil {
            for y in stride(from: corner.y - 12, to: corner.y + 24, by: 1) {
                if let menu = touches.handler.actions(CGPoint(x: x, y: y)), menu.key == running.key {
                    dots = CGPoint(x: x, y: y)
                    break
                }
            }
        }
        let point = try XCTUnwrap(dots, "no ⋯ for \(running.key)")
        XCTAssertTrue(touches.hitTest(point, with: nil) === touches.actions)
        XCTAssertTrue(touches.actions.showsMenuAsPrimaryAction)
        let held = try XCTUnwrap(touches.handler.menu(point)?.menu)
        XCTAssertEqual((held.children.first as? UIMenu)?.children.map(\.title), ["Open Chat", "Send Voice Note"])
        XCTAssertEqual(touches.actions.menu?.title, held.title)
        XCTAssertEqual(
            touches.actions.menu?.children.compactMap { ($0 as? UIMenu)?.children.map(\.title) },
            held.children.compactMap { ($0 as? UIMenu)?.children.map(\.title) })
    }

    func testWindowPicturesAndHeightsWaitWhileTheBoardMovesAndFollowWhenItRests() async throws {
        let cache = RasterCache()
        let square = { (side: CGFloat) in AnyView(Color.red.frame(width: side, height: side)) }
        cache.holding = true
        cache.request("a", version: "1", scale: 2, view: square(10))
        try? await Task.sleep(nanoseconds: 300_000_000)
        XCTAssertNil(cache.slot("a").image, "drawn while the board moved")
        cache.holding = false
        let drawn = await wait { cache.slot("a").image != nil }
        XCTAssertTrue(drawn)
        XCTAssertEqual(cache.slot("a").image?.width, 20)
        XCTAssertEqual(cache.slot("a").size, CGSize(width: 10, height: 10))
        // The same picture is never drawn twice; a new version replaces it.
        let first = cache.slot("a").generation
        cache.request("a", version: "1", scale: 2, view: square(10))
        try? await Task.sleep(nanoseconds: 300_000_000)
        XCTAssertEqual(cache.slot("a").generation, first)
        cache.request("a", version: "2", scale: 2, view: square(12))
        let redrawn = await wait { cache.slot("a").generation == first + 1 }
        XCTAssertTrue(redrawn)
        XCTAssertEqual(cache.slot("a").size, CGSize(width: 12, height: 12))
        // Windows no longer drawn in detail let theirs go.
        cache.keep(["b"])
        XCTAssertNil(cache.slot("a").image)
        // Heights wait for the board too, are laid out once per version, and
        // are told again at once to whoever asks after.
        var heights: [CGFloat] = []
        cache.holding = true
        cache.measure("a", version: "1", view: AnyView(Color.red.frame(height: 30))) { heights.append($0) }
        try? await Task.sleep(nanoseconds: 300_000_000)
        XCTAssertEqual(heights, [])
        cache.holding = false
        let measured = await wait { heights == [30] }
        XCTAssertTrue(measured, "\(heights)")
        cache.measure("a", version: "1", view: AnyView(Color.red.frame(height: 99))) { heights.append($0) }
        XCTAssertEqual(heights, [30, 30])
        cache.measure("a", version: "2", view: AnyView(Color.red.frame(height: 40))) { heights.append($0) }
        let remeasured = await wait { heights == [30, 30, 40] }
        XCTAssertTrue(remeasured, "\(heights)")
    }

    func testHistoryPersistsAcrossLaunches() async throws {
        let first = model()
        first.start()
        _ = await wait { first.isOnline }
        first.flush()
        let second = model()
        XCTAssertEqual(second.state.messages["t-running"]?.count, first.state.messages["t-running"]?.count)
    }
}

extension PageReply {
    var isReply: Bool {
        if case .reply = self { return true }
        return false
    }
}

final class StatePersistenceTests: XCTestCase {
    var directory: URL!

    override func setUp() {
        directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
    }

    override func tearDown() {
        try? FileManager.default.removeItem(at: directory)
    }

    func state() -> ChatState {
        var state = ChatState()
        state.epoch = "e1"
        state.upsert(Message(id: "1", topic: "t1", from: .agent, ts: 1, text: "one"))
        state.upsert(Message(id: "2", topic: "t2", from: .agent, ts: 2, text: "two"))
        state.upsert(Message(id: "3", topic: nil, from: .agent, ts: 3, text: "root"))
        return state
    }

    func chats(_ persistence: StatePersistence) -> [String] {
        ((try? FileManager.default.contentsOfDirectory(atPath: persistence.directory.path)) ?? []).sorted()
    }

    func testEachChatIsSavedAndRemovedOnItsOwn() throws {
        let url = directory.appendingPathComponent("state.json")
        var state = state()
        let persistence = StatePersistence(url: url)
        persistence.saveNow(state)
        XCTAssertEqual(chats(persistence).count, 3)
        // The state file holds no messages; each chat has a file of its own.
        let saved = try JSONDecoder().decode(ChatState.self, from: Data(contentsOf: url))
        XCTAssertTrue(saved.messages.isEmpty)
        XCTAssertEqual(StatePersistence(url: url).load(), state)

        state.upsert(Message(id: "4", topic: "t1", from: .agent, ts: 4, text: "four"))
        state.messages["t2"] = nil
        persistence.save(state)
        persistence.saveNow(state)
        XCTAssertEqual(chats(persistence).count, 2)
        XCTAssertEqual(StatePersistence(url: url).load(), state)
    }

    func testAStateSavedWholeLoadsAndIsThenSavedByChat() throws {
        let url = directory.appendingPathComponent("state.json")
        let state = state()
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        try JSONEncoder().encode(state).write(to: url)
        let persistence = StatePersistence(url: url)
        XCTAssertEqual(persistence.load(), state)
        persistence.saveNow(state)
        XCTAssertEqual(chats(persistence).count, 3)
        XCTAssertEqual(StatePersistence(url: url).load(), state)
    }

    func testChatsOfAnUnreadableStateAreDropped() throws {
        let url = directory.appendingPathComponent("state.json")
        let persistence = StatePersistence(url: url)
        persistence.saveNow(state())
        try Data("{}".utf8).write(to: url)
        XCTAssertNil(StatePersistence(url: url).load())
        XCTAssertEqual(chats(persistence), [])
        persistence.clear()
        XCTAssertFalse(FileManager.default.fileExists(atPath: url.path))
    }
}

final class MediaTests: XCTestCase {
    func image(_ size: CGSize) -> UIImage {
        let format = UIGraphicsImageRendererFormat.default()
        format.scale = 1
        return UIGraphicsImageRenderer(size: size, format: format).image { context in
            for x in stride(from: 0, to: Int(size.width), by: 40) {
                UIColor(hue: CGFloat(x) / size.width, saturation: 0.8, brightness: 0.9, alpha: 1).setFill()
                context.fill(CGRect(x: CGFloat(x), y: 0, width: 40, height: size.height))
            }
        }
    }

    func testLargePhotosBecomeBoundedJPEGs() throws {
        let photo = try PhotoPreparation.jpeg(from: image(CGSize(width: 6000, height: 4000)))
        XCTAssertEqual(photo.mime, "image/jpeg")
        XCTAssertLessThanOrEqual(photo.data.count, PhotoPreparation.maxBytes)
        XCTAssertEqual(Array(photo.data.prefix(2)), [0xFF, 0xD8])
        let decoded = try XCTUnwrap(UIImage(data: photo.data))
        XCTAssertLessThanOrEqual(max(decoded.size.width, decoded.size.height), PhotoPreparation.maxDimension)
    }

    func testHEICIsConvertedToJPEG() throws {
        let heic = try XCTUnwrap(image(CGSize(width: 800, height: 600)).heicData())
        let photo = try PhotoPreparation.jpeg(from: heic)
        XCTAssertEqual(Array(photo.data.prefix(2)), [0xFF, 0xD8])
    }

    func testVoiceSettingsProduceM4AThatTheServerAccepts() throws {
        let url = FileManager.default.temporaryDirectory.appendingPathComponent("\(UUID().uuidString).m4a")
        defer { try? FileManager.default.removeItem(at: url) }
        do {
            let file = try AVAudioFile(forWriting: url, settings: VoiceRecorder.settings)
            let format = try XCTUnwrap(AVAudioFormat(standardFormatWithSampleRate: 24_000, channels: 1))
            let buffer = try XCTUnwrap(AVAudioPCMBuffer(pcmFormat: format, frameCapacity: 24_000))
            buffer.frameLength = 24_000
            try file.write(from: buffer)
        }
        let data = try Data(contentsOf: url)
        XCTAssertEqual(String(decoding: data[4..<8], as: UTF8.self), "ftyp")
        XCTAssertTrue(["M4A ", "mp42", "isom"].contains(String(decoding: data[8..<12], as: UTF8.self)))
    }

    func testDocumentsKeepNameAndType() throws {
        let url = FileManager.default.temporaryDirectory.appendingPathComponent("notes.txt")
        try Data("hello".utf8).write(to: url)
        let attachment = try DocumentPreparation.attachment(at: url)
        XCTAssertEqual(attachment.kind, .document)
        XCTAssertEqual(attachment.fileName, "notes.txt")
        XCTAssertEqual(attachment.mime, "text/plain")
    }

    func testStyledBoldUsesUTF16Ranges() {
        let value = styled("😀 bold", bold: [[3, 7]])
        var bold: [String] = []
        for run in value.runs
        where run[AttributeScopes.UIKitAttributes.FontAttribute.self]?.fontDescriptor.symbolicTraits.contains(.traitBold) == true {
            bold.append(String(value[run.range].characters))
        }
        XCTAssertEqual(bold, ["bold"])
    }

    func testBlobCacheRoundTrip() {
        let cache = BlobCache(directory: FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString))
        XCTAssertNil(cache.url("b1"))
        let url = cache.store(id: "b1", data: Data([1, 2, 3]), mime: "image/png")
        XCTAssertEqual(url.pathExtension, "png")
        XCTAssertEqual(cache.url("b1"), url)
        cache.clear()
        XCTAssertNil(cache.url("b1"))
    }
}

@MainActor
final class ChatScrollTests: XCTestCase {
    /// Like UIKit on a 3x phone, an offset lands on a whole pixel.
    final class PixelScrollView: UIScrollView {
        override var contentOffset: CGPoint {
            get { super.contentOffset }
            set { super.contentOffset = CGPoint(x: newValue.x, y: (newValue.y * 3).rounded() / 3) }
        }
    }

    func testAFollowingChatSettlesAtAnEndBetweenPixels() {
        let scroll = PixelScrollView(frame: CGRect(x: 0, y: 0, width: 390, height: 700))
        scroll.contentSize = CGSize(width: 390, height: 5000.25)
        let tracker = PullTracker()
        tracker.attach(scroll)
        tracker.follow(settling: 2)
        XCTAssertEqual(scroll.contentOffset.y, 4300.25, accuracy: 1)
        scroll.contentSize.height = 5100.1
        XCTAssertEqual(scroll.contentOffset.y, 4400.1, accuracy: 1)
        XCTAssertTrue(tracker.following)
    }
}

/// Marked sends keep their draft, pictures, and recordings until the agent
/// accepts them, and go again whole when rejected or failed.
@MainActor
final class MarkSendFlowTests: XCTestCase {
    var directory: URL!

    override func setUp() {
        directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        for key in [AppModel.markSendsKey, AppModel.markDraftsKey] { UserDefaults.standard.removeObject(forKey: key) }
        MockSocket.markedSends = []
        MockSocket.rejectsMarks = false
        MockSocket.failsMarks = false
    }

    override func tearDown() {
        try? FileManager.default.removeItem(at: directory)
        for key in [AppModel.markSendsKey, AppModel.markDraftsKey] { UserDefaults.standard.removeObject(forKey: key) }
        MockSocket.rejectsMarks = false
        MockSocket.failsMarks = false
    }

    func model() -> AppModel {
        AppModel(
            factory: MockServer(),
            keychain: MemoryCredentialStore(StoredCredentials(server: URL(string: "wss://mock.invalid/v1")!, token: MockServer.token, device: "d")),
            persistence: StatePersistence(url: directory.appendingPathComponent("state.json")),
            blobs: BlobCache(directory: directory.appendingPathComponent("blobs"), kept: directory.appendingPathComponent("kept")))
    }

    func wait(_ timeout: TimeInterval = 8, _ check: @escaping () -> Bool) async -> Bool {
        let deadline = Date().addingTimeInterval(timeout)
        while Date() < deadline {
            if check() { return true }
            try? await Task.sleep(nanoseconds: 20_000_000)
        }
        return check()
    }

    /// A draft with one spoken mark on the plot, and its send.
    func prepare(_ model: AppModel) -> (send: MarkSend, clip: Blob, client: String) {
        let clip = model.keepClip(
            OutgoingAttachment(kind: .voice, mime: "audio/mp4", data: Data(repeating: 7, count: 512), fileName: nil, duration: 2))
        var draft = MarkDraft(message: "g-media", topic: "t-media", blobs: ["m-img-plot"])
        draft.add(Mark(blob: "m-img-plot", note: "Bigger", region: .rect(MarkRect(x: 0.1, y: 0.1, w: 0.2, h: 0.2)), voice: clip))
        model.setMarkDraft(draft, for: "g-media")
        let plot = Blob(id: "m-img-plot", mime: "image/png", size: 100, width: 1500, height: 1000)
        let send = MarkSend(
            draft: "g-media", topic: "t-media", replyTo: "1", text: "Please fix", marks: draft.marks, marked: [plot], replyVoice: nil)
        return (send, clip, UUID().uuidString)
    }

    let picture = OutgoingAttachment(kind: .photo, mime: "image/jpeg", data: Data([0xFF, 0xD8, 0xFF, 0xD9]), fileName: nil, duration: nil)

    func sent(_ model: AppModel, _ client: String) -> Message? { model.state.sent(clientId: client, in: "t-media") }

    func testAcceptedSendLetsGoOfItsDraftPicturesAndRecordings() async throws {
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        let (send, clip, client) = prepare(model)
        XCTAssertTrue(model.postMarks(send, pictures: [(picture, [1])], clientId: client))
        XCTAssertNotNil(model.markSends[client])
        let accepted = await wait { self.sent(model, client)?.delivery == .accepted }
        XCTAssertTrue(accepted)
        let settled = await wait { model.markSends.isEmpty }
        XCTAssertTrue(settled)
        XCTAssertNil(model.markDrafts["g-media"])
        XCTAssertFalse(model.blobs.has(clip.id))
        XCTAssertFalse(model.blobs.has("local-\(client)-m0"))
        // What went: the marks, the picture with its numbers, and the note's recording.
        let frame = try XCTUnwrap(MockSocket.markedSends.last)
        XCTAssertEqual(frame["marks"].array?.count, 1)
        let attachments = frame["attachments"].array ?? []
        XCTAssertEqual(attachments.map { $0["kind"].string }, ["photo", "voice"])
        XCTAssertEqual(attachments[1]["marks"], [1])
    }

    func testARejectedSendKeepsEverythingAndGoesAgainWhole() async throws {
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        MockSocket.rejectsMarks = true
        let (send, clip, client) = prepare(model)
        model.postMarks(send, pictures: [(picture, [1])], clientId: client)
        let rejected = await wait { self.sent(model, client)?.delivery == .rejected }
        XCTAssertTrue(rejected)
        // The hub took it and the agent turned it down: nothing is let go.
        try? await Task.sleep(nanoseconds: 300_000_000)
        XCTAssertNotNil(model.markSends[client])
        XCTAssertNotNil(model.markDrafts["g-media"])
        XCTAssertTrue(model.blobs.has(clip.id))
        XCTAssertTrue(model.blobs.has("local-\(client)-m0"))
        MockSocket.rejectsMarks = false
        model.resend(try XCTUnwrap(sent(model, client)))
        let again = await wait { MockSocket.markedSends.count == 2 }
        XCTAssertTrue(again)
        let frame = try XCTUnwrap(MockSocket.markedSends.last)
        XCTAssertEqual(frame["text"].string, "Please fix")
        XCTAssertEqual(frame["marks"].array?.first?["note"].string, "Bigger")
        XCTAssertEqual((frame["attachments"].array ?? []).map { $0["kind"].string }, ["photo", "voice"])
        let settled = await wait { model.markSends.isEmpty }
        XCTAssertTrue(settled)
        XCTAssertNil(model.markDrafts["g-media"])
        XCTAssertFalse(model.blobs.has(clip.id))
    }

    func testAFailedTranscriptionKeepsTheDraftAndResendsIt() async throws {
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        MockSocket.failsMarks = true
        let (send, clip, client) = prepare(model)
        model.postMarks(send, pictures: [(picture, [1])], clientId: client)
        let failed = await wait { self.sent(model, client)?.delivery == .failed }
        XCTAssertTrue(failed)
        XCTAssertNotNil(model.markDrafts["g-media"])
        XCTAssertTrue(model.blobs.has(clip.id))
        MockSocket.failsMarks = false
        model.resend(try XCTUnwrap(sent(model, client)))
        XCTAssertNil(sent(model, client), "the failed copy gives way to the new send")
        let settled = await wait { model.markSends.isEmpty }
        XCTAssertTrue(settled)
        XCTAssertFalse(model.blobs.has(clip.id))
    }

    /// Review finding 2: a failed send with an audio time mark resends with
    /// its saved pictures, numbered as first sent.
    func testAFailedSendWithAnAudioMarkResendsItsPictures() async throws {
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        MockSocket.failsMarks = true
        MockSocket.markedSends = []
        let clip = model.keepClip(
            OutgoingAttachment(kind: .voice, mime: "audio/mp4", data: Data(repeating: 7, count: 512), fileName: nil, duration: 2))
        let sample = Blob(id: "m-aud-two", mime: "audio/mpeg", size: 864, fileName: "whoosh-2.mp3", durationMs: 1850)
        let plot = Blob(id: "m-img-plot", mime: "image/png", size: 100, width: 1500, height: 1000)
        var draft = MarkDraft(message: "g-media", topic: "t-media", blobs: [sample.id, plot.id])
        draft.audio = [sample.id]
        draft.add(Mark(blob: sample.id, note: "Cut here", time: .at(420), voice: clip))
        draft.add(Mark(blob: plot.id, note: "Bigger", region: .rect(MarkRect(x: 0.1, y: 0.1, w: 0.2, h: 0.2))))
        XCTAssertEqual(draft.pictures.map(\.numbers), [[2]])
        model.setMarkDraft(draft, for: "g-media")
        let send = MarkSend(draft: "g-media", topic: "t-media", replyTo: "1", text: "", marks: draft.marks, marked: [sample, plot], replyVoice: nil)
        let client = UUID().uuidString
        model.postMarks(send, pictures: [(picture, [2])], clientId: client)
        let failed = await wait { self.sent(model, client)?.delivery == .failed }
        XCTAssertTrue(failed)
        MockSocket.failsMarks = false
        model.resend(try XCTUnwrap(sent(model, client)))
        let settled = await wait { model.markSends.isEmpty }
        XCTAssertTrue(settled, "resent, not refused for missing pictures")
        let again = try XCTUnwrap(MockSocket.markedSends.last)
        XCTAssertEqual((again["attachments"].array ?? []).filter { $0["kind"] == "photo" }.map { $0["marks"] }, [[2]])
    }

    func testARestartSettlesASendAcceptedMeanwhile() async throws {
        let first = model()
        first.start()
        _ = await wait { first.isOnline }
        MockSocket.rejectsMarks = true
        let (send, clip, client) = prepare(first)
        first.postMarks(send, pictures: [(picture, [1])], clientId: client)
        _ = await wait { self.sent(first, client)?.delivery == .rejected }
        // As if the agent accepted it after the app last heard: the saved state says so.
        var state = first.state
        let id = try XCTUnwrap(sent(first, client)).id
        _ = state.apply(["type": "outcome", "seq": .number(Double(state.seq + 1)), "topic": "t-media", "id": .string(id), "outcome": "accepted"])
        XCTAssertEqual(state.sent(clientId: client, in: "t-media")?.delivery, .accepted)
        StatePersistence(url: directory.appendingPathComponent("state.json")).saveNow(state)
        XCTAssertNotNil(AppModel.loadMarkSends()[client])
        let second = model()
        second.start()
        XCTAssertTrue(second.markSends.isEmpty)
        XCTAssertNil(AppModel.loadMarkSends()[client])
        XCTAssertNil(second.markDrafts["g-media"])
        XCTAssertFalse(second.blobs.has(clip.id))
    }
}

/// A player whose item isn't ready yet takes no seek: the latest waits.
@MainActor
final class VideoPlaybackTests: XCTestCase {
    func testSeeksAndStepsWaitForTheItem() {
        let playback = VideoPlayback(blob: Blob(id: "m-v", mime: "video/mp4", size: 1, durationMs: 6000))
        playback.seek(to: 3, exact: true)
        XCTAssertEqual(playback.pendingSeek?.seconds, 3)
        XCTAssertEqual(playback.time, 3)
        // Scrubbing while loading: only the latest is kept, approximate.
        playback.seek(to: 4.5, exact: false)
        XCTAssertEqual(playback.pendingSeek?.seconds, 4.5)
        XCTAssertEqual(playback.pendingSeek?.exact, false)
        // A frame step while loading moves the waiting seek, exactly.
        playback.step(1)
        XCTAssertEqual(playback.pendingSeek?.seconds ?? 0, 4.5 + 1.0 / 30, accuracy: 1e-9)
        XCTAssertEqual(playback.pendingSeek?.exact, true)
        XCTAssertEqual(playback.player.currentTime().seconds, 0)
        // Past the end is the end.
        playback.seek(to: 99, exact: true)
        XCTAssertEqual(playback.pendingSeek?.seconds, 6)
    }
}

/// Paused-frame marks sit where the player draws the picture, in its own view.
@MainActor
final class PlayerMarksTests: XCTestCase {
    func testMarksUseThePlayersPictureRect() {
        let bounds = CGRect(x: 0, y: 0, width: 402, height: 874)
        // The player's own rect wins: it already knows the safe area is ignored.
        let video = CGRect(x: 0, y: 324, width: 402, height: 226)
        XCTAssertEqual(PlayerSurface.pictureRect(videoRect: video, bounds: bounds, aspect: 16 / 9), video)
        // Before it knows, the picture fitted to the same view.
        let fitted = PlayerSurface.pictureRect(videoRect: .zero, bounds: bounds, aspect: 16 / 9)
        XCTAssertEqual(fitted.width, 402, accuracy: 0.5)
        XCTAssertEqual(fitted.midY, bounds.midY, accuracy: 0.5)
        // The overlay is the player view's own child, the same size.
        let surface = PlayerSurface.Surface(frame: bounds)
        surface.layoutIfNeeded()
        XCTAssertTrue(surface.overlay.superview === surface)
        XCTAssertEqual(surface.overlay.frame, bounds)
    }
}

/// The marks canvas keeps its zoom when the keyboard comes and goes, keeps
/// its overlay's backing store bounded, and redraws only what drawing shows.
@MainActor
final class MarkCanvasTests: XCTestCase {
    func testZoomSurvivesASizeChange() {
        let canvas = MarkCanvas.CanvasScroll()
        canvas.frame = CGRect(x: 0, y: 0, width: 400, height: 600)
        canvas.setImage(nil, aspect: 1.5)
        canvas.layoutIfNeeded()
        canvas.zoomScale = 3
        canvas.layoutIfNeeded()
        // The keyboard takes the lower part, then gives it back.
        canvas.frame = CGRect(x: 0, y: 0, width: 400, height: 300)
        canvas.layoutIfNeeded()
        XCTAssertEqual(canvas.zoomScale, 3, accuracy: 0.01)
        canvas.frame = CGRect(x: 0, y: 0, width: 400, height: 600)
        canvas.layoutIfNeeded()
        XCTAssertEqual(canvas.zoomScale, 3, accuracy: 0.01)
        // A new picture starts fitted.
        canvas.setImage(nil, aspect: 0.75)
        canvas.layoutIfNeeded()
        XCTAssertEqual(canvas.zoomScale, 1, accuracy: 0.01)
    }

    func testTheOverlayBackingIsBounded() {
        let size = CGSize(width: 400, height: 267)
        XCTAssertEqual(MarkCanvas.Overlay.backingScale(screen: 3, zoom: 1, size: size), 3)
        XCTAssertEqual(MarkCanvas.Overlay.backingScale(screen: 3, zoom: 6, size: size), 9, "at most three times the screen")
        XCTAssertLessThanOrEqual(MarkCanvas.Overlay.backingScale(screen: 3, zoom: 6, size: CGSize(width: 1400, height: 900)) * 1400, 4096.5)
    }

    func testANoteTypedRedrawsNothing() {
        let overlay = MarkCanvas.Overlay(frame: CGRect(x: 0, y: 0, width: 400, height: 300))
        var mark = Mark(id: "a", number: 1, blob: "m", region: .rect(MarkRect(x: 0.1, y: 0.1, w: 0.2, h: 0.2)))
        overlay.show([mark], selected: "a")
        let drawn = overlay.fullRedraws
        mark.note = "Bigger"
        overlay.show([mark], selected: "a")
        XCTAssertEqual(overlay.fullRedraws, drawn)
        mark.region = .rect(MarkRect(x: 0.2, y: 0.1, w: 0.2, h: 0.2))
        overlay.show([mark], selected: "a")
        XCTAssertEqual(overlay.fullRedraws, drawn + 1)
        overlay.show([mark], selected: nil)
        XCTAssertEqual(overlay.fullRedraws, drawn + 2)
    }
}

/// Players exist only near the page shown, and a page leaving lets its go.
@MainActor
final class PlayerLifetimeTests: XCTestCase {
    func item(_ id: String, video: Bool) -> MediaItem {
        MediaItem(blob: Blob(id: id, mime: video ? "video/mp4" : "image/png", size: 1, durationMs: video ? 1000 : nil), message: "1", topic: "t")
    }

    func testOnlyTheShownPageAndItsNeighboursHavePlayers() {
        let items = [item("v1", video: true), item("p1", video: false), item("v2", video: true), item("v3", video: true), item("v4", video: true)]
        XCTAssertEqual(MediaViewer.playerWindow(items, around: "v1"), ["v1"])
        XCTAssertEqual(MediaViewer.playerWindow(items, around: "p1"), ["v1", "v2"])
        XCTAssertEqual(MediaViewer.playerWindow(items, around: "v3"), ["v2", "v3", "v4"])
        XCTAssertEqual(MediaViewer.playerWindow(items, around: "gone"), [])
    }

    func testStopLetsGoOfTheItem() {
        let playback = VideoPlayback(blob: Blob(id: "m-v", mime: "video/mp4", size: 1, durationMs: 1000))
        playback.player.replaceCurrentItem(with: AVPlayerItem(url: URL(fileURLWithPath: "/nonexistent/clip.mp4")))
        playback.seek(to: 0.5, exact: true)
        playback.stop()
        XCTAssertNil(playback.player.currentItem)
        XCTAssertNil(playback.pendingSeek)
        XCTAssertNil(playback.asset)
        XCTAssertEqual(playback.phase, .loading)
    }
}

/// A frame step is one step per tap, and repeats only once held.
@MainActor
final class RepeaterTests: XCTestCase {
    func testRepeatsOnlyAfterAHold() async {
        let repeater = Repeater()
        var count = 0
        repeater.begin(delay: 0.3, every: 0.1) { count += 1 }
        try? await Task.sleep(nanoseconds: 200_000_000)
        XCTAssertEqual(count, 0, "a tap's press doesn't repeat")
        try? await Task.sleep(nanoseconds: 350_000_000)
        XCTAssertGreaterThanOrEqual(count, 1)
        repeater.stop()
        let stopped = count
        try? await Task.sleep(nanoseconds: 300_000_000)
        XCTAssertEqual(count, stopped)
    }
}

/// Try Again tries again, however many times it failed before.
@MainActor
final class VideoRetryTests: XCTestCase {
    func testTryAgainAlwaysAsksAgain() async {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        // Never online: every ask is refused at once.
        let model = AppModel(
            factory: MockServer(), keychain: MemoryCredentialStore(nil),
            persistence: StatePersistence(url: directory.appendingPathComponent("state.json")),
            blobs: BlobCache(directory: directory.appendingPathComponent("blobs")))
        let playback = VideoPlayback(blob: Blob(id: "m-v", mime: "video/mp4", size: 1, durationMs: 1000))
        await playback.start(model: model)
        XCTAssertEqual(playback.loads, 1)
        if case .failed = playback.phase {} else { XCTFail("refused while offline: \(playback.phase)") }
        for attempt in 2...5 {
            await playback.retry(model: model)
            XCTAssertEqual(playback.loads, attempt)
        }
    }
}

/// Full screen takes the inline tile's player as it is, and gives it back the same way.
@MainActor
final class VideoHandoverTests: XCTestCase {
    var directory: URL!

    override func setUp() {
        directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        // The repository's tiny video, one second of H.264.
        MockSocket.mediaURL = TestFiles.url("media/tiny.mp4").absoluteString
        MockSocket.mediaRequests = 0
        MockSocket.mediaAsks = [:]
    }

    override func tearDown() {
        try? FileManager.default.removeItem(at: directory)
        MockSocket.mediaURL = nil
    }

    func online() async -> AppModel {
        let model = AppModel(
            factory: MockServer(),
            keychain: MemoryCredentialStore(StoredCredentials(server: URL(string: "wss://mock.invalid/v1")!, token: MockServer.token, device: "d")),
            persistence: StatePersistence(url: directory.appendingPathComponent("state.json")),
            blobs: BlobCache(directory: directory.appendingPathComponent("blobs"), kept: directory.appendingPathComponent("kept")))
        model.start()
        let deadline = Date().addingTimeInterval(5)
        while !model.isOnline && Date() < deadline { try? await Task.sleep(nanoseconds: 20_000_000) }
        return model
    }

    let intro = Blob(id: "m-vid-intro", mime: "video/mp4", size: 1, width: 160, height: 90, durationMs: 1000)
    let portrait = Blob(id: "m-vid-portrait", mime: "video/mp4", size: 1, width: 160, height: 90, durationMs: 1000)
    var items: [MediaItem] {
        [
            MediaItem(blob: intro, message: "1", topic: "t-media"),
            MediaItem(blob: Blob(id: "m-img-hero", mime: "image/png", size: 1), message: "2", topic: "t-media"),
            MediaItem(blob: portrait, message: "2", topic: "t-media"),
        ]
    }

    func testFullScreenAdoptsTheInlinePlayerAsItIs() async throws {
        let model = await online()
        // Playing in place.
        let tile = VideoPlayback(blob: intro)
        await tile.start(model: model, play: true)
        XCTAssertEqual(MockSocket.mediaAsks[intro.id], 1)
        let player = tile.player
        let item = try XCTUnwrap(player.currentItem)
        tile.seek(to: 0.5, exact: true)
        // Full screen: the page for it has the very same player.
        let viewer = ViewerPlayers(adopted: tile)
        viewer.keep(around: intro.id, in: items)
        XCTAssertTrue(viewer.players[intro.id] === tile)
        // The page starts it as a page does: nothing is loaded, asked for, or replaced.
        try await XCTUnwrap(viewer.players[intro.id]).start(model: model, at: 0.5, play: true)
        XCTAssertEqual(tile.loads, 1)
        XCTAssertEqual(MockSocket.mediaAsks[intro.id], 1, "no new media request for it")
        XCTAssertTrue(tile.player === player)
        XCTAssertTrue(player.currentItem === item)
        XCTAssertEqual(tile.time, 0.5, accuracy: 0.05)
        XCTAssertTrue(tile.playing)
        // Its page leaves: paused, kept whole for the tile.
        viewer.keep(around: portrait.id, in: items)
        XCTAssertNil(viewer.players[intro.id])
        XCTAssertTrue(player.currentItem === item)
        XCTAssertFalse(tile.playing)
        let neighbour = try XCTUnwrap(viewer.players[portrait.id])
        XCTAssertFalse(neighbour === tile)
        await neighbour.start(model: model)
        XCTAssertNotNil(neighbour.player.currentItem)
        // Back to it: the same player again, and the viewer's own player, out of reach, let go.
        viewer.keep(around: intro.id, in: items)
        XCTAssertTrue(viewer.players[intro.id] === tile)
        XCTAssertNil(viewer.players[portrait.id])
        XCTAssertNil(neighbour.player.currentItem)
        tile.play()
        // Closing hands it back still playing, as it is.
        viewer.close()
        XCTAssertTrue(viewer.players.isEmpty)
        XCTAssertTrue(tile.playing)
        XCTAssertTrue(tile.player === player)
        XCTAssertTrue(player.currentItem === item)
        XCTAssertEqual(tile.loads, 1)
        XCTAssertEqual(MockSocket.mediaAsks[intro.id], 1, "no new media request for it")
    }

    func testExpandedWhileStillLoadingAsksOnce() async throws {
        let model = await online()
        let tile = VideoPlayback(blob: intro)
        // Tapped to play, then straight to full screen before the URL came.
        let tapped = Task { await tile.start(model: model, play: true) }
        await tile.start(model: model, at: 0, play: true)
        await tapped.value
        XCTAssertEqual(tile.loads, 1)
        XCTAssertEqual(MockSocket.mediaAsks[intro.id], 1)
    }

    func testAStopDuringALoadLeavesNothingBehind() async throws {
        let model = await online()
        let playback = VideoPlayback(blob: intro)
        let loading = Task { await playback.start(model: model, play: true) }
        // The page leaves while the URL is on its way.
        while playback.loads == 0 { await Task.yield() }
        XCTAssertNil(playback.asset, "still asking")
        playback.stop()
        await loading.value
        XCTAssertNil(playback.player.currentItem)
        XCTAssertNil(playback.asset)
    }

    func testAURLIsKeptUntilCloseToItsExpiry() async throws {
        let model = await online()
        let first = VideoPlayback(blob: intro)
        await first.start(model: model)
        // The viewer opening on a video the tile already streams asks for no new URL.
        let second = VideoPlayback(blob: intro)
        await second.start(model: model)
        XCTAssertEqual(MockSocket.mediaAsks[intro.id], 1)
        XCTAssertNotNil(second.asset)
    }
}

/// The marks editor's playing, on a real 30-second clip.
@MainActor
final class EditorPlayerTests: XCTestCase {
    var directory: URL!
    let clip = Blob(id: "m-vid-intro", mime: "video/mp4", size: 1, width: 256, height: 144, durationMs: 30_000)

    override func setUp() {
        directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        // Thirty seconds at 30 fps, silent.
        MockSocket.mediaURL = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
            .appendingPathComponent("Media/count.mp4").absoluteString
        MockSocket.mediaAsks = [:]
    }

    override func tearDown() {
        try? FileManager.default.removeItem(at: directory)
        MockSocket.mediaURL = nil
    }

    func online() async -> AppModel {
        let model = AppModel(
            factory: MockServer(),
            keychain: MemoryCredentialStore(StoredCredentials(server: URL(string: "wss://mock.invalid/v1")!, token: MockServer.token, device: "d")),
            persistence: StatePersistence(url: directory.appendingPathComponent("state.json")),
            blobs: BlobCache(directory: directory.appendingPathComponent("blobs"), kept: directory.appendingPathComponent("kept")))
        model.start()
        let deadline = Date().addingTimeInterval(5)
        while !model.isOnline && Date() < deadline { try? await Task.sleep(nanoseconds: 20_000_000) }
        return model
    }

    func until(_ seconds: Double = 20, _ condition: @escaping () -> Bool) async {
        let deadline = Date().addingTimeInterval(seconds)
        while !condition() && Date() < deadline { try? await Task.sleep(nanoseconds: 20_000_000) }
    }

    /// The editor's way in: its frames need only the asset; the player gets its item on Play.
    func loaded() async -> VideoPlayback {
        let model = await online()
        let playback = VideoPlayback(blob: clip, muted: true)
        await playback.start(model: model, at: 0, item: false)
        XCTAssertNotNil(playback.asset)
        XCTAssertNil(playback.player.currentItem, "no item until it plays")
        // The model must outlive the test's use of the player.
        models.append(model)
        return playback
    }

    var models: [AppModel] = []

    /// The player's own clock: the Linux simulator's time observer is quiet in tests.
    func now(_ playback: VideoPlayback) -> Double { playback.player.currentTime().seconds }

    func testPlayThenPauseLandsTheMarkOnTheFrameShown() async {
        let playback = await loaded()
        let editor = EditorPlayer()
        XCTAssertTrue(editor.play(playback, from: 0))
        XCTAssertTrue(editor.playing)
        XCTAssertFalse(playback.muted, "plays with sound, as the chat does")
        XCTAssertNotNil(playback.player.currentItem)
        await until { self.now(playback) > 0.4 }
        XCTAssertGreaterThan(now(playback), 0.4, "the video plays")

        var landed: Double?
        var shown = -1.0
        var stillWhileLanding = false
        await editor.pause(playback) { at in
            stillWhileLanding = !playback.playing
            shown = self.now(playback)
            landed = at
        }
        XCTAssertTrue(stillWhileLanding, "paused before its frame is read")
        XCTAssertFalse(editor.live)
        XCTAssertFalse(playback.playing)
        guard let landed else { return XCTFail("no frame landed") }
        XCTAssertGreaterThan(landed, 0.3)
        XCTAssertEqual(landed, ((shown * 30 + 1e-6).rounded(.down) + 0.5) / 30, accuracy: 1e-6, "halfway through the frame showing")

        // A frame mark made now is at the paused frame.
        var draft = MarkDraft(message: "g-media", topic: "t-media", blobs: [clip.id])
        let mark = draft.add(Mark(blob: clip.id, time: .at(Int((landed * 1000).rounded()))))
        XCTAssertEqual(Double(mark.time?.frameMs ?? -1), shown * 1000, accuracy: 1000.0 / 30)
        playback.stop()
    }

    func testPlayedToTheEndStopsThereAndPlaysAgainFromTheStart() async {
        let playback = await loaded()
        let editor = EditorPlayer()
        XCTAssertTrue(editor.play(playback, from: 0))
        await until(60) { self.now(playback) > 29.9 }
        try? await Task.sleep(nanoseconds: 500_000_000)
        XCTAssertGreaterThan(now(playback), 29.9, "no loop: it stops at the end")
        XCTAssertTrue(editor.live, "the editor pauses it on its last frame")
        var landed: Double?
        await editor.pause(playback) { landed = $0 }
        XCTAssertEqual(landed ?? -1, 30 - 0.5 / 30, accuracy: 1e-6, "on the last frame that can be marked")
        XCTAssertGreaterThan(now(playback), 29.5, "still at the end, not looped")

        XCTAssertTrue(editor.play(playback, from: landed ?? 0))
        XCTAssertLessThan(playback.time, 0.2, "Play from the end starts again at 0")
        playback.stop()
    }

    /// Review finding 7: paused before its item is ready, it stands where Play started it, not at 0.
    func testAPauseBeforeTheItemIsReadyStandsWhereItPlaysFrom() async {
        let playback = await loaded()
        let editor = EditorPlayer()
        XCTAssertTrue(editor.play(playback, from: 8))
        XCTAssertNotEqual(playback.player.currentItem?.status, .readyToPlay, "still loading")
        var landed: Double?
        await editor.pause(playback) { landed = $0 }
        XCTAssertEqual(landed ?? -1, 8, accuracy: 1.0 / 30)
        playback.stop()
    }

    /// Review finding 8: opened at one place, moved to another before the first Play, it plays from there.
    func testTheFirstPlayStartsWhereTheOwnerStands() async {
        let model = await online()
        let playback = VideoPlayback(blob: clip, muted: true)
        await playback.start(model: model, at: 12, item: false)
        models.append(model)
        let editor = EditorPlayer()
        XCTAssertTrue(editor.play(playback, from: 0))
        await until { playback.player.currentItem?.status == .readyToPlay && self.now(playback) > 0.1 }
        XCTAssertLessThan(now(playback), 5, "from 0, not from 12")
        playback.stop()
    }

    func testAScrubOrLeavingStopsAtOnce() async {
        let playback = await loaded()
        let editor = EditorPlayer()
        editor.play(playback, from: 0)
        await until { self.now(playback) > 0.4 }
        let at = editor.stop(playback)
        XCTAssertGreaterThan(at ?? -1, 0.3)
        XCTAssertFalse(editor.live)
        XCTAssertFalse(playback.playing)
        XCTAssertNil(editor.stop(playback), "nothing to stop once stopped")
        playback.stop()
    }
}

/// Videos played are kept whole on the device, and played from there after.
@MainActor
final class VideoCacheTests: XCTestCase {
    var directory: URL!
    var source: URL!
    var size = 0
    var models: [AppModel] = []

    /// Counts downloads; `cut` keeps only part of each, as a dropped connection does.
    final class Fetcher: @unchecked Sendable {
        let lock = NSLock()
        private var count = 0
        var cut = false
        var fails = false
        /// Seconds each download takes.
        var slow: Double = 0
        var downloads: Int { lock.withLock { count } }

        func fetch(_ url: URL) async throws -> URL {
            lock.withLock { count += 1 }
            if slow > 0 { try? await Task.sleep(nanoseconds: UInt64(slow * 1e9)) }
            if fails { throw URLError(.networkConnectionLost) }
            let temp = FileManager.default.temporaryDirectory.appendingPathComponent("fetch-\(UUID().uuidString)")
            var data = try Data(contentsOf: url)
            if cut { data = data.prefix(data.count / 2) }
            try data.write(to: temp)
            return temp
        }
    }

    override func setUp() {
        directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        source = TestFiles.url("media/tiny.mp4")
        size = ((try? FileManager.default.attributesOfItem(atPath: source.path))?[.size] as? NSNumber).map { Int($0.int64Value) } ?? 0
        MockSocket.mediaURL = source.absoluteString
        MockSocket.mediaAsks = [:]
    }

    override func tearDown() {
        try? FileManager.default.removeItem(at: directory)
        MockSocket.mediaURL = nil
    }

    var blob: Blob { Blob(id: "m-vid-intro", mime: "video/mp4", size: size, width: 160, height: 90, durationMs: 1000) }

    func online(_ fetcher: Fetcher, cap: Int64 = VideoKeeping.cap) async -> AppModel {
        let model = AppModel(
            factory: MockServer(),
            keychain: MemoryCredentialStore(StoredCredentials(server: URL(string: "wss://mock.invalid/v1")!, token: MockServer.token, device: "d")),
            persistence: StatePersistence(url: directory.appendingPathComponent("state.json")),
            blobs: BlobCache(directory: directory.appendingPathComponent("blobs"), kept: directory.appendingPathComponent("kept")))
        model.videoCache = VideoCache(directory: directory.appendingPathComponent("videos"), cap: cap, fetch: { try await fetcher.fetch($0) })
        model.start()
        let deadline = Date().addingTimeInterval(5)
        while !model.isOnline && Date() < deadline { try? await Task.sleep(nanoseconds: 20_000_000) }
        models.append(model)
        return model
    }

    /// Every file left under the cache, temporary ones included.
    func files() -> [String] {
        let videos = directory.appendingPathComponent("videos")
        guard let walk = FileManager.default.enumerator(at: videos, includingPropertiesForKeys: [.isRegularFileKey]) else { return [] }
        return walk.compactMap { $0 as? URL }.filter { (try? $0.resourceValues(forKeys: [.isRegularFileKey]).isRegularFile) == true }.map(\.lastPathComponent)
    }

    func testASecondPlayAsksForNothingAndFetchesNothing() async {
        XCTAssertGreaterThan(size, 0)
        let fetcher = Fetcher()
        let model = await online(fetcher)
        let first = VideoPlayback(blob: blob)
        await first.start(model: model, play: true)
        XCTAssertEqual(MockSocket.mediaAsks[blob.id], 1)
        XCTAssertEqual(first.asset?.url, source, "the first play streams")
        let kept = await model.videoCache.downloading(blob.id)?.value
        XCTAssertEqual(kept, model.videoCache.target(blob))
        XCTAssertEqual(fetcher.downloads, 1)
        first.stop()

        // Later, the grant long gone: a new player plays the copy.
        model.mediaGrants = [:]
        let second = VideoPlayback(blob: blob)
        await second.start(model: model, play: true)
        XCTAssertEqual(MockSocket.mediaAsks[blob.id], 1, "no media request")
        XCTAssertEqual(fetcher.downloads, 1, "no download")
        XCTAssertEqual(second.asset?.url, model.videoCache.target(blob))
        XCTAssertNotNil(second.player.currentItem)
        XCTAssertNil(model.videoCache.downloading(blob.id))
        // Posters, frames and marked frames read the same copy.
        let url = await model.videoURL(blob)
        XCTAssertEqual(url, model.videoCache.target(blob))
        XCTAssertEqual(MockSocket.mediaAsks[blob.id], 1)
        second.stop()
    }

    func testPlayPressedBeforeItsURLCameStillKeepsACopy() async {
        let fetcher = Fetcher()
        let model = await online(fetcher)
        let playback = VideoPlayback(blob: blob)
        playback.play()
        await playback.start(model: model)
        let kept = await model.videoCache.downloading(blob.id)?.value
        XCTAssertEqual(kept, model.videoCache.target(blob))
        XCTAssertEqual(fetcher.downloads, 1)
        playback.stop()
    }

    func testAVideoShownButNotPlayedDownloadsNothing() async {
        let fetcher = Fetcher()
        let model = await online(fetcher)
        let shown = VideoPlayback(blob: blob)
        await shown.start(model: model)
        _ = await model.videoURL(blob)
        XCTAssertEqual(fetcher.downloads, 0)
        XCTAssertNil(model.videoCache.downloading(blob.id))
        shown.stop()
    }

    func testATruncatedDownloadLeavesNoCopyAndPlaybackStreams() async {
        let fetcher = Fetcher()
        fetcher.cut = true
        let model = await online(fetcher)
        let playback = VideoPlayback(blob: blob)
        await playback.start(model: model, play: true)
        let kept = await model.videoCache.downloading(blob.id)?.value
        XCTAssertNil(kept)
        XCTAssertNil(model.videoCache.file(blob))
        XCTAssertEqual(files(), [], "nothing left behind, no partial file")
        XCTAssertEqual(playback.asset?.url, source, "still streaming")
        XCTAssertNotNil(playback.player.currentItem)
        XCTAssertTrue(playback.playing)
        playback.stop()

        // A failed one too.
        fetcher.cut = false
        fetcher.fails = true
        let again = await model.videoCache.keep(blob, from: source).value
        XCTAssertNil(again)
        XCTAssertEqual(files(), [])
    }

    func testOneDownloadPerBlob() async {
        let fetcher = Fetcher()
        let model = await online(fetcher)
        let one = model.videoCache.keep(blob, from: source)
        let two = model.videoCache.keep(blob, from: source)
        let (a, b) = (await one.value, await two.value)
        XCTAssertEqual(a, b)
        XCTAssertNotNil(a)
        XCTAssertEqual(fetcher.downloads, 1)
        _ = await model.videoCache.keep(blob, from: source).value
        XCTAssertEqual(fetcher.downloads, 1, "kept: nothing to download")
    }

    /// Review finding 12: a copy a player has open stays, however old.
    func testACopyInPlayIsNeverEvicted() async {
        let fetcher = Fetcher()
        let model = await online(fetcher, cap: Int64(size) * 3 / 2)
        var older = blob
        older.id = "m-vid-older"
        _ = await model.videoCache.keep(older, from: source).value
        let playing = VideoPlayback(blob: older)
        await playing.start(model: model, play: true)
        XCTAssertEqual(playing.asset?.url, model.videoCache.target(older), "plays the copy")
        try? await Task.sleep(nanoseconds: 1_100_000_000)
        _ = await model.videoCache.keep(blob, from: source).value
        XCTAssertNotNil(model.videoCache.file(older), "kept while it plays")
        playing.stop()
        // Once let go, it is the first to go.
        var third = blob
        third.id = "m-vid-third"
        _ = await model.videoCache.keep(third, from: source).value
        XCTAssertNil(model.videoCache.file(older))
    }

    /// Review finding 17: a clear while a download runs leaves nothing behind.
    func testAClearDuringADownloadKeepsNothing() async {
        let fetcher = Fetcher()
        fetcher.slow = 0.5
        let model = await online(fetcher)
        let download = model.videoCache.keep(blob, from: source)
        model.videoCache.clear()
        let kept = await download.value
        XCTAssertNil(kept)
        XCTAssertEqual(files(), [])
    }

    /// Review finding 17: offline, a copy on the device can still be read.
    func testOfflineAKeptCopyCanBeRead() async throws {
        let model = AppModel(
            factory: MockServer(),
            keychain: MemoryCredentialStore(StoredCredentials(server: URL(string: "wss://mock.invalid/v1")!, token: MockServer.token, device: "d")),
            persistence: StatePersistence(url: directory.appendingPathComponent("state.json")),
            blobs: BlobCache(directory: directory.appendingPathComponent("blobs"), kept: directory.appendingPathComponent("kept")))
        model.videoCache = VideoCache(directory: directory.appendingPathComponent("videos"))
        XCTAssertFalse(model.isOnline)
        XCTAssertFalse(model.canRead(blob))
        let target = model.videoCache.target(blob)
        try FileManager.default.createDirectory(at: target.deletingLastPathComponent(), withIntermediateDirectories: true)
        try FileManager.default.copyItem(at: source, to: target)
        XCTAssertTrue(model.canRead(blob))
    }

    /// Review finding 17: unpairing forgets caption choices and marked frames.
    func testUnpairingForgetsCaptionsAndFrames() async throws {
        let model = await online(Fetcher())
        let defaults = try XCTUnwrap(UserDefaults(suiteName: "unpair-\(UUID().uuidString)"))
        model.subtitles = SubtitleStore(directory: directory.appendingPathComponent("subtitles"), defaults: defaults)
        let track = Subtitle(id: "m-t", fileName: "intro.narration.srt", role: .narration, label: "Narration", cues: 1)
        var video = blob
        video.subtitles = [track]
        model.subtitles.choose(track, for: video)
        MarkedFrames.store([(key: "m-v@0", image: UIGraphicsImageRenderer(size: CGSize(width: 2, height: 2)).image { _ in })])
        model.unpair()
        XCTAssertNil(defaults.dictionary(forKey: SubtitleStore.choicesKey))
        XCTAssertNil(SubtitleStore(directory: directory.appendingPathComponent("subtitles"), defaults: defaults).chosen(video))
        XCTAssertEqual(MarkedFrames.cached, 0)
    }

    func testTheLeastRecentlyUsedCopyGoesOverTheCap() async {
        let fetcher = Fetcher()
        // Room for one copy and a half.
        let model = await online(fetcher, cap: Int64(size) * 3 / 2)
        var older = blob
        older.id = "m-vid-older"
        _ = await model.videoCache.keep(older, from: source).value
        XCTAssertNotNil(model.videoCache.file(older))
        try? await Task.sleep(nanoseconds: 1_100_000_000)
        _ = await model.videoCache.keep(blob, from: source).value
        XCTAssertNotNil(model.videoCache.file(blob), "the one just kept stays")
        XCTAssertNil(model.videoCache.file(older), "the older one went")
    }
}

/// The frames under a marked reply.
@MainActor
final class MarkedFrameTests: XCTestCase {
    var directory: URL!
    var source: URL!
    var size = 0
    var models: [AppModel] = []

    override func setUp() {
        directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        source = TestFiles.url("media/tiny.mp4")
        size = ((try? FileManager.default.attributesOfItem(atPath: source.path))?[.size] as? NSNumber).map { Int($0.int64Value) } ?? 0
        MockSocket.mediaURL = source.absoluteString
        MockSocket.mediaAsks = [:]
        MarkedFrames.clear()
    }

    override func tearDown() {
        try? FileManager.default.removeItem(at: directory)
        MockSocket.mediaURL = nil
        MarkedFrames.clear()
    }

    var blob: Blob { Blob(id: "m-vid-intro", mime: "video/mp4", size: size, width: 160, height: 90, durationMs: 1000) }

    func online() async -> AppModel {
        let model = AppModel(
            factory: MockServer(),
            keychain: MemoryCredentialStore(StoredCredentials(server: URL(string: "wss://mock.invalid/v1")!, token: MockServer.token, device: "d")),
            persistence: StatePersistence(url: directory.appendingPathComponent("state.json")),
            blobs: BlobCache(directory: directory.appendingPathComponent("blobs"), kept: directory.appendingPathComponent("kept")))
        model.videoCache = VideoCache(directory: directory.appendingPathComponent("videos"), fetch: { _ in throw URLError(.cancelled) })
        model.start()
        let deadline = Date().addingTimeInterval(5)
        while !model.isOnline && Date() < deadline { try? await Task.sleep(nanoseconds: 20_000_000) }
        models.append(model)
        return model
    }

    /// Five frame marks on one video, the last on its last readable frame, as the editor places it.
    let times = [100, 300, 500, 700, 966]

    func loadAll(_ blob: Blob, _ model: AppModel) async -> [MarkedFrames.Outcome] {
        // As the message shows them: each picture asks at once.
        var outcomes: [Int: MarkedFrames.Outcome] = [:]
        await withTaskGroup(of: (Int, MarkedFrames.Outcome).self) { group in
            for time in times {
                group.addTask { @MainActor in (time, await MarkedFrames.image(blob, timeMs: time, among: self.times, model: model)) }
            }
            for await (time, outcome) in group { outcomes[time] = outcome }
        }
        return times.map { outcomes[$0] ?? .failed }
    }

    func loaded(_ outcome: MarkedFrames.Outcome) -> Bool {
        if case .image = outcome { return true }
        return false
    }

    func testEveryFrameOfOneVideoLoadsFromOneReadOfOneAsset() async {
        let model = await online()
        let outcomes = await loadAll(blob, model)
        XCTAssertEqual(outcomes.filter(loaded).count, times.count, "every marked frame loads")
        XCTAssertEqual(MockSocket.mediaAsks[blob.id], 1, "one media request")
        XCTAssertEqual(MarkedFrames.opened[blob.id], 1, "one asset for all its marks")
    }

    /// Review finding 6: a read that crosses the memory limit keeps its own frames.
    func testAReadPastTheLimitKeepsItsOwnFrames() async {
        let model = await online()
        let filler = UIGraphicsImageRenderer(size: CGSize(width: 2, height: 2)).image { _ in }
        MarkedFrames.store((0..<(MarkedFrames.limit - 2)).map { (key: "m-other@\($0)", image: filler) })
        let outcomes = await loadAll(blob, model)
        XCTAssertEqual(outcomes.filter(loaded).count, times.count)
        XCTAssertTrue(times.allSatisfy { MarkedFrames.cached(blob, $0) }, "every frame just read is still there")
        XCTAssertLessThanOrEqual(MarkedFrames.cached, MarkedFrames.limit)
    }

    func testAVideoPlayedBeforeGivesItsFramesWithNoNetwork() async {
        let model = await online()
        // Its kept copy, as a play leaves it.
        let target = model.videoCache.target(blob)
        try? FileManager.default.createDirectory(at: target.deletingLastPathComponent(), withIntermediateDirectories: true)
        try? FileManager.default.copyItem(at: source, to: target)
        let outcomes = await loadAll(blob, model)
        XCTAssertEqual(outcomes.filter(loaded).count, times.count)
        XCTAssertNil(MockSocket.mediaAsks[blob.id], "no media request")
    }

    func testAFrameThatCantBeReadOffersRetryAndOnlyAGoneVideoSaysSo() async {
        let model = await online()
        // Not a video: nothing decodes.
        MockSocket.mediaURL = URL(fileURLWithPath: #filePath).absoluteString
        let failed = await MarkedFrames.image(blob, timeMs: 300, among: times, model: model)
        XCTAssertEqual(failed, .failed)
        XCTAssertEqual(MarkedPictureView.placeholder(blob: blob, outcome: failed), .retry)

        // Retried once it can be read (review finding 5: the failed grant is
        // let go, so Retry asks again): it loads, nothing was remembered as lost.
        MockSocket.mediaURL = source.absoluteString
        let again = await MarkedFrames.image(blob, timeMs: 300, among: times, model: model)
        XCTAssertTrue(loaded(again))

        // Only Muxscope saying it's gone reads as gone.
        let gone = Blob(id: "m-vid-gone", mime: "video/mp4", size: 900_000, durationMs: 9000)
        let outcome = await MarkedFrames.image(gone, timeMs: 1000, model: model)
        XCTAssertEqual(outcome, .gone)
        XCTAssertEqual(MarkedPictureView.placeholder(blob: gone, outcome: outcome), .gone)
        XCTAssertEqual(MarkedPictureView.placeholder(blob: blob, outcome: nil), .loading)
    }
}

/// A marks session holds the one reply it opened on.
final class MarkSessionMediaTests: XCTestCase {
    func message(_ id: String, _ from: Sender, _ text: String, _ blobs: [String] = [], history: Bool = false) -> Message {
        var message = Message(id: id, topic: "t-media", from: from, ts: Int64(id) ?? 0, kind: blobs.isEmpty ? .text : .album, text: text, format: .markdown)
        message.blobs = blobs.map { Blob(id: $0, mime: $0.contains("vid") ? "video/mp4" : "image/png", size: 1) }
        if history { message.history = true }
        return message
    }

    /// The items Marks opens with on `blob`, as the viewer hands them over.
    func session(_ items: [MediaItem], on blob: String) -> [String] {
        let start = items.first { $0.id == blob }!
        return items.filter { $0.group == start.group }.map(\.id)
    }

    /// Review finding 16: a restored draft knows its sounds again, so its audio marks never become pictures.
    func testARestoredDraftKnowsItsSounds() {
        let sample = MediaItem(blob: Blob(id: "m-aud-1", mime: "audio/wav", size: 1, durationMs: 1000), message: "2", topic: "t")
        let video = MediaItem(blob: Blob(id: "m-vid-1", mime: "video/mp4", size: 1, durationMs: 1000), message: "3", topic: "t")
        var saved = MarkDraft(message: "1", topic: "t", blobs: [])
        saved.add(Mark(blob: "m-aud-1", time: .at(400)))
        let draft = MarkEditor.restored(saved, items: [sample, video])
        XCTAssertEqual(draft.blobs, ["m-aud-1", "m-vid-1"])
        XCTAssertEqual(draft.audio, ["m-aud-1"])
        XCTAssertEqual(draft.pictures, [])
    }

    /// Review finding 15: a restored draft's cue marks on another video get their track loaded too.
    func testTheTracksADraftNamesAreLoaded() {
        let shown = Subtitle(id: "m-t1", fileName: "a.narration.srt", role: .narration, label: "Narration", cues: 2)
        let other = Subtitle(id: "m-t2", fileName: "b.onscreen.srt", role: .onscreen, label: "On-screen text", cues: 2)
        let first = MediaItem(blob: Blob(id: "m-v1", mime: "video/mp4", size: 1, durationMs: 9000, subtitles: [shown]), message: "2", topic: "t")
        let second = MediaItem(blob: Blob(id: "m-v2", mime: "video/mp4", size: 1, durationMs: 9000, subtitles: [other]), message: "3", topic: "t")
        var draft = MarkDraft(message: "1", topic: "t", blobs: ["m-v1", "m-v2"])
        draft.add(Mark(blob: "m-v2", time: .segment(start: 0, end: 1000), cue: CueMark(track: "m-t2", cue: 1, edit: .remove)))
        XCTAssertEqual(MarkEditor.tracksToLoad(draft, items: [first, second], shown: [shown]).map(\.id), ["m-t1", "m-t2"])
    }

    func testMarksOnAReplyHoldOnlyThatReplysMedia() {
        let items = MediaItem.list([
            message("10", .agent, "An older cut, from before the restart.", ["m-img-old", "m-vid-old"], history: true),
            message("20", .owner, "Two cuts, please"),
            message("21", .agent, "First cut"), message("22", .agent, "", ["m-img-a"]), message("23", .agent, "", ["m-vid-a"]),
            message("24", .agent, "Second cut"), message("25", .agent, "", ["m-img-b"]), message("26", .agent, "", ["m-vid-b"]),
        ])
        XCTAssertEqual(session(items, on: "m-vid-b"), ["m-img-b", "m-vid-b"])
        XCTAssertEqual(session(items, on: "m-img-b"), ["m-img-b", "m-vid-b"])
        XCTAssertEqual(session(items, on: "m-img-a"), ["m-img-a", "m-vid-a"])
        XCTAssertEqual(session(items, on: "m-vid-old"), ["m-img-old", "m-vid-old"])
        // Each mark replies to a message of its own reply, which the server checks.
        XCTAssertEqual(items.first { $0.id == "m-vid-b" }?.message, "26")
        XCTAssertEqual(items.first { $0.id == "m-vid-b" }?.group, "24")
    }
}

/// Agents' audio files: played through `media`, kept whole after the first
/// play, and one sound at a time with videos, voice notes and spoken replies.
@MainActor
final class AudioFileTests: XCTestCase {
    var directory: URL!
    var models: [AppModel] = []
    let media = TestFiles.url("media")

    override func setUp() {
        directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        MockSocket.mediaAsks = [:]
    }

    override func tearDown() {
        try? FileManager.default.removeItem(at: directory)
        MockSocket.mediaURL = nil
    }

    func size(_ name: String) -> Int {
        ((try? FileManager.default.attributesOfItem(atPath: media.appendingPathComponent(name).path))?[.size] as? NSNumber)
            .map { Int($0.int64Value) } ?? 0
    }

    func online() async -> AppModel {
        let model = AppModel(
            factory: MockServer(),
            keychain: MemoryCredentialStore(StoredCredentials(server: URL(string: "wss://mock.invalid/v1")!, token: MockServer.token, device: "d")),
            persistence: StatePersistence(url: directory.appendingPathComponent("state.json")),
            blobs: BlobCache(directory: directory.appendingPathComponent("blobs"), kept: directory.appendingPathComponent("kept")))
        model.videoCache = VideoCache(directory: directory.appendingPathComponent("videos"))
        model.start()
        let deadline = Date().addingTimeInterval(5)
        while !model.isOnline && Date() < deadline { try? await Task.sleep(nanoseconds: 20_000_000) }
        models.append(model)
        return model
    }

    /// The mock grants the intro's blob; an audio file plays under that id.
    func audio(_ name: String, mime: String) -> Blob {
        MockSocket.mediaURL = media.appendingPathComponent(name).absoluteString
        return Blob(id: "m-vid-intro", mime: mime, size: size(name), fileName: name, durationMs: 250)
    }

    func testAnAudioFilePlaysThroughMediaAndIsKeptForNextTime() async {
        let model = await online()
        let blob = audio("tiny.mp3", mime: "audio/mpeg")
        XCTAssertTrue(blob.isAudioFile)
        let first = VideoPlayback(blob: blob)
        await first.start(model: model, play: true)
        XCTAssertEqual(MockSocket.mediaAsks[blob.id], 1)
        XCTAssertTrue(first.playing)
        let kept = await model.videoCache.downloading(blob.id)?.value
        XCTAssertEqual(kept?.pathExtension, "mp3", "named so it decodes")
        first.stop()
        model.mediaGrants = [:]
        let second = VideoPlayback(blob: blob)
        await second.start(model: model, play: true)
        XCTAssertEqual(MockSocket.mediaAsks[blob.id], 1, "the second play asks for nothing")
        XCTAssertEqual(second.asset?.url, kept)
        second.stop()
    }

    func testOneSoundAtATime() async {
        let model = await online()
        let blob = audio("tiny.wav", mime: "audio/wav")
        let row = VideoPlayback(blob: blob)
        await row.start(model: model, play: true)
        XCTAssertTrue(row.playing)
        // A video starting pauses the audio file.
        let video = VideoPlayback(blob: Blob(id: "m-vid-portrait", mime: "video/mp4", size: 1, durationMs: 1000))
        video.play()
        XCTAssertFalse(row.playing)
        XCTAssertTrue(video.playing)
        // A voice note or spoken reply starting pauses the video.
        let voice = AudioPlayback()
        voice.toggle(id: "b-note", url: media.appendingPathComponent("tiny.wav"))
        XCTAssertEqual(voice.playing, "b-note")
        XCTAssertFalse(video.playing)
        // And the audio file starting again stops the voice note.
        row.play()
        XCTAssertTrue(row.playing)
        XCTAssertNil(voice.playing)
        // Going quiet lets go: the next one stops nothing it shouldn't.
        row.pause()
        video.play()
        XCTAssertTrue(video.playing)
        XCTAssertFalse(row.playing)
        video.stop()
        row.stop()
    }

    /// Review finding 10: a sample counts where it falls in the whole sound, however long.
    func testPeaksLineUpWithTheirPlaceInTheSound() throws {
        var folder = PeakFolder(total: 10_000, buckets: 10)
        // Read in uneven chunks: silence, then a burst in the last tenth.
        folder.add([Int16](repeating: 0, count: 4_321))
        folder.add([Int16](repeating: 0, count: 4_679))
        folder.add([Int16](repeating: 12_000, count: 1_000))
        let peaks = try XCTUnwrap(folder.peaks)
        XCTAssertEqual(peaks.count, 10)
        XCTAssertEqual(peaks[9], 1)
        XCTAssertEqual(peaks.prefix(9).max(), 0)
        // A file that runs a little long still ends in the last bucket.
        folder.add([4_000, 4_000])
        XCTAssertEqual(folder.peaks?.count, 10)
    }

    func testAWaveformIsReadOncePerBlob() async throws {
        let model = await online()
        let blob = audio("tiny.wav", mime: "audio/wav")
        let target = model.videoCache.target(blob)
        try FileManager.default.createDirectory(at: target.deletingLastPathComponent(), withIntermediateDirectories: true)
        try FileManager.default.copyItem(at: media.appendingPathComponent("tiny.wav"), to: target)
        SoundPeaks.kept = [:]
        let reads = SoundPeaks.reads
        let first = await SoundPeaks.waveform(blob, model: model)
        XCTAssertEqual(first?.count, 240)
        let second = await SoundPeaks.waveform(blob, model: model)
        XCTAssertEqual(first, second)
        XCTAssertEqual(SoundPeaks.reads, reads + 1, "read from the file once")
    }

    /// Review finding 11: recording a spoken note pauses what plays, so it doesn't record it.
    func testRecordingPausesWhatPlays() async {
        let model = await online()
        let blob = audio("tiny.wav", mime: "audio/wav")
        let row = VideoPlayback(blob: blob)
        await row.start(model: model, play: true)
        XCTAssertTrue(row.playing)
        let recorder = VoiceRecorder()
        // The microphone's permission may never be answered here: the pause comes before it.
        Task { await recorder.start() }
        await Task.yield()
        XCTAssertFalse(row.playing, "paused as the microphone opens")
        _ = recorder.finish(cancel: true)
        row.play()
        XCTAssertTrue(row.playing)
        row.stop()
    }

    /// Review finding 14: a sound whose URL comes late doesn't start over one started meanwhile.
    func testASlowFirstPlayDoesNotStartOverTheNextSound() async {
        let model = await online()
        let blob = audio("tiny.wav", mime: "audio/wav")
        let first = VideoPlayback(blob: blob)
        let started = Task { await first.start(model: model, play: true) }
        await Task.yield()
        let second = VideoPlayback(blob: Blob(id: "m-vid-portrait", mime: "video/mp4", size: 1, durationMs: 1000))
        second.play()
        await started.value
        XCTAssertTrue(second.playing, "the later sound keeps playing")
        XCTAssertFalse(first.playing, "the earlier one stays paused")
        first.stop()
        second.stop()
    }

    func testAGoneSoundPausesNothing() async {
        let model = await online()
        MockSocket.mediaURL = nil
        let gone = VideoPlayback(blob: Blob(id: "m-vid-gone", mime: "video/mp4", size: 900_000, durationMs: 9000))
        await gone.start(model: model)
        guard case .gone = gone.phase else { return XCTFail("not gone: \(gone.phase)") }
        let other = VideoPlayback(blob: Blob(id: "m-vid-portrait", mime: "video/mp4", size: 1, durationMs: 1000))
        other.play()
        gone.play()
        XCTAssertFalse(gone.playing)
        XCTAssertTrue(other.playing)
        other.stop()
    }

    func testReadingAloudIsOneSoundAtATime() async {
        let model = await online()
        let blob = audio("tiny.wav", mime: "audio/wav")
        let row = VideoPlayback(blob: blob)
        await row.start(model: model, play: true)
        let speaker = Speaker()
        speaker.speak(id: "1", topic: nil, text: "Hello there")
        XCTAssertFalse(row.playing, "reading aloud pauses the sound")
        row.play()
        XCTAssertFalse(speaker.speaking, "and a sound stops the reading")
        row.stop()
    }

    func testTheFileExtensionFollowsTheFormat() {
        XCTAssertEqual(VideoCache.fileExtension(Blob(id: "m-a", mime: "audio/mp4", size: 1)), "m4a")
        XCTAssertEqual(VideoCache.fileExtension(Blob(id: "m-a", mime: "audio/mpeg", size: 1)), "mp3")
        XCTAssertEqual(VideoCache.fileExtension(Blob(id: "m-a", mime: "audio/wav", size: 1)), "wav")
        XCTAssertEqual(VideoCache.fileExtension(Blob(id: "m-a", mime: "audio/flac", size: 1)), "flac")
        XCTAssertEqual(VideoCache.fileExtension(Blob(id: "m-v", mime: "video/quicktime", size: 1)), "mov")
        XCTAssertEqual(VideoCache.fileExtension(Blob(id: "m-v", mime: "video/mp4", size: 1)), "mp4")
    }
}

/// A marked send on a video frame and an audio file's segment, as
/// fixtures/app/media-voice.json has it: exact on the wire, no picture of the sound.
@MainActor
final class AudioMarkSendTests: XCTestCase {
    var directory: URL!
    var models: [AppModel] = []

    override func setUp() {
        directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        MockSocket.markedSends = []
    }

    override func tearDown() { try? FileManager.default.removeItem(at: directory) }

    func online() async -> AppModel {
        let model = AppModel(
            factory: MockServer(),
            keychain: MemoryCredentialStore(StoredCredentials(server: URL(string: "wss://mock.invalid/v1")!, token: MockServer.token, device: "d")),
            persistence: StatePersistence(url: directory.appendingPathComponent("state.json")),
            blobs: BlobCache(directory: directory.appendingPathComponent("blobs"), kept: directory.appendingPathComponent("kept")))
        model.start()
        let deadline = Date().addingTimeInterval(5)
        while !model.isOnline && Date() < deadline { try? await Task.sleep(nanoseconds: 20_000_000) }
        models.append(model)
        return model
    }

    func fixture() throws -> JSON {
        let file = TestFiles.url("app/media-voice.json")
        let json = try JSON.parse(String(contentsOf: file, encoding: .utf8))
        return try XCTUnwrap(json["frames"].array?.first { $0["type"].string == "message" && $0["message"]["marks"].array != nil }?["message"])
    }

    func testAnAudioMarkGoesAsATimeWithNoPicture() async throws {
        let model = await online()
        let message = try fixture()
        let marked = try XCTUnwrap(message["marked"].array).map { json in
            Blob(
                id: json["id"].string ?? "", mime: json["mime"].string ?? "", size: Int(json["size"].number ?? 0),
                width: json["width"].number.map { Int($0) }, height: json["height"].number.map { Int($0) },
                fileName: json["file_name"].string, durationMs: json["duration_ms"].number.map { Int($0) })
        }
        let (video, audio) = (marked[0], marked[1])
        XCTAssertTrue(audio.isAudioFile)
        var draft = MarkDraft(message: "450", topic: "t1", blobs: [video.id, audio.id])
        draft.audio = [audio.id]
        // A spoken note on the frame, a typed one on the sample's tail, as the editor makes them.
        model.blobs.store(id: "local-voice-test", data: Data(repeating: 1, count: 4096), mime: "audio/mp4", keep: true)
        draft.add(Mark(blob: video.id, time: .at(500), voice: Blob(id: "local-voice-test", mime: "audio/mp4", size: 4096, duration: 2)))
        draft.add(Mark(blob: audio.id, note: "fade the tail", time: .segment(start: 200, end: 432)))
        XCTAssertNil(draft.problem(media: [video, audio]))
        // One picture: the video's frame; none for the sound.
        XCTAssertEqual(draft.pictures.map(\.blob), [video.id])
        XCTAssertEqual(draft.pictures.first?.numbers, [1])
        let frame = UIGraphicsImageRenderer(size: CGSize(width: 16, height: 9)).image { _ in }
        let pictures = try draft.pictures.map { picture in
            (attachment: try MarkDrawing.attachment(frame, marks: draft.marks.filter { picture.numbers.contains($0.number) }), numbers: picture.numbers)
        }
        let send = MarkSend(
            draft: "450", topic: "t1", replyTo: "450", text: "Fix the intro", marks: draft.marks, marked: [video, audio], replyVoice: nil)
        XCTAssertTrue(model.postMarks(send, pictures: pictures))
        let deadline = Date().addingTimeInterval(5)
        while MockSocket.markedSends.isEmpty && Date() < deadline { try? await Task.sleep(nanoseconds: 20_000_000) }
        let sent = try XCTUnwrap(MockSocket.markedSends.last)
        XCTAssertEqual(sent["marks"], message["marks"], "the marks exactly as the fixture's")
        let attachments = sent["attachments"].array ?? []
        XCTAssertEqual(attachments.filter { $0["kind"] == "photo" }.map { $0["marks"] }, [[1]])
        XCTAssertEqual(attachments.filter { $0["kind"] == "voice" }.map { $0["marks"] }, [[1]])
    }
}

/// Captions: off by default, a track chosen per video and kept on the device,
/// its cues loaded through `media` and drawn at the play head.
@MainActor
final class CaptionTests: XCTestCase {
    var directory: URL!
    var models: [AppModel] = []

    override func setUp() {
        directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try? FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        MockSocket.mediaAsks = [:]
    }

    override func tearDown() {
        try? FileManager.default.removeItem(at: directory)
        MockSocket.mediaURL = nil
    }

    let narration = Subtitle(id: "m-sub-narration", fileName: "intro.narration.srt", role: .narration, label: "Narration", cues: 3)
    let onscreen = Subtitle(id: "m-sub-onscreen", fileName: "intro.onscreen.vtt", role: .onscreen, label: "On-screen text", language: "en", cues: 3)
    var video: Blob {
        Blob(id: "m-vid-intro", mime: "video/mp4", size: 1, width: 160, height: 90, durationMs: 6000, subtitles: [narration, onscreen])
    }

    func online() async -> AppModel {
        let model = AppModel(
            factory: MockServer(),
            keychain: MemoryCredentialStore(StoredCredentials(server: URL(string: "wss://mock.invalid/v1")!, token: MockServer.token, device: "d")),
            persistence: StatePersistence(url: directory.appendingPathComponent("state.json")),
            blobs: BlobCache(directory: directory.appendingPathComponent("blobs"), kept: directory.appendingPathComponent("kept")))
        model.start()
        let deadline = Date().addingTimeInterval(5)
        while !model.isOnline && Date() < deadline { try? await Task.sleep(nanoseconds: 20_000_000) }
        models.append(model)
        return model
    }

    func testCaptionsAreOffUntilATrackIsChosenAndTheChoiceStays() async throws {
        let model = await online()
        let track = directory.appendingPathComponent("narration.vtt")
        try WebVTTTestTrack.narration.write(to: track, atomically: true, encoding: .utf8)
        MockSocket.mediaURL = track.absoluteString
        let defaults = try XCTUnwrap(UserDefaults(suiteName: "captions-\(UUID().uuidString)"))
        let store = SubtitleStore(directory: directory.appendingPathComponent("subtitles"), defaults: defaults)
        model.subtitles = store

        // Off by default: nothing drawn, nothing asked for.
        XCTAssertNil(store.chosen(video))
        XCTAssertNil(CaptionOverlay.text(store, video: video, time: 1))
        XCTAssertNil(MockSocket.mediaAsks[narration.id])

        // Turned on: the track loads once through media, and its cue at the play head shows.
        store.choose(narration, for: video)
        let cues = await store.load(narration, model: model)
        XCTAssertEqual(cues?.count, 3)
        XCTAssertEqual(CaptionOverlay.text(store, video: video, time: 1), "Most people never drove one.")
        XCTAssertEqual(CaptionOverlay.text(store, video: video, time: 2.5), "Scroll the comments\non any post.")
        XCTAssertEqual(CaptionOverlay.text(store, video: video, time: 5), "Tom & Jerry <3")
        _ = await store.load(narration, model: model)
        XCTAssertEqual(MockSocket.mediaAsks[narration.id], 1)

        // The choice stays for that video on this device, and the copy on disk needs no request.
        let again = SubtitleStore(directory: directory.appendingPathComponent("subtitles"), defaults: defaults)
        XCTAssertEqual(again.chosen(video)?.id, narration.id)
        XCTAssertNil(again.chosen(Blob(id: "m-other", mime: "video/mp4", size: 1, subtitles: [narration])), "per video")
        _ = await again.load(narration, model: model)
        XCTAssertEqual(MockSocket.mediaAsks[narration.id], 1)

        // Off again.
        store.choose(nil, for: video)
        XCTAssertNil(CaptionOverlay.text(store, video: video, time: 1))
        // A gone track can't be chosen into view.
        store.choose(onscreen, for: video)
        var gone = video
        gone.subtitles?[1].cues = 0
        XCTAssertNil(store.chosen(gone))
    }
}

enum WebVTTTestTrack {
    static let narration = """
        WEBVTT

        1
        00:00:00.000 --> 00:00:02.000
        Most people never drove one.

        2
        00:00:02.000 --> 00:00:04.200
        Scroll the comments
        on any post.

        3
        00:00:04.200 --> 00:00:06.000
        Tom &amp; Jerry &lt;3

        """
}

/// Cue suggestions made as the editor's sheet makes them, sent exactly as
/// fixtures/app/media-subtitles.json has them.
@MainActor
final class CueSendTests: XCTestCase {
    var directory: URL!
    var models: [AppModel] = []

    override func setUp() {
        directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        MockSocket.markedSends = []
    }

    override func tearDown() { try? FileManager.default.removeItem(at: directory) }

    func online() async -> AppModel {
        let model = AppModel(
            factory: MockServer(),
            keychain: MemoryCredentialStore(StoredCredentials(server: URL(string: "wss://mock.invalid/v1")!, token: MockServer.token, device: "d")),
            persistence: StatePersistence(url: directory.appendingPathComponent("state.json")),
            blobs: BlobCache(directory: directory.appendingPathComponent("blobs"), kept: directory.appendingPathComponent("kept")))
        model.start()
        let deadline = Date().addingTimeInterval(5)
        while !model.isOnline && Date() < deadline { try? await Task.sleep(nanoseconds: 20_000_000) }
        models.append(model)
        return model
    }

    let narration = Subtitle(id: "m-44444444444444444444444444444444", fileName: "intro.narration.srt", role: .narration, label: "Narration", cues: 3)
    let onscreen = Subtitle(
        id: "m-55555555555555555555555555555555", fileName: "intro.onscreen.vtt", role: .onscreen, label: "On-screen text", language: "en", cues: 2)
    var video: Blob {
        Blob(
            id: "m-22222222222222222222222222222222", mime: "video/mp4", size: 5972, width: 160, height: 90, fileName: "intro.mp4",
            durationMs: 12480, subtitles: [narration, onscreen])
    }
    let narrationCues = [
        Cue(number: 1, startMs: 0, endMs: 2500, text: "Most people who hate them never drove one."),
        Cue(number: 2, startMs: 3000, endMs: 5400, text: "Scroll the comments on any post."),
        Cue(number: 3, startMs: 8200, endMs: 10900, text: "Most people never even drove one."),
    ]
    let onscreenCues = [Cue(number: 1, startMs: 0, endMs: 2500, text: "50% OFF"), Cue(number: 2, startMs: 9000, endMs: 12000, text: "Link")]

    func fixture() throws -> JSON {
        let file = TestFiles.url("app/media-subtitles.json")
        let json = try JSON.parse(String(contentsOf: file, encoding: .utf8))
        return try XCTUnwrap(json["frames"].array?.first { $0["type"].string == "message" }?["message"])
    }

    /// Review finding 3: a note on a changed or removed cue keeps the suggestion.
    func testANoteOnAChangedCueKeepsTheChange() throws {
        var draft = MarkDraft(message: "550", topic: "t1", blobs: [video.id])
        let cue = narrationCues[2]
        draft.setCue(CueEditSheet.mark(CueEditing(video: video.id, kind: .change, track: narration, cue: cue), text: "Most never drove one.", note: "", cues: narrationCues))
        let change = try XCTUnwrap(draft.cueMark(video: video.id, track: narration.id, cue: 3))
        // Note, typed.
        let noting = CueEditing(video: video.id, kind: .note, track: narration, cue: cue, mark: change)
        draft.setCue(CueEditSheet.mark(noting, text: "", note: "slower", cues: narrationCues), editing: noting.editing)
        let noted = try XCTUnwrap(draft.cueMark(video: video.id, track: narration.id, cue: 3))
        XCTAssertEqual(noted.cue?.edit, .change)
        XCTAssertEqual(noted.cue?.suggest, "Most never drove one.")
        XCTAssertEqual(noted.note, "slower")
        // Done with the note emptied: the change stays.
        let clearing = CueEditing(video: video.id, kind: .note, track: narration, cue: cue, mark: noted)
        draft.setCue(CueEditSheet.mark(clearing, text: "", note: "", cues: narrationCues), editing: clearing.editing)
        XCTAssertEqual(draft.cueMark(video: video.id, track: narration.id, cue: 3)?.cue?.suggest, "Most never drove one.")
        // On a removed cue too.
        draft.setCue(CueEditSheet.mark(CueEditing(video: video.id, kind: .remove, track: narration, cue: narrationCues[0]), text: "", note: "", cues: narrationCues))
        let removal = try XCTUnwrap(draft.cueMark(video: video.id, track: narration.id, cue: 1))
        let onRemoval = CueEditing(video: video.id, kind: .note, track: narration, cue: narrationCues[0], mark: removal)
        draft.setCue(CueEditSheet.mark(onRemoval, text: "", note: "it repeats", cues: narrationCues), editing: onRemoval.editing)
        XCTAssertEqual(draft.cueMark(video: video.id, track: narration.id, cue: 1)?.cue?.edit, .remove)
        XCTAssertEqual(draft.cueMark(video: video.id, track: narration.id, cue: 1)?.note, "it repeats")
    }

    func testChangeRemoveAddAndNoteSendExactly() async throws {
        let model = await online()
        let message = try fixture()
        var draft = MarkDraft(message: "550", topic: "t1", blobs: [video.id])
        func apply(_ editing: CueEditing, text: String = "", note: String = "") {
            draft.setCue(CueEditSheet.mark(editing, text: text, note: note, cues: editing.track.id == narration.id ? narrationCues : onscreenCues), editing: editing.editing)
        }
        let n = narrationCues
        // Change, edited twice: the second wording stands, one mark.
        apply(CueEditing(video: video.id, kind: .change, track: narration, cue: n[2]), text: "Most never.")
        apply(CueEditing(video: video.id, kind: .change, track: narration, cue: n[2], mark: draft.cueMark(video: video.id, track: narration.id, cue: 3)), text: "Most never drove one.")
        apply(CueEditing(video: video.id, kind: .remove, track: narration, cue: n[0]), note: "too much")
        apply(CueEditing(video: video.id, kind: .add, track: narration, cue: nil, atMs: 11500), text: "Link in bio.")
        apply(CueEditing(video: video.id, kind: .change, track: onscreen, cue: onscreenCues[0]), text: "40% OFF")
        // A change edited back to its words is no mark.
        apply(CueEditing(video: video.id, kind: .change, track: onscreen, cue: onscreenCues[1]), text: "Link")
        // A note alone, spoken: recorded on the mark once it is saved.
        model.blobs.store(id: "local-voice-cue", data: Data(repeating: 2, count: 4096), mime: "audio/mp4", keep: true)
        let spoken = Mark(blob: video.id, time: .segment(start: 3000, end: 5400), voice: Blob(id: "local-voice-cue", mime: "audio/mp4", size: 4096, duration: 2),
            cue: CueMark(track: narration.id, cue: 2, edit: nil))
        draft.setCue(spoken)

        let cues = [narration.id: narrationCues, onscreen.id: onscreenCues]
        XCTAssertNil(draft.problem(media: [video], cues: cues))
        XCTAssertEqual(draft.pictures, [])
        let send = MarkSend(draft: "550", topic: "t1", replyTo: "550", text: "Tighten the script", marks: draft.marks, marked: [video], replyVoice: nil)
        XCTAssertTrue(model.postMarks(send, pictures: []))
        let deadline = Date().addingTimeInterval(5)
        while MockSocket.markedSends.isEmpty && Date() < deadline { try? await Task.sleep(nanoseconds: 20_000_000) }
        let sent = try XCTUnwrap(MockSocket.markedSends.last)
        XCTAssertEqual(sent["marks"], message["marks"])
        XCTAssertEqual(sent["text"], message["text"])
        let attachments = sent["attachments"].array ?? []
        XCTAssertEqual(attachments.filter { $0["kind"] == "voice" }.map { $0["marks"] }, [[5]])
        XCTAssertTrue(attachments.filter { $0["kind"] == "photo" }.isEmpty)
        // The owner's message shows them as sent.
        let shown = try XCTUnwrap(model.state.messages.values.flatMap { $0 }.first { $0.marks?.count == 5 })
        XCTAssertEqual(shown.marks?.map(\.cue?.edit), [.change, .remove, .add, .change, nil])
    }
}

/// The owner's sent cue marks, as their message shows them, live and in a history copy.
final class CueMarkTextTests: XCTestCase {
    func messages() throws -> [Message] {
        let file = TestFiles.url("app/media-subtitles.json")
        let json = try JSON.parse(String(contentsOf: file, encoding: .utf8))
        return (json["frames"].array ?? []).flatMap { frame -> [Message] in
            if let message = Message(json: frame["message"]) { return [message] }
            return (frame["messages"].array ?? []).compactMap { Message(json: $0) }
        }
    }

    func testCueMarksReadAsWhatTheyDo() throws {
        let all = try messages()
        let live = try XCTUnwrap(all.first { !$0.isHistory && $0.marks?.count == 5 })
        let history = try XCTUnwrap(all.first { $0.isHistory && $0.marks?.count == 5 })
        for message in [live, history] {
            let marks = try XCTUnwrap(message.marks)
            let video = try XCTUnwrap(message.marked?.first)
            func role(_ mark: Mark) -> Subtitle.Role? { video.subtitles?.first { $0.id == mark.cue?.track }?.role }
            let headings = marks.map { CueMarkText.heading($0.cue!, role: role($0), atMs: $0.cue?.edit == .add ? $0.time?.frameMs : nil) }
            XCTAssertEqual(headings, [
                "Change narration cue 3", "Remove narration cue 1", "New narration cue after 3, at 0:11.5",
                "Change on-screen text cue 1", "Note on narration cue 2",
            ])
            XCTAssertEqual(CueMarkText.words(marks[0].cue!, current: "Most people never even drove one."),
                "\u{201C}Most people never even drove one.\u{201D} \u{2192} \u{201C}Most never drove one.\u{201D}")
            XCTAssertEqual(CueMarkText.words(marks[0].cue!, current: nil), "\u{201C}Most never drove one.\u{201D}")
            XCTAssertEqual(CueMarkText.words(marks[2].cue!, current: nil), "\u{201C}Link in bio.\u{201D}")
            XCTAssertEqual(CueMarkText.words(marks[3].cue!, current: "50% OFF"), "\u{201C}50% OFF\u{201D} \u{2192} \u{201C}40% OFF\u{201D}")
        }
    }
}

/// The repository's fixtures these tests use, copied beside them so a copy
/// of ios/ alone (as the Linux simulator builds) still has them. MuxscopeKit's
/// AppTestFixtureTests keeps the copies the same as fixtures/.
enum TestFiles {
    static func url(_ path: String) -> URL {
        URL(fileURLWithPath: #filePath).deletingLastPathComponent().appendingPathComponent("Fixtures").appendingPathComponent(path)
    }
}

/// Review finding 9: at 29.97 fps the frame Marks reads for a paused time is
/// the frame the player showed, not the one before it.
@MainActor
final class NTSCFrameTests: XCTestCase {
    func pixels(_ image: UIImage?) -> Data? { image?.pngData() }

    func testEveryPausedFrameIsTheFrameShown() async throws {
        let clip = URL(fileURLWithPath: #filePath).deletingLastPathComponent().appendingPathComponent("Media/ntsc.mp4")
        let asset = AVURLAsset(url: clip)
        let frame = 1001.0 / 30000
        // The rate as AVFoundation reports it, a Float.
        let fps = Double(Float(30000.0 / 1001))
        var wrong: [Int] = []
        for k in 1..<40 {
            let pts = Double(k) * frame
            // Paused a few milliseconds into frame k, as the player showed it.
            let paused = VideoFrames.paused(at: pts + 0.004, duration: 2, durationMs: 2000, fps: fps)
            let read = await Posters.exactFrame(asset, at: paused, fps: fps, maxPixels: 256)
            let shown = await Posters.frame(asset, at: pts + frame / 2, maxPixels: 256, exact: true)
            XCTAssertNotNil(shown)
            if pixels(read?.image) != pixels(shown) { wrong.append(k) }
        }
        print("NTSC wrong frames: \(wrong)")
        XCTAssertEqual(wrong, [], "frames read one early")
    }
}

/// A manager's colour, against the vectors both clients test (`COLOR-DECISIONS.md`).
final class ManagerColorTests: XCTestCase {
    func testFNV1aAndIndexMatchTheSharedVectors() {
        let vectors: [(key: String, hash: UInt32, project: UInt32?, index: UInt32)] = [
            ("", 0x811c_9dc5, nil, 5),
            ("a", 0xe40c_292c, nil, 8),
            ("t1762681234567000", 0xc78b_59d9, nil, 9),
            ("t1762681234567000", 0xc78b_59d9, 9, 4),
            ("t1762681234567001", 0xc68b_5846, 4, 5),
            ("t-lead", 0x93a0_aba8, nil, 8),
            ("t-store", 0x1ece_318b, 3, 5),
            ("t-checkout", 0x83b9_b8ce, nil, 8),
            ("tΩβ", 0xb2c8_9a8a, nil, 8),
        ]
        for vector in vectors {
            XCTAssertEqual(ManagerColor.fnv1a(vector.key), vector.hash, vector.key)
            XCTAssertEqual(ManagerColor.index(key: vector.key, projectColor: vector.project), vector.index, vector.key)
        }
        // Moving off its project's colour wraps from the last allowed colour to the first.
        XCTAssertEqual(ManagerColor.index(hash: 0x0000_0005, projectColor: 9), 4)
        // Never an attention-like hue.
        for hash in UInt32(0)..<64 {
            for project in [UInt32?.none] + (UInt32(0)..<12).map(Optional.some) {
                XCTAssert(ManagerColor.allowed.contains(ManagerColor.index(hash: hash, projectColor: project)))
            }
        }
    }
}

@MainActor
final class PasteTests: XCTestCase {
    func png(_ color: UIColor) -> Data {
        let format = UIGraphicsImageRendererFormat.default()
        format.scale = 1
        return UIGraphicsImageRenderer(size: CGSize(width: 4, height: 3), format: format).image { context in
            color.setFill()
            context.fill(CGRect(x: 0, y: 0, width: 4, height: 3))
        }.pngData()!
    }

    func testAPasteSplitsImagesFromText() {
        let pasted = PastedItems([
            [UTType.png.identifier: png(.red)],
            [UTType.utf8PlainText.identifier: "first"],
            // A picture copied from Safari carries its address: the picture alone is taken.
            [UTType.jpeg.identifier: UIImage(data: png(.blue))!, UTType.url.identifier: URL(string: "https://example.invalid/a.jpg")!],
            [UTType.plainText.identifier: "second"],
        ])
        XCTAssertEqual(pasted.images.count, 2)
        XCTAssertEqual(pasted.images.first?.size, CGSize(width: 4, height: 3))
        XCTAssertEqual(pasted.text, "first\nsecond")
    }

    func testTextAloneHasNoImages() {
        let pasted = PastedItems([[UTType.utf8PlainText.identifier: "just text"]])
        XCTAssertTrue(pasted.images.isEmpty)
        XCTAssertEqual(pasted.text, "just text")
    }

    func testAPastedImageAttachesAsAPhoto() throws {
        let photo = try PhotoPreparation.jpeg(from: PastedItems([[UTType.png.identifier: png(.green)]]).images[0])
        XCTAssertEqual(photo.kind, .photo)
        XCTAssertEqual(photo.mime, "image/jpeg")
        XCTAssertNotNil(photo.preview)
    }
}
