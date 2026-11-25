import Foundation

// Plugin page elements for code changes (docs/dev/plugin-ui-diffs.md): a
// segmented control between views, a file tree sent in parts, hunks numbered
// and paired side by side, and the owner's marks on nodes with `mark`, drafted
// on the device and sent as a message's `page_marks`.

/// One of a `segmented` node's options: this page's (`selected`, nothing to
/// follow), or another view to open.
public struct UiSegment: Equatable, Sendable, Identifiable {
    /// Its index in the node's options, the `item` an action names.
    public var item: Int
    public var label: String
    /// The label where room is short, such as a phone.
    public var short: String?
    public var count: Int?
    public var selected: Bool
    public var on: UiOn?

    public var id: Int { item }

    /// What it reads as: the short label when narrow, and its count.
    public func title(narrow: Bool) -> String {
        let name = narrow ? (short ?? label) : label
        return count.map { "\(name) \($0)" } ?? name
    }

    /// A node's options this app can draw: the selected one, and those whose `on` it can follow.
    public static func options(_ node: JSON) -> [UiSegment] {
        (node["options"].array ?? []).enumerated().compactMap { item, option in
            guard let label = option["label"].string else { return nil }
            let selected = option["selected"] == true
            let on = selected ? nil : UiOn(option["on"])
            guard selected || on != nil else { return nil }
            let count = option["count"].number.flatMap { $0.isFinite && $0 >= 0 ? Int($0) : nil }
            let short = option["short"].string.flatMap { $0.isEmpty ? nil : $0 }
            return UiSegment(item: item, label: label, short: short, count: count, selected: selected, on: on)
        }
    }
}

/// One of a `picker`'s options: its label and spans; the selected one, or one opening another page.
public struct UiPickOption: Equatable, Sendable, Identifiable {
    public var item: Int
    public var label: String
    public var spans: [JSON]
    public var selected: Bool
    public var on: UiOn?

    public var id: Int { item }

    /// A node's options this app can draw: the selected one, and those whose `on` it can follow.
    public static func options(_ node: JSON) -> [UiPickOption] {
        (node["options"].array ?? []).enumerated().compactMap { item, option in
            guard let label = option["label"].string, !label.isEmpty else { return nil }
            let selected = option["selected"] == true
            let on = selected ? nil : UiOn(option["on"])
            guard selected || on != nil else { return nil }
            return UiPickOption(item: item, label: label, spans: option["spans"].array ?? [], selected: selected, on: on)
        }
    }
}

/// One of a node's `actions` this app can follow (a diff element's, a `row`'s),
/// with its index, the `item` a call names.
public struct UiNodeAction: Equatable, Sendable, Identifiable {
    public var item: Int
    public var label: String
    public var on: UiOn
    public var icon: UiIcon = UiIcon()
    /// Its accessible name, when its label alone does not say it.
    public var aria: String? = nil
    /// A question asked before it acts.
    public var ask: UiAsk? = nil

    public var id: Int { item }

    public static func of(_ node: JSON) -> [UiNodeAction] {
        (node["actions"].array ?? []).enumerated().compactMap { item, action in
            guard let label = action["label"].string, !label.isEmpty, let on = UiOn(action["on"]) else { return nil }
            return UiNodeAction(
                item: item, label: label, on: on, icon: UiIcon(action["icon"]),
                aria: action["aria"].string.flatMap { $0.isEmpty ? nil : $0 }, ask: UiAsk(action["ask"]))
        }
    }
}

// MARK: Hunks

/// A line of a `diff_hunk`: its index in the node's `lines`, its op, its text, and its numbers on each side.
public struct HunkLine: Equatable, Hashable, Sendable {
    public enum Op: String, Sendable {
        case context = " "
        case added = "+"
        case removed = "-"
    }

    public var index: Int
    public var op: Op
    public var text: String
    public var old: Int?
    public var new: Int?

    public init(index: Int, op: Op, text: String, old: Int? = nil, new: Int? = nil) {
        self.index = index
        self.op = op
        self.text = text
        self.old = old
        self.new = new
    }
}

/// Where a hunk's numbers start on each side.
public struct HunkStart: Equatable, Sendable {
    public var old: Int
    public var new: Int

    public init(old: Int, new: Int) {
        self.old = old
        self.new = new
    }
}

/// One row of a hunk side by side: the old line on the left, the new on the right.
public struct SplitRow: Equatable, Sendable {
    public var left: HunkLine?
    public var right: HunkLine?

    public init(left: HunkLine? = nil, right: HunkLine? = nil) {
        self.left = left
        self.right = right
    }
}

public enum DiffHunk {
    private static func count(_ value: JSON) -> Int? {
        guard let n = value.number, n.isFinite, n >= 0 else { return nil }
        return Int(n)
    }

    /// A hunk's lines, numbered from its own starts, or from `from` for a part
    /// that names none (it continues the one before), and where a part after it
    /// would start.
    public static func lines(_ node: JSON, from: HunkStart? = nil) -> (lines: [HunkLine], next: HunkStart) {
        var old = count(node["old_start"]) ?? from?.old ?? 1
        var new = count(node["new_start"]) ?? from?.new ?? 1
        var lines: [HunkLine] = []
        for (index, entry) in (node["lines"].array ?? []).enumerated() {
            guard let raw = entry[0].string, let op = HunkLine.Op(rawValue: raw), let text = entry[1].string else { continue }
            var line = HunkLine(index: index, op: op, text: text)
            if op != .added {
                line.old = old
                old += 1
            }
            if op != .removed {
                line.new = new
                new += 1
            }
            lines.append(line)
        }
        return (lines, HunkStart(old: old, new: new))
    }

    /// A hunk side by side: context on both sides, each run of removals paired
    /// with the additions after it.
    public static func split(_ lines: [HunkLine]) -> [SplitRow] {
        var rows: [SplitRow] = []
        var i = 0
        while i < lines.count {
            if lines[i].op == .context {
                rows.append(SplitRow(left: lines[i], right: lines[i]))
                i += 1
                continue
            }
            var removed: [HunkLine] = []
            var added: [HunkLine] = []
            while i < lines.count, lines[i].op == .removed {
                removed.append(lines[i])
                i += 1
            }
            while i < lines.count, lines[i].op == .added {
                added.append(lines[i])
                i += 1
            }
            for k in 0..<max(removed.count, added.count) {
                rows.append(SplitRow(left: k < removed.count ? removed[k] : nil, right: k < added.count ? added[k] : nil))
            }
        }
        return rows
    }
}

// MARK: File trees

/// A file a `file_tree` lists.
public struct TreeFile: Equatable, Hashable, Sendable {
    public var path: String
    public var status: String
    public var add: Int
    public var del: Int
    /// The `diff_file` a tap scrolls to.
    public var node: String?

    public init(path: String, status: String = "modified", add: Int = 0, del: Int = 0, node: String? = nil) {
        self.path = path
        self.status = status
        self.add = add
        self.del = del
        self.node = node
    }
}

/// A `file_tree` drawn as rows: folders folded to their common path, then their files, each at its depth.
public struct FileTreeRow: Equatable, Hashable, Sendable, Identifiable {
    public var key: String
    public var name: String
    public var depth: Int
    /// A file's row; nil for a folder's.
    public var file: TreeFile?

    public var id: String { key }
}

public enum FileTree {
    /// A `file_tree`'s files, with those of the `file_tree` nodes its `parts`
    /// name after them, in order: one list, as big changes send it in parts.
    public static func files(_ page: UiPage, _ node: JSON) -> [TreeFile] {
        var entries = node["entries"].array ?? []
        var seen: Set<String> = []
        for key in (node["parts"].array ?? []).compactMap(\.string) where seen.insert(key).inserted {
            guard let part = page.nodes[key], part["kind"] == "file_tree" else { continue }
            entries += part["entries"].array ?? []
        }
        return entries.compactMap { entry in
            guard let path = entry["path"].string, !path.isEmpty else { return nil }
            let count = { (v: JSON) in v.number.flatMap { $0.isFinite && $0 >= 0 ? Int($0) : nil } ?? 0 }
            return TreeFile(
                path: path, status: entry["status"].string ?? "modified", add: count(entry["add"]), del: count(entry["del"]),
                node: entry["node"].string)
        }
    }

    private final class Folder {
        var folders: [String: Folder] = [:]
        var files: [(name: String, file: TreeFile)] = []
    }

    public static func rows(_ files: [TreeFile]) -> [FileTreeRow] {
        let root = Folder()
        for file in files {
            let parts = file.path.split(separator: "/").map(String.init)
            var at = root
            for part in parts.dropLast() {
                if let next = at.folders[part] {
                    at = next
                } else {
                    let next = Folder()
                    at.folders[part] = next
                    at = next
                }
            }
            at.files.append((parts.last ?? file.path, file))
        }
        var rows: [FileTreeRow] = []
        func walk(_ folder: Folder, _ depth: Int, _ prefix: String) {
            for name in folder.folders.keys.sorted() {
                // A folder holding only one folder folds into it: `src/kit` rather than `src`, then `kit`.
                var label = name
                var inner = folder.folders[name]!
                while inner.files.isEmpty, inner.folders.count == 1, let (more, next) = inner.folders.first {
                    label += "/\(more)"
                    inner = next
                }
                let key = "\(prefix)\(label)/"
                rows.append(FileTreeRow(key: key, name: label, depth: depth))
                walk(inner, depth + 1, key)
            }
            for (name, file) in folder.files { rows.append(FileTreeRow(key: file.path, name: name, depth: depth, file: file)) }
        }
        walk(root, 0, "")
        return rows
    }
}

// MARK: Marks on page nodes

/// What a node with `mark` says of itself: the item the plugin names it by, and a label per line.
public struct UiMark: Equatable, Sendable {
    public var item: String
    public var labels: [String]

    public init(item: String, labels: [String] = []) {
        self.item = item
        self.labels = labels
    }

    public init?(_ node: JSON?) {
        guard let node, let item = node["mark"]["item"].string else { return nil }
        self.init(item: item, labels: (node["mark"]["labels"].array ?? []).compactMap(\.string))
    }

    /// A line's label: its own, else its place.
    public func label(_ line: Int) -> String {
        line < labels.count && !labels[line].isEmpty ? labels[line] : "line \(line + 1)"
    }

    /// Where a mark is, in its node's labels: `new 42`, `new 42 to new 44`; nil for the node itself.
    public func place(line: Int?, endLine: Int?) -> String? {
        guard let line else { return nil }
        guard let endLine, endLine != line else { return label(line) }
        return "\(label(line)) to \(label(endLine))"
    }
}

/// A page mark as the owner drafts it on this device: a node, a line or range of its lines, and a note.
public struct PageMarkDraft: Codable, Equatable, Hashable, Sendable, Identifiable {
    public var id: String
    public var node: String
    public var line: Int?
    public var endLine: Int?
    public var note: String

    public init(id: String = UUID().uuidString, node: String, line: Int? = nil, endLine: Int? = nil, note: String = "") {
        self.id = id
        self.node = node
        self.line = line
        self.endLine = line == nil ? nil : endLine
        self.note = note
    }

    /// Whether a line of its node is inside it.
    public func covers(_ index: Int) -> Bool {
        guard let line else { return false }
        return index >= line && index <= (endLine ?? line)
    }

    /// Its last line, where its note goes under.
    public var lastLine: Int? { line.map { endLine ?? $0 } }
}

public enum PageMarks {
    /// A range's lines past its first, at most.
    public static let span = 50
    public static let most = 20
    public static let noteMost = 1000

    /// A range the owner picked, first line first, within `span` of where it began.
    public static func range(from: Int, to: Int) -> (line: Int, endLine: Int?) {
        let end = to > from ? min(to, from + span) : max(to, from - span)
        let (line, last) = from <= end ? (from, end) : (end, from)
        return (line, last == line ? nil : last)
    }

    /// Why these drafts can't go yet, else nil: the server's limits.
    public static func problem(_ drafts: [PageMarkDraft]) -> String? {
        if drafts.isEmpty { return "Mark a line first" }
        if drafts.count > most { return "At most \(most) marks in one send" }
        if let empty = drafts.firstIndex(where: { $0.note.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }) {
            return "Write a note for mark \(empty + 1)"
        }
        if drafts.contains(where: { $0.note.trimmingCharacters(in: .whitespacesAndNewlines).count > noteMost }) {
            return "A note is at most \(noteMost) characters"
        }
        return nil
    }

    /// The `page_marks` of a send, numbered 1 to N in the order drafted.
    public static func wire(plugin: String, page: String, _ drafts: [PageMarkDraft]) -> [WirePageMark] {
        drafts.enumerated().map { i, d in
            WirePageMark(
                number: UInt32(i + 1), plugin: plugin, page: page, node: d.node, line: d.line.map { UInt32($0) },
                end_line: d.line != nil && d.endLine != nil && d.endLine != d.line ? d.endLine.map { UInt32($0) } : nil,
                note: d.note.trimmingCharacters(in: .whitespacesAndNewlines))
        }
    }

    /// Each mark as the owner's message shows it: its node's item and its lines' labels.
    public static func shown(_ page: UiPage, _ marks: [WirePageMark]) -> [WirePageMarkShown] {
        marks.map { m in
            let mark = UiMark(page.nodes[m.node])
            return WirePageMarkShown(
                number: m.number, plugin: m.plugin, page: m.page, item: mark?.item ?? m.node,
                where: mark?.place(line: m.line.map(Int.init), endLine: m.end_line.map(Int.init)), note: m.note)
        }
    }

    /// The `page_marks` field of a `send` frame.
    public static func json(_ marks: [WirePageMark]) -> JSON {
        .array(
            marks.map { m in
                var fields: [String: JSON] = [
                    "number": .number(Double(m.number)), "plugin": .string(m.plugin), "page": .string(m.page),
                    "node": .string(m.node), "note": .string(m.note),
                ]
                if let line = m.line { fields["line"] = .number(Double(line)) }
                if let end = m.end_line { fields["end_line"] = .number(Double(end)) }
                return .object(fields)
            })
    }

    /// Drafts as this device kept them; anything it cannot read is dropped.
    public static func kept(_ data: Data?) -> [PageMarkDraft] {
        guard let data, let value = try? JSON.parse(String(decoding: data, as: UTF8.self)) else { return [] }
        return (value.array ?? []).compactMap { d in
            guard let id = d["id"].string, let node = d["node"].string else { return nil }
            let line = d["line"].number.flatMap { $0 >= 0 ? Int($0) : nil }
            let end = line == nil ? nil : d["endLine"].number.flatMap { $0 >= 0 ? Int($0) : nil }
            return PageMarkDraft(id: id, node: node, line: line, endLine: end, note: d["note"].string ?? "")
        }
    }

    /// Where a page's drafts are kept on this device.
    public static func key(plugin: String, page: String) -> String { "ui-marks:\(plugin):\(page)" }

    /// The chat a page's marks go to: its root node's `chat`.
    public static func chat(_ page: UiPage) -> String? {
        guard let chat = page.nodes[page.root]?["chat"].string, !chat.isEmpty else { return nil }
        return chat
    }

    /// Whether a page takes marks: it names its chat and has a node with `mark`.
    public static func takes(_ page: UiPage) -> Bool {
        chat(page) != nil && page.nodes.values.contains { !$0["mark"]["item"].isNull }
    }

    /// The plugin page a `vendetta://page/PLUGIN/PAGE` link names.
    public static func link(_ url: URL) -> (plugin: String, page: String)? {
        guard url.scheme?.lowercased() == "vendetta", url.host()?.lowercased() == "page" else { return nil }
        let parts = url.pathComponents.filter { $0 != "/" }
        guard parts.count == 2, !parts[0].isEmpty, !parts[1].isEmpty, url.query == nil, url.fragment == nil else { return nil }
        return (parts[0], parts[1])
    }
}

extension UiPage {
    /// The `diff_file` a node is in: itself, or the one whose children name it.
    public func file(of key: String) -> String? {
        if nodes[key]?["kind"] == "diff_file" { return key }
        return nodes.first { $0.value["kind"] == "diff_file" && ($0.value["children"].array ?? []).contains(.string(key)) }?.key
    }
}
