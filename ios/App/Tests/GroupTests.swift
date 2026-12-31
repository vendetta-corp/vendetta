import SwiftUI
import UIKit
import VendettaKit
import XCTest

@testable import Vendetta

/// Chats of several agents, against the mock's (`MockGroups`): what one shows, what it asks for, and what waits here
/// for one that can't be reached.
@MainActor
final class GroupTests: XCTestCase {
    private var directory: URL!
    private var groups: MockGroups { MockGroups.shared }

    override func setUp() async throws {
        directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        MockSocket.resetRecords()
        MockList.reset()
        MockLog.reset()
        MockSocket.sends = []
    }

    override func tearDown() async throws {
        MockGroups.reset()
        MockLog.reset()
        try? FileManager.default.removeItem(at: directory)
    }

    private func start(_ names: String...) async -> AppModel {
        MockGroups.reset(showing: names)
        groups.pace = (0.02, 0.02)
        let model = AppModel(
            factory: MockServer(),
            keychain: MemoryCredentialStore(
                StoredCredentials(server: URL(string: "wss://mock.invalid/v1")!, token: MockServer.token, device: "d")),
            persistence: StatePersistence(url: directory.appendingPathComponent("state.json")),
            blobs: BlobCache(directory: directory.appendingPathComponent("blobs"), kept: directory.appendingPathComponent("kept")))
        model.start()
        await wait("online") { model.isOnline && model.synced }
        return model
    }

    private func wait(_ what: String, line: UInt = #line, _ check: () -> Bool) async {
        let end = Date().addingTimeInterval(20)
        while !check(), Date() < end { try? await Task.sleep(for: .milliseconds(20)) }
        XCTAssertTrue(check(), what, line: line)
    }

    /// Opened, with its messages read.
    private func open(_ topic: String, _ model: AppModel) async -> ChatFeed {
        model.show(.topic(topic))
        let feed = model.feed(topic)
        model.log.follow(topic)
        await wait("its messages") { feed.isRead && !self.drawn(feed, model).shown.isEmpty }
        return feed
    }

    private func drawn(_ feed: ChatFeed, _ model: AppModel) -> ChatRows {
        feed.rows(RowsOptions(rows: 200, showThinking: true, showToolCalls: true)) { model.rows(feed.id, $0) }
    }

    private func said(_ model: AppModel, _ topic: String) -> [String] {
        MockSocket.sends.filter { $0["topic"].string == topic }.compactMap { $0["text"].string }
    }

    func testAGroupShowsWhoWroteWhoJoinedAndHowItsAsksStand() async throws {
        let model = await start("plain", "full", "question")
        let feed = await open("group-plain", model)
        let drawn = drawn(feed, model)
        XCTAssertEqual(drawn.shown.map { drawn.looks[$0.id]?.writer?.name }, [nil, "Copy", "Photos", nil])
        XCTAssertEqual(drawn.shown.last?.inGroup?.cut, true)
        XCTAssertEqual(drawn.lines.values.flatMap { $0 }.map { $0.what.isEmpty ? $0.lead : $0.what }.sorted(), ["Copy joined", "Photos joined"])
        XCTAssertEqual(feed.group?.members.map(\.name), ["Copy", "Photos"])
        XCTAssertNil(feed.group?.says)

        let full = try XCTUnwrap(model.feed("group-full").group)
        XCTAssertEqual(full.asks.compactMap(\.title), ["Let it answer", "Let it answer", "Let it answer", "Resend", "Let it answer", "Let it answer"])
        XCTAssertTrue(full.stops)
        XCTAssertNotNil(full.full)

        // A member's question shows in its group, and counts in its own chat alone.
        let asks = try XCTUnwrap(model.listing.topics["group-question"])
        XCTAssertEqual(asks.state, .question)
        XCTAssertNotEqual(model.countedState(asks), .question)
        XCTAssertEqual(model.feed("group-question").group?.asks.map(\.card), ["t-question"])
    }

    func testWithTheSwitchOffNothingOfGroupsShows() async throws {
        let model = await start()
        XCTAssertTrue(model.listing.groupChats)
        MockGroups.reset()
        let off = AppModel(
            factory: MockServer(),
            keychain: MemoryCredentialStore(
                StoredCredentials(server: URL(string: "wss://mock.invalid/v1")!, token: MockServer.token, device: "d")),
            persistence: StatePersistence(url: directory.appendingPathComponent("off.json")),
            blobs: BlobCache(directory: directory.appendingPathComponent("off"), kept: directory.appendingPathComponent("off-kept")))
        off.start()
        await wait("online") { off.isOnline && off.synced }
        XCTAssertFalse(off.listing.groupChats)
        XCTAssertTrue(off.listing.topics.values.allSatisfy { $0.groupChat == nil })
    }

    func testWhatCanBeDoneAboutAGroupsAsksAndAgents() async throws {
        let model = await start("full")
        let topic = "group-full"
        let feed = await open(topic, model)
        let held = try XCTUnwrap(feed.group?.asks.first)
        let let_go = await model.changeGroup(topic, .askAgain(held))
        XCTAssertTrue(let_go)
        await wait("answered") { feed.group?.asks.contains { $0.row == held.row && $0.member == held.member } == false }
        let second = try XCTUnwrap(feed.group?.asks.first { $0.member == 2 })
        _ = await model.changeGroup(topic, .cancel(second))
        await wait("taken back") { feed.group?.asks.first { $0.member == 2 }?.cancels == false }
        _ = await model.changeGroup(topic, .rename(2, "Pay"))
        await wait("renamed") { feed.group?.members.contains { $0.name == "Pay" } == true }
        _ = await model.changeGroup(topic, .remove(1))
        await wait("one left") { feed.group?.members.count == 7 && feed.group?.full == nil }
        _ = await model.changeGroup(topic, .stop(3))
        _ = await model.changeGroup(topic, .add(agent: "t-running"))
        await wait("one joined") { feed.group?.members.last?.topic == "t-running" }
        await model.interrupt(topic: topic)
        await wait("stopped") { feed.group?.stops == false }
        // Its agents say themselves that they stopped.
        XCTAssertNil(model.interrupted[topic])
        XCTAssertEqual(
            groups.actions.compactMap { $0["action"].string },
            ["group_ask_again", "group_cancel_ask", "group_rename_member", "group_remove", "interrupt", "group_add", "interrupt"])
        XCTAssertEqual(groups.actions[4]["args"]["no"].int, 3)
        XCTAssertTrue(groups.actions[6]["args"]["no"].isNull)

        // Refused, it says why.
        groups.change(topic) { $0.away = true }
        let refused = await model.changeGroup(topic, .remove(2))
        XCTAssertFalse(refused)
        XCTAssertEqual(model.toast?.isError, true)
    }

    /// The line over the message box, while the project of its agents is shared.
    func testAGroupSaysWhoElseReadsWhatItAsks() async throws {
        let model = await start("plain")
        let feed = await open("group-plain", model)
        XCTAssertNil(feed.group?.readBy)
        groups.change("group-plain") { $0.readBy = ["Ana"] }
        await wait("said") { feed.group?.readBy == "Ana can read these agents' own chats, and what is asked of them here." }
        groups.change("group-plain") { $0.readBy = [] }
        await wait("no more") { feed.group?.readBy == nil }
    }

    /// What is written for a group that can't be reached waits here, and goes as it can be again, on the same connection.
    func testWhatWaitsForAGroupGoesAsItIsBack() async throws {
        let model = await start("away")
        let topic = "group-away"
        _ = await open(topic, model)
        model.send(text: "First", topic: topic)
        model.send(text: "Second", topic: topic)
        await wait("held") { model.state.messages[topic]?.filter { $0.receipt == .waiting }.count == 2 }
        XCTAssertEqual(said(model, topic), [])
        groups.change(topic) { $0.away = false }
        await wait("gone") { self.said(model, topic) == ["First", "Second"] && model.state.held.isEmpty }
    }

    /// Refused though the group is not known to be away, a message goes again by itself after its rest, and what was
    /// written after it goes behind it.
    func testARefusedMessageGoesAgainAfterItsRestBeforeWhatCameAfterIt() async throws {
        let model = await start("plain")
        let topic = "group-plain"
        _ = await open(topic, model)
        groups.refuses = [["message": "It is still starting", "reason": "starting"]]
        model.send(text: "First", topic: topic)
        await wait("refused") { !model.restingChats.isEmpty }
        model.send(text: "Second", topic: topic)
        // Nor does anything else that has what waits go.
        model.sendWaiting()
        XCTAssertEqual(said(model, topic), ["First"])
        await wait("gone") { self.said(model, topic) == ["First", "First", "Second"] }
        XCTAssertTrue(model.restingChats.isEmpty)
    }

    /// Create pressed again after its answer was lost makes no second group; another choice is another group.
    func testTheSameChoiceIsTheSameGroup() async throws {
        let model = await start()
        var ids = GroupIds()
        let first = ids.id(title: " Launch ", agents: [("t-notes", ""), ("t-media", "Photos")])
        XCTAssertEqual(first.count, 16)
        XCTAssertEqual(ids.id(title: "Launch", agents: [("t-notes", " "), ("t-media", "Photos ")]), first)
        XCTAssertNotEqual(ids.id(title: "Launch", agents: [("t-media", "Photos"), ("t-notes", "")]), first)
        XCTAssertNotEqual(ids.id(title: "Launch", agents: [("t-notes", "Copy"), ("t-media", "Photos")]), first)

        groups.losesCreate = true
        let agents = [(topic: "t-notes", name: "Copy"), (topic: "t-media", name: "Photos")]
        let lost = await model.createGroup(first, title: "Launch", agents: agents)
        XCTAssertNotNil(lost)
        let made = await model.createGroup(first, title: "Launch", agents: agents)
        XCTAssertNil(made)
        XCTAssertEqual(groups.groups.count, 1)
        // The app keeps the ids, not the form; once made, the same choice is another group.
        let asked = model.groupIds.id(title: "Launch", agents: [("t-notes", "")])
        XCTAssertEqual(model.groupIds.id(title: "Launch", agents: [("t-notes", "")]), asked)
        model.groupIds.made(asked)
        XCTAssertNotEqual(model.groupIds.id(title: "Launch", agents: [("t-notes", "")]), asked)
        await wait("opened") { model.current == .topic("group-\(first)") }
        XCTAssertEqual(model.feed("group-\(first)").group?.members.map(\.name), ["Copy", "Photos"])
        // A deleted group's id makes none again.
        let again = model.groupIds.id(title: "Launch", agents: [("t-notes", "")])
        _ = await model.request("agents", "delete", ["topic": .string("group-\(first)")])
        await wait("deleted") { model.listing.topics["group-\(first)"] == nil }
        XCTAssertNotEqual(model.groupIds.id(title: "Launch", agents: [("t-notes", "")]), again)
    }

    /// `@` lists a group's agents first, by their names there, and leaves out their own chats, groups, and what reads as one of them.
    func testMentionsBeginWithAGroupsAgents() async throws {
        let model = await start("plain")
        groups.change("group-plain") { $0.members[0].name = "Deploy" }
        await wait("renamed") { model.feed("group-plain").group?.members.first?.name == "Deploy" }
        let members = try XCTUnwrap(model.feed("group-plain").group?.members)
        let all = model.mentionable(in: ("group-plain", members))
        let chats = Set(all.chats.map(\.topic))
        XCTAssertTrue(chats.isDisjoint(with: ["t-notes", "t-media", "group-plain", "t-approval"]))
        XCTAssertTrue(chats.contains("t-coach"))
        XCTAssertEqual(MentionList(all, first: members.map(Mention.member), open: "group-plain").rows.prefix(2).map(\.id), ["member-1", "member-2"])
        // Named, they are asked from the text alone.
        XCTAssertEqual(Mention.references("@Deploy go", mentions: members.map(Mention.member)), .array([]))
    }

    /// What a member asks is answered from its card in the group, in the member's own chat; one of several steps only there.
    func testWhatAMemberAsksIsAnsweredFromTheGroup() async throws {
        let model = await start("approval", "question")
        let own = model.feed("t-approval")
        await wait("asks") { own.asking != nil && model.feed("t-question").asking != nil }
        XCTAssertNil(model.cardAnswer(model.feed("t-question")))
        guard case .approval(let message, _, let deny)? = model.cardAnswer(own) else { return XCTFail("No answers") }
        XCTAssertEqual(message.id, own.asking)
        let sent = await model.answer(asked: "group t-approval", deny, on: message)
        XCTAssertTrue(sent)
        await wait("answered") { own.asking != message.id }
    }

    /// What a person wrote is a card of theirs by the group's name; the owner adds them with what they read chosen.
    func testTheOwnerHasPeopleInAGroup() async throws {
        let model = await start("people")
        let topic = "group-people", feed = await open("group-people", model)
        let drawn = drawn(feed, model)
        XCTAssertEqual(drawn.shown.map { drawn.looks[$0.id]?.writer?.name }, [nil, "Planner", "Ana", "Ana", "Bo"])
        XCTAssertEqual(drawn.shown.map { drawn.looks[$0.id]?.kind == .origin }, [false, false, true, true, true])
        XCTAssertEqual(feed.group?.people.map(\.name), ["Ana", "Bo"])
        XCTAssertEqual(feed.group?.asks.map(\.title), ["Let it answer"])

        guard case .success(let people) = await model.groupPeople(topic) else { return XCTFail("No people") }
        let invites = model.state.groupInvites(topic, people)
        XCTAssertEqual(invites.map(\.person), ["chris", "ana", "bo"])
        XCTAssertEqual(invites.map { $0.why == nil }, [true, false, false])
        XCTAssertNotEqual(
            model.state.groupAddingPerson(topic, name: "Chris", all: false), model.state.groupAddingPerson(topic, name: "Chris", all: true))
        let added = await model.changeGroup(topic, .addPerson("chris", all: true))
        XCTAssertTrue(added)
        await wait("joined") { feed.group?.people.last?.name == "Chris" }
        XCTAssertEqual(groups.actions.last?["args"], ["topic": .string(topic), "person": "chris", "all": true])
        _ = await model.changeGroup(topic, .rename(4, "Robin"))
        await wait("renamed") { feed.group?.people.contains { $0.name == "Robin" } == true }
        _ = await model.changeGroup(topic, .remove(4))
        await wait("removed") { feed.group?.people.map(\.name) == ["Ana", "Chris"] }
    }

    /// Who is in another's group as a person reads and writes there, changes nothing, and may leave.
    func testAPersonIsInAnothersGroup() async throws {
        let model = await start("guest")
        XCTAssertFalse(model.listing.groupChats)
        let topic = "group-guest", feed = await open("group-guest", model)
        let drawn = drawn(feed, model)
        XCTAssertEqual(drawn.shown.map { drawn.looks[$0.id]?.writer?.name }, ["the owner", "Planner", nil, "Bo"])
        XCTAssertEqual(drawn.shown.first.flatMap { drawn.looks[$0.id]?.quote }, "An earlier message")
        XCTAssertEqual(drawn.shown.map { drawn.looks[$0.id]?.marks.count }, [0, 2, 0, 0])
        XCTAssertEqual(drawn.shown.map(\.isOwn), [false, false, true, false])
        let group = try XCTUnwrap(feed.group)
        XCTAssertEqual(group.people.map(\.name), ["The owner", "Ana", "Bo"])
        XCTAssertFalse(group.changes)
        XCTAssertTrue(group.leaves)
        XCTAssertEqual(group.asks.map(\.title), [nil])
        let actions = ChatAction.items(.row, for: feed.topic, unread: false).flatMap { $0 }.map(\.action)
        XCTAssertTrue(actions.contains(.leaveGroup))
        XCTAssertFalse(actions.contains(.delete) || actions.contains(.rename))
        let mentions = model.mentionable(in: (topic, group.members))
        XCTAssertTrue(mentions.chats.isEmpty && mentions.tasks.isEmpty)

        model.send(text: "@Planner is it done?", topic: topic)
        await wait("answered") { self.drawn(feed, model).shown.last?.text == "Done." }
        _ = await model.changeGroup(topic, .leave)
        await wait("gone") { model.listing.topics[topic] == nil }
    }

    /// `/read` opens no terminal of a group: it is words there.
    func testReadIsWordsInAGroup() async throws {
        let model = await start("plain")
        _ = await open("group-plain", model)
        model.send(text: "/read", topic: "group-plain")
        await wait("sent") { self.said(model, "group-plain") == ["/read"] }
    }

    /// What was typed in a chat that is gone goes to a group as to an agent, but not to one that takes nothing.
    func testWhatIsLeftOverCanGoToAGroup() async throws {
        let model = await start("plain", "closed")
        let asked = ChatsAsked(chats: model.listing.shown, query: "")
        XCTAssertEqual(asked.agents(exited: false, groups: true).map(\.id).filter { $0.hasPrefix("group-") }, ["group-plain"])
        XCTAssertFalse(asked.agents(exited: false).contains { $0.groupChat != nil })
        model.drafts["t-gone"] = "for the group"
        model.place(draft: "t-gone", in: "group-plain")
        XCTAssertEqual(model.current, .topic("group-plain"))
        XCTAssertNil(model.drafts["t-gone"])
    }

    func testAPushOpensItsGroup() async throws {
        let model = await start("plain")
        model.openPush(PushTarget(topic: "group-plain", fleetKey: nil))
        await wait("open") { model.current == .topic("group-plain") }
    }
}
