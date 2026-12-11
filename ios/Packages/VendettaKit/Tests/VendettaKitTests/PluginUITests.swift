import XCTest

@testable import VendettaKit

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

    func testCopyForwardAndANewAgentsDraft() throws {
        XCTAssertEqual(UiOn(["copy": "https://git.example.dev/me/app/issues/1"]), .copy("https://git.example.dev/me/app/issues/1"))
        XCTAssertNil(UiOn(["copy": ""]), "nothing to copy")
        XCTAssertNil(UiOn(["copy": 4]))
        XCTAssertNotNil(UiOn(["copy": .string(String(repeating: "é", count: 2048))]), "4 KiB as UTF-8")
        XCTAssertNil(UiOn(["copy": .string(String(repeating: "é", count: 2049))]), "past 4 KiB")

        let draft = "Issue #1 in me/app: Crash when the config is empty\nhttps://git.example.dev/me/app/issues/1\n\n"
        XCTAssertEqual(
            UiOn(["navigate": ["new_agent": ["project": "app", "draft": .string(draft)]]]),
            .navigate("new_agent", ["project": "app", "draft": draft]))
        XCTAssertEqual(UiOn(["navigate": ["forward": ["draft": .string(draft)]]]), .navigate("forward", ["draft": draft]))
        XCTAssertNil(UiOn(["navigate": ["forward": [:]]]), "a forward without its draft is skipped")
        XCTAssertNil(UiOn(["navigate": ["forward": ["draft": ""]]]))

        XCTAssertEqual(UiOn.forwarded(draft, after: ""), draft)
        XCTAssertEqual(UiOn.forwarded(draft, after: " \n"), draft, "a blank draft gives way")
        XCTAssertEqual(UiOn.forwarded(draft, after: "Look at this too\n"), "Look at this too\n\n" + draft)
    }

    func testAnItemPageDrawsItsButtonRow() throws {
        let page = try XCTUnwrap(
            UiPage.parse(
                JSON.parse(
                    """
                    {"type": "ui_page", "plugin": "forges", "page": "item-0011223344556677", "rev": 1, "title": "Issue #1", "root": "top",
                     "nodes": {
                       "top": {"kind": "stack", "axis": "column", "children": ["head", "meta", "actions"]},
                       "head": {"kind": "header", "title": "Crash when the config is empty", "subtitle": "Issue #1 in me/app · Open"},
                       "meta": {"kind": "text", "style": "caption", "text": "Opened by me"},
                       "actions": {"kind": "stack", "axis": "row", "children": ["new", "forward", "copy", "open"]},
                       "new": {"kind": "button", "label": "New agent", "style": "primary",
                               "on": {"navigate": {"new_agent": {"project": "app", "draft": "Issue #1"}}}},
                       "forward": {"kind": "button", "label": "Send to agent", "on": {"navigate": {"forward": {"draft": "Issue #1"}}}},
                       "copy": {"kind": "button", "label": "Copy link", "style": "ghost", "on": {"copy": "https://git.example.dev/me/app/issues/1"}},
                       "open": {"kind": "button", "label": "Open", "style": "ghost", "on": {"url": "https://git.example.dev/me/app/issues/1"}}
                     }}
                    """)))
        XCTAssertFalse(page.needsUpdate)
        for key in ["new", "forward", "copy", "open"] {
            XCTAssertTrue(UiPage.drawable(try XCTUnwrap(page.nodes[key])), key)
        }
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
                           "detail": "", "updated_ms": 0, "conversation_key": "c1", "kept": false, "muted": false, "ephemeral": false}},
                       "agent:2": {"kind": "agent", "facets": {"project": ["api"]}, "search": ["Orders"],
                         "agent": {"id": "2", "title": "Orders", "provider": "codex", "project": "api", "state": "idle",
                           "detail": "", "updated_ms": 0, "conversation_key": "c2", "kept": false, "muted": false, "ephemeral": false}},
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
                "state": "idle", "detail": "", "updated_ms": 0, "conversation_key": "c1", "kept": false, "muted": false, "ephemeral": false}}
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

    func testTopLevelShowsTeamNodesOnlyAndTreesCountTheirMembers() throws {
        let page = try XCTUnwrap(UiPage.parse(try JSON.parse(
            """
            {"rev": 1, "title": "Overview", "root": "lane", "nodes": {
              "lane": {"kind": "lane", "count": "visible", "children": ["agent:lead", "agent:sub"]},
              "agent:lead": {"kind": "agent", "agent": {"state": "team_working"}, "facets": {"level": ["top"], "project": ["web"]},
                "team": ["team:lead:sub"]},
              "agent:sub": {"kind": "agent", "agent": {"state": "idle"}, "facets": {"project": ["web"]}, "team": ["team:sub:dev"]},
              "team:lead:sub": {"kind": "agent", "agent": {"state": "idle"}, "only": {"level": ["top"]},
                "facets": {"project": ["web"]}, "team": ["team:sub:dev"]},
              "team:sub:dev": {"kind": "agent", "agent": {"state": "running"}, "only": {"level": ["top"]}, "facets": {"project": ["api"]}}
            }}
            """)))
        let all = page.visible(UiFilter())
        XCTAssertEqual(all.hidden, ["team:lead:sub", "team:sub:dev"], "team nodes show in Top level alone")
        XCTAssertEqual(all.counts["lane"], 2)
        XCTAssertEqual(all.trees["agent:lead"], UiVisible.Tree(members: 2, working: 1, shown: false), "no disclosure in All agents")
        let top = page.visible(UiFilter(facets: ["level": ["top"]]))
        XCTAssertEqual(top.hidden, ["agent:sub"])
        XCTAssertEqual(top.counts["lane"], 1)
        XCTAssertEqual(top.trees["agent:lead"], UiVisible.Tree(members: 2, working: 1, shown: true))
        let api = page.visible(UiFilter(facets: ["level": ["top"], "project": ["api"]]))
        XCTAssertEqual(api.trees["agent:lead"]?.shown, true, "a member deeper down passes")
        XCTAssertEqual(api.hidden, ["agent:lead", "agent:sub", "team:lead:sub"])
    }

    func testTeamWorkingIsItsOwnStateAndIdleForTurns() throws {
        let state = try JSONDecoder().decode(WireTopicState.self, from: Data("\"team_working\"".utf8))
        XCTAssertEqual(AgentState(state), .teamWorking)
        XCTAssertEqual(AgentState.teamWorking.label, "Team working")
        XCTAssertEqual(AgentState.teamWorking.own, .idle)
        XCTAssertTrue(AgentState.teamWorking.working)
        XCTAssertFalse(AgentState.teamWorking.needsAttention)
        XCTAssertFalse(AgentState.idle.working)
        XCTAssertEqual(SimpleState.shown(.teamWorking), .teamWorking)
        XCTAssertFalse(SimpleState.working(state: .teamWorking, messages: [], now: Date()), "the manager itself is not replying")
    }

    // MARK: Providers' slots and elements

    func testTheProvidersSlotsAndTheirIcons() throws {
        let list = UiContribution.parse(try JSON.parse(
            """
            [
              {"plugin": "github", "id": "github", "slot": "connections", "label": "GitHub", "order": 2, "on": {"page": "github"}},
              {"plugin": "vendetta", "id": "claude-login", "slot": "connections", "label": "Claude", "order": 1,
               "icon": {"symbol": "sparkles"}, "on": {"page": "claude-login"}},
              {"plugin": "github", "id": "github-source", "slot": "new_project", "label": "Copy from GitHub",
               "icon": {"symbol": "git", "image": "data:image/png;base64,iVBORw0KGgo="}, "on": {"action": "list"}},
              {"plugin": "claude-proxy", "id": "shared-tools", "slot": "people", "label": "Skills and MCP servers",
               "icon": {"symbol": "box", "image": "https://example.test/x.png"}, "on": {"page": "share"}},
              {"plugin": "vendetta", "id": "given", "slot": "people", "label": "Takes from you", "inline": true,
               "order": -1, "on": {"page": "people"}}
            ]
            """))
        XCTAssertEqual(UiContribution.slotted(list, slot: "connections", simple: true).map(\.name), ["claude-login", "github"])
        let source = try XCTUnwrap(UiContribution.slotted(list, slot: "new_project", simple: false).first)
        XCTAssertEqual(source.on, .action("list"))
        XCTAssertEqual(source.symbol, "git")
        XCTAssertNotNil(source.icon.pngData)
        let slot = UiContribution.slotted(list, slot: "people", simple: false)
        XCTAssertEqual(slot.map(\.name), ["given", "shared-tools"])
        XCTAssertEqual(slot.map(\.inline), [true, false])
        let people = try XCTUnwrap(slot.last)
        XCTAssertEqual(people.on, .page("share"))
        XCTAssertNil(people.icon.image, "a picture that is not a data URL is dropped")
        XCTAssertTrue(UiPage.drawable(["kind": "provider", "name": "GitHub"]))
        XCTAssertTrue(UiPage.drawable(["kind": "toggle_row", "title": "ledger", "value": true, "on": ["action": "share"]]))
    }

    func testAnAskReadsItsChoicesAndKeepsTheirPlaces() throws {
        let ask = try XCTUnwrap(UiAsk([
            "title": "Reload Ana's sessions?", "text": "Their running conversations get it after a reload.", "note": "None is interrupted.",
            "choices": [
                ["label": "Now", "on": ["action": "share"]],
                ["label": "Odd", "on": ["navigate": ["elsewhere": [:]]]],
                ["label": "Later", "style": "destructive", "on": ["action": "share"]],
                ["label": "Not yet"],
                ["style": "primary"],
            ],
        ]))
        XCTAssertEqual(ask.title, "Reload Ana's sessions?")
        XCTAssertEqual(ask.cancel, "Cancel")
        XCTAssertEqual(ask.message, "Their running conversations get it after a reload.\n\nNone is interrupted.")
        XCTAssertEqual(ask.choices.map(\.label), ["Now", "Later", "Not yet"], "a choice it cannot follow, or without a label, is left out")
        XCTAssertEqual(ask.choices.map(\.index), [0, 2, 3], "each keeps the place `choice` names")
        XCTAssertTrue(ask.choices[1].destructive)
        XCTAssertNil(ask.choices[2].on, "a choice without `on` just closes")
        XCTAssertEqual(UiAsk(["title": "T", "text": "x", "cancel": "Keep", "choices": []])?.cancel, "Keep")
        XCTAssertNil(UiAsk(.null))
    }

    func testAnAsksFieldsAreReadAndWhatWasTypedGoesBackAsContextFields() throws {
        let ask = try XCTUnwrap(UiAsk([
            "title": "Add a source", "text": "A source is a public index of apps.",
            "fields": [
                ["id": "name", "label": "Name", "placeholder": "ana"],
                ["id": "url", "label": "Index URL"],
                ["id": "Bad", "label": "Not a word"],
                ["id": "nolabel"],
            ],
            "choices": [["label": "Add", "style": "primary", "on": ["action": "source_add"]]],
        ]))
        XCTAssertEqual(ask.fields.map(\.id), ["name", "url"], "an id that is no lowercase word, or a field without a label, is left out")
        XCTAssertEqual(ask.fields.first?.placeholder, "ana")
        XCTAssertNil(ask.fields.last?.placeholder)
        let sent = ask.context(["name": "  ana ", "url": "https://ana.example/apps/index.json\n"])
        XCTAssertEqual(sent, ["fields": ["name": "ana", "url": "https://ana.example/apps/index.json"]])
        XCTAssertEqual(ask.context([:]), ["fields": ["name": "", "url": ""]], "every field goes back, empty when nothing was typed")
        XCTAssertNil(UiAsk(["title": "T", "text": "x", "choices": []])?.context(["name": "x"]), "an ask without fields sends none")
        let long = try XCTUnwrap(UiAsk(["fields": [["id": "a", "label": "A"]], "choices": []]))
        XCTAssertEqual(long.context(["a": String(repeating: "x", count: 3000)])?["fields"]?["a"].string?.count, UiAsk.fieldMax)
        let many = try XCTUnwrap(UiAsk(["fields": .array(["a", "b", "c", "d", "e", "f"].map { ["id": .string($0), "label": "F"] }), "choices": []]))
        XCTAssertEqual(many.fields.map(\.id), ["a", "b", "c", "d"], "at most four fields, as messaging takes")
    }

    func testAnAsksMultilineFieldStartsWithItsValueAndKeepsItsLines() throws {
        let ask = try XCTUnwrap(UiAsk([
            "text": "What to skip",
            "fields": [
                ["id": "name", "label": "Name", "value": "nightly"],
                ["id": "skip", "label": "Skipped", "kind": "multiline", "value": "node_modules\ntarget"],
            ],
            "choices": [["label": "Save", "on": ["action": "skip"]]],
        ]))
        XCTAssertEqual(ask.fields.map(\.multiline), [false, true])
        XCTAssertEqual(ask.fields.map(\.text), ["nightly", "node_modules\ntarget"])
        XCTAssertEqual(ask.context([:]), ["fields": ["name": "nightly", "skip": "node_modules\ntarget"]], "untouched, a field sends what it started with")
        XCTAssertEqual(ask.context(["skip": "a\r\nb\n\n"]), ["fields": ["name": "nightly", "skip": "a\nb\n\n"]])
        let long = String(repeating: "é\n", count: UiAsk.multilineMax)
        XCTAssertEqual(ask.context(["skip": long])?["fields"]?["skip"].string?.unicodeScalars.count, UiAsk.multilineMax)
    }

    func testAnAskWithAFieldOfAnUnknownKindOffersOnlyCancel() throws {
        let ask = try XCTUnwrap(UiAsk([
            "text": "Pick a day",
            "fields": [["id": "name", "label": "Name"], ["id": "day", "label": "Day", "kind": "date"]],
            "choices": [["label": "Save", "on": ["action": "save"]]],
        ]))
        XCTAssertTrue(ask.unknown)
        XCTAssertTrue(ask.choices.isEmpty)
        XCTAssertTrue(ask.fields.isEmpty)
        XCTAssertTrue(ask.message.hasSuffix("Update the app to answer this."))
    }

    func testAnAsksToggleFieldGoesBackAsTrueOrFalse() throws {
        let ask = try XCTUnwrap(UiAsk([
            "title": "Add a source",
            "fields": [
                ["id": "name", "label": "Name"],
                ["id": "review", "label": "Review each app before agents use it", "kind": "toggle"],
                ["id": "keep", "label": "Keep", "kind": "toggle", "value": true],
            ],
            "choices": [["label": "Add", "on": ["action": "source_add"]]],
        ]))
        XCTAssertEqual(ask.fields.map(\.toggle), [false, true, true])
        XCTAssertEqual(ask.fields.map(\.value), [false, false, true], "a switch is off unless `value`")
        XCTAssertEqual(ask.context(["name": "bo"]), ["fields": ["name": "bo", "review": "false", "keep": "true"]])
        XCTAssertEqual(ask.context(["name": "bo"], switches: ["review": true, "keep": false]),
                       ["fields": ["name": "bo", "review": "true", "keep": "false"]])
    }

        func testARowsActionsCarryTheirAskAndAChatWithoutATopicIsNoClick() {
        let actions = UiNodeAction.of([
            "kind": "row",
            "actions": [
                ["label": "Open chat", "on": ["navigate": ["chat": ["topic": "t7"]]]],
                ["label": "Unfilled", "on": ["navigate": ["chat": [:]]]],
                ["label": "Remove", "on": ["action": "source_remove"],
                 "ask": ["title": "Remove ana?", "text": "Its apps leave.", "choices": [["label": "Remove", "style": "destructive", "on": ["action": "source_remove"]]]]],
            ],
        ])
        XCTAssertEqual(actions.map(\.label), ["Open chat", "Remove"], "a chat messaging did not name is left out")
        XCTAssertEqual(actions.map(\.item), [0, 2], "the others keep their places")
        XCTAssertEqual(actions[0].on, .navigate("chat", ["topic": "t7"]))
        XCTAssertNil(actions[0].ask)
        XCTAssertEqual(actions[1].ask?.title, "Remove ana?")
        XCTAssertNil(UiOn(["navigate": ["terminal": ["topic": ""]]]))
        // A page_view is a route this app knows: the Apps page's In use rows draw.
        XCTAssertEqual(UiOn(["navigate": ["page_view": ["page": "gym-log-3f9a1c", "topic": "t7"]]]),
                       .navigate("page_view", ["page": "gym-log-3f9a1c", "topic": "t7"]))
    }

    func testAToggleRowReadsItsSwitchActionsAndAsks() {
        let row = UiToggleRow([
            "kind": "toggle_row", "title": "ledger", "detail": "Runs as you", "status": "On", "tone": "ok", "value": true,
            "on": ["action": "share"],
            "ask": ["title": "Stop?", "text": "x", "choices": [["label": "Stop", "on": ["action": "share"]]]],
            "actions": [
                ["label": "Everyone", "pressed": true, "aria": "Share ledger with everyone", "icon": ["symbol": "team"], "on": ["action": "everyone"],
                 "ask": ["title": "Stop sharing ledger with everyone?", "text": "y", "choices": [["label": "Stop", "on": ["action": "everyone"]]]]],
                ["label": "Odd", "on": ["navigate": ["elsewhere": [:]]]],
                ["label": "Info", "icon": ["symbol": "key"], "on": ["page": "info"]],
            ],
        ])
        XCTAssertEqual(row.title, "ledger")
        XCTAssertTrue(row.value)
        XCTAssertFalse(row.locked)
        XCTAssertTrue(row.switchable)
        XCTAssertEqual(row.actions[0].aria, "Share ledger with everyone")
        XCTAssertEqual(row.ask?.choices.first?.label, "Stop")
        XCTAssertEqual(row.actions.map(\.label), ["Everyone", "Info"])
        XCTAssertEqual(row.actions.map(\.item), [0, 2])
        XCTAssertTrue(row.actions[0].pressed)
        XCTAssertNotNil(row.actions[0].ask)
        XCTAssertEqual(row.actions[1].symbol, "key")
        XCTAssertTrue(UiToggleRow(["title": "x", "value": true, "locked": true, "on": ["action": "a"]]).locked)
        let unavailable = UiToggleRow(["title": "x", "status": "Unavailable", "tone": "muted", "value": false])
        XCTAssertFalse(unavailable.switchable, "without `on`, no switch")
        XCTAssertFalse(unavailable.locked)
        XCTAssertFalse(row.busy)
        XCTAssertNil(row.confirmOff)
    }

    /// Where a setting's value comes from, after its status; nothing for the default or an unknown source.
    func testAToggleRowSaysWhereItsValueComesFrom() {
        XCTAssertEqual(UiToggleRow(["title": "x", "source": "coordinator"]).sourceLabel, "From coordinator")
        XCTAssertEqual(UiToggleRow(["title": "x", "source": "here"]).sourceLabel, "Set here")
        XCTAssertNil(UiToggleRow(["title": "x", "source": "default"]).sourceLabel)
        XCTAssertNil(UiToggleRow(["title": "x", "source": "elsewhere"]).sourceLabel)
        XCTAssertNil(UiToggleRow(["title": "x"]).sourceLabel)
    }

    func testAToggleRowBusyAndItsConfirmationBeforeOff() {
        let master = UiToggleRow([
            "kind": "toggle_row", "title": "Master", "value": true, "busy": true, "on": ["action": "share"],
            "confirm_off": "Their Master stops.",
        ])
        XCTAssertTrue(master.busy)
        XCTAssertEqual(master.confirmOff, "Their Master stops.")
        XCTAssertNil(UiToggleRow(["title": "x", "value": true, "confirm_off": ""]).confirmOff)
    }

    func testARowReadsItsActionsWithTheirPlaces() {
        let row: JSON = [
            "kind": "row", "title": "Fix the build", "on": ["page": "forges:item:a"],
            "actions": [
                ["label": "New agent", "icon": ["symbol": "plus"], "on": ["navigate": ["new_agent": ["draft": "Fix it", "project": "app"]]]],
                ["label": "Odd", "on": ["navigate": ["elsewhere": [:]]]],
                ["label": "Send to agent", "icon": ["symbol": "forward"], "on": ["navigate": ["forward": ["draft": "Fix it"]]]],
                ["label": "Copy link", "aria": "Copy the link to Fix the build", "on": ["copy": "https://git.example/me/app/pulls/4"]],
                ["label": "", "on": ["copy": "x"]],
            ],
        ]
        let actions = UiNodeAction.of(row)
        XCTAssertEqual(actions.map(\.label), ["New agent", "Send to agent", "Copy link"], "one it cannot follow, or without a label, is left out")
        XCTAssertEqual(actions.map(\.item), [0, 2, 3], "each keeps the place `item` names")
        XCTAssertEqual(actions[0].on, .navigate("new_agent", ["draft": "Fix it", "project": "app"]))
        XCTAssertEqual(actions[0].icon.symbol, "plus")
        XCTAssertEqual(actions[2].on, .copy("https://git.example/me/app/pulls/4"))
        XCTAssertEqual(actions[2].aria, "Copy the link to Fix the build")
        XCTAssertNil(actions[1].aria)
        XCTAssertEqual(UiNodeAction.of(["kind": "row", "title": "x"]), [], "a row without actions has none")
    }
}
