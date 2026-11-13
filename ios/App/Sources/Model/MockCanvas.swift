import AVFoundation
import Foundation
import MuxscopeKit
import UIKit

#if DEBUG

// MARK: The canvas, its screens, and the overview, as the worker prepares them

extension MockSocket {
    /// Where windows are, by key, as the worker keeps them.
    nonisolated(unsafe) static var placed: [String: (x: Int, y: Int)] = [:]
    /// How many `canvas_move` requests arrived, for tests.
    nonisolated(unsafe) static var canvasMoves = 0
    /// The heights the app draws windows at, by key, as its latest `sizes` said; the rest are 24.
    nonisolated(unsafe) static var heights: [String: Int] = [:]
    /// The latest `sizes` that arrived, and how many canvas reads did, for tests.
    nonisolated(unsafe) static var sizesSent: [JSON] = []
    nonisolated(unsafe) static var canvasReads = 0
    /// Whether the latest `canvas`, `canvas_move`, and `canvas_tidy` asked for every ended agent, for tests.
    nonisolated(unsafe) static var exitedSent: [String: Bool] = [:]

    /// Takes a request's `sizes`, kept to 8–400 rows.
    static func take(sizes: JSON) {
        let list = sizes.array ?? []
        sizesSent = list
        heights = Dictionary(
            list.compactMap { size in size["key"].string.map { ($0, min(400, max(8, size["h"].int ?? 24))) } },
            uniquingKeysWith: { _, last in last })
    }

    static func height(_ key: String) -> Int { heights[key] ?? window.h }
    /// The newest prompt sent to each chat, which its screen shows.
    nonisolated(unsafe) static var prompts: [String: String] = [:]
    static let screensSince = Date()
    static let providers = [
        "t-master": "claude", "t-running": "claude", "t-question": "omp", "t-starting": "omp", "t-approval": "omp",
        "t-thinking": "codex", "t-coach": "claude", "t-lead": "claude", "t-grocery": "claude", "t-pantry": "claude",
    ]
    /// Which window, or schedule's note, started which, by key: the weekly
    /// report started Docs pass, which ended after starting Refactor.
    static let parents = [
        "conv-t-running": "conv-t-master", "conv-t-approval": "conv-t-master", "conv-t-coach": "conv-t-master",
        "conv-t-thinking": "conv-t-approval", "proc-b1-48211-7731": "conv-t-running",
        "conv-t-question": "conv-docs", "conv-docs": "note:weekly-report:muxscope",
    ]
    /// What ended conversations without a chat last said, as their windows show it.
    static let endedPeeks: [String: [(owner: Bool, text: String, hours: Double)]] = [
        "conv-coach": [
            (true, "Plan this week's sessions.", 27),
            (false, "Three sessions: Monday, Wednesday, and Friday. The plan is pinned to the coach's chat.", 26),
        ],
        "conv-tesla": [(false, "Deliveries rose 6% on the quarter; the summary is in the research notes.", 72)],
    ]

    /// Every conversation, as the server lists it: clean titles, live first, running leading.
    static func history(now: Double) -> [JSON] {
        let entries: [JSON] = [
            ["id": "h-1", "title": "Fix flaky tests", "provider": "claude", "project": "muxscope",
             "state": "running", "updated_ms": .number(now - 60_000), "topic": "t-running", "conversation_key": "conv-running", "kept": false, "ephemeral": false],
            ["id": "h-2", "title": "Refactor", "provider": "omp", "project": "muxscope",
             "state": "question", "updated_ms": .number(now - 300_000), "topic": "t-question", "conversation_key": "conv-refactor", "kept": false, "ephemeral": false],
            // An agent still starting: no activity yet.
            ["id": "h-5", "title": "Index rebuild", "provider": "claude", "project": "muxscope",
             "state": "starting", "updated_ms": 0, "topic": "t-starting", "conversation_key": "conv-starting", "kept": false, "ephemeral": false],
            ["id": "h-3", "title": "Personal coach", "provider": "claude", "project": "peak-coach", "state": "exited",
             "updated_ms": .number(now - 86_400_000), "conversation_key": "conv-coach", "kept": false, "ephemeral": false],
            ["id": "h-4", "title": "Tesla news research", "provider": "claude", "project": "xdealer", "state": "exited",
             "updated_ms": .number(now - 3 * 86_400_000), "conversation_key": "conv-tesla", "kept": false, "ephemeral": false],
            // Release lead's team: the manager, and its member in another project.
            ["id": "h-9", "title": "Release lead", "provider": "claude", "project": "muxscope", "state": "idle",
             "updated_ms": .number(now - 180_000), "topic": "t-lead", "conversation_key": "conv-t-lead", "kept": false, "ephemeral": false],
            ["id": "h-11", "title": "Review the release checklist and notes", "provider": "claude", "project": "muxscope",
             "state": "idle", "updated_ms": .number(now - 200_000), "topic": "t-checklist", "conversation_key": "conv-t-checklist",
             "kept": false, "ephemeral": false],
            ["id": "h-10", "title": "Deploy", "provider": "omp", "project": "shop", "state": "approval",
             "updated_ms": .number(now - 240_000), "topic": "t-approval", "conversation_key": "conv-t-approval", "kept": false, "ephemeral": false],
            ["id": "h-6", "title": "Docs pass", "provider": "claude", "project": "muxscope", "state": "exited",
             "updated_ms": .number(now - 2 * 86_400_000), "topic": "t-docs", "conversation_key": "conv-docs", "kept": false, "ephemeral": false],
            ["id": "h-7", "title": "Grocery list", "provider": "claude", "project": "groceries", "state": "idle",
             "updated_ms": .number(now - 120_000), "topic": "t-grocery", "conversation_key": "conv-t-grocery", "kept": false, "ephemeral": false,
             "machine": machines["t-grocery"]!],
            ["id": "h-8", "title": "Pantry check", "provider": "claude", "project": "groceries", "state": "exited",
             "updated_ms": .number(now - 10 * 3_600_000), "topic": "t-pantry", "conversation_key": "conv-t-pantry", "kept": false, "ephemeral": false,
             "machine": machines["t-pantry"]!],
        ]
        return entries.filter { !MockSocket.deleted.contains($0["id"].string ?? "") }.map(withKeep)
    }

    /// Ended conversations on the board: every one that started a window on
    /// it, and those that started them, so each chain is whole; with `all`,
    /// every one in history too.
    static func endedWindows(_ live: [JSON], all: Bool, now: Double) -> [JSON] {
        let entries = history(now: now).filter { $0["state"] == "exited" }
        let shown = Set(live.compactMap { $0["key"].string })
        var wanted: [String] = []
        var up = live.compactMap { $0["parent"].string }
        while !up.isEmpty {
            var next: [String] = []
            for key in up where !shown.contains(key) && !wanted.contains(key) && entries.contains(where: { $0["conversation_key"].string == key }) {
                wanted.append(key)
                if let parent = parents[key] { next.append(parent) }
            }
            up = next
        }
        if all { for key in entries.compactMap({ $0["conversation_key"].string }) where !wanted.contains(key) { wanted.append(key) } }
        return entries.filter { wanted.contains($0["conversation_key"].string ?? "") }.map { entry in
            let key = entry["conversation_key"].string ?? ""
            var window: [String: JSON] = [
                "key": .string(key), "title": entry["title"], "provider": entry["provider"], "project": entry["project"],
                "state": "exited", "detail": "", "updated_ms": entry["updated_ms"], "conversation_key": .string(key), "kept": false, "ephemeral": false,
                "terminal": false, "exited": true,
            ]
            if let topic = entry["topic"].string { window["topic"] = .string(topic) }
            if let parent = parents[key] { window["parent"] = .string(parent) }
            window["machine"] = entry["machine"].isNull ? nil : entry["machine"]
            if let peek = endedPeeks[key] {
                window["peek"] = .array(peek.map { said in
                    ["owner": .bool(said.owner), "response": false, "text": .string(said.text),
                     "ts_ms": .number(now - said.hours * 3_600_000)]
                })
            }
            return .object(window)
        }
    }
    /// Notes are 80 columns by 6 rows.
    static let noteRows = 6
    /// Agents in the groceries project machine: Grocery list's machine runs,
    /// Pantry check's stopped, so it is exited and a prompt to it is refused.
    static let machines: [String: JSON] = [
        "t-grocery": ["name": "groceries", "state": "running"], "t-pantry": ["name": "groceries", "state": "stopped"],
    ]
    static let machineStopped = "groceries is stopped. Start it, or resume the conversation, which starts it."
    /// Running outside tmux: no screen, so its window shows what it last said.
    static let outsideTmux: Set<String> = ["t-coach"]
    static let projects = [
        "g-mux": "muxscope", "g-shop": "shop", "g-master": "muxscope-master", "g-coach": "peak-coach", "g-groceries": "groceries",
    ]
    static let masterProject = "muxscope-master"
    static let window = (w: 80, h: 24)
    static let gap = (x: 4, y: 3)
    static let frameGap = (x: 16, y: 10)

    /// What each chat last asked and was told, oldest first.
    static func peek(_ topic: String, now: Double) -> [JSON] {
        func said(_ owner: Bool, _ text: String, _ minutes: Double, response: Bool = false) -> JSON {
            ["owner": .bool(owner), "response": .bool(response), "text": .string(text), "ts_ms": .number(now - minutes * 60_000)]
        }
        switch topic {
        case "t-coach":
            return [
                said(true, "Bench press: 60 kg × 8, 8, 7", 7),
                said(false, "Logged 3 sets. The last one slowed down, so rest the full 90 seconds before set 4.", 6),
            ]
        case "t-running":
            return [
                said(true, prompts[topic] ?? "Run the suite and fix flakes", 8),
                said(false, "I'll reproduce the flake first by running the scheduler tests in a loop.", 7, response: true),
            ]
        case "t-question": return [said(false, "Which storage backend should the cache use?", 5)]
        case "t-approval": return [said(false, "Agent needs approval: git push origin main.", 4)]
        case "t-thinking":
            return [said(true, prompts[topic] ?? "Some cart totals are a cent off. Find out why.", 4),
                    said(false, "Checking how the totals are rounded.", 3, response: true)]
        case "t-master": return [said(false, "Good morning. Two agents need you.", 9)]
        default: return []
        }
    }

    /// Every live agent, from the chats the snapshot lists, and one process
    /// without a chat yet; the ended ones that started them, and with
    /// `exited`, every recent ended one.
    func canvasWindows(exited: Bool = false) -> [JSON] {
        let now = (Date().timeIntervalSince1970 * 1000).rounded()
        // The three-level team stays off the board, whose tests place the rest.
        let offBoard: Set<String> = ["t-store", "t-checkout", "t-banner", "t-payments", "t-tax"]
        let topics = (snapshot()["topics"].array ?? []).filter { $0["state"] != "exited" && !offBoard.contains($0["id"].string ?? "") }
        var windows: [JSON] = topics.map { topic in
            let id = topic["id"].string ?? ""
            let master = topic["master"] == true
            let key = "conv-\(id)"
            var window: [String: JSON] = [
                "key": .string(key), "title": master ? "Master" : topic["title"],
                "provider": .string(Self.providers[id] ?? "claude"),
                "project": .string(Self.projects[topic["group"].string ?? ""] ?? ""), "state": topic["state"],
                "detail": .string(topic["state"] == "question" ? "Which storage backend should the cache use?" : ""),
                "updated_ms": .number(now - 60_000), "topic": .string(id), "conversation_key": .string(key), "kept": false, "ephemeral": false,
                "terminal": .bool(!Self.outsideTmux.contains(id)),
            ]
            let peek = Self.peek(id, now: now)
            if !peek.isEmpty { window["peek"] = .array(peek) }
            if let parent = Self.parents[key] { window["parent"] = .string(parent) }
            window["machine"] = Self.machines[id]
            return .object(window)
        }
        // A process before its provider names a conversation: no chat, so no screen to read.
        windows.append([
            "key": "proc-b1-48211-7731", "title": "aider", "provider": "aider", "project": "dot", "state": "running",
            "detail": "", "updated_ms": .number(now - 240_000), "conversation_key": "", "kept": false, "ephemeral": false, "terminal": true,
            "parent": .string(Self.parents["proc-b1-48211-7731"] ?? ""),
        ])
        return (windows + Self.endedWindows(windows, all: exited, now: now)).map(Self.withKeep)
    }

    /// A note for each schedule that started a window on the board, in that
    /// window's project; the window's parent is its key.
    static func notes(_ windows: [JSON]) -> [JSON] {
        var keys: [String] = []
        for key in windows.compactMap({ $0["parent"].string }) where key.hasPrefix("note:") && !keys.contains(key) { keys.append(key) }
        return keys.map { key in
            let parts = key.split(separator: ":").map(String.init)
            let id = parts.count > 1 ? parts[1] : "", project = parts.count > 2 ? parts[2] : ""
            let prompt = MockPlanner.shared.prompt(id).map { String($0.split(separator: "\n").first ?? "") }
            return [
                "key": .string(key), "kind": "schedule", "id": .string(id), "title": .string(id),
                "detail": .string(prompt ?? "This schedule was removed."), "project": .string(project),
                "rows": .number(Double(noteRows)), "note": true,
            ]
        }
    }

    /// The colors projects get, first come first served, as the worker gives them.
    static let colorOrder: [UInt32] = [0, 6, 3, 9, 1, 7, 4, 10, 2, 8, 5, 11]
    /// Colors the owner chose, by project.
    nonisolated(unsafe) static var projectColors: [String: UInt32] = [:]

    /// A frame around a project's windows, as the server draws it, in its color and under its parent.
    func frame(_ project: String, _ windows: [JSON], color: UInt32, parent: String?) -> JSON {
        let states = windows.map { $0["state"].string ?? "" }
        let urgency = states.map { ["question", "approval"].contains($0) ? 0 : ["running", "starting"].contains($0) ? 1 : $0 == "idle" ? 2 : 3 }
        let left = windows.map { $0["x"].int ?? 0 }.min() ?? 0
        let top = windows.map { $0["y"].int ?? 0 }.min() ?? 0
        let right = windows.map { ($0["x"].int ?? 0) + ($0["w"].int ?? 0) }.max() ?? 0
        let bottom = windows.map { ($0["y"].int ?? 0) + ($0["h"].int ?? 0) }.max() ?? 0
        var value: [String: JSON] = [
            "project": .string(project), "state": .string(["attention", "running", "ready", "unknown"][urgency.min() ?? 3]),
            "color": .number(Double(color)),
            "x": .number(Double(left - 2)), "y": .number(Double(top - 3)),
            "w": .number(Double(right - left + 4)), "h": .number(Double(bottom - top + 4)),
        ]
        if let parent { value["parent"] = .string(parent) }
        return .object(value)
    }

    /// Projects in the tree's order: the Master's first, then by name.
    func projectOrder(_ windows: [JSON]) -> [String] {
        Set(windows.compactMap { $0["project"].string }).sorted { a, b in
            a == Self.masterProject || (b != Self.masterProject && a < b)
        }
    }

    /// Tidy forgets the owner's drags, so the board is its tree again.
    func tidy(_ windows: [JSON]) {
        Self.placed = [:]
    }

    /// A project's windows as a tree, relative to its frame's content: each
    /// window above those it launched there, centered over them, 4 columns and
    /// 3 rows apart. Returns their places and the content's size.
    func arrange(_ members: [JSON]) -> (places: [String: (x: Int, y: Int)], w: Int, h: Int) {
        let keys = Set(members.compactMap { $0["key"].string })
        let byTitle = { (a: JSON, b: JSON) in
            (a["title"] == "Master" ? 0 : 1, a["title"].string ?? "") < (b["title"] == "Master" ? 0 : 1, b["title"].string ?? "")
        }
        func children(_ key: String) -> [JSON] { members.filter { $0["parent"].string == key }.sorted(by: byTitle) }
        func width(_ window: JSON) -> Int {
            let below = children(window["key"].string ?? "")
            return max(Self.window.w, below.map(width).reduce(0, +) + Self.gap.x * max(0, below.count - 1))
        }
        var places: [String: (x: Int, y: Int)] = [:]
        var height = 0
        func place(_ window: JSON, left: Int, top: Int) {
            let span = width(window)
            let tall = window["rows"].int ?? Self.height(window["key"].string ?? "")
            places[window["key"].string ?? ""] = (left + (span - Self.window.w) / 2, top)
            height = max(height, top + tall)
            let below = children(window["key"].string ?? "")
            let row = below.map(width).reduce(0, +) + Self.gap.x * max(0, below.count - 1)
            var x = left + (span - row) / 2
            for child in below {
                place(child, left: x, top: top + tall + Self.gap.y)
                x += width(child) + Self.gap.x
            }
        }
        let roots = members.filter { !keys.contains($0["parent"].string ?? "") }.sorted(by: byTitle)
        var x = 0
        for root in roots {
            place(root, left: x, top: 0)
            x += width(root) + Self.gap.x
        }
        return (places, max(0, x - Self.gap.x), height)
    }

    /// The board as the worker lays it out: the Master's project on top,
    /// centered over the other projects in one row beneath it, 16 columns
    /// apart and 10 rows down; the owner's drags where they were dropped.
    func canvas(exited: Bool = false) -> JSON {
        let live = canvasWindows(exited: exited)
        // A frame holds its notes too.
        let windows = live + Self.notes(live)
        let projects = projectOrder(windows)
        let master = projects.first == Self.masterProject ? Self.masterProject : nil
        let trees = Dictionary(uniqueKeysWithValues: projects.map { project in
            (project, arrange(windows.filter { $0["project"].string == project }))
        })
        let row = projects.filter { $0 != master }
        let rowWidth = row.map { trees[$0]!.w + 4 }.reduce(0, +) + Self.frameGap.x * max(0, row.count - 1)
        let masterWidth = master.map { trees[$0]!.w + 4 } ?? 0
        let middle = max(rowWidth, masterWidth) / 2
        var origins: [String: (x: Int, y: Int)] = [:]
        if let master { origins[master] = (middle - masterWidth / 2, 0) }
        let rowTop = master.map { trees[$0]!.h + 4 + Self.frameGap.y } ?? 0
        var x = middle - rowWidth / 2
        for project in row {
            origins[project] = (x, rowTop)
            x += trees[project]!.w + 4 + Self.frameGap.x
        }
        let shown: [JSON] = windows.map { window in
            guard case .object(var object) = window, let project = window["project"].string,
                let origin = origins[project], let key = window["key"].string
            else { return window }
            let place = Self.placed[key] ?? trees[project].flatMap { tree in
                tree.places[key].map { (origin.x + 2 + $0.x, origin.y + 3 + $0.y) }
            } ?? (origin.x + 2, origin.y + 3)
            object["x"] = .number(Double(place.x))
            object["y"] = .number(Double(place.y))
            object["w"] = .number(Double(Self.window.w))
            object["h"] = .number(Double(window["rows"].int ?? Self.height(key)))
            return .object(object)
        }
        let cleared = clear(shown, projects: projects)
        var colors = Self.projectColors
        let frames: [JSON] = projects.enumerated().map { index, project in
            let color = Self.projectColors[project] ?? Self.colorOrder[index % Self.colorOrder.count]
            colors[project] = color
            return frame(project, cleared.filter { $0["project"].string == project }, color: color, parent: project == master ? nil : master)
        }
        return [
            "as_of_ms": .number((Date().timeIntervalSince1970 * 1000).rounded()),
            "windows": .array(cleared.filter { $0["note"] != true }),
            "notes": .array(cleared.filter { $0["note"] == true }.map { note in
                guard case .object(var fields) = note else { return note }
                fields["note"] = nil
                fields["rows"] = nil
                return .object(fields)
            }),
            "frames": .array(frames),
            // Every kept colour, live or not.
            "colors": .array(colors.sorted { $0.key < $1.key }.map { key, color in
                let parts = key.split(separator: "@", maxSplits: 1, omittingEmptySubsequences: false).map(String.init)
                var kept: [String: JSON] = ["project": .string(parts[0]), "color": .number(Double(color))]
                if parts.count == 2 { kept["person"] = .string(parts[1]) }
                return .object(kept)
            }),
        ]
    }

    /// No two windows of a project closer than 4 columns and 3 rows, and no two
    /// frames closer than 4 columns and 2 rows: one that would moves down
    /// just far enough to clear those placed before it.
    func clear(_ windows: [JSON], projects: [String]) -> [JSON] {
        func rect(_ w: JSON) -> (x: Int, y: Int, w: Int, h: Int) {
            (w["x"].int ?? 0, w["y"].int ?? 0, w["w"].int ?? 0, w["h"].int ?? 0)
        }
        func moved(_ w: JSON, down: Int) -> JSON {
            guard case .object(var object) = w else { return w }
            object["y"] = .number(Double((w["y"].int ?? 0) + down))
            return .object(object)
        }
        var placed: [JSON] = []
        for project in projects {
            var own: [JSON] = []
            for var window in windows.filter({ $0["project"].string == project }) {
                // Clear the windows of its project placed before it.
                while let other = own.first(where: { o in
                    let (a, b) = (rect(window), rect(o))
                    return a.x < b.x + b.w + Self.gap.x && b.x < a.x + a.w + Self.gap.x
                        && a.y < b.y + b.h + Self.gap.y && b.y < a.y + a.h + Self.gap.y
                }) {
                    window = moved(window, down: rect(other).y + rect(other).h + Self.gap.y - rect(window).y)
                }
                own.append(window)
            }
            // Then the frame clears the frames placed before it, moving whole.
            let frameOf = { (members: [JSON]) -> (x: Int, y: Int, w: Int, h: Int) in
                let f = self.frame(project, members, color: 0, parent: nil)
                return (f["x"].int ?? 0, f["y"].int ?? 0, f["w"].int ?? 0, f["h"].int ?? 0)
            }
            let others = Set(placed.compactMap { $0["project"].string })
            while let other = others.map({ p in frameOf(placed.filter { $0["project"].string == p }) }).first(where: { b in
                let a = frameOf(own)
                return a.x < b.x + b.w + 4 && b.x < a.x + a.w + 4 && a.y < b.y + b.h + 2 && b.y < a.y + a.h + 2
            }) {
                let down = other.y + other.h + 2 - frameOf(own).y
                own = own.map { moved($0, down: down) }
            }
            placed += own
        }
        return placed
    }

    // MARK: Screens

    static func run(_ t: String, _ style: [String: JSON] = [:]) -> JSON {
        var value = style
        value["t"] = .string(t)
        return .object(value)
    }

    static func wrap(_ text: String, _ width: Int) -> [String] {
        var lines: [String] = []
        var line = ""
        for word in text.split(separator: " ") {
            if !line.isEmpty && line.count + 1 + word.count > width {
                lines.append(line)
                line = String(word)
            } else {
                line = line.isEmpty ? String(word) : line + " " + word
            }
        }
        lines.append(line)
        return lines
    }

    static let spinner = ["·", "✢", "✳", "✶", "✻", "✽"]
    static let steps = [
        ("Read", "ios/Packages/MuxscopeKit/Sources/MuxscopeKit/Canvas.swift"), ("Edit", "ios/App/Sources/Views/CanvasViews.swift"),
        ("Bash", "swift test --package-path ios/Packages/MuxscopeKit"), ("Grep", "ChatActions in ios/App"),
        ("Read", "docs/app-protocol.md"), ("Edit", "ios/App/Sources/Model/AppModel.swift"),
    ]

    static func reply(_ topic: String) -> String {
        switch topic {
        case "t-master": "Good morning. Two agents need you: Refactor asks which cache backend to use, and Deploy waits for approval to push."
        case "t-running": "It fails about one run in five: the retry helper races the lease timer. Fixing that now."
        case "t-question": "The cache needs a backend before I can wire the reads through it."
        case "t-approval": "The release is tagged and the changelog is updated. Pushing it needs your approval."
        case "t-thinking": "Totals are summed from rounded line prices, so a cart can drift by a cent."
        default: "Ready when you are."
        }
    }

    static func claudeScreen(_ topic: String, _ state: String, cols: Int, tick: Int) -> [[JSON]] {
        let claude: JSON = "#d77757"
        var lines: [[JSON]] = []
        let prompt = prompts[topic] ?? (topic == "t-master" ? "What needs me this morning?" : "Run the suite and fix flakes")
        lines.append([run("> ", ["fg": "8", "b": true]), run(String(prompt.prefix(cols - 4)), ["fg": "8"])])
        lines.append([])
        for (i, text) in wrap(reply(topic), cols - 4).prefix(4).enumerated() { lines.append([run(i > 0 ? "  " : "⏺ "), run(text)]) }
        lines.append([])
        lines.append([run("⏺ ", ["fg": "2"]), run("Bash", ["b": true]), run("(swift test)")])
        lines.append([run("  ⎿  ", ["d": true]), run("122 passed", ["fg": "2"]), run(", 0 failed", ["d": true])])
        lines.append([])
        lines.append([run("⏺ ", ["fg": "2"]), run("Update", ["b": true]), run("(Sources/Scheduler/Retry.swift)")])
        lines.append([run("  ⎿  Updated Sources/Scheduler/Retry.swift with 2 additions and 1 removal", ["d": true])])
        let pad = { (text: String) in text.padding(toLength: max(text.count, cols - 12), withPad: " ", startingAt: 0) }
        lines.append([run("      41 ", ["d": true]), run(pad("-  lease.arm(after: attempt.start)"), ["bg": "#5a1f27"])])
        lines.append([run("      41 ", ["d": true]), run(pad("+  await attempt.settled()"), ["bg": "#1d4a2c"])])
        lines.append([run("      42 ", ["d": true]), run(pad("+  lease.arm(after: attempt.end)"), ["bg": "#1d4a2c"])])
        if state == "running" {
            let done = tick / 4
            for i in max(0, done - 3)..<done {
                let (name, arg) = steps[i % steps.count]
                lines.append([])
                lines.append([run("⏺ ", ["fg": "2"]), run(name, ["b": true]), run("(\(arg))")])
            }
        }
        lines.append([])
        if state == "running" || state == "starting" {
            lines.append([
                run("\(spinner[tick % spinner.count]) ", ["fg": claude]),
                run(state == "starting" ? "Starting… " : "Pondering… ", ["fg": claude, "b": true]),
                run("(\(tick)s · ↑ \(String(format: "%.1f", 1.2 + Double(tick) / 10))k tokens · esc to interrupt)", ["d": true]),
            ])
            lines.append([])
        }
        let inner = cols - 2
        lines.append([run("╭" + String(repeating: "─", count: inner) + "╮", ["fg": "8"])])
        lines.append([run("│ ", ["fg": "8"]), run(">", ["b": true]), run(String(repeating: " ", count: inner - 2)), run("│", ["fg": "8"])])
        lines.append([run("╰" + String(repeating: "─", count: inner) + "╯", ["fg": "8"])])
        lines.append([run("  ⏵⏵ accept edits on", ["fg": "13"]), run(" (shift+tab to cycle)", ["d": true])])
        return lines
    }

    static func codexScreen(_ topic: String, _ state: String, cols: Int, tick: Int) -> [[JSON]] {
        var lines: [[JSON]] = []
        let prompt = prompts[topic] ?? "Some cart totals are a cent off. Find out why."
        lines.append([run("› ", ["fg": "6", "b": true]), run(String(prompt.prefix(cols - 4)), ["b": true])])
        lines.append([])
        for (i, text) in wrap(reply(topic), cols - 4).prefix(3).enumerated() { lines.append([run(i > 0 ? "  " : "• ", ["d": true]), run(text)]) }
        lines.append([])
        lines.append([run("• ", ["fg": "2"]), run("Ran", ["b": true]), run(" rg -n 'round' src/cart")])
        lines.append([run("  └ ", ["d": true]), run("3 files changed, "), run("41 insertions(+)", ["fg": "2"]), run(", "), run("12 deletions(-)", ["fg": "1"])])
        lines.append([])
        if state == "running" {
            lines.append([run(["◦", "•"][tick % 2] + " "), run("Working", ["b": true]), run(" (\(tick)s • esc to interrupt)", ["d": true])])
            lines.append([])
        }
        lines.append([run("› ", ["b": true]), run("Ask Codex to do anything", ["d": true])])
        lines.append([])
        lines.append([run("  gpt-5.5-codex high · 68% context left · ~/projects/shop", ["d": true])])
        return lines
    }

    static func ompScreen(_ topic: String, _ title: String, _ state: String, cols: Int, tick: Int) -> [[JSON]] {
        var lines: [[JSON]] = []
        lines.append([run(" omp ", ["fg": "5", "v": true, "b": true]), run(" \(title) · Sonnet 5", ["fg": "5"])])
        lines.append([])
        lines.append([run("you ", ["fg": "4", "b": true]), run(String((prompts[topic] ?? "Wire the cache into the reads").prefix(cols - 6)))])
        lines.append([])
        for text in wrap(reply(topic), cols - 2).prefix(4) { lines.append([run(text)]) }
        lines.append([])
        switch state {
        case "approval":
            lines.append([run(" ⚠ Approval required ", ["fg": "3", "b": true])])
            lines.append([run("   bash: ", ["d": true]), run("git push origin main", ["fg": "#e8a87c"])])
            lines.append([])
            lines.append([run("   "), run(" Allow once ", ["v": true]), run("  Always  ", ["d": true]), run("  Deny  ", ["fg": "1"])])
        case "question":
            lines.append([run("  Question 1 of 1", ["fg": "6", "b": true])])
            lines.append([run("  Which storage backend should the cache use?", ["b": true])])
            lines.append([run("  › 1. SQLite ", ["fg": "6", "b": true]), run("(recommended)", ["fg": "6", "i": true])])
            lines.append([run("    2. In-memory")])
            lines.append([run("  Press enter to confirm or esc to cancel", ["d": true])])
        case "starting":
            lines.append([run("\(spinner[tick % spinner.count]) Restoring the conversation…", ["fg": "5", "i": true])])
        default: break
        }
        lines.append([])
        lines.append([run(String(repeating: "─", count: cols), ["d": true])])
        lines.append([run("❯ ", ["fg": "5", "b": true])])
        let status = " \(state) "
        lines.append([
            run(status, ["v": true, "fg": state == "approval" ? "3" : "8"]),
            run(" ctx 18% · $1.23 ".leftPadded(to: cols - status.count), ["d": true]),
        ])
        return lines
    }

    /// The screen a chat's terminal shows now: running agents tick each second and add a step every few.
    func screen(_ topic: JSON) -> (cols: Int, rows: Int, lines: [[JSON]]) {
        let id = topic["id"].string ?? ""
        let state = topic["state"].string ?? "unknown"
        let master = topic["master"] == true
        let cols = master ? 100 : id == "t-running" ? 132 : 80
        let rows = id == "t-running" ? 40 : master ? 30 : 24
        let tick = Int(Date().timeIntervalSince(Self.screensSince))
        var lines: [[JSON]]
        switch Self.providers[id] {
        case "codex": lines = Self.codexScreen(id, state, cols: cols, tick: tick)
        case "omp": lines = Self.ompScreen(id, topic["title"].string ?? "", state, cols: cols, tick: tick)
        default: lines = Self.claudeScreen(id, state, cols: cols, tick: tick)
        }
        lines = Array(lines.suffix(rows))
        while lines.count < rows { lines.insert([], at: 0) }
        return (cols, rows, lines)
    }

    /// `screens`: each chat's screen, without lines while its hash is unchanged.
    func screens(_ list: [JSON]) -> JSON {
        let topics = snapshot()["topics"].array ?? []
        return ["screens": .array(list.map { entry -> JSON in
            let id = entry["topic"]
            guard let topic = topics.first(where: { $0["id"] == id }), topic["state"] != "exited" else {
                return ["topic": id, "unavailable": "not_live"]
            }
            if Self.outsideTmux.contains(id.string ?? "") { return ["topic": id, "unavailable": "no_terminal"] }
            let screen = screen(topic)
            let lines = JSON.array(screen.lines.map { .array($0) })
            let hash = String(SHA256Hex.of(Data(lines.serialized().utf8)).prefix(16))
            if entry["hash"].string == hash { return ["topic": id, "hash": .string(hash)] }
            return [
                "topic": id, "hash": .string(hash), "cols": .number(Double(screen.cols)), "rows": .number(Double(screen.rows)),
                "lines": lines,
            ]
        })]
    }

    // MARK: The overview

    func overview() -> JSON {
        let now = (Date().timeIntervalSince1970 * 1000).rounded()
        let topics = (snapshot()["topics"].array ?? []).filter { $0["state"] != "exited" }
        func agent(_ topic: JSON) -> JSON {
            let id = topic["id"].string ?? ""
            var value: [String: JSON] = [
                "id": .string("h-\(id)"), "title": topic["master"] == true ? "Master" : topic["title"],
                "provider": .string(Self.providers[id] ?? "claude"),
                "project": .string(Self.projects[topic["group"].string ?? ""] ?? ""), "state": topic["state"],
                "detail": .string(topic["state"] == "question" ? "Which storage backend should the cache use?" : ""),
                "updated_ms": .number(now - 60_000), "topic": .string(id), "conversation_key": .string("conv-\(id)"), "kept": false, "ephemeral": false,
            ]
            let peek = Self.peek(id, now: now)
            if !peek.isEmpty { value["peek"] = .array(peek) }
            value["machine"] = Self.machines[id]
            return Self.withKeep(.object(value))
        }
        let attention = topics.filter { ["question", "approval"].contains($0["state"].string ?? "") }.map(agent)
        let running = topics.filter { ["running", "starting"].contains($0["state"].string ?? "") }.map(agent)
        let ready = topics.filter { $0["state"] == "idle" }.map(agent)
        let ended: [JSON] = [
            ["id": "h-3", "title": "Personal coach", "provider": "claude", "project": "peak-coach", "state": "exited",
             "detail": "", "updated_ms": .number(now - 3 * 3_600_000), "conversation_key": "conv-coach", "kept": false, "ephemeral": false],
            ["id": "h-6", "title": "Docs pass", "provider": "claude", "project": "muxscope", "state": "exited", "detail": "",
             "updated_ms": .number(now - 5 * 3_600_000), "topic": "t-docs", "conversation_key": "conv-docs", "kept": false, "ephemeral": false],
            ["id": "h-8", "title": "Pantry check", "provider": "claude", "project": "groceries", "state": "exited", "detail": "",
             "updated_ms": .number(now - 10 * 3_600_000), "topic": "t-pantry", "conversation_key": "conv-t-pantry", "kept": false, "ephemeral": false,
             "machine": Self.machines["t-pantry"]!],
        ].filter { !MockSocket.deleted.contains($0["id"].string ?? "") }.map(Self.withKeep)
        var projects: [JSON] = []
        for name in Set(topics.compactMap { Self.projects[$0["group"].string ?? ""] }).sorted() {
            let members = topics.filter { Self.projects[$0["group"].string ?? ""] == name }.map { $0["state"].string ?? "" }
            projects.append([
                "name": .string(name),
                "attention": .number(Double(members.filter { $0 == "question" || $0 == "approval" }.count)),
                "running": .number(Double(members.filter { $0 == "running" || $0 == "starting" }.count)),
                "ready": .number(Double(members.filter { $0 == "idle" }.count)),
            ])
        }
        return [
            "as_of_ms": .number(now), "attention": .array(attention), "running": .array(running), "ready": .array(ready),
            "ended": .array(ended), "projects": .array(projects),
            "project_files": .array(Self.projectFiles.filter { $0["state"] != "trusted" || !($0["pending"].array ?? []).isEmpty }.map {
                ["folder": $0["folder"], "project": $0["project"], "hash": $0["hash"], "state": $0["state"], "trusted": $0["trusted"],
                 "error": $0["error"], "pending": $0["pending"]]
            }),
            "schedules": [
                "available": true, "worker_running": true, "paused": 0,
                "next": [["id": "daily-health", "provider": "claude", "project": "dot", "prompt": "Daily cluster health check",
                          "reminder": false, "next_ms": .number(now + 3 * 3_600_000)],
                         ["id": "file-5a1c0ffee123-nightly-review", "provider": "claude", "project": "shop",
                          "prompt": "Review yesterday's merges.", "reminder": false, "file": true,
                          "next_ms": .number(now + 9 * 3_600_000)]],
                "problems": [["id": "weekly-report", "provider": "omp", "project": "muxscope",
                              "prompt": "Summarize last week's commits", "reminder": false, "problem": "recovery",
                              "at_ms": .number(now - 90_000_000)]],
            ],
            "tasks": [
                "available": true, "timezone": "Europe/Athens", "pending": 1,
                "items": [
                    ["id": "task-passport", "title": "Renew passport", "due_ms": .number(now - 2 * 86_400_000), "all_day": false,
                     "deadline": true, "overdue": true],
                    ["id": "task-standup", "title": "Write standup notes", "project": "muxscope", "due_ms": .number(now + 3_600_000),
                     "all_day": false, "deadline": false, "overdue": false],
                ],
            ],
        ]
    }
}

extension String {
    /// Spaces before it up to `width`.
    fileprivate func leftPadded(to width: Int) -> String {
        count >= width ? self : String(repeating: " ", count: width - count) + self
    }
}

#endif
