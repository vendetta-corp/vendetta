import Foundation
import XCTest

@testable import MuxscopeKit

/// Rows beneath a provider (docs/app-protocol.md, "Providers", `items`) and
/// People's requests for them, read from data alone.
final class ProviderEntriesTests: XCTestCase {
    func row(
        _ id: String, _ title: String, subtitle: String? = "Kind A", status: String = "off", detail: String? = nil,
        everyone: Bool? = nil, reload: Bool? = nil, actions: [JSON] = ["share", "share_all"]
    ) -> JSON {
        var fields: [String: JSON] = [
            "id": .string(id), "title": .string(title), "status": .string(status), "actions": .array(actions),
        ]
        if let subtitle { fields["subtitle"] = .string(subtitle) }
        if let detail { fields["detail"] = .string(detail) }
        if let everyone { fields["everyone"] = .bool(everyone) }
        if let reload { fields["reload"] = .bool(reload) }
        return .object(fields)
    }

    func provider(_ id: String = "picker", items: JSON?, actions: [JSON] = []) -> JSON {
        var fields: [String: JSON] = [
            "id": .string(id), "name": "Picker", "icon": ["symbol": "box"], "origin": "admin",
            "state": ["status": "shared", "detail": "2 shared"], "actions": .array(actions), "offers": [],
        ]
        if let items { fields["items"] = items }
        return .object(fields)
    }

    func instance(_ name: String, providers: [JSON]) -> JSON {
        [
            "name": .string(name), "display_name": .string(name.capitalized), "port": 8800, "web_url": "https://h:8800",
            "state": "ready", "worker_running": true, "endpoint_up": true, "current": true, "link": "linked",
            "projects": [], "providers": .array(providers),
        ]
    }

    // MARK: Decoding

    func testMalformedRowsAreLeftOutNeverTheProvider() throws {
        let list = Providers(json: [
            "version": 2,
            "providers": [
                provider(items: [
                    row("a:1", "one"),
                    ["id": "a:2"],
                    row("a:3", "three", status: "hibernating", detail: "Asleep"),
                    "not a row",
                ]),
                provider("plain", items: nil),
                provider("odd", items: "not a list"),
            ],
        ])
        XCTAssertEqual(list.all.map(\.id), ["picker", "plain", "odd"])
        XCTAssertEqual(list.all[0].rows.map(\.id), ["a:1", "a:3"])
        XCTAssertNil(list.all[1].items)
        XCTAssertNil(list.all[2].items)
        // An unknown status is its detail, with no status word.
        let unknown = list.all[0].rows[1]
        XCTAssertNil(unknown.statusLabel)
        XCTAssertEqual(unknown.detailLine, "Asleep")
        XCTAssertEqual(try row("x", "x", status: "dormant").decode(WireProviderEntry.self).detailLine, "Unavailable")
    }

    func testSwitchesComeFromActionsAndEveryoneLocksThemOn() throws {
        let off = try row("a", "a", actions: ["share", "share_all", "teleport"]).decode(WireProviderEntry.self)
        XCTAssertEqual(off.knownActions, [.share, .shareAll])
        XCTAssertEqual(off.switchOn, false)
        XCTAssertEqual(off.everyoneOn, false)
        XCTAssertFalse(off.locked)

        let on = try row("b", "b", status: "shared", actions: ["unshare", "share_all"]).decode(WireProviderEntry.self)
        XCTAssertEqual(on.switchOn, true)
        XCTAssertEqual(on.statusLabel, "On")

        let everyone = try row("c", "c", status: "shared", everyone: true, actions: ["unshare_all"]).decode(WireProviderEntry.self)
        XCTAssertEqual(everyone.switchOn, true)
        XCTAssertTrue(everyone.locked)
        XCTAssertEqual(everyone.everyoneOn, true)

        // Picked, then unavailable: on, so it can be turned off.
        let gone = try row("d", "d", status: "unavailable", detail: "Unreadable", actions: ["unshare"]).decode(WireProviderEntry.self)
        XCTAssertEqual(gone.switchOn, true)
        XCTAssertNil(gone.everyoneOn)

        let theirs = try row("e", "e", status: "own", actions: ["unshare", "share_all"]).decode(WireProviderEntry.self)
        XCTAssertEqual(theirs.statusLabel, "Theirs wins")

        let none = try row("f", "f", status: "unavailable", actions: []).decode(WireProviderEntry.self)
        XCTAssertNil(none.switchOn)
        XCTAssertNil(none.everyoneOn)
    }

    func testGroupsFollowSubtitlesInOrderAndSearchFilters() throws {
        let rows = try [
            row("x:a", "alpha", subtitle: "Second kind", detail: "Runs things", reload: true),
            row("s:b", "bravo", subtitle: "First kind", detail: "Writes notes"),
            row("mcp:c", "charlie", subtitle: "Second kind", reload: false),
            row("x:d", "delta", subtitle: nil),
        ].map { try $0.decode(WireProviderEntry.self) }
        let groups = ProviderEntryGroup.groups(rows)
        XCTAssertEqual(groups.map(\.title), ["Second kind", "First kind", nil])
        XCTAssertEqual(groups[0].rows.map(\.title), ["alpha", "charlie"])
        XCTAssertEqual(ProviderEntryGroup.groups(rows, query: "NOTES").flatMap(\.rows).map(\.title), ["bravo"])
        XCTAssertEqual(ProviderEntryGroup.groups(rows, query: "second").flatMap(\.rows).map(\.title), ["alpha", "charlie"])
        XCTAssertTrue(ProviderEntryGroup.groups(rows, query: "zulu").isEmpty)
        XCTAssertEqual(ProviderEntryGroup.searchAbove, 8)
        // Only the row's own flag asks, never its ID.
        XCTAssertTrue(rows[0].asksReload)
        XCTAssertFalse(rows[1].asksReload)
        XCTAssertFalse(rows[2].asksReload)
    }

    func testInstancesCarryMachinesSharedAndRowProvidersApart() {
        let value: JSON = [
            "instances": [
                instance("ana", providers: [
                    ["id": "given", "name": "Given", "icon": [:], "origin": "admin", "state": ["status": "shared"],
                     "actions": ["unshare"], "offers": []],
                    provider(items: [row("a:1", "one"), ["broken": true]], actions: ["reload"]),
                    ["id": "theirs", "name": "Theirs", "icon": [:], "origin": "own", "state": ["status": "connected"],
                     "actions": [], "offers": []],
                ])
            ],
            "machines_shared": provider(items: [row("a:1", "one", actions: ["share"])]),
        ]
        let result = WireInstancesResult.read(value)
        let list = result.instances
        XCTAssertEqual(list.count, 1)
        XCTAssertEqual(list[0].givenProviders.map(\.id), ["given"])
        XCTAssertEqual(list[0].otherProviders.map(\.id), ["theirs"])
        XCTAssertEqual(list[0].itemProviders.map(\.id), ["picker"])
        XCTAssertEqual(list[0].itemProviders[0].rows.map(\.id), ["a:1"])
        XCTAssertTrue(list[0].itemProviders[0].reloads)
        XCTAssertEqual(ProviderAction.reload.title, "Reload their sessions")
        XCTAssertEqual(result.machines_shared?.rows.first?.everyoneOn, nil)
        XCTAssertNil(WireInstancesResult.read(["instances": []]).machines_shared)
        XCTAssertNil(WireInstancesResult.read(["instances": [], "machines_shared": ["id": "broken"]]).machines_shared)
    }

    // MARK: Requests

    func testShareItemEveryoneAndReloadRequests() {
        let one = ProviderEntryShare(instance: "ana", provider: "picker", item: "mcp:a", on: true, reload: true)
        XCTAssertEqual(
            one.request.fields,
            [
                "type": "people", "action": "share",
                "args": ["name": "ana", "provider": "picker", "item": "mcp:a", "on": true, "reload": true],
            ])
        let off = ProviderEntryShare(instance: WireInstance.machines, provider: "picker", item: "s:b", on: false)
        XCTAssertEqual(
            off.request.fields,
            ["type": "people", "action": "share", "args": ["name": "_machines", "provider": "picker", "item": "s:b", "on": false]])
        let everyone = ProviderEntryShare(instance: nil, provider: "picker", item: "s:b", on: true)
        XCTAssertEqual(
            everyone.request.fields,
            ["type": "people", "action": "share", "args": ["provider": "picker", "item": "s:b", "everyone": true, "on": true]])
        XCTAssertEqual(SharingRequest.reload(name: "ana").fields, ["type": "people", "action": "reload", "args": ["name": "ana"]])
    }

    func testSwitchesShowWhatWasAskedUntilSettled() throws {
        let row = try self.row("s:b", "b", actions: ["share", "share_all"]).decode(WireProviderEntry.self)
        var switches = ProviderEntrySwitches()
        XCTAssertEqual(switches.shown(row, instance: "ana", provider: "picker").on, false)
        let share = ProviderEntryShare(instance: "ana", provider: "picker", item: "s:b", on: true)
        switches.asked(share)
        XCTAssertEqual(switches.shown(row, instance: "ana", provider: "picker").on, true)
        XCTAssertTrue(switches.shown(row, instance: "ana", provider: "picker").busy)
        // Another person's switch is untouched.
        XCTAssertFalse(switches.shown(row, instance: "boris", provider: "picker").busy)
        switches.settled(share)
        XCTAssertEqual(switches.shown(row, instance: "ana", provider: "picker").on, false)

        let all = ProviderEntryShare(instance: nil, provider: "picker", item: "s:b", on: true)
        switches.asked(all)
        XCTAssertEqual(switches.shownEveryone(row, provider: "picker").on, true)
        // Everyone's change makes every person's switch wait.
        XCTAssertTrue(switches.shown(row, instance: "boris", provider: "picker").busy)
    }

    func testReloadSummary() {
        XCTAssertEqual(
            reloadSummary(["name": "ana", "sessions": [
                ["key": "1", "state": "reloaded"], ["key": "2", "state": "pending"], ["key": "3", "state": "pending"],
                ["key": "4", "state": "by_hand"], ["key": "5", "state": "warped"],
            ]]),
            "1 reloaded · 2 reload when idle · 1 started by hand, told to restart · 1 warped")
        XCTAssertEqual(reloadSummary(["name": "ana", "sessions": []]), "No running conversations to reload")
    }
}
