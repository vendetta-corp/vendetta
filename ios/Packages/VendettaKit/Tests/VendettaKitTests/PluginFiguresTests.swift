import XCTest

@testable import VendettaKit

/// Plugin UI's figures as the app reads them: a nav entry's status, meters,
/// sparklines and their gaps, tables, and the `plugin_page` route, on the
/// Resources page's fixtures (tests/fixtures/resources-*.json).
final class PluginFiguresTests: XCTestCase {
    private func fixture(_ name: String) throws -> JSON {
        let url = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
            .appendingPathComponent("../../../../../tests/fixtures/\(name)").standardized
        return try JSON.parse(String(contentsOf: url, encoding: .utf8))
    }

    func testANavStatusTakesTheBadgesPlace() throws {
        var nav = try fixture("resources-nav.json").object ?? [:]
        nav["plugin"] = "resources"
        nav["badge"] = 3
        let entry = try XCTUnwrap(UiContribution.parse(.array([.object(nav)])).first)
        XCTAssertEqual(entry.status, UiStatus(text: "88%", tone: "ask"))
        XCTAssertTrue(entry.status?.dot == true, "ask draws its dot")
        XCTAssertEqual(entry.on, .page("resources"))
        XCTAssertNil(UiStatus(["text": "  "]), "a blank status is none")
        XCTAssertEqual(UiStatus(["text": "1234567890abcdef"])?.text, "1234567890ab", "twelve characters at most")
        XCTAssertFalse(UiStatus(["text": "8%"])?.dot ?? true, "no tone, no dot")
        XCTAssertTrue(UiStatus(["text": "8%", "tone": "alarm"])?.dot ?? false)
    }

    func testPluginPageRouteNamesBoth() {
        XCTAssertEqual(
            UiOn(["navigate": ["plugin_page": ["plugin": "resources", "page": "resources"]]]),
            .navigate("plugin_page", ["plugin": "resources", "page": "resources"]))
        XCTAssertNil(UiOn(["navigate": ["plugin_page": ["plugin": "resources"]]]), "no page")
        XCTAssertNil(UiOn(["navigate": ["plugin_page": ["plugin": "", "page": "resources"]]]), "no plugin")
    }

    func testTheResourcesPageDrawsWhole() throws {
        for name in ["resources-page.json", "resources-page-measuring.json"] {
            let page = try XCTUnwrap(UiPage.parse(fixture(name)))
            XCTAssertFalse(page.needsUpdate, "\(name): every node is one this app draws")
            for (key, node) in page.nodes { XCTAssertTrue(UiPage.drawable(node), "\(name): \(key)") }
        }
    }

    func testMeters() throws {
        let page = try XCTUnwrap(UiPage.parse(fixture("resources-page.json")))
        let gauge = UiMeter(page.nodes["g:arch:cpu"] ?? .null)
        XCTAssertTrue(gauge.compact)
        XCTAssertEqual(gauge.value, 0.91)
        XCTAssertEqual(gauge.tone, "ask")
        XCTAssertEqual(gauge.spoken, "CPU, 91%")
        let disk = UiMeter(page.nodes["m:arch:disk:0"] ?? .null)
        XCTAssertFalse(disk.compact)
        XCTAssertEqual(disk.text, "27.2 GiB free")
        XCTAssertEqual(disk.caption, "of 928 GiB · containers")
        XCTAssertEqual(UiMeter(["kind": "meter", "title": "X", "value": .number(1.7)]).value, 1, "past full is full")
        XCTAssertEqual(UiMeter(["kind": "meter", "title": "X", "value": -2]).value, 0)
        XCTAssertEqual(UiMeter(["kind": "meter", "title": "Swap", "value": .number(0.125)]).spoken, "Swap, 13%", "no figure: the percent")
    }

    func testSparklineGapsAndScale() throws {
        let page = try XCTUnwrap(UiPage.parse(fixture("resources-page.json")))
        let cpu = UiSparkline(page.nodes["s:arch:cpu"] ?? .null)
        XCTAssertEqual(cpu.points.count, 90)
        XCTAssertEqual(cpu.scale, 100)
        XCTAssertEqual(cpu.runs.count, 2, "two missed samples split the line")
        XCTAssertEqual(cpu.runs[0].last?.index, 9)
        XCTAssertEqual(cpu.runs[1].first?.index, 12)
        XCTAssertEqual(cpu.caption, "15 min")
        let rx = UiSparkline(page.nodes["s:arch:rx"] ?? .null)
        XCTAssertNil(rx.max)
        XCTAssertEqual(rx.heights.compactMap { $0 }.max(), 1, "no max: the largest point is the top")
        let cores = UiSparkline(page.nodes["cores:arch"] ?? .null)
        XCTAssertTrue(cores.bars)
        XCTAssertEqual(cores.points.count, 16)

        let quiet = UiSparkline(["kind": "sparkline", "points": [0, 0, nil, 0]])
        XCTAssertEqual(quiet.scale, 1, "all zero stays on the floor")
        XCTAssertEqual(quiet.runs.map { $0.map(\.index) }, [[0, 1], [3]])
        let long = UiSparkline(["kind": "sparkline", "points": .array((0..<300).map { .number(Double($0)) })])
        XCTAssertEqual(long.points.count, 240)
        XCTAssertEqual(long.points.first, 60, "the newest 240")
        XCTAssertEqual(UiSparkline(["kind": "sparkline", "points": [nil, nil]]).runs.count, 0)
    }

    func testTables() throws {
        let page = try XCTUnwrap(UiPage.parse(fixture("resources-page.json")))
        let agents = UiTable(page.nodes["agents:arch"] ?? .null)
        XCTAssertEqual(agents.columns.map(\.label), ["Agent", "Project", "CPU", "Memory"])
        XCTAssertEqual(agents.columns.map(\.end), [false, false, true, true])
        XCTAssertEqual(agents.shown(narrow: true), [0, 2, 3], "Project hides on a phone")
        XCTAssertEqual(agents.shown(narrow: false), [0, 1, 2, 3])
        XCTAssertEqual(agents.rows[0].cells[1].text, "vendetta")
        XCTAssertTrue(agents.rows[0].cells[1].faint)
        XCTAssertEqual(agents.rows[0].cells[2].text, "13%")
        let sandboxes = UiTable(page.nodes["mt:arch"] ?? .null)
        XCTAssertNil(sandboxes.title)
        XCTAssertEqual(sandboxes.rows.map(\.muted), [false, false, true], "a stopped sandbox is dimmed")
        let none = UiTable(page.nodes["agents:edge"] ?? .null)
        XCTAssertTrue(none.rows.isEmpty)
        XCTAssertEqual(none.empty, "No agent in a scope")
        let short = UiTable(["kind": "table", "columns": [["label": "A"], ["label": "B"]], "rows": [["cells": ["x"]], ["cells": ["1", "2", "3"]]]])
        XCTAssertEqual(short.rows.map { $0.cells.map(\.text) }, [["x", ""], ["1", "2"]], "rows fill the grid, no more")
    }
}
