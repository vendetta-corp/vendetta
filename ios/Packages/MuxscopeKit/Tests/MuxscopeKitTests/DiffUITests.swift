import XCTest

@testable import MuxscopeKit

/// The diff elements as the app reads them (docs/dev/plugin-ui-diffs.md):
/// links, the views' control, hunks numbered and side by side, trees folded,
/// and the owner's page marks from draft to the message that shows them.
final class DiffUITests: XCTestCase {
    func testAWebLinkIsHttpsAndShort() {
        XCTAssertEqual(UiOn(["url": "https://git.example/pulls/4"]), .url("https://git.example/pulls/4"))
        XCTAssertNil(UiOn(["url": "http://git.example/pulls/4"]), "only https")
        XCTAssertNil(UiOn(["url": "javascript:alert(1)"]))
        XCTAssertNil(UiOn(["url": .string("https://x.example/" + String(repeating: "a", count: 2000))]), "at most 2,000 characters")
        XCTAssertNil(UiOn(["url": 4]))
        XCTAssertTrue(UiPage.drawable(["kind": "button", "on": ["url": "https://git.example"]]))
        XCTAssertFalse(UiPage.drawable(["kind": "button", "on": ["url": "ftp://git.example"]]), "a link it can't open skips the node")
        for kind in ["segmented", "file_tree", "diff_file", "diff_hunk", "thread"] {
            XCTAssertTrue(UiPage.drawable(.object(["kind": .string(kind)])), kind)
        }
    }

    func testTheViewsControlKeepsTheSelectedAndWhatItCanOpen() {
        let node: JSON = [
            "kind": "segmented", "label": "Views",
            "options": [
                ["label": "Branch vs main", "short": "Branch", "selected": true],
                ["label": "Commits", "count": 3, "on": ["page": "commits-c1"]],
                ["label": "Elsewhere", "on": ["navigate": ["nowhere": [:]]]],
                ["label": "Uncommitted", "count": 2, "on": ["page": "work-c1"]],
            ],
        ]
        let options = UiSegment.options(node)
        XCTAssertEqual(options.map(\.label), ["Branch vs main", "Commits", "Uncommitted"])
        XCTAssertEqual(options.map(\.item), [0, 1, 3], "each keeps its index")
        XCTAssertTrue(options[0].selected)
        XCTAssertNil(options[0].on)
        XCTAssertEqual(options[1].count, 3)
        XCTAssertEqual(options[2].on, .page("work-c1"))
        XCTAssertEqual(options.map { $0.title(narrow: true) }, ["Branch", "Commits 3", "Uncommitted 2"], "the short label where room is short")
        XCTAssertEqual(options[0].title(narrow: false), "Branch vs main")
        let actions = UiNodeAction.of(["actions": [["label": "Load diff", "on": ["action": "load"]], ["label": "Odd"]]])
        XCTAssertEqual(actions, [UiNodeAction(item: 0, label: "Load diff", on: .action("load"))])
    }

    func testAPickerKeepsTheSelectedAndWhatItCanOpen() {
        let node: JSON = [
            "kind": "picker", "label": "Revision",
            "options": [
                ["label": "Revision 3 · latest", "selected": true, "spans": [["text": "3 commits", "faint": true]]],
                ["label": "Revision 2", "on": ["page": "change-c1-r2"]],
                ["label": "Gone", "on": ["navigate": ["nowhere": [:]]]],
                ["label": "", "on": ["page": "change-c1-r0"]],
                ["label": "Revision 1", "on": ["page": "change-c1-r1"]],
            ],
        ]
        let options = UiPickOption.options(node)
        XCTAssertEqual(options.map(\.label), ["Revision 3 · latest", "Revision 2", "Revision 1"])
        XCTAssertEqual(options.map(\.item), [0, 1, 4])
        XCTAssertTrue(options[0].selected)
        XCTAssertEqual(options[0].spans.count, 1)
        XCTAssertEqual(options[2].on, .page("change-c1-r1"))
        XCTAssertTrue(UiPage.kinds.contains("picker"))
    }

    func testHunksNumberEachSideAndAPartWithoutStartsContinues() {
        let hunk: JSON = [
            "kind": "diff_hunk", "header": "@@ -40,4 +40,5 @@", "old_start": 40, "new_start": 40,
            "lines": [[" ", "a"], ["-", "b"], ["+", "c"], ["+", "d"], [" ", "e"], ["?", "skipped"]],
        ]
        let (lines, next) = DiffHunk.lines(hunk)
        XCTAssertEqual(lines.map(\.op), [.context, .removed, .added, .added, .context])
        XCTAssertEqual(lines.map(\.old), [40, 41, nil, nil, 42])
        XCTAssertEqual(lines.map(\.new), [40, nil, 41, 42, 43])
        XCTAssertEqual(next, HunkStart(old: 43, new: 44))
        // A later part of a split hunk with no starts goes on from there; its own starts win.
        let part: JSON = ["kind": "diff_hunk", "lines": [["+", "f"], [" ", "g"]]]
        XCTAssertEqual(DiffHunk.lines(part, from: next).lines.map(\.new), [44, 45])
        XCTAssertEqual(DiffHunk.lines(part, from: next).lines.map(\.old), [nil, 43])
        let started: JSON = ["kind": "diff_hunk", "old_start": 7, "new_start": 9, "lines": [[" ", "h"]]]
        XCTAssertEqual(DiffHunk.lines(started, from: next).lines.first?.new, 9)
    }

    func testSideBySidePairsRemovalsWithTheAdditionsAfterThem() {
        let lines = DiffHunk.lines([
            "old_start": 1, "new_start": 1, "lines": [[" ", "a"], ["-", "b"], ["-", "c"], ["+", "d"], [" ", "e"], ["+", "f"]],
        ]).lines
        let rows = DiffHunk.split(lines)
        XCTAssertEqual(rows.map { $0.left?.text }, ["a", "b", "c", "e", nil])
        XCTAssertEqual(rows.map { $0.right?.text }, ["a", "d", nil, "e", "f"])
    }

    func testATreeFoldsFoldersAndReadsItsParts() throws {
        let page = try XCTUnwrap(
            UiPage.parse([
                "root": "tree",
                "nodes": [
                    "tree": [
                        "kind": "file_tree", "parts": ["tree:1", "missing"],
                        "entries": [
                            ["path": "src/kit/a.rs", "status": "modified", "add": 3, "del": 1, "node": "f:1"],
                            ["path": "src/kit/b.rs", "status": "added", "add": 9, "node": "f:2"],
                        ],
                    ],
                    "tree:1": ["kind": "file_tree", "entries": [["path": "README.md", "status": "untracked"], ["path": ""]]],
                ],
            ]))
        let files = FileTree.files(page, page.nodes["tree"]!)
        XCTAssertEqual(files.map(\.path), ["src/kit/a.rs", "src/kit/b.rs", "README.md"])
        XCTAssertEqual(files[1].del, 0)
        let rows = FileTree.rows(files)
        XCTAssertEqual(rows.map(\.name), ["src/kit", "a.rs", "b.rs", "README.md"], "src holds only kit: one folder")
        XCTAssertEqual(rows.map(\.depth), [0, 1, 1, 0])
        XCTAssertNil(rows[0].file)
        XCTAssertEqual(rows[1].file?.node, "f:1")
    }

    func testAMarkSaysItsLinesInTheNodesLabels() {
        let mark = UiMark(item: "change c1 · src/auth.rs", labels: ["new 42", "old 17", "new 43", "new 44"])
        XCTAssertEqual(mark.place(line: 0, endLine: 3), "new 42 to new 44")
        XCTAssertEqual(mark.place(line: 1, endLine: nil), "old 17")
        XCTAssertEqual(mark.place(line: 2, endLine: 2), "new 43")
        XCTAssertNil(mark.place(line: nil, endLine: nil), "the node itself")
        XCTAssertEqual(mark.place(line: 6, endLine: nil), "line 7", "a line without a label is its place")
        XCTAssertEqual(UiMark(["mark": ["item": "f"]] as JSON)?.labels, [])
        XCTAssertNil(UiMark(["mark": ["labels": ["x"]]] as JSON))
    }

    func testARangeRunsForwardWithinItsSpan() {
        XCTAssertTrue(PageMarks.range(from: 4, to: 6) == (4, 6))
        XCTAssertTrue(PageMarks.range(from: 6, to: 4) == (4, 6), "picked upwards, it still starts first")
        XCTAssertTrue(PageMarks.range(from: 4, to: 4) == (4, nil))
        XCTAssertTrue(PageMarks.range(from: 0, to: 80) == (0, 50), "at most 50 past its first line")
        XCTAssertTrue(PageMarks.range(from: 80, to: 0) == (30, 80))
    }

    func testDraftsGoAsNumberedPageMarksWithTheServersLimits() throws {
        let drafts = [
            PageMarkDraft(id: "a", node: "h:2:0", line: 4, endLine: 6, note: "  Read this from the config "),
            PageMarkDraft(id: "b", node: "f:2", note: "Split this file"),
            PageMarkDraft(id: "c", node: "h:2:0", line: 3, endLine: 3, note: "x"),
        ]
        XCTAssertNil(PageMarks.problem(drafts))
        XCTAssertEqual(PageMarks.problem([]), "Mark a line first")
        XCTAssertEqual(PageMarks.problem([drafts[0], PageMarkDraft(node: "f:2", note: " ")]), "Write a note for mark 2")
        XCTAssertEqual(PageMarks.problem(Array(repeating: drafts[1], count: 21)), "At most 20 marks in one send")
        XCTAssertEqual(PageMarks.problem([PageMarkDraft(node: "f", note: String(repeating: "a", count: 1001))]), "A note is at most 1000 characters")
        let wire = PageMarks.wire(plugin: "diff", page: "change-c1", drafts)
        XCTAssertEqual(wire.map(\.number), [1, 2, 3])
        XCTAssertEqual(wire[0].line, 4)
        XCTAssertEqual(wire[0].end_line, 6)
        XCTAssertEqual(wire[0].note, "Read this from the config")
        XCTAssertNil(wire[1].line)
        XCTAssertNil(wire[2].end_line, "a range of one line names none")
        XCTAssertEqual(
            PageMarks.json(wire)[0],
            ["number": 1, "plugin": "diff", "page": "change-c1", "node": "h:2:0", "line": 4, "end_line": 6,
             "note": "Read this from the config"])
        XCTAssertEqual(PageMarks.json(wire)[1]["line"], .null)

        let page = try XCTUnwrap(
            UiPage.parse([
                "root": "top",
                "nodes": [
                    "top": ["kind": "stack", "chat": "42", "children": ["f:2"]],
                    "f:2": ["kind": "diff_file", "path": "src/auth.rs", "mark": ["item": "change c1 · src/auth.rs"], "children": ["h:2:0"]],
                    "h:2:0": [
                        "kind": "diff_hunk", "mark": ["item": "change c1 · src/auth.rs", "labels": ["new 39", "new 40", "new 41", "new 42", "new 43", "new 44", "new 45"]],
                    ],
                ],
            ]))
        let shown = PageMarks.shown(page, wire)
        XCTAssertEqual(shown[0].where, "new 43 to new 45")
        XCTAssertEqual(shown[0].item, "change c1 · src/auth.rs")
        XCTAssertNil(shown[1].where)
        XCTAssertEqual(PageMarks.chat(page), "42")
        XCTAssertTrue(PageMarks.takes(page))
        XCTAssertEqual(page.file(of: "h:2:0"), "f:2")
        XCTAssertEqual(page.file(of: "f:2"), "f:2")
    }

    func testDraftsKeptOnTheDeviceReadBack() throws {
        let drafts = [PageMarkDraft(id: "a", node: "h:1:0", line: 2, endLine: 5, note: "n"), PageMarkDraft(id: "b", node: "f:1")]
        let data = try JSONEncoder().encode(drafts)
        XCTAssertEqual(PageMarks.kept(data), drafts)
        XCTAssertEqual(PageMarks.kept(Data("[{\"node\":\"x\"},{\"id\":\"c\",\"node\":\"y\",\"endLine\":3}]".utf8)).map(\.id), ["c"])
        XCTAssertNil(PageMarks.kept(Data("[{\"id\":\"c\",\"node\":\"y\",\"endLine\":3}]".utf8)).first?.endLine, "no range without its line")
        XCTAssertEqual(PageMarks.kept(nil), [])
        XCTAssertEqual(PageMarks.key(plugin: "diff", page: "change-c1"), "ui-marks:diff:change-c1")
    }

    func testAPageLinkNamesAPluginsPage() throws {
        let link = try XCTUnwrap(PageMarks.link(URL(string: "muxscope://page/diff/change-c7f3a-r3")!))
        XCTAssertEqual(link.plugin, "diff")
        XCTAssertEqual(link.page, "change-c7f3a-r3")
        XCTAssertNil(PageMarks.link(URL(string: "muxscope://page/diff")!))
        XCTAssertNil(PageMarks.link(URL(string: "muxscope://topic/42")!))
        XCTAssertNil(PageMarks.link(URL(string: "https://page/diff/x")!))
    }

    func testAMessagesPageMarksReachTheAppThroughTheEngine() throws {
        var state = ChatState()
        _ = state.apply(
            try JSON.parse(
                """
                {"type":"message","seq":5,"message":{"id":"m1","topic":"42","from":"owner","ts":1,"kind":"text","text":"",
                 "format":"plain","page_marks":[
                  {"number":1,"plugin":"diff","page":"change-c1","item":"change c1 · src/auth.rs","where":"new 42 to new 44","note":"Read this"},
                  {"number":2,"plugin":"diff","page":"change-c1","item":"change c1 · src/auth.rs","note":"Split it"}]}}
                """))
        let message = try XCTUnwrap(state.messages["42"]?.first)
        XCTAssertEqual(message.pageMarks?.map(\.number), [1, 2])
        XCTAssertEqual(message.pageMarks?.first?.where, "new 42 to new 44")
        XCTAssertEqual(message.preview, "2 marks")
        XCTAssertFalse(message.isBlank)
        // The app's own placeholder carries them too, until Muxscope's copy replaces it.
        _ = state.addOutgoing(clientId: "c-1", topic: "42", text: "Look", pageMarks: message.pageMarks)
        XCTAssertEqual(state.messages["42"]?.first { $0.clientId == "c-1" }?.pageMarks, message.pageMarks)
    }

    func testAPatchTouchesOnlyItsNodes() throws {
        let page = try XCTUnwrap(
            UiPage.parse([
                "rev": 1, "root": "top", "title": "T",
                "nodes": ["top": ["kind": "stack", "children": ["f:1"]], "f:1": ["kind": "diff_file", "lazy": true], "old": ["kind": "text"]],
            ]))
        let next = page.applying([
            "rev": 2, "title": "U",
            "set": ["f:1": ["kind": "diff_file", "children": ["h:1:0"]], "h:1:0": ["kind": "diff_hunk"], "old": nil],
        ])
        XCTAssertEqual(next.rev, 2)
        XCTAssertEqual(next.title, "U")
        XCTAssertEqual(next.nodes["f:1"]?["children"], ["h:1:0"])
        XCTAssertEqual(next.nodes["h:1:0"]?["kind"], "diff_hunk")
        XCTAssertNil(next.nodes["old"])
        XCTAssertEqual(next.nodes["top"], page.nodes["top"])
    }
}
