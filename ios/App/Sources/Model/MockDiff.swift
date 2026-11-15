import Foundation
import MuxscopeKit

#if DEBUG

// MARK: The diff plugin, as the mock serves it

/// The `diff` plugin's Changes nav entry and its pages, built on request as
/// `plugins/diff` builds them (docs/dev/plugin-ui-diffs.md): the Changes list,
/// and a change's three views joined by a segmented control: Branch vs main
/// (`change-ID`), Commits (`commits-ID`, each `commit-ID-SHA12`), and
/// Uncommitted (`work-ID`). Its lockfile comes collapsed, its hunks on the
/// `load` action by patch; the owner's page marks echo back as their message
/// and come back on the page as threads.
extension MockSocket {
    /// Each diff page as it was last sent, by page id.
    nonisolated(unsafe) static var diffSent: [String: (rev: Double, nodes: [String: JSON])] = [:]
    /// Files whose hunks a device asked for, by `page|node`.
    nonisolated(unsafe) static var diffLoaded: Set<String> = []
    /// Threads the owner's marks made, by page.
    nonisolated(unsafe) static var diffThreads: [String: [JSON]] = [:]
    /// The page-mark sends taken, in order, for tests to read.
    nonisolated(unsafe) static var pageMarkSends: [JSON] = []

    static let diffChange = "c7f3a"
    static let diffTopic = "t-lead"
    /// The change's revisions, newest first: number, minutes ago, commits, +, −.
    static let diffRevisions: [(n: Int, minutes: Double, commits: Int, add: Int, del: Int)] = [
        (3, 12, 3, 32, 12), (2, 95, 2, 24, 9), (1, 60 * 5, 1, 11, 2),
    ]
    static let diffCommits: [(sha: String, subject: String, minutes: Double)] = [
        ("3b9c2f71a0d4e5b6", "Link: exponential backoff with jitter", 50),
        ("8e1d4c0b7a6f5e3d", "Session: wait out the backoff before reopening", 30),
        ("c0ffee12d3a4b5c6", "Tests: reconnect after three drops", 12),
    ]

    var diffContributions: [JSON] {
        [
            ["plugin": "diff", "id": "changes", "slot": "nav", "label": "Changes", "icon": ["symbol": "git"], "modes": ["advanced"], "order": 20, "badge": 1,
             "on": ["page": "changes"]],
            ["plugin": "diff", "id": "changes", "slot": "chat_menu", "label": "Changes", "icon": ["symbol": "git"], "on": ["action": "changes"]],
        ]
    }

    /// `ui_open`, `ui_close`, and `ui_action` for the diff plugin; true when it was one.
    func handleDiffUi(_ frame: JSON) -> Bool {
        guard frame["plugin"] == "diff" else { return false }
        let page = frame["page"].string ?? ""
        switch frame["type"].string {
        case "ui_open":
            guard let built = Self.diffPage(page) else {
                push(["type": "ui_page", "request": frame["request"], "plugin": "diff", "page": .string(page), "gone": true])
                return true
            }
            let rev = (Self.diffSent[page]?.rev ?? 0) + 1
            Self.diffSent[page] = (rev, built.nodes)
            push([
                "type": "ui_page", "request": frame["request"], "plugin": "diff", "page": .string(page), "rev": .number(rev),
                "title": .string(built.title), "root": "top", "nodes": .object(built.nodes),
            ])
        case "ui_close":
            Self.diffSent[page] = nil
        case "ui_action":
            let node = frame["node"].string ?? ""
            if node == "changes", frame["page"].isNull {
                push(["type": "ui_action_result", "request": frame["request"], "ok": true, "on": ["page": "changes"]])
                return true
            }
            let published = Self.diffPage(page)?.nodes[node]
            let on = frame["item"].int.map { published?["actions"][$0]["on"] ?? .null } ?? published?["on"] ?? .null
            guard on["action"] == "load" else {
                push(["type": "ui_action_result", "request": frame["request"], "ok": false, "message": "No such action"])
                return true
            }
            push(["type": "ui_action_result", "request": frame["request"], "ok": true])
            // The plugin reads the file's hunks a moment later; only what is new travels.
            Task { @MainActor [weak self] in
                try? await Task.sleep(nanoseconds: 1_200_000_000)
                Self.diffLoaded.insert("\(page)|\(node)")
                self?.refreshDiff()
            }
        default:
            return false
        }
        return true
    }

    /// Each open diff page's patch, as messaging sends it.
    func refreshDiff() {
        for (page, sent) in Self.diffSent {
            guard let built = Self.diffPage(page) else { continue }
            var set: [String: JSON] = [:]
            for (key, node) in built.nodes where sent.nodes[key] != node { set[key] = node }
            for key in sent.nodes.keys where built.nodes[key] == nil { set[key] = .null }
            guard !set.isEmpty else { continue }
            let rev = sent.rev + 1
            Self.diffSent[page] = (rev, built.nodes)
            push(["type": "ui_patch", "plugin": "diff", "page": .string(page), "rev": .number(rev), "set": .object(set)])
        }
    }

    /// A `send` with `page_marks`: echoed as the owner's message with each mark
    /// in the plugin's words, and drawn back on its page as a thread.
    func takePageMarks(_ frame: JSON) {
        let client = frame["client_id"]
        let marks = frame["page_marks"].array ?? []
        guard (1...20).contains(marks.count), frame["attachments"].isNull, frame["marks"].isNull else {
            push(["type": "send_failed", "client_id": client, "message": "Send 1 to 20 marks"])
            return
        }
        var shown: [JSON] = []
        for (index, mark) in marks.enumerated() {
            let page = mark["page"].string ?? ""
            guard mark["number"].int == index + 1, let node = Self.diffPage(page)?.nodes[mark["node"].string ?? ""],
                let item = node["mark"]["item"].string
            else {
                push(["type": "send_failed", "client_id": client, "message": "The page changed; mark it again"])
                return
            }
            let labels = (node["mark"]["labels"].array ?? []).compactMap(\.string)
            var entry: [String: JSON] = [
                "number": mark["number"], "plugin": "diff", "page": .string(page), "item": .string(item), "note": mark["note"],
            ]
            if let line = mark["line"].int {
                let end = mark["end_line"].int ?? line
                let label = { (i: Int) in i < labels.count ? labels[i] : "line \(i + 1)" }
                entry["where"] = .string(end == line ? label(line) : "\(label(line)) to \(label(end))")
            }
            shown.append(.object(entry))
        }
        Self.pageMarkSends.append(frame)
        let id = next()
        push(["type": "sent", "client_id": client, "id": .string(id)])
        let message: [String: JSON] = [
            "id": .string(id), "topic": frame["topic"], "from": "owner", "ts": now(), "client_id": client, "kind": "text",
            "format": "plain", "text": frame["text"].isNull ? "" : frame["text"], "page_marks": .array(shown),
        ]
        event(["type": "message", "message": .object(message)])
        event(["type": "delivered", "id": .string(id)])
        event(["type": "outcome", "topic": frame["topic"], "id": .string(id), "outcome": "accepted"])
        // The plugin reads each mark back: an open thread where it was made.
        let base = 3 + Self.diffThreads.values.map(\.count).reduce(0, +)
        for (index, mark) in marks.enumerated() {
            let page = mark["page"].string ?? ""
            var anchor: [String: JSON] = ["node": mark["node"]]
            if let line = mark["end_line"].int ?? mark["line"].int { anchor["line"] = .number(Double(line)) }
            Self.diffThreads[page, default: []].append([
                "anchor": .object(anchor), "number": .number(Double(base + index)), "state": "open",
                "items": [["who": "owner", "text": mark["note"], "time": now()]],
            ])
        }
        refreshDiff()
    }

    // MARK: The pages, as plugins/diff builds them

    private static func h(_ header: String?, _ old: Int, _ new: Int, _ text: String) -> JSON {
        let lines: [JSON] = text.split(separator: "\n", omittingEmptySubsequences: false).map { line in
            let op = line.first.map { $0 == "+" || $0 == "-" ? String($0) : " " } ?? " "
            return [.string(op), .string(String(line.dropFirst()))]
        }
        var node: [String: JSON] = ["kind": "diff_hunk", "old_start": .number(Double(old)), "new_start": .number(Double(new)), "lines": .array(lines)]
        if let header { node["header"] = .string(header) }
        return .object(node)
    }

    /// A headerless part of the hunk before, as a plugin splits a long one: no starts, numbered on from it.
    private static func rest(_ text: String) -> JSON {
        guard case .object(var node) = h(nil, 0, 0, text) else { return .null }
        node["old_start"] = nil
        node["new_start"] = nil
        return .object(node)
    }

    static let linkHunk = h(
        "@@ -40,12 +40,21 @@ impl Link {", 40, 40,
        """
         impl Link {
             /// Connects, and on a drop connects again after a pause.
        -    pub async fn run(&mut self) -> Result<()> {
        -        let wait = Duration::from_millis(250);
        +    pub async fn run(&mut self, retry: &Retry) -> Result<()> {
        +        let mut backoff = retry.backoff();
                 loop {
                     match self.connect().await {
        -                Ok(conn) => self.serve(conn).await?,
        -                Err(err) => warn!("link: {err}"),
        +                Ok(conn) => {
        +                    backoff.reset();
        +                    self.serve(conn).await?;
        +                }
        +                Err(err) => warn!("link: {err}; retrying in {:?}", backoff.peek()),
                     }
        -            sleep(wait).await;
        +            sleep(backoff.next()).await;
                 }
             }
        """)
    static let linkRest = rest(
        """

        +    /// The longest pause between attempts, from `[app] retry_max_ms`.
        +    pub fn retry_cap(config: &Config) -> Duration {
        +        Duration::from_millis(config.app.retry_max_ms.unwrap_or(30_000))
        +    }
        +
             fn connect(&self) -> impl Future<Output = Result<Conn>> + '_ {
        """)
    static let linkTests = h(
        "@@ -118,7 +134,9 @@ mod tests {", 118, 134,
        """
             #[tokio::test]
             async fn reconnects_after_a_drop() {
                 let (link, server) = fixture().await;
        -        server.drop_next(1);
        +        server.drop_next(3);
        +        let retry = Retry::fast();
        +        tokio::spawn(async move { link.run(&retry).await });
                 assert!(server.connected_within(Duration::from_secs(2)).await);
             }
         }
        """)
    static let sessionHunk = h(
        "@@ -88,12 +88,16 @@ export class Session {", 88, 88,
        """
           private reconnect() {
             if (this.closed) return;
        -    setTimeout(() => this.open(), 1000);
        +    const wait = this.backoff.next();
        +    this.emit({ kind: "waiting", until: Date.now() + wait });
        +    this.timer = setTimeout(() => this.open(), wait);
           }

           private opened() {
        -    this.attempts = 0;
        +    this.backoff.reset();
        +    clearTimeout(this.timer);
             this.emit({ kind: "online" });
           }
        """)
    static let backoffHunk = h(
        "@@ -1,15 +1,16 @@", 1, 1,
        """
        -// Retries with a fixed pause.
        -export class Retry {
        +// Exponential backoff with full jitter, capped.
        +export class Backoff {
           private attempt = 0;
        -  constructor(private readonly pause = 1000) {}
        +  constructor(private readonly base = 250, private readonly cap = 30_000) {}

           next(): number {
        -    return this.pause;
        +    const ceiling = Math.min(this.cap, this.base * 2 ** this.attempt++);
        +    return Math.round(Math.random() * ceiling);
           }
        """)
    static let lockHunk = h(
        "@@ -88,6 +88,15 @@ dependencies = [", 88, 88,
        """
          "tokio",
         ]

        +[[package]]
        +name = "fastrand"
        +version = "2.3.0"
        +source = "registry+https://github.com/rust-lang/crates.io-index"
        +checksum = "37909eebbb50d72f9059c3b6d82c0463f2ff062c9e95845c43a6c9c0355411be"
        +
         [[package]]
         name = "link"
        """)
    static let docsHunk = h(
        "@@ -0,0 +1,6 @@", 0, 1,
        """
        +# Reconnecting
        +
        +The link waits between attempts: 250 ms at first, doubling up to
        +`[app] retry_max_ms` (30 s), with full jitter so many clients don't
        +reconnect at once. A connection that lasts resets the wait.
        +
        """)
    static let sessionWorkHunk = h(
        "@@ -96,6 +96,7 @@ export class Session {", 96, 96,
        """
           private opened() {
             this.backoff.reset();
             clearTimeout(this.timer);
        +    this.waitingSince = undefined;
             this.emit({ kind: "online" });
           }
        """)

    /// A mark's labels: `new N`, or `old N` for a removed line.
    private static func labels(_ hunk: JSON, from: (old: Int, new: Int)) -> [JSON] {
        var old = hunk["old_start"].int ?? from.old
        var new = hunk["new_start"].int ?? from.new
        return (hunk["lines"].array ?? []).map { line in
            switch line[0].string {
            case "-":
                defer { old += 1 }
                return .string("old \(old)")
            case "+":
                defer { new += 1 }
                return .string("new \(new)")
            default:
                defer { old += 1; new += 1 }
                return .string("new \(new)")
            }
        }
    }

    private struct File {
        var path: String
        var oldPath: String? = nil
        var status = "modified"
        var tree: String? = nil
        var reason: String? = nil
        var lazy = false
        var hunks: [JSON]
    }

    private struct Thread {
        var file: Int
        var hunk: Int? = nil
        var line: Int? = nil
        var number: Int
        var state: String
        var kicker: String
        var items: [(who: String, text: String, minutes: Double)]
    }

    private static let branchFiles: [File] = [
        File(path: "crates/link/src/link.rs", hunks: [linkHunk, linkRest, linkTests]),
        File(path: "web/src/session.ts", hunks: [sessionHunk]),
        File(path: "web/src/backoff.ts", oldPath: "web/src/retry.ts", status: "renamed", hunks: [backoffHunk]),
        File(path: "Cargo.lock", reason: "lockfile", lazy: true, hunks: [lockHunk]),
    ]

    private static let branchThreads: [Thread] = [
        Thread(
            file: 0, hunk: 0, line: 5, number: 1, state: "open", kicker: "Mark 1",
            items: [("owner", "Read the cap from the config rather than hard-coding it.", 40), ("agent", "Done: retry_cap reads [app] retry_max_ms.", 32)]),
        Thread(
            file: 1, number: 2, state: "outdated", kicker: "Mark 2 · from r1, changed since",
            items: [("owner", "Reset the attempts when the link comes back.", 90)]),
    ]

    private static let workFiles: [File] = [
        File(path: "docs/link.md", status: "added", tree: "untracked", hunks: [docsHunk]),
        File(path: "web/src/session.ts", tree: "unstaged", hunks: [sessionWorkHunk]),
    ]

    private static func ago(_ minutes: Double) -> JSON { .number((Date().timeIntervalSince1970 * 1000 - minutes * 60_000).rounded()) }

    private static func counts(_ file: File) -> (Int, Int) {
        var add = 0, del = 0
        for hunk in file.hunks {
            for line in hunk["lines"].array ?? [] {
                if line[0] == "+" { add += 1 } else if line[0] == "-" { del += 1 }
            }
        }
        return (add, del)
    }

    /// Files as a view draws them: a tree, and each file with its hunks and threads, under `files`.
    private static func files(_ nodes: inout [String: JSON], page: String, _ files: [File], _ threads: [Thread], item: (String) -> String) -> [String] {
        var keys: [String] = []
        var entries: [JSON] = []
        for (i, file) in files.enumerated() {
            let (add, del) = counts(file)
            entries.append(["path": .string(file.path), "status": .string(file.tree ?? file.status), "add": .number(Double(add)), "del": .number(Double(del)), "node": .string("f:\(i)")])
            let lazy = file.lazy && !diffLoaded.contains("\(page)|f:\(i)")
            var children: [JSON] = []
            if !lazy {
                var next = (old: 1, new: 1)
                for (k, hunk) in file.hunks.enumerated() {
                    let key = "h:\(i):\(k)"
                    guard case .object(var node) = hunk else { continue }
                    node["mark"] = ["item": .string(item(file.path)), "labels": .array(labels(hunk, from: next))]
                    let read = DiffHunk.lines(hunk, from: HunkStart(old: next.old, new: next.new)).next
                    next = (read.old, read.new)
                    nodes[key] = .object(node)
                    children.append(.string(key))
                }
            }
            for (k, thread) in threads.enumerated() where thread.file == i {
                // A thread on a line of a file not loaded yet sits under its header.
                var anchor: [String: JSON] = ["node": .string("f:\(i)")]
                if let hunk = thread.hunk, !lazy, let line = thread.line {
                    anchor = ["node": .string("h:\(i):\(hunk)"), "line": .number(Double(line))]
                }
                nodes["t:\(k)"] = [
                    "kind": "thread", "anchor": .object(anchor), "number": .number(Double(thread.number)), "state": .string(thread.state),
                    "kicker": .string(thread.kicker),
                    "items": .array(thread.items.map { ["who": .string($0.who), "text": .string($0.text), "time": ago($0.minutes)] }),
                ]
                children.append(.string("t:\(k)"))
            }
            // The owner's marks, come back as threads where they were made.
            for (k, thread) in (diffThreads[page] ?? []).enumerated() {
                let anchor = thread["anchor"]["node"].string ?? ""
                guard anchor == "f:\(i)" || anchor.hasPrefix("h:\(i):") else { continue }
                guard case .object(var node) = thread else { continue }
                node["kind"] = "thread"
                if nodes[anchor] == nil { node["anchor"] = ["node": .string("f:\(i)")] }
                nodes["t:m\(k)"] = .object(node)
                children.append(.string("t:m\(k)"))
            }
            var node: [String: JSON] = [
                "kind": "diff_file", "path": .string(file.path), "status": .string(file.status), "add": .number(Double(add)),
                "del": .number(Double(del)), "mark": ["item": .string(item(file.path))], "children": .array(children),
            ]
            if let old = file.oldPath { node["old_path"] = .string(old) }
            if let reason = file.reason {
                node["collapsed"] = true
                node["reason"] = .string(reason)
            }
            if lazy {
                node["lazy"] = true
                node["actions"] = [["label": "Load diff", "on": ["action": "load", "args": ["file": .string(file.path)]]]]
            }
            nodes["f:\(i)"] = .object(node)
            keys.append("f:\(i)")
        }
        nodes["tree"] = ["kind": "file_tree", "label": "Files", "show": "wide", "entries": .array(entries)]
        nodes["files:0"] = ["kind": "stack", "axis": "column", "children": .array(keys.map(JSON.string))]
        nodes["files"] = ["kind": "stack", "axis": "column", "children": ["files:0"]]
        return ["tree", "files"]
    }

    private static func views(_ selected: Int) -> JSON {
        let options: [(String, String, Int?)] = [
            ("Branch vs main", "change-\(diffChange)", nil), ("Commits", "commits-\(diffChange)", diffCommits.count),
            ("Uncommitted", "work-\(diffChange)", workFiles.count),
        ]
        return [
            "kind": "segmented", "label": "Views",
            "options": .array(options.enumerated().map { index, option in
                var value: [String: JSON] = ["label": .string(option.0)]
                if index == 0 { value["short"] = "Branch" }
                if let count = option.2 { value["count"] = .number(Double(count)) }
                if index == selected { value["selected"] = true } else { value["on"] = ["page": .string(option.1)] }
                return .object(value)
            }),
        ]
    }

    /// The revision a page names (`-rN`), else the latest.
    private static func revision(_ page: String) -> Int {
        page.range(of: "-r", options: .backwards).flatMap { Int(page[$0.upperBound...]) } ?? diffRevisions[0].n
    }

    /// The revision picker, as the plugin sends it: each opens the same view of its revision.
    private static func picker(_ shown: Int, view: String) -> JSON {
        let latest = diffRevisions[0].n
        return [
            "kind": "picker", "label": "Revision",
            "options": .array(diffRevisions.map { revision in
                var option: [String: JSON] = [
                    "label": .string("Revision \(revision.n)" + (revision.n == latest ? " · latest" : "")),
                    "spans": [["text": .string("\(revision.commits) commit\(revision.commits == 1 ? "" : "s")"), "faint": true],
                              ["text": .string("+\(revision.add) −\(revision.del)"), "mono": true], ["time": ago(revision.minutes), "style": "age"]],
                ]
                if revision.n == shown {
                    option["selected"] = true
                } else {
                    let suffix = revision.n == latest ? "" : "-r\(revision.n)"
                    option["on"] = ["page": .string("\(view)-\(diffChange)\(suffix)")]
                }
                return .object(option)
            }),
        ]
    }

    private static func root(_ children: [String]) -> JSON {
        ["kind": "stack", "axis": "column", "chat": .string(diffTopic), "children": .array(children.map(JSON.string))]
    }

    /// A page of the plugin by id; nil for one it does not have.
    static func diffPage(_ page: String) -> (title: String, nodes: [String: JSON])? {
        let title = "Backoff for the link"
        var nodes: [String: JSON] = [:]
        switch page {
        case "changes":
            let (add, del) = branchFiles.map(counts).reduce((0, 0)) { ($0.0 + $1.0, $0.1 + $1.1) }
            nodes["head"] = ["kind": "header", "title": "Changes", "subtitle": "2 changes · 1 with open comments", "search": true,
                             "search_label": "Search changes"]
            nodes["row:\(diffChange)"] = [
                "kind": "row", "title": .string(title), "project": ["name": "muxscope"],
                "spans": [["text": "link-backoff", "faint": true], ["text": "Open", "tone": "accent"], ["text": .string("+\(add) −\(del)"), "mono": true],
                          ["text": "1 comment", "tone": "ask"], ["time": ago(12), "style": "age"]],
                "search": [.string(title), "link-backoff"], "on": ["page": .string("change-\(diffChange)")],
            ]
            nodes["row:b21e0"] = [
                "kind": "row", "title": "Checkout totals round per line", "project": ["name": "shop"],
                "spans": [["text": "totals-per-line", "faint": true], ["text": "Merged", "tone": "ok"], ["text": "+18 −6", "mono": true],
                          ["time": ago(60 * 26), "style": "age"]],
                "search": ["Checkout totals"], "on": ["page": "change-b21e0"],
            ]
            nodes["list"] = ["kind": "list", "children": .array([.string("row:\(diffChange)"), "row:b21e0"]), "empty": "No changes yet"]
            nodes["top"] = ["kind": "stack", "axis": "column", "children": ["head", "list"]]
            return ("Changes", nodes)
        case let page where page == "change-\(diffChange)" || page.hasPrefix("change-\(diffChange)-r"):
            let n = revision(page)
            nodes["head"] = ["kind": "header", "title": .string(title),
                             "subtitle": "link-backoff → main · Open · main is 2 ahead", "trailing": ["pr"]]
            nodes["revisions"] = picker(n, view: "change")
            var top = ["head", "views", "revisions"]
            if n != diffRevisions[0].n {
                nodes["newer"] = ["kind": "notice", "kicker": .string("r\(diffRevisions[0].n) is newer"), "tone": "accent",
                                  "text": "This is an earlier revision of the change", "on": ["page": .string("change-\(diffChange)")]]
                top.append("newer")
            }
            nodes["pr"] = ["kind": "button", "label": "PR #41", "icon": ["symbol": "git"], "style": "secondary",
                           "on": ["url": "https://git.example.dev/muxscope/pulls/41"]]
            nodes["views"] = views(0)
            let item = { (path: String) in "change \(diffChange) · \(path)" }
            let keys = files(&nodes, page: page, branchFiles, branchThreads, item: item)
            nodes["top"] = root(top + keys)
            return (title, nodes)
        case let page where page == "commits-\(diffChange)" || page.hasPrefix("commits-\(diffChange)-r"):
            nodes["head"] = ["kind": "header", "title": .string(title), "search": true, "search_label": "Search commits",
                             "subtitle": "link-backoff → main · Open"]
            let shown = revision(page)
            nodes["revisions"] = picker(shown, view: "commits")
            var top = ["head", "views", "revisions"]
            if shown != diffRevisions[0].n {
                nodes["newer"] = ["kind": "notice", "kicker": .string("r\(diffRevisions[0].n) is newer"), "tone": "accent",
                                  "text": "This is an earlier revision of the change", "on": ["page": .string("commits-\(diffChange)")]]
                top.append("newer")
            }
            nodes["views"] = views(1)
            var rows: [JSON] = []
            for commit in diffCommits.reversed() {
                let short = String(commit.sha.prefix(12))
                nodes["commit:\(short)"] = [
                    "kind": "row", "title": .string(commit.subject),
                    "spans": [["text": .string(String(commit.sha.prefix(8))), "mono": true, "faint": true],
                              ["text": "+9 −4", "mono": true], ["time": ago(commit.minutes), "style": "age"]],
                    "search": [.string(commit.subject), .string(commit.sha)], "on": ["page": .string("commit-\(diffChange)-\(short)")],
                ]
                rows.append(.string("commit:\(short)"))
            }
            nodes["commits"] = ["kind": "list", "title": "3 commits, newest first", "children": .array(rows), "empty": "No commits"]
            nodes["top"] = root(top + ["commits"])
            return ("Commits · \(title)", nodes)
        case let page where page.hasPrefix("commit-\(diffChange)-"):
            guard let commit = diffCommits.first(where: { page == "commit-\(diffChange)-\($0.sha.prefix(12))" }) else { return nil }
            let short8 = String(commit.sha.prefix(8))
            nodes["head"] = ["kind": "header", "title": .string(commit.subject), "subtitle": .string("\(short8) · Release lead · +9 −4")]
            nodes["back"] = ["kind": "button", "label": "Back to commits", "style": "ghost", "back": true,
                             "on": ["page": .string("commits-\(diffChange)")]]
            let item = { (path: String) in "change \(diffChange) commit \(short8) · \(path)" }
            let keys = files(&nodes, page: page, [branchFiles[0]], [], item: item)
            nodes["top"] = root(["head", "back"] + keys)
            return (commit.subject, nodes)
        case "work-\(diffChange)":
            nodes["head"] = ["kind": "header", "title": .string(title), "subtitle": "Release lead · uncommitted in ~/projects/muxscope-wt/link-backoff"]
            nodes["views"] = views(2)
            nodes["uncommitted"] = [
                "kind": "notice", "kicker": "Not committed yet", "tone": "ask",
                "text": "Staged, unstaged, and untracked changes in ~/projects/muxscope-wt/link-backoff. They are never part of a revision or merged state; comments on them move to the commit that holds their line.",
            ]
            nodes["read"] = ["kind": "row", "kicker": "Read",
                             "spans": [["time": ago(2), "style": "age"], ["text": "again when you open this view or the agent's turn ends", "faint": true]]]
            let item = { (path: String) in "change \(diffChange) uncommitted · \(path)" }
            let keys = files(&nodes, page: page, workFiles, [], item: item)
            nodes["top"] = root(["head", "views", "uncommitted", "read"] + keys)
            return ("Uncommitted · \(title)", nodes)
        default:
            return nil
        }
    }
}

#endif
