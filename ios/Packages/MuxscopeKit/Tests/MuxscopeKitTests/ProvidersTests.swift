import Foundation
import XCTest

@testable import MuxscopeKit

/// Providers rendered from data alone: the plugin UI's `provider` element
/// (docs/dev/plans/plugin-providers.md) and People's capability switches.
final class ProvidersTests: XCTestCase {
    /// A `provider` node; `actions` are ids, each with an action `on`.
    func node(
        _ name: String = "Lantern", status: String = "not_connected", origin: String = "own", actions: [String] = ["connect"],
        icon: JSON = ["symbol": "code"], state: [String: JSON] = [:], extra: [String: JSON] = [:]
    ) -> JSON {
        var stateFields: [String: JSON] = ["status": .string(status)]
        for (key, value) in state { stateFields[key] = value }
        var fields: [String: JSON] = [
            "kind": "provider", "name": .string(name), "icon": icon, "origin": .string(origin), "state": .object(stateFields),
            "actions": .array(actions.map { ["id": .string($0), "on": ["action": .string($0)]] }),
        ]
        for (key, value) in extra { fields[key] = value }
        return .object(fields)
    }

    func provider(_ json: JSON) throws -> UiProvider { try XCTUnwrap(UiProvider(json)) }

    /// A provider as `instances` lists it for People.
    func wireProvider(
        _ id: String, status: String = "not_connected", origin: String = "own", actions: [JSON] = ["connect"],
        state: [String: JSON] = [:]
    ) -> JSON {
        var stateFields: [String: JSON] = ["status": .string(status)]
        for (key, value) in state { stateFields[key] = value }
        return [
            "id": .string(id), "name": .string(id.capitalized), "icon": ["symbol": "code"], "origin": .string(origin),
            "state": .object(stateFields), "actions": .array(actions), "offers": [],
        ]
    }

    func decoded(_ json: JSON) throws -> WireProvider { try json.decode(WireProvider.self) }

    // MARK: The element

    /// Unknown actions, statuses, and symbols read; a node without a name is no provider.
    func testUnknownValuesReadAndANamelessNodeIsNone() throws {
        let alpha = try provider(
            node(status: "hibernating", actions: ["connect", "teleport", "connect"], icon: ["symbol": "rocket"], state: ["flow": ["kind": "carrier_pigeon"]]))
        XCTAssertEqual(alpha.state, .other("hibernating"))
        XCTAssertEqual(alpha.actions, [.connect: 0], "an unknown id is skipped, a repeated one taken once")
        XCTAssertEqual(alpha.icon.drawn, .box)
        XCTAssertNil(alpha.flow, "not connecting, so no flow, whatever the state carries")
        XCTAssertNil(UiProvider(["kind": "provider", "origin": "own"]))
        XCTAssertNil(UiProvider(["kind": "row", "name": "Lantern"]))
        // An action without a click this app can follow has no button.
        let odd = try provider(node(extra: ["actions": [["id": "connect", "on": ["navigate": ["elsewhere": [:]]]]]]))
        XCTAssertEqual(odd.buttons, [])
        XCTAssertEqual(try provider(node(actions: ["teleport", "connect"])).item(.connect), 1, "its place among all the actions")
    }

    func testSymbolsMapAndOnlyPNGOrSVGPicturesAreKept() {
        XCTAssertEqual(ProviderSymbol("git"), .git)
        XCTAssertEqual(ProviderSymbol("server").systemName, "server.rack")
        XCTAssertEqual(ProviderSymbol("nope"), .box)
        XCTAssertEqual(ProviderSymbol(nil), .box)
        for symbol in ProviderSymbol.allCases { XCTAssertFalse(symbol.systemName.isEmpty) }
        let png = UiIcon(symbol: nil, image: "data:image/png;base64,iVBORw0KGgo=")
        XCTAssertEqual(png.pngData, Data([0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A]))
        XCTAssertEqual(png.drawn, .box)
        let svg = UiIcon(["symbol": "key", "image": "data:image/svg+xml;base64,PHN2Zy8+"])
        XCTAssertNotNil(svg.image)
        XCTAssertNil(svg.pngData, "an SVG draws its symbol")
        XCTAssertEqual(svg.drawn, .key)
        XCTAssertNil(UiIcon(symbol: "key", image: "https://example.test/logo.png").image, "only data URLs")
        XCTAssertNil(UiIcon(symbol: "key", image: "data:text/html;base64,PGI+").image)
    }

    func testStatusLinesAndAnUnknownStatusShowsItsDetail() throws {
        func line(_ status: String, _ state: [String: JSON] = [:]) throws -> String {
            try provider(node(status: status, state: state)).statusLine
        }
        XCTAssertEqual(try line("not_connected"), "Not connected")
        XCTAssertEqual(try line("connected", ["account": "octo"]), "Connected as octo")
        XCTAssertEqual(try line("connected", ["account": "octo", "detail": "Expires in 3 days"]), "Connected as octo · Expires in 3 days")
        XCTAssertEqual(try line("connected"), "Connected")
        XCTAssertEqual(try line("error", ["detail": "The token was revoked"]), "Error · The token was revoked")
        XCTAssertEqual(try line("shared", ["detail": "From Georgi"]), "On · From Georgi")
        XCTAssertEqual(try line("off"), "Off")
        XCTAssertEqual(try line("unavailable", ["detail": "Georgi has none set up"]), "Unavailable · Georgi has none set up")
        XCTAssertEqual(try line("somewhere_new", ["detail": "Waiting for the moon"]), "Waiting for the moon")
        XCTAssertEqual(try line("somewhere_new"), "Unavailable")
        XCTAssertTrue(try provider(node(origin: "admin")).fromAdmin)
        XCTAssertFalse(try provider(node(extra: ["origin": .null])).fromAdmin, "without an origin it is the person's own")
    }

    func testButtonsAreTheKnownActionsAndAFlowCarriesItsOwnCancel() throws {
        XCTAssertEqual(try provider(node(actions: ["connect", "submit", "dance"])).buttons, [.connect])
        XCTAssertEqual(try provider(node(status: "connected", actions: ["disconnect"])).buttons, [.disconnect])
        let connecting = try provider(
            node(
                status: "connecting", actions: ["cancel"],
                state: ["flow": ["kind": "device_code", "code": "WXYZ-1234", "url": "https://example.test/device", "expires_ms": 1000]]))
        XCTAssertEqual(connecting.buttons, [])
        XCTAssertEqual(
            connecting.flow, .deviceCode(code: "WXYZ-1234", url: URL(string: "https://example.test/device")!, expiresMs: 1000))
        XCTAssertEqual(connecting.item(.cancel), 0)
        // No flow to show: Cancel stands alone.
        XCTAssertEqual(try provider(node(status: "connecting", actions: ["cancel"])).buttons, [.cancel])
        // The admin's: status only.
        XCTAssertEqual(try provider(node(status: "shared", origin: "admin", actions: ["connect"])).buttons, [])
    }

    func testFlowsTakeOnlyWebAddressesAndAnUnknownOneAsksForAnUpdate() {
        func flow(_ fields: [String: JSON]) -> ProviderFlow { ProviderFlow(.object(fields)) }
        XCTAssertEqual(
            flow(["kind": "open_url", "url": "https://example.test/authorize", "expires_ms": 5]),
            .openURL(url: URL(string: "https://example.test/authorize")!, expiresMs: 5))
        XCTAssertEqual(
            flow(["kind": "open_url", "url": "http://127.0.0.1:8123/login"]),
            .openURL(url: URL(string: "http://127.0.0.1:8123/login")!, expiresMs: nil), "loopback http is this device")
        XCTAssertEqual(
            flow(["kind": "open_url", "url": "http://localhost:9/x"]), .openURL(url: URL(string: "http://localhost:9/x")!, expiresMs: nil))
        XCTAssertEqual(flow(["kind": "open_url", "url": "http://example.test/authorize"]), .unknown("open_url"), "plain http elsewhere")
        XCTAssertEqual(flow(["kind": "device_code", "code": "C", "url": "http://10.0.0.2/device"]), .unknown("device_code"))
        XCTAssertEqual(
            flow(["kind": "secret", "label": "API key", "placeholder": "sk-…", "help_url": "https://example.test/keys"]),
            .secret(label: "API key", placeholder: "sk-…", helpURL: URL(string: "https://example.test/keys")))
        XCTAssertEqual(
            flow(["kind": "secret", "help_url": "http://example.test/keys"]), .secret(label: "Secret", placeholder: nil, helpURL: nil),
            "a help page that is not https is left out")
        XCTAssertEqual(flow(["kind": "telepathy"]), .unknown("telepathy"))
        XCTAssertEqual(flow(["kind": "device_code", "url": "https://example.test"]), .unknown("device_code"))
        XCTAssertEqual(flow(["kind": "open_url", "url": "javascript:alert(1)"]), .unknown("open_url"))
        XCTAssertEqual(Kit.constants.updateNote, "Update the app to connect this")
        XCTAssertNil(UiLink.url("https://exa mple.test"))
        XCTAssertNil(UiLink.url("ftp://example.test"))
        XCTAssertEqual(UiLink.url("HTTPS://example.test/a"), URL(string: "HTTPS://example.test/a"))
    }

    func testExpiryCountsDown() {
        let flow = ProviderFlow.deviceCode(code: "C", url: URL(string: "https://e.test")!, expiresMs: 1_000_000)
        XCTAssertEqual(flow.expiry(now: Date(timeIntervalSince1970: 1000 - 540)), "Expires in 9 min")
        XCTAssertEqual(flow.expiry(now: Date(timeIntervalSince1970: 1000 - 30)), "Expires in 30 s")
        XCTAssertEqual(flow.expiry(now: Date(timeIntervalSince1970: 1001)), "Expired")
        XCTAssertNil(ProviderFlow.secret(label: "K", placeholder: nil, helpURL: nil).expiry())
    }

    // MARK: Read-only rows

    func row(_ id: String, _ title: String, subtitle: String? = "Kind A", status: String = "shared", detail: String? = nil) -> JSON {
        var fields: [String: JSON] = ["id": .string(id), "title": .string(title), "status": .string(status)]
        if let subtitle { fields["subtitle"] = .string(subtitle) }
        if let detail { fields["detail"] = .string(detail) }
        return .object(fields)
    }

    func testMalformedRowsAreLeftOutNeverTheProvider() throws {
        let picker = try provider(node(origin: "admin", actions: [], extra: ["items": [
            row("a:1", "one"), ["id": "a:2"], row("a:3", "three", status: "hibernating", detail: "Asleep"), "not a row",
        ]]))
        XCTAssertEqual(picker.items?.map(\.id), ["a:1", "a:3"])
        XCTAssertNil(try provider(node()).items)
        XCTAssertNil(try provider(node(extra: ["items": "not a list"])).items)
        let unknown = try XCTUnwrap(picker.items?[1])
        XCTAssertNil(unknown.statusLabel, "an unknown status is its detail, with no status word")
        XCTAssertEqual(unknown.detailLine, "Asleep")
        XCTAssertEqual(picker.items?[0].statusLabel, "On")
        let dormant = try provider(node(extra: ["items": [row("x", "x", status: "dormant")]]))
        XCTAssertEqual(dormant.items?.first?.detailLine, "Unavailable")
        let theirs = try provider(node(extra: ["items": [row("e", "e", status: "own")]]))
        XCTAssertEqual(theirs.items?.first?.statusLabel, "Theirs wins")
    }

    func testGroupsFollowSubtitlesInOrderAndSearchFilters() throws {
        let rows = try XCTUnwrap(provider(node(extra: ["items": [
            row("x:a", "alpha", subtitle: "Second kind", detail: "Runs things"),
            row("s:b", "bravo", subtitle: "First kind", detail: "Writes notes"),
            row("mcp:c", "charlie", subtitle: "Second kind"),
            row("x:d", "delta", subtitle: nil),
        ]])).items)
        let groups = UiProvider.Group.groups(rows)
        XCTAssertEqual(groups.map(\.title), ["Second kind", "First kind", nil])
        XCTAssertEqual(groups[0].rows.map(\.title), ["alpha", "charlie"])
        XCTAssertEqual(UiProvider.Group.groups(rows, query: "NOTES").flatMap(\.rows).map(\.title), ["bravo"])
        XCTAssertEqual(UiProvider.Group.groups(rows, query: "second").flatMap(\.rows).map(\.title), ["alpha", "charlie"])
        XCTAssertTrue(UiProvider.Group.groups(rows, query: "zulu").isEmpty)
        XCTAssertEqual(UiProvider.Group.searchAbove, 8)
    }

    // MARK: New project's sources

    func testSourceItemsNeedACloneURLAndTheContextIsTheQueryAndCursor() {
        let items = UiSourceItems([
            "items": [
                ["id": "1", "title": "garden", "subtitle": "ana/garden", "private": true, "updated_ms": 5, "clone_url": "https://alpha.test/ana/garden.git"],
                ["id": "2", "title": "no url"],
                ["id": "3", "title": "blank", "clone_url": ""],
                ["title": "no id", "clone_url": "https://alpha.test/x.git"],
            ],
            "cursor": "next",
        ])
        XCTAssertEqual(items.items.map(\.id), ["1"])
        XCTAssertEqual(items.cursor, "next")
        XCTAssertTrue(items.items[0].private)
        XCTAssertEqual(items.items[0].updatedMs, 5)
        XCTAssertEqual(items.items[0].source, .clone("https://alpha.test/ana/garden.git", name: nil))
        XCTAssertEqual(items.items[0].source.name, "garden")
        XCTAssertNil(UiSourceItems(["items": [], "cursor": ""]).cursor)
        XCTAssertEqual(UiSourceItems.context(query: "  gar "), ["query": "gar"])
        XCTAssertEqual(UiSourceItems.context(query: "", cursor: "c2"), ["cursor": "c2"])
        XCTAssertEqual(UiSourceItems.context(query: " "), [:])
        let more = items.appending(UiSourceItems(["items": [
            ["id": "1", "title": "garden", "clone_url": "https://alpha.test/ana/garden.git"],
            ["id": "4", "title": "pond", "clone_url": "https://alpha.test/ana/pond.git"],
        ]]))
        XCTAssertEqual(more.items.map(\.id), ["1", "4"], "a row already listed is not listed twice")
        XCTAssertNil(more.cursor)
    }

    func testTheProvidersFramesAreGone() {
        var state = ChatState()
        XCTAssertEqual(state.apply(["type": "providers", "seq": 1, "version": 1, "providers": []]), [])
        XCTAssertFalse(RequestRetry.isRead(kind: "providers", action: "list"))
    }

    // MARK: People

    func instances(_ providers: [JSON]) -> [WireInstance] {
        WireInstance.list([
            "instances": [
                [
                    "name": "ana", "display_name": "Ana", "port": 8744, "web_url": "https://desk:8744",
                    "state": "ready", "worker_running": true, "endpoint_up": true, "current": true, "link": "linked",
                    "projects": [], "providers": .array(providers),
                ]
            ]
        ])
    }

    /// The admin's providers are switches (on while shared, the detail their
    /// hint); the person's own are status lines; one unreadable is left out,
    /// never the person.
    func testPeopleSwitchesComeFromProviders() throws {
        let list = instances([
            wireProvider("lantern", status: "shared", origin: "admin", actions: ["unshare"], state: ["detail": "Pending update"]),
            wireProvider("kettle", status: "off", origin: "admin", actions: ["share"], state: ["detail": "Not set up on your side"]),
            ["id": "broken"],
            wireProvider("compass", status: "connected", actions: [], state: ["account": "ana"]),
        ])
        let ana = try XCTUnwrap(list.first)
        XCTAssertEqual(ana.givenProviders.map(\.id), ["lantern", "kettle"])
        XCTAssertEqual(ana.givenProviders.map(\.switchOn), [true, false])
        XCTAssertEqual(ana.givenProviders.map(\.state.detail), ["Pending update", "Not set up on your side"])
        XCTAssertEqual(ana.otherProviders.map(\.personLine), ["Compass: connected as ana"])
    }

    func testShareSendsTheProviderAndTheSwitch() {
        XCTAssertEqual(
            SharingRequest.shareProvider(name: "ana", provider: "kettle", on: false).fields,
            ["type": "people", "action": "share", "args": ["name": "ana", "provider": "kettle", "on": false]])
        XCTAssertFalse(RequestRetry.isRead(SharingRequest.shareProvider(name: "ana", provider: "kettle", on: true).fields))
        XCTAssertEqual(
            ProviderShare(instance: "ana", provider: "kettle", name: "Kettle", on: false).title("Ana"), "Turning Kettle off for Ana")
    }

    func shareJob(_ id: String, _ state: WireJobState) -> WireJob {
        WireJob(
            id: id, kind: .instanceUpdate, instance: nil, target: "ana", step: state == .running ? "folder" : "machines",
            steps: ["image", "units", "folder", "restart", "machines"], labels: nil, step_label: nil, state: state, error: nil, started_ms: 1, ended_ms: nil, pairing: nil)
    }

    /// The switch shows what was asked while the request is out and its job
    /// runs; once the job ends, the registry as `instances` says, never a guess.
    func testASwitchFollowsItsJobThenTheRegistry() throws {
        let kettle = try decoded(wireProvider("kettle", status: "shared", origin: "admin", actions: ["unshare"]))
        let off = ProviderShare(instance: "ana", provider: "kettle", name: "Kettle", on: false)
        var switches = ProviderSwitches()
        XCTAssertEqual(switches.shown(kettle, instance: "ana", jobs: Jobs()), .init(on: true, busy: false))

        switches.asked(off)
        XCTAssertEqual(switches.shown(kettle, instance: "ana", jobs: Jobs()), .init(on: false, busy: true))
        XCTAssertEqual(switches.shown(kettle, instance: "ben", jobs: Jobs()), .init(on: true, busy: false))

        switches.began(off, job: "j1")
        XCTAssertEqual(switches.started["j1"], off)
        let running = Jobs([shareJob("j1", .running)])
        XCTAssertEqual(switches.shown(kettle, instance: "ana", jobs: running), .init(on: false, busy: true))
        switches.reread(jobs: running)
        XCTAssertNotNil(switches.pending[.init("ana", "kettle")])

        let failed = Jobs([shareJob("j1", .failed)])
        XCTAssertEqual(switches.shown(kettle, instance: "ana", jobs: failed), .init(on: true, busy: true))
        switches.reread(jobs: failed)
        XCTAssertEqual(switches.shown(kettle, instance: "ana", jobs: failed), .init(on: true, busy: false))
        let turnedOff = try decoded(wireProvider("kettle", status: "off", origin: "admin", actions: ["share"]))
        XCTAssertEqual(switches.shown(turnedOff, instance: "ana", jobs: failed), .init(on: false, busy: false))
    }

    func testARefusalLeavesTheSwitchAsTheRegistrySays() throws {
        let kettle = try decoded(wireProvider("kettle", status: "shared", origin: "admin", actions: ["unshare"]))
        let off = ProviderShare(instance: "ana", provider: "kettle", name: "Kettle", on: false)
        var switches = ProviderSwitches()
        switches.asked(off)
        switches.refused(off, "Only the admin can do that.")
        XCTAssertEqual(switches.shown(kettle, instance: "ana", jobs: Jobs()), .init(on: true, busy: false))
        XCTAssertEqual(switches.refusals["ana"], "Only the admin can do that.")
        switches.asked(off)
        XCTAssertNil(switches.refusals["ana"])
    }
}
