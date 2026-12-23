import Foundation
import VendettaKit

#if DEBUG

// MARK: The chat list, as the mock's server orders it

/// The mock's chat list (docs/app-protocol.md, Chat list): hand-written, the
/// order its world declares chats and groups in, moved only as the server
/// moves rows: a new chat on top, a reorder's rows where the owner put them,
/// a pinned chat into its siblings' pinned rows, an exited one into their
/// exited rows. It never orders by time or name, so the app shows only what
/// it is sent.
enum MockList {
    /// The chats in the order rows list them: as the world declares them,
    /// each new one first, reorders applied.
    nonisolated(unsafe) static var order: [String] = []
    /// The list last sent, so a `list` event goes only when it changed.
    nonisolated(unsafe) static var sent: JSON?
    /// A whole list a test serves in place of the mock's own.
    nonisolated(unsafe) static var fixed: JSON?

    /// As the mock starts: its world's own order, nothing sent.
    static func reset() {
        order = []
        sent = nil
        fixed = nil
    }

    /// Moves `topics`, one row's siblings, into the places they hold, in that order.
    static func reorder(_ topics: [String]) {
        let wanted = Set(topics)
        var next = topics.makeIterator()
        order = order.map { wanted.contains($0) ? next.next() ?? $0 : $0 }
    }

    /// The list for the world's `topics` and `groups`; `history` and `files`
    /// name the projects only they know.
    static func value(topics: [JSON], groups: [JSON], pins: Pins, history: [JSON], files: [JSON]) -> JSON {
        if let fixed { return fixed }
        let ids = topics.compactMap { $0["id"].string }
        if order.isEmpty {
            order = ids
        } else {
            let known = Set(order)
            let present = Set(ids)
            order = ids.filter { !known.contains($0) } + order.filter(present.contains)
        }
        let byId = Dictionary(topics.map { ($0["id"].string ?? "", $0) }, uniquingKeysWith: { first, _ in first })
        let rank = Dictionary(order.enumerated().map { ($0.element, $0.offset) }, uniquingKeysWith: { first, _ in first })
        /// A project's title: another person's names them too.
        func title(_ group: JSON) -> String { ProjectGroup.title(group["name"].string ?? "", sharedBy: group["shared_by"].string) }
        let names = Dictionary(groups.map { ($0["id"].string ?? "", title($0)) }, uniquingKeysWith: { first, _ in first })
        let masters = topics.filter { $0["master"].bool == true }
        let master = (masters.first { $0["state"].string != "exited" } ?? masters.first)?["id"].string
        func group(_ id: String) -> String { byId[id]?["group"].string ?? "" }
        func band(_ id: String) -> String {
            if pins.agents.contains(id) { return "pinned" }
            if let declared = byId[id]?["declared"], declared != .null { return "declared" }
            return byId[id]?["state"].string == "exited" ? "exited" : "live"
        }
        // In order, each band's rows together: the band moves a row, never time.
        func placed(_ chats: [String]) -> [String] {
            let sorted = chats.sorted { (rank[$0] ?? 0) < (rank[$1] ?? 0) }
            return ["pinned", "declared", "live", "exited"].flatMap { b in sorted.filter { band($0) == b } }
        }
        func managers(_ id: String) -> [String] {
            (byId[id]?["managers"].array ?? []).compactMap(\.string).filter { $0 != id && $0 != master && byId[$0] != nil }
        }
        var members: [String: [String]] = [:]
        for id in ids where id != master {
            for manager in managers(id) { members[manager, default: []].append(id) }
        }
        func rows(_ id: String, depth: Int, path: Set<String>, under manager: String?) -> [JSON] {
            var row: [String: JSON] = ["topic": .string(id), "depth": .number(Double(depth)), "band": .string(band(id))]
            if let manager, group(manager) != group(id) { row["elsewhere"] = true }
            let team = path.contains(id) ? [] : placed(members[id] ?? [])
            return [.object(row)] + team.flatMap { rows($0, depth: min(depth + 1, Tree.deepest), path: path.union([id]), under: id) }
        }
        var sections: [String: [JSON]] = [:]
        for id in placed(ids.filter { $0 != master }) {
            let above = managers(id)
            let away = !above.isEmpty && above.allSatisfy { group($0) != group(id) }
            guard above.isEmpty || away else { continue }
            var top = rows(id, depth: 0, path: [], under: nil)
            if away, case .object(var head) = top[0] {
                head["managed_by"] = .string(above[0])
                top[0] = .object(head)
            }
            sections[group(id), default: []] += top
        }
        var listed: [JSON] = []
        var seen: Set<String> = []
        func add(_ id: String, _ title: String, rows key: String? = nil) {
            guard !title.isEmpty, seen.insert(title).inserted else { return }
            listed.append(["id": .string(id), "title": .string(title), "rows": .array(sections[key ?? id] ?? [])])
        }
        let chats = Kit.constants.chats
        let idOf = Dictionary(names.map { ($0.value, $0.key) }, uniquingKeysWith: { first, _ in first })
        add(idOf[chats] ?? "chats", chats)
        for project in pins.projects { add(idOf[project] ?? "project:\(project)", project) }
        // Those with chats as their first row stands: a new chat brings its project up.
        let first = Dictionary(sections.map { ($0.key, $0.value.compactMap { rank[$0["topic"].string ?? ""] }.min() ?? 0) }, uniquingKeysWith: { a, _ in a })
        for id in sections.keys.sorted(by: { (first[$0] ?? 0) < (first[$1] ?? 0) }) {
            if id.isEmpty { add("ungrouped", "Other", rows: "") } else { add(id, names[id] ?? "") }
        }
        // Then those with none: shared ones, then one's own.
        for item in groups where item["shared_by"].string != nil { add(item["id"].string ?? "", title(item)) }
        for item in groups { add(item["id"].string ?? "", title(item)) }
        // Another person's ended conversation makes no project of one's own.
        for entry in history where entry["state"].string == "exited" && entry["shared"] == .null {
            let project = entry["project"].string ?? ""
            add(idOf[project] ?? "project:\(project)", project)
        }
        for file in files {
            let project = file["project"].string ?? ""
            add(idOf[project] ?? "project:\(project)", project)
        }
        var list: [String: JSON] = ["sections": .array(listed)]
        if let master { list["master"] = .string(master) }
        return .object(list)
    }
}

extension MockSocket {
    /// The list as the snapshot carries it.
    func listValue(_ snapshot: JSON) -> JSON {
        MockList.value(
            topics: snapshot["topics"].array ?? [], groups: snapshot["groups"].array ?? [], pins: Self.pinned,
            history: Self.history(now: (Date().timeIntervalSince1970 * 1000).rounded()), files: Self.projectFiles)
    }

    /// The `list` event, when the list changed since the last one sent: as the
    /// server, before the reply to the request that changed it.
    func pushList() {
        let list = listValue(snapshot())
        guard list != MockList.sent else { return }
        MockList.sent = list
        var frame = list.object ?? [:]
        frame["type"] = "list"
        event(.object(frame))
    }
}

#endif
