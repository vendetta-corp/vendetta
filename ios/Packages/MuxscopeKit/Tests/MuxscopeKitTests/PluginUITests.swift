import XCTest

@testable import MuxscopeKit

/// Plugin pages as the app reads them: contributions, a page and its
/// patches, and what a filter leaves visible, through the kit.
final class PluginUITests: XCTestCase {
    func testContributionsReadWhatThisAppDrawsInSlotOrder() throws {
        let frame = try JSON.parse(
            """
            [
              {"plugin": "dashboard", "id": "overview", "slot": "nav", "label": "Overview", "icon": {"symbol": "grid"},
               "home": true, "modes": ["advanced"], "order": 0, "badge": 2, "on": {"page": "overview"}},
              {"plugin": "notes", "id": "note", "slot": "chat_menu", "label": "Note", "when": {"live": true},
               "on": {"action": "note"}},
              {"plugin": "notes", "id": "later", "slot": "nav", "label": "Later", "order": 0, "on": {"navigate": {"tasks": {}}}},
              {"plugin": "notes", "id": "odd", "slot": "nav", "label": "Odd", "on": {"navigate": {"elsewhere": {}}}},
              {"plugin": "notes", "id": "bare", "slot": "nav", "on": {"page": "x"}}
            ]
            """)
        let list = UiContribution.parse(frame)
        XCTAssertEqual(list.map(\.name), ["overview", "note", "later"], "an unknown route or a missing label is skipped")
        XCTAssertEqual(list[0].badge, 2)
        XCTAssertEqual(list[0].symbol, "grid")
        XCTAssertEqual(list[1].on, .action("note"))
        XCTAssertEqual(list[2].on, .navigate("tasks", [:]))
        XCTAssertEqual(UiContribution.slotted(list, slot: "nav", simple: false).map(\.name), ["later", "overview"])
        XCTAssertEqual(UiContribution.slotted(list, slot: "nav", simple: true).map(\.name), ["later"])
        XCTAssertEqual(UiContribution.home(list, simple: false)?.name, "overview")
        XCTAssertNil(UiContribution.home(list, simple: true), "Simple has no home page: the chat list")
        XCTAssertTrue(list[1].shows(live: true))
        XCTAssertFalse(list[1].shows(live: false))
    }

    func page() throws -> UiPage {
        try XCTUnwrap(
            UiPage.parse(
                JSON.parse(
                    """
                    {"type": "ui_page", "plugin": "dashboard", "page": "overview", "rev": 3, "title": "Overview", "root": "top",
                     "nodes": {
                       "top": {"kind": "stack", "children": ["lanes", "later"]},
                       "lanes": {"kind": "lanes", "children": ["lane:a"]},
                       "lane:a": {"kind": "lane", "count": "visible", "children": ["agent:1", "agent:2"]},
                       "agent:1": {"kind": "agent", "facets": {"project": ["web"]}, "search": ["Checkout form"],
                         "agent": {"id": "1", "title": "Checkout", "provider": "codex", "project": "web", "state": "running",
                           "detail": "", "updated_ms": 0, "conversation_key": "c1", "kept": false, "ephemeral": false}},
                       "agent:2": {"kind": "agent", "facets": {"project": ["api"]}, "search": ["Orders"],
                         "agent": {"id": "2", "title": "Orders", "provider": "codex", "project": "api", "state": "idle",
                           "detail": "", "updated_ms": 0, "conversation_key": "c2", "kept": false, "ephemeral": false}},
                       "later": {"kind": "chart", "required": true}
                     }}
                    """)))
    }

    func testAPageReadsItsAgentsAndSaysWhenItNeedsANewerApp() throws {
        var page = try page()
        XCTAssertEqual(page.rev, 3)
        XCTAssertEqual(page.agents["agent:1"]?.title, "Checkout")
        XCTAssertEqual(page.keys(page.nodes["lane:a"]!), ["agent:1", "agent:2"])
        XCTAssertTrue(page.needsUpdate, "a required node of an unknown kind")
        page.nodes["later"] = ["kind": "chart"]
        XCTAssertFalse(page.needsUpdate)
        XCTAssertEqual(page.first("lanes")?.key, "lanes")
    }

    func testPatchesApplyThroughTheKit() throws {
        let page = try page()
        XCTAssertTrue(page.follows(4))
        XCTAssertFalse(page.follows(5))
        let patch = try JSON.parse(
            """
            {"type": "ui_patch", "rev": 4, "title": "Agents", "set": {
              "agent:2": null,
              "agent:1": {"kind": "agent", "agent": {"id": "1", "title": "Checkout v2", "provider": "codex", "project": "web",
                "state": "idle", "detail": "", "updated_ms": 0, "conversation_key": "c1", "kept": false, "ephemeral": false}}
            }}
            """)
        let next = page.applying(patch)
        XCTAssertEqual(next.rev, 4)
        XCTAssertEqual(next.title, "Agents")
        XCTAssertNil(next.nodes["agent:2"])
        XCTAssertNil(next.agents["agent:2"])
        XCTAssertEqual(next.agents["agent:1"]?.title, "Checkout v2")
        XCTAssertEqual(next.keys(next.nodes["lane:a"]!), ["agent:1"], "a child gone is not drawn")
    }

    func testFiltersHideWhatFailsAndCountWhatPasses() throws {
        let page = try page()
        XCTAssertEqual(page.visible(UiFilter()).counts["lane:a"], 2)
        let web = UiFilter().toggling("project", "web")
        XCTAssertEqual(web.facets, ["project": ["web"]])
        XCTAssertEqual(page.visible(web).hidden, ["agent:2"])
        XCTAssertEqual(page.visible(web).counts["lane:a"], 1)
        XCTAssertEqual(page.visible(UiFilter(query: "orders")).hidden, ["agent:1"], "the kit's folding search")
        XCTAssertEqual(web.toggling("project", "web"), UiFilter())
        XCTAssertEqual(UiFilter().adding(["team": ["c1"]]).adding(["team": ["c1", "c2"]]).picked("team"), ["c1", "c2"])
        XCTAssertEqual(UiFilter(facets: ["project": ["web"]], query: "x").kept, UiFilter(facets: ["project": ["web"]]))
        XCTAssertFalse(UiFilter(query: "  ").narrows)
    }
}
