import Foundation
import XCTest

@testable import MuxscopeKit

/// Providers (docs/app-protocol.md, "Providers"), rendered from data alone.
final class ProvidersTests: XCTestCase {
    func provider(
        _ id: String, status: String = "not_connected", origin: String = "own", actions: [JSON] = ["connect"],
        offers: [JSON] = [], icon: JSON = ["symbol": "code"], extra: [String: JSON] = [:], state: [String: JSON] = [:]
    ) -> JSON {
        var stateFields: [String: JSON] = ["status": .string(status)]
        for (key, value) in state { stateFields[key] = value }
        var fields: [String: JSON] = [
            "id": .string(id), "name": .string(id.capitalized), "icon": icon, "origin": .string(origin),
            "state": .object(stateFields), "actions": .array(actions), "offers": .array(offers),
        ]
        for (key, value) in extra { fields[key] = value }
        return .object(fields)
    }

    func decoded(_ json: JSON) throws -> WireProvider { try json.decode(WireProvider.self) }

    // MARK: Decoding

    /// Unknown kinds, actions, statuses, and symbols decode; a provider that
    /// cannot be read is left out, never the list.
    func testUnknownValuesDecodeAndAnUnreadableProviderIsLeftOut() {
        let list = Providers(json: [
            "version": 1,
            "providers": [
                provider(
                    "alpha", status: "hibernating", actions: ["connect", "teleport"],
                    offers: [["kind": "weather", "label": "Rain"], ["kind": "project_source", "label": "Copy from Alpha"]],
                    icon: ["symbol": "rocket"], state: ["flow": ["kind": "carrier_pigeon"]]),
                ["id": "broken"],
                provider("beta"),
            ],
        ])
        XCTAssertEqual(list.all.map(\.id), ["alpha", "beta"])
        let alpha = list.all[0]
        XCTAssertEqual(alpha.status, .other("hibernating"))
        XCTAssertEqual(alpha.knownActions, [.connect])
        XCTAssertEqual(alpha.icon.drawn, .box)
        // Not connecting, so no flow, whatever the state carries.
        XCTAssertNil(alpha.flow)
        // Not connected: it offers New project nothing yet.
        XCTAssertNil(alpha.projectSource)
    }

    func testSymbolsMapAndUnknownOnesDrawAsBox() {
        XCTAssertEqual(ProviderSymbol("git"), .git)
        XCTAssertEqual(ProviderSymbol("server").systemName, "server.rack")
        XCTAssertEqual(ProviderSymbol("nope"), .box)
        XCTAssertEqual(ProviderSymbol(nil), .box)
        for symbol in ProviderSymbol.allCases { XCTAssertFalse(symbol.systemName.isEmpty) }
        let png = WireProviderIcon(symbol: nil, image: "data:image/png;base64,iVBORw0KGgo=")
        XCTAssertEqual(png.pngData, Data([0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A]))
        XCTAssertEqual(png.drawn, .box)
        XCTAssertNil(WireProviderIcon(symbol: "key", image: "data:image/svg+xml;base64,PHN2Zy8+").pngData)
    }

    // MARK: Status lines

    func testStatusLinesAndAnUnknownStatusShowsItsDetail() throws {
        func line(_ status: String, _ state: [String: JSON] = [:]) throws -> String {
            try decoded(provider("p", status: status, state: state)).statusLine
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
        XCTAssertEqual(
            try decoded(provider("lantern", status: "connected", state: ["account": "ana"])).personLine, "Lantern: connected as ana")
    }

    // MARK: Buttons and flows

    func testButtonsAreTheKnownActionsAndAFlowCarriesItsOwnCancel() throws {
        let idle = try decoded(provider("p", actions: ["connect", "connect", "share", "dance"]))
        XCTAssertEqual(idle.buttons, [.connect])
        let connected = try decoded(provider("p", status: "connected", actions: ["disconnect"]))
        XCTAssertEqual(connected.buttons, [.disconnect])
        let connecting = try decoded(
            provider(
                "p", status: "connecting", actions: ["cancel"],
                state: ["flow": ["kind": "device_code", "code": "WXYZ-1234", "url": "https://example.test/device", "expires_ms": 1000]]))
        XCTAssertEqual(connecting.buttons, [])
        XCTAssertEqual(
            connecting.flow, .deviceCode(code: "WXYZ-1234", url: URL(string: "https://example.test/device")!, expiresMs: 1000))
        // No flow to show: Cancel stands alone.
        let bare = try decoded(provider("p", status: "connecting", actions: ["cancel"]))
        XCTAssertEqual(bare.buttons, [.cancel])
        // The admin's: status only.
        let given = try decoded(provider("p", status: "shared", origin: "admin", actions: ["connect", "share"]))
        XCTAssertEqual(given.buttons, [])
    }

    func testFlowsAndAnUnknownOneAsksForAnUpdate() {
        func flow(_ fields: [String: JSON]) -> ProviderFlow {
            var all: [String: JSON] = ["kind": .null]
            for (key, value) in fields { all[key] = value }
            return ProviderFlow(try! JSON.object(all).decode(WireProviderFlow.self))
        }
        XCTAssertEqual(
            flow(["kind": "open_url", "url": "https://example.test/authorize", "expires_ms": 5]),
            .openURL(url: URL(string: "https://example.test/authorize")!, expiresMs: 5))
        XCTAssertEqual(
            flow(["kind": "secret", "label": "API key", "placeholder": "sk-…", "help_url": "https://example.test/keys"]),
            .secret(label: "API key", placeholder: "sk-…", helpURL: URL(string: "https://example.test/keys")))
        XCTAssertEqual(flow(["kind": "secret"]), .secret(label: "Secret", placeholder: nil, helpURL: nil))
        XCTAssertEqual(flow(["kind": "telepathy"]), .unknown("telepathy"))
        // A known kind without what it needs, or with an address that is not the web's.
        XCTAssertEqual(flow(["kind": "device_code", "url": "https://example.test"]), .unknown("device_code"))
        XCTAssertEqual(flow(["kind": "open_url", "url": "javascript:alert(1)"]), .unknown("open_url"))
        XCTAssertEqual(ProviderFlow.updateNote, "Update the app to connect this")
    }

    func testExpiryCountsDown() {
        let flow = ProviderFlow.deviceCode(code: "C", url: URL(string: "https://e.test")!, expiresMs: 1_000_000)
        XCTAssertEqual(flow.expiry(now: Date(timeIntervalSince1970: 1000 - 540)), "Expires in 9 min")
        XCTAssertEqual(flow.expiry(now: Date(timeIntervalSince1970: 1000 - 30)), "Expires in 30 s")
        XCTAssertEqual(flow.expiry(now: Date(timeIntervalSince1970: 1001)), "Expired")
        XCTAssertNil(ProviderFlow.secret(label: "K", placeholder: nil, helpURL: nil).expiry())
    }

    // MARK: Project sources

    func testProjectSourcesAreTheConnectedOnesOffers() throws {
        let list = Providers(json: [
            "version": 1,
            "providers": [
                provider(
                    "alpha", status: "connected", actions: ["disconnect"],
                    offers: [["kind": "git_host", "hosts": ["alpha.test"]], ["kind": "project_source", "label": "Copy from Alpha"]]),
                provider("beta", status: "not_connected", offers: [["kind": "project_source", "label": "Copy from Beta"]]),
                provider("gamma", status: "connected", offers: [["kind": "project_source"]]),
                provider("delta", status: "connected", offers: [["kind": "git_host", "hosts": []]]),
            ],
        ])
        XCTAssertEqual(list.projectSources.map(\.provider), ["alpha", "gamma"])
        XCTAssertEqual(list.projectSources.map(\.label), ["Copy from Alpha", "Gamma"])

        let items = ProviderItems([
            "items": [
                ["id": "1", "title": "garden", "subtitle": "ana/garden", "private": true, "updated_ms": 5, "clone_url": "https://alpha.test/ana/garden.git"],
                ["id": "2", "title": "no url"],
                ["id": "3", "title": "blank", "clone_url": ""],
            ],
            "cursor": "next",
        ])
        XCTAssertEqual(items.items.map(\.id), ["1"])
        XCTAssertEqual(items.cursor, "next")
        XCTAssertEqual(items.items[0].source, .clone("https://alpha.test/ana/garden.git", name: nil))
        XCTAssertEqual(items.items[0].source.name, "garden")
    }

    // MARK: Requests

    func testRequests() {
        XCTAssertEqual(ProviderRequest.list.fields, ["type": "providers", "action": "list"])
        XCTAssertEqual(
            ProviderRequest.connect("alpha").fields,
            ["type": "providers", "action": "call", "args": ["provider": "alpha", "action": "connect"]])
        XCTAssertEqual(
            ProviderRequest.submit("alpha", secret: "s3cret").fields["args"],
            ["provider": "alpha", "action": "submit", "args": ["secret": "s3cret"]])
        XCTAssertEqual(
            ProviderRequest.items("alpha", query: "  gar ").fields["args"],
            ["provider": "alpha", "action": "list", "args": ["offer": "project_source", "query": "gar"]])
        XCTAssertEqual(
            ProviderRequest.items("alpha").fields["args"], ["provider": "alpha", "action": "list", "args": ["offer": "project_source"]])
        XCTAssertEqual(ProviderRequest.items("alpha").timeout, 35)
        XCTAssertEqual(ProviderRequest.cancel("alpha").timeout, 15)
        XCTAssertTrue(RequestRetry.isRead(ProviderRequest.list.fields))
        // A call is never asked again, a list of items included.
        XCTAssertFalse(RequestRetry.isRead(ProviderRequest.items("alpha").fields))
        XCTAssertFalse(RequestRetry.isRead(ProviderRequest.connect("alpha").fields))
    }

    // MARK: State and events

    func testTheFeatureAndTheEventFollowSequence() {
        var state = ChatState()
        func features(_ providers: JSON) -> JSON {
            ["personal_hub": false, "narration": false, "narration_rewrite": false, "voice_max_seconds": 900, "providers": providers]
        }
        _ = state.apply(["type": "welcome", "epoch": "e", "seq": 0, "device": "d", "features": features(1)])
        XCTAssertEqual(state.providersVersion, 1)
        _ = state.apply(["type": "welcome", "epoch": "e", "seq": 0, "device": "d", "features": features(.null)])
        XCTAssertEqual(state.providersVersion, 0, "a server without the layer hides it")

        let first: JSON = ["type": "providers", "seq": 5, "version": 1, "providers": [provider("alpha", status: "connecting")]]
        guard case .providers(let list) = state.apply(first).first else { return XCTFail("no providers") }
        XCTAssertEqual(list.all.map(\.status), [.connecting])
        XCTAssertEqual(list.version, 1)
        // A replayed one is ignored by its seq.
        XCTAssertEqual(state.apply(first), [])
        XCTAssertEqual(
            state.apply(["type": "providers", "seq": 4, "version": 1, "providers": [provider("alpha", status: "connected")]]), [])
        guard
            case .providers(let next) = state.apply(
                ["type": "providers", "seq": 6, "version": 1, "providers": [provider("alpha", status: "connected")]]
            ).first
        else { return XCTFail("no providers") }
        XCTAssertEqual(next["alpha"]?.status, .connected)
    }

    func testTheResultIsARequestResult() {
        var state = ChatState()
        let effects = state.apply([
            "type": "providers_result", "request": "r1", "action": "call", "ok": false, "message": "Busy connecting already",
        ])
        XCTAssertEqual(effects, [.result(RequestResult(request: "r1", ok: false, message: "Busy connecting already"))])
    }

    // MARK: People

    func instances(_ providers: [JSON]) -> [WireInstance] {
        WireInstance.list([
            "instances": [
                [
                    "name": "ana", "display_name": "Ana", "uid": 1001, "port": 8744, "web_url": "https://desk:8744",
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
            provider("lantern", status: "shared", origin: "admin", actions: ["unshare"], state: ["detail": "Pending update"]),
            provider("kettle", status: "off", origin: "admin", actions: ["share"], state: ["detail": "Not set up on your side"]),
            ["id": "broken"],
            provider("compass", status: "connected", actions: [], state: ["account": "ana"]),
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
            id: id, kind: .instanceUpdate, instance: nil, target: "ana", step: state == .running ? "copy" : "installed",
            steps: ["copy", "setup", "restart", "installed"], state: state, error: nil, started_ms: 1, ended_ms: nil, pairing: nil)
    }

    /// The switch shows what was asked while the request is out and its job
    /// runs; once the job ends, the registry as `instances` says, never a guess.
    func testASwitchFollowsItsJobThenTheRegistry() throws {
        let kettle = try decoded(provider("kettle", status: "shared", origin: "admin", actions: ["unshare"]))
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
        let turnedOff = try decoded(provider("kettle", status: "off", origin: "admin", actions: ["share"]))
        XCTAssertEqual(switches.shown(turnedOff, instance: "ana", jobs: failed), .init(on: false, busy: false))
    }

    func testARefusalLeavesTheSwitchAsTheRegistrySays() throws {
        let kettle = try decoded(provider("kettle", status: "shared", origin: "admin", actions: ["unshare"]))
        let off = ProviderShare(instance: "ana", provider: "kettle", name: "Kettle", on: false)
        var switches = ProviderSwitches()
        switches.asked(off)
        switches.refused(off, "Run `muxscope instance update` in a terminal once: sudo asks for a password.")
        XCTAssertEqual(switches.shown(kettle, instance: "ana", jobs: Jobs()), .init(on: true, busy: false))
        XCTAssertEqual(switches.refusals["ana"], "Run `muxscope instance update` in a terminal once: sudo asks for a password.")
        switches.asked(off)
        XCTAssertNil(switches.refusals["ana"])
    }
}
