import Foundation
import VendettaKit

#if DEBUG

/// The mock's group chats (docs/app-protocol.md, "Group chats"), as `web/mock/groups.ts`: each a chat with `group_chat`
/// whose messages come from the log's mock, and members that answer what they are asked.
/// `MUX_GROUP_CHATS=plain,full,…` turns them on with the groups of those names (`shown`); any other word, with none.
final class MockGroups: @unchecked Sendable {
    nonisolated(unsafe) static var shared = MockGroups()

    /// Starts anew; `showing` them, or off.
    static func reset(showing names: [String]? = nil) { shared = MockGroups(showing: names) }

    struct Member { var no: Int, name: String, topic: String?, left = false, busy = false, waitsFor: String? = nil, resetsMs: Double? = nil }
    /// `person`: their name in the list of people, for the owner alone.
    struct Person { var no: Int, name: String, person: String?, left = false }
    struct Ask { var row: Int, from: Int, member: Int, state: String, why: String? = nil, again = false }
    struct Group {
        var topic: String, title: String, chat: String
        /// The reader's number: 0 for the owner, who keeps it.
        var you = 0
        var members: [Member] = [], people: [Person] = [], asks: [Ask] = []
        /// Whom the project of its agents is shared with.
        var readBy: [String] = []
        var away = false, outOfUse: String?

        var next: Int { (members.map(\.no) + people.map(\.no)).max().map { $0 + 1 } ?? 1 }
        func name(_ no: Int) -> String { (members.map { ($0.no, $0.name) } + people.map { ($0.no, $0.name) }).first { $0.0 == no }?.1 ?? "" }
    }

    /// Who else uses this Vendetta, as `group_people` lists them.
    static let everyone = [("ana", "Ana"), ("bo", "Bo"), ("chris", "Chris")]

    /// The server's switch.
    let on: Bool
    private(set) var groups: [String: Group] = [:]
    /// What was asked of a group, in order.
    private(set) var actions: [JSON] = []
    /// Asked for once, a new group is made, and its answer lost.
    var losesCreate = false
    /// The next sends are refused so.
    var refuses: [JSON] = []
    /// How long a member takes to begin, and then to answer, in seconds.
    var pace = (0.2, 1.0)
    private var rows: [String: Int] = [:]
    private var names: [String]
    private let lock = NSRecursiveLock()

    init(showing names: [String]? = ProcessInfo.processInfo.environment["MUX_GROUP_CHATS"].map { $0.split(separator: ",").map(String.init) }) {
        // One another keeps is there with the switch off, too.
        on = names.map { $0 != ["guest"] } ?? false
        self.names = names ?? []
    }

    /// The groups as chats, for a snapshot.
    func topics() -> [JSON] {
        lock.withLock {
            let making = names
            names = []
            making.forEach(show)
            return groups.values.sorted { $0.topic < $1.topic }.map(json)
        }
    }

    private func json(_ group: Group) -> JSON {
        let given = group.asks.filter { $0.state == "given" }.compactMap { ask in group.members.first { $0.no == ask.member } }
        let state = given.contains { $0.waitsFor == "question" } ? "question"
            : given.contains { $0.waitsFor == "approval" } ? "approval" : given.isEmpty ? "idle" : "running"
        var chat: [String: JSON] = [
            "members": .array(group.members.map { member in
                let open = group.asks.contains { $0.member == member.no && ["given", "waiting"].contains($0.state) }
                var one: [String: JSON] = ["no": .number(Double(member.no)), "name": .string(member.name)]
                if let topic = member.topic { one.merge(["topic": .string(topic), "harness": .string(MockSocket.provider(topic))]) { $1 } }
                if member.left { one["left"] = true }
                if open { one["busy"] = true }
                if let waits = member.waitsFor { one["waits_for"] = .string(waits) }
                if let resets = member.resetsMs { one["resets_ms"] = .number(resets) }
                return .object(one)
            }),
            "asks": .array(group.asks.map { ask in
                var one: [String: JSON] = [
                    "row": .number(Double(ask.row)), "from": .number(Double(ask.from)), "member": .number(Double(ask.member)),
                    "state": .string(ask.state),
                ]
                if let why = ask.why { one["why"] = .string(why) }
                if ask.again { one["again"] = true }
                return .object(one)
            }),
        ]
        chat["people"] = .array(group.people.map { person in
            var one: [String: JSON] = ["no": .number(Double(person.no)), "name": .string(person.name)]
            if let person = person.person { one["person"] = .string(person) }
            if person.left { one["left"] = true }
            return .object(one)
        })
        if group.you != 0 { chat["you"] = .number(Double(group.you)) }
        if !group.readBy.isEmpty { chat["read_by"] = .array(group.readBy.map { .string($0) }) }
        if group.away { chat["away"] = true }
        if let why = group.outOfUse { chat["out_of_use"] = .string(why) }
        return [
            "id": .string(group.topic), "title": .string(group.title), "state": .string(state), "master": false, "manager": false, "read": "0",
            "created_ms": .number(MockSocket.base), "muted": false, "kept": false, "ephemeral": false, "reload_pending": false,
            "group_chat": .object(chat),
        ]
    }

    // MARK: What a test does

    /// Changes a group and tells the app.
    func change(_ topic: String, _ edit: (inout Group) -> Void) {
        let told: JSON? = lock.withLock {
            guard var group = groups[topic] else { return nil }
            edit(&group)
            groups[topic] = group
            return json(group)
        }
        if let told { MockSocket.live?.event(["type": "topic", "topic": told]) }
    }

    // MARK: Writing

    private func make(_ id: String, _ title: String, _ agents: [(String, String)], ago: Double = 0) -> String {
        let topic = "group-\(id)", ts = now(ago)
        groups[topic] = Group(topic: topic, title: title, chat: "g-\(id)")
        MockLog.shared.group(topic, "g-\(id)", title: title)
        agents.forEach { join(topic, $0.0, $0.1, ts) }
        return topic
    }

    private func now(_ ago: Double) -> Double { (Date().timeIntervalSince1970 * 1000).rounded() - ago * 60_000 }

    private func join(_ topic: String, _ chat: String, _ name: String, _ ts: Double) {
        let no = groups[topic]?.next ?? 1
        groups[topic]?.members.append(Member(no: no, name: name, topic: chat))
        notice(topic, "\(name) joined", ts)
    }

    private func invite(_ topic: String, _ person: String?, _ name: String, _ ts: Double) {
        let no = groups[topic]?.next ?? 1
        groups[topic]?.people.append(Person(no: no, name: name, person: person))
        notice(topic, "\(name) joined", ts)
    }

    private func notice(_ topic: String, _ line: String, _ ts: Double) {
        guard let chat = groups[topic]?.chat else { return }
        _ = MockLog.shared.groupRow(chat, "notice", ts, ["name": "group", "line": .string(line)])
    }

    /// A message of member `by` (0: the owner), which asks those it names and, of the owner's, whose it answers.
    @discardableResult
    private func write(_ topic: String, by: Int, _ text: String, to replied: String? = nil, cut: Bool = false, client: JSON = .null, files: Int = 0, ago: Double = 0,
        marks: [String: JSON] = [:])
        -> (n: Int, to: [Int])
    {
        guard let group = groups[topic] else { return (0, []) }
        let said = text.lowercased(), answered = replied.flatMap { rows[$0] }
        let agent = group.members.contains { $0.no == by }
        let to = group.members.filter {
            !$0.left && $0.no != by && (said.contains("@\($0.name.lowercased())") || !agent && answered == $0.no)
        }.map(\.no)
        var message: [String: JSON] = [
            "text": .string(text), "from": agent ? "agent" : "owner", "format": agent ? "markdown" : "plain",
        ]
        if !agent, by != group.you { message["origin"] = ["kind": "person", "name": .string(by == 0 ? "The owner" : group.name(by))] }
        if let replied { message["reply_to"] = .string(replied) }
        if !client.isNull { message["client_id"] = client }
        var fields: [String: JSON] = [:]
        if files > 0 { fields["files"] = .array((0..<files).map { _ in ["hash": "ab12", "size": 70, "mime": "image/png"] }) }
        let n = MockLog.shared.groupRow(group.chat, agent ? "reply" : "message", now(ago), fields, message) { n in
            var mark = marks.merging(["n": .number(Double(n)), "by": .number(Double(by))]) { $1 }
            if !to.isEmpty { mark["to"] = .array(to.map { .number(Double($0)) }) }
            if cut { mark["cut"] = true }
            return .object(mark)
        }
        rows["\(group.chat).\(n)"] = by
        return (n, to)
    }

    private func ask(_ topic: String, _ row: Int, _ member: Int, _ state: String, from: Int = 0, why: String? = nil, again: Bool = false) {
        groups[topic]?.asks.append(Ask(row: row, from: from, member: member, state: state, why: why, again: again))
    }

    // MARK: Answers

    /// A frame about a group; false for any other.
    func handle(_ frame: JSON, _ socket: MockSocket) -> Bool {
        let action = frame["action"].string ?? "", args = frame["args"]
        let topic = (frame["type"] == "send" ? frame["topic"] : args["topic"]).string ?? ""
        if frame["type"] == "send", let group = lock.withLock({ groups[topic] }) {
            send(frame, group, socket)
            return true
        }
        guard frame["type"] == "agents", action == "group_create" && on || lock.withLock({ groups[topic] }) != nil, action != "mute" else { return false }
        lock.withLock { actions.append(frame) }
        if action == "group_create" {
            let id = args["group"].string ?? "", made = "group-\(id)"
            let agents = (args["agents"].array ?? []).map { ($0["topic"].string ?? "", $0["name"].string ?? "") }
            let known = lock.withLock { groups[made] != nil }
            if !known { lock.withLock { _ = make(id, args["title"].string ?? "", agents) } }
            change(made) { _ in }
            if losesCreate {
                losesCreate = false
                answer(frame, refused: "The answer was lost", socket)
            } else {
                answer(frame, ["topic": .string(made)], socket)
            }
            return true
        }
        let row = args["row"].int ?? 0, no = args["no"].int ?? 0
        if lock.withLock({ groups[topic]?.away == true }) {
            answer(frame, refused: "This group can't be reached now", socket)
            return true
        }
        if action == "group_people" {
            answer(frame, ["people": .array(Self.everyone.map { ["person": .string($0.0), "name": .string($0.1)] })], socket)
            return true
        }
        if action == "group_leave" {
            lock.withLock { groups[topic] = nil }
            socket.event(["type": "topic_deleted", "topic": .string(topic)])
            answer(frame, [:], socket)
            return true
        }
        let asked = { (ask: Ask) in ask.row == row && ask.member == no }
        change(topic) { group in
            let named = group.name(no)
            func each(_ which: (Ask) -> Bool, _ edit: (inout Ask) -> Void) { for at in group.asks.indices where which(group.asks[at]) { edit(&group.asks[at]) } }
            switch action {
            case "group_add":
                let chat = args["agent"].string ?? "", name = socket.topicJSON(chat)?["title"].string ?? chat
                group.members.append(Member(no: group.next, name: name, topic: chat))
                notice(topic, "\(name) joined", now(0))
            case "group_add_person":
                let person = args["person"].string ?? "", name = Self.everyone.first { $0.0 == person }?.1 ?? person
                group.people.append(Person(no: group.next, name: name, person: person))
                notice(topic, "\(name) joined", now(0))
            case "group_remove":
                for at in group.people.indices where group.people[at].no == no { group.people[at].left = true }
                for at in group.members.indices where group.members[at].no == no { group.members[at].left = true }
                group.asks.removeAll { $0.member == no && $0.state != "answered" }
                notice(topic, "\(named) left", now(0))
            case "group_rename_member":
                let name = args["name"].string ?? ""
                for at in group.people.indices where group.people[at].no == no { group.people[at].name = name }
                for at in group.members.indices where group.members[at].no == no { group.members[at].name = name }
                notice(topic, "\(named) is now \(name)", now(0))
            case "group_ask_again": each(asked) { ($0.state, $0.why, $0.again) = ("waiting", nil, false) }
            case "group_cancel_ask": each(asked) { ($0.state, $0.why, $0.again) = ("cancelled", group.you == 0 ? "owner" : "author", true) }
            case "interrupt":
                each({ ["given", "waiting", "held"].contains($0.state) && (args["no"].isNull || $0.member == no) }) {
                    ($0.state, $0.why, $0.again) = ("unanswered", "stopped", true)
                }
                notice(topic, args["no"].isNull ? "You stopped the group" : "You stopped \(named)", now(0))
            case "rename": group.title = args["name"].string ?? group.title
            default: break
            }
        }
        if action == "group_ask_again" { turn(topic, row, no) }
        if action == "delete" {
            lock.withLock { groups[topic] = nil }
            socket.event(["type": "topic_deleted", "topic": .string(topic)])
            answer(frame, ["deleted": true], socket)
        } else {
            answer(frame, [:], socket)
        }
        return true
    }

    private func answer(_ frame: JSON, _ value: JSON, _ socket: MockSocket) {
        socket.push(["type": "agents_result", "request": frame["request"], "action": frame["action"], "ok": true, "value": value])
    }

    private func answer(_ frame: JSON, refused why: String, _ socket: MockSocket) {
        socket.push(["type": "agents_result", "request": frame["request"], "action": frame["action"], "ok": false, "message": .string(why)])
    }

    private func send(_ frame: JSON, _ group: Group, _ socket: MockSocket) {
        MockSocket.sends.append(frame)
        let client = frame["client_id"]
        if !refuses.isEmpty {
            guard case .object(let why) = refuses.removeFirst() else { return }
            return socket.push(.object(why.merging(["type": "send_failed", "client_id": client]) { $1 }))
        }
        if group.away { return socket.push(["type": "send_failed", "client_id": client, "message": "It is still starting", "reason": "starting"]) }
        if let why = group.outOfUse { return socket.push(["type": "send_failed", "client_id": client, "message": .string(why)]) }
        let written = lock.withLock {
            write(
                group.topic, by: group.you, frame["text"].string ?? "", to: frame["reply_to"].string, client: client,
                files: frame["attachments"].array?.count ?? 0)
        }
        socket.push(["type": "sent", "client_id": client, "id": .string("\(group.chat).\(written.n)"), "outcome": "accepted"])
        change(group.topic) { group in group.asks += written.to.map { Ask(row: written.n, from: group.you, member: $0, state: "waiting") } }
        written.to.forEach { turn(group.topic, written.n, $0) }
    }

    /// A member is given what it was asked, then answers.
    private func turn(_ topic: String, _ row: Int, _ no: Int) {
        let pace = pace
        func at(_ state: String) -> Bool {
            lock.withLock { groups[topic]?.asks.contains { $0.row == row && $0.member == no && $0.state == state } == true }
        }
        func to(_ state: String) {
            change(topic) { group in for at in group.asks.indices where group.asks[at].row == row && group.asks[at].member == no { group.asks[at].state = state } }
        }
        Task { @MainActor in
            try? await Task.sleep(for: .seconds(pace.0))
            guard MockGroups.shared === self, at("waiting") else { return }
            to("given")
            try? await Task.sleep(for: .seconds(pace.1))
            guard MockGroups.shared === self, at("given") else { return }
            lock.withLock { _ = write(topic, by: no, "Done.", to: "\(groups[topic]?.chat ?? "").\(row)") }
            to("answered")
        }
    }

    // MARK: The groups to look at

    private static let long = [
        "Shop front page with the new product pictures", "Checkout and payment provider migration agent", "Warehouse stock numbers and reorder levels",
        "Customer mails", "Translations into eleven languages for the spring launch", "Search", "Accessibility", "Release",
    ]
    private static let eight = ["t-media", "t-checkout", "t-store", "t-notes", "t-audit", "t-lead", "t-coach", "t-checklist"]

    private func plain(_ id: String) -> String {
        let topic = make(id, "Checkout launch", [("t-notes", "Copy"), ("t-media", "Photos")], ago: 40)
        let first = write(topic, by: 0, "@Copy write the text for the new checkout page, then let Photos pick a picture that fits it.", ago: 38)
        ask(topic, first.n, 1, "answered")
        let second = write(
            topic, by: 1, "The text is in `checkout.md`:\n\n- one line over the button\n- the return policy, short\n\n@Photos which picture goes with it?",
            to: "g-\(id).\(first.n)", ago: 36)
        ask(topic, second.n, 2, "answered", from: 1)
        write(topic, by: 2, "The one with the open parcel. It leaves room for the line over the button.", to: "g-\(id).\(second.n)", ago: 34)
        write(topic, by: 2, "I cropped it to 3:2 as well.", cut: true, ago: 33)
        return topic
    }

    private func asking(_ waits: String, _ title: String, _ chat: String, _ name: String) {
        let topic = make(waits, title, [(chat, name), ("t-notes", "Copy")], ago: 30)
        let row = write(topic, by: 0, "@\(name) go on with it, please", ago: 9)
        ask(topic, row.n, 1, "given")
        groups[topic]?.members[0].waitsFor = waits
    }

    private func show(_ name: String) {
        switch name {
        case "plain": _ = plain("plain")
        case "away": groups[plain("away")]?.away = true
        case "closed": groups[plain("closed")]?.outOfUse = "Its sandbox was deleted. You can read it or delete it."
        case "stopped":
            let topic = plain("stopped"), row = write(topic, by: 0, "@Copy @Photos make a short version of both", ago: 5)
            for no in [1, 2] { ask(topic, row.n, no, "unanswered", why: "stopped", again: true) }
            notice(topic, "You stopped the group", now(4))
        case "empty":
            let topic = make("empty", "Old plans", [("t-coach", "Coach")], ago: 300)
            write(topic, by: 1, "The plan is finished.", ago: 290)
            groups[topic]?.members[0].left = true
            notice(topic, "Coach left", now(280))
        // Two people write in it, and an ask of one is held.
        case "people":
            let topic = make("people", "Garden plan", [("t-notes", "Planner"), ("t-media", "Photos")], ago: 60)
            for (person, name) in Self.everyone.prefix(2) { invite(topic, person, name, now(58)) }
            let first = write(topic, by: 0, "@Planner make a plan for the beds by the wall. Ana knows what grew there last year.", ago: 50)
            ask(topic, first.n, 1, "answered")
            let second = write(topic, by: 1, "Beans go along the wall, with lettuce in front until June.", to: "g-people.\(first.n)", ago: 48)
            write(topic, by: 3, "Last year the beans had too much shade there. The corner by the shed was better.", ago: 40)
            let third = write(topic, by: 3, "@Planner can you swap the two beds?", to: "g-people.\(second.n)", ago: 39)
            ask(topic, third.n, 1, "held", from: 3)
            write(topic, by: 4, "I can bring the poles on Saturday.", ago: 30)
        // One another keeps, which this reader is in as a person.
        case "guest":
            let topic = "group-guest", chat = "g-guest"
            groups[topic] = Group(
                topic: topic, title: "Garden plan", chat: chat, you: 3,
                members: [Member(no: 1, name: "Planner", topic: nil), Member(no: 2, name: "Photos", topic: nil)],
                people: [Person(no: 3, name: "Ana", person: nil), Person(no: 4, name: "Bo", person: nil)])
            MockLog.shared.hostGroup(topic, chat, title: "Garden plan")
            notice(topic, "You joined", now(58))
            let first = write(
                topic, by: 0, "@Planner make a plan for the beds by the wall. Ana knows what grew there last year.", ago: 50, marks: ["re_earlier": true])
            ask(topic, first.n, 1, "answered")
            let second = write(
                topic, by: 1, "Beans go along the wall, with lettuce in front until June. The drawing has the distances.", to: "\(chat).\(first.n)", ago: 48,
                marks: ["withheld": [["mime": "image/png", "size": 48000]], "linked": 1])
            let third = write(topic, by: 3, "The corner by the shed was better. @Planner can you swap the two beds?", to: "\(chat).\(second.n)", ago: 39)
            ask(topic, third.n, 1, "held", from: 3)
            write(topic, by: 4, "I can bring the poles on Saturday.", ago: 30)
        case "new": _ = make("new", "Copy, Photos", [("t-notes", "Copy"), ("t-media", "Photos")])
        case "question": asking("question", "Panel work", "t-question", "HUD")
        case "approval": asking("approval", "Release day", "t-approval", "Deploy")
        case "full":
            let topic = make("full", "Everything that has to be ready before the spring launch of the shop", Array(zip(Self.eight, Self.long)), ago: 90)
            let first = write(topic, by: 0, Self.long.map { "@\($0)" }.joined(separator: " ") + " what is still open on your side?", ago: 20)
            for (at, state) in ["held", "held", "given", "waiting", "held", "answered", "own_chat", "may_have_arrived"].enumerated() {
                ask(topic, first.n, at + 1, state, again: state == "may_have_arrived")
            }
            let second = write(topic, by: 6, "Search is done. @Release @Customer mails can you both tell people when it goes out?", to: "g-full.\(first.n)", ago: 15)
            for no in [8, 4] { ask(topic, second.n, no, "held", from: 6) }
            groups[topic]?.members[3].waitsFor = "limit"
            groups[topic]?.members[3].resetsMs = now(-95)
        default: break
        }
    }
}

#endif
