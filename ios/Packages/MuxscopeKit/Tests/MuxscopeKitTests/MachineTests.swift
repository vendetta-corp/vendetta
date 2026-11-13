import Foundation
import XCTest

@testable import MuxscopeKit

/// Agents in project machines (docs/machines.md) and the worker's refusals for them.
final class MachineTests: XCTestCase {
    let groceries: JSON = ["name": "groceries", "state": "running"]

    func topic(_ fields: [String: JSON] = [:]) -> JSON {
        var topic: [String: JSON] = [
            "id": "t1", "title": "cart", "state": "idle", "group": "g", "master": false, "manager": false, "read": "0",
            "created_ms": 0, "muted": false, "kept": false, "ephemeral": false, "reload_pending": false,
        ]
        for (key, value) in fields { topic[key] = value }
        return .object(topic)
    }

    func chat(_ fields: [String: JSON] = [:]) -> Topic { Topic(wire: try! topic(fields).decode(WireTopic.self)) }

    func testAChatNamesItsMachineAndFollowsItsState() throws {
        XCTAssertNil(chat().machine)
        XCTAssertEqual(chat(["machine": groceries]).machine, WireAgentMachine(name: "groceries", state: .running))
        var state = ChatState()
        _ = state.apply(["type": "topic", "seq": 1, "topic": topic(["machine": groceries])])
        XCTAssertEqual(state.topics["t1"]?.machine?.state, .running)
        _ = state.apply([
            "type": "topic", "seq": 2, "topic": topic(["machine": ["name": "groceries", "state": "unreachable"]]),
        ])
        XCTAssertEqual(state.topics["t1"]?.machine?.state, .unreachable)
        // Saved with the chat, for a resumed connection that sends no topics.
        let saved = try JSONDecoder().decode(ChatState.self, from: JSONEncoder().encode(state))
        XCTAssertEqual(saved.topics["t1"]?.machine, WireAgentMachine(name: "groceries", state: .unreachable))
        // A chat saved without one is local.
        let old = try JSONDecoder().decode(
            Topic.self, from: Data(#"{"id":"t","title":"a","state":"idle","master":false,"read":0,"createdMs":0}"#.utf8))
        XCTAssertNil(old.machine)
    }

    func testOnlyARunningMachineShowsUndimmedAndWithoutAState() {
        let running = WireAgentMachine(name: "groceries", state: .running)
        XCTAssertFalse(running.dimmed)
        XCTAssertNil(running.stateLabel)
        XCTAssertEqual(running.accessibilityLabel, "In machine groceries")
        for (state, label) in [(WireMachineState.stopped, "stopped"), (.unreachable, "unreachable"), (.unavailable, "unavailable")] {
            let machine = WireAgentMachine(name: "groceries", state: state)
            XCTAssertTrue(machine.dimmed)
            XCTAssertEqual(machine.stateLabel, label)
            XCTAssertEqual(machine.accessibilityLabel, "In machine groceries, \(label)")
        }
    }

    func testAHistoryEntryCarriesItsMachineAndFollowsItsChat() throws {
        let wire = try JSON.object([
            "id": "h1", "title": "cart", "provider": "claude", "project": "groceries", "state": "exited",
            "updated_ms": 0, "topic": "t1", "conversation_key": "k1", "kept": false, "ephemeral": false,
            "machine": ["name": "groceries", "state": "stopped"],
        ]).decode(WireHistoryEntry.self)
        let entry = HistoryEntry(wire: wire)
        XCTAssertEqual(entry.machine?.state, .stopped)
        // The chat's topic events are newer than the history read.
        XCTAssertEqual(entry.following(chat(["machine": groceries])).machine?.state, .running)
        XCTAssertEqual(entry.following(nil).machine?.state, .stopped)
    }

    func testOverviewAgentsAndCanvasWindowsInAMachineHaveNoHostPane() throws {
        let agent: JSON = [
            "id": "a", "title": "A", "provider": "claude", "project": "groceries", "state": "running", "detail": "",
            "updated_ms": 1, "conversation_key": "k", "kept": false, "ephemeral": false, "pid": 0, "pane": "", "session": "",
            "machine": ["name": "groceries", "state": "running"],
        ]
        let overview: JSON = [
            "as_of_ms": 0, "attention": [], "running": [agent], "ready": [], "ended": [],
            "projects": [], "schedules": ["available": true, "worker_running": true, "paused": 0, "next": [], "problems": []],
            "tasks": ["available": false, "timezone": "UTC", "pending": 0, "items": []],
        ]
        let parsed = try XCTUnwrap(Overview.parse(overview))
        XCTAssertEqual(parsed.wire.running[0].machine?.name, "groceries")
        // A running machine's agent has a screen, as the server says, though
        // it has no pid or host pane; a stopped one's does not.
        let canvas = try XCTUnwrap(
            Board.parse([
                "as_of_ms": 5,
                "windows": [
                    [
                        "key": "k1", "title": "One", "provider": "claude", "project": "groceries", "state": "running",
                        "detail": "", "updated_ms": 1, "conversation_key": "k1", "kept": false, "ephemeral": false, "topic": "t1",
                        "x": 0, "y": 3, "w": 80, "h": 24, "terminal": true, "pid": 0, "pane": "",
                        "machine": ["name": "groceries", "state": "running"],
                    ],
                    [
                        "key": "k2", "title": "Two", "provider": "claude", "project": "groceries", "state": "exited",
                        "detail": "", "updated_ms": 1, "conversation_key": "k2", "kept": false, "ephemeral": false, "topic": "t2",
                        "x": 90, "y": 3, "w": 80, "h": 24, "terminal": false, "exited": true,
                        "machine": ["name": "groceries", "state": "stopped"],
                    ],
                ],
                "frames": [["project": "groceries", "state": "running", "color": 0, "x": -2, "y": 0, "w": 180, "h": 28]],
            ]))
        XCTAssertEqual(canvas.windows.map(\.machine?.state), [.running, .stopped])
        XCTAssertEqual(Board.pollOrder(
                canvas.windows, camera: CanvasCamera(x: 0, y: 0, zoom: 0.5), viewport: CanvasSize(w: 2000, h: 2000)), ["t1"])
    }

    func testARefusedRequestSaysWhyAndIsNeverUncertain() {
        var state = ChatState()
        let effects = state.apply(
            frame(
                #"{"type":"agents_result","request":"r1","ok":false,"uncertain":true,"reason":"machine_stopped","message":"groceries is stopped. Start it, or resume the conversation."}"#
            ))
        guard case .result(let result) = effects.first else { return XCTFail("\(effects)") }
        XCTAssertEqual(result.refusal, .stopped)
        XCTAssertFalse(result.uncertain)
        XCTAssertEqual(result.message, "groceries is stopped. Start it, or resume the conversation.")
        for (type, reason, refusal) in [
            ("schedule_result", "machine_unsupported", WireRefusal.unsupported),
            ("task_result", "machine_unreachable", .unreachable),
            ("page_result", "machine_unavailable", .unavailable),
            ("timer_result", "machine_stopped", .stopped),
        ] {
            let effects = state.apply(
                frame(#"{"type":"\#(type)","request":"r","ok":false,"reason":"\#(reason)","message":"No."}"#))
            guard case .result(let result) = effects.first else { return XCTFail("\(type): \(effects)") }
            XCTAssertEqual(result.refusal, refusal, type)
            XCTAssertEqual(result.message, "No.", type)
        }
        // Without a reason it is an ordinary failure, uncertain when it says so.
        guard case .result(let plain) = state.apply(
            frame(#"{"type":"agents_result","request":"r2","ok":false,"uncertain":true,"message":"Lost"}"#)).first
        else { return XCTFail() }
        XCTAssertNil(plain.refusal)
        XCTAssertTrue(plain.uncertain)
        // An unknown reason is not a machine's.
        guard case .result(let other) = state.apply(
            frame(#"{"type":"agents_result","request":"r3","ok":false,"reason":"other","message":"No"}"#)).first
        else { return XCTFail() }
        XCTAssertNil(other.refusal)
    }

    func testARefusedSendSaysWhyAndIsNotOfferedAgain() {
        var state = ChatState()
        _ = state.apply(["type": "topic", "seq": 1, "topic": topic(["machine": ["name": "groceries", "state": "stopped"]])])
        state.addOutgoing(clientId: "c1", topic: "t1", text: "buy milk")
        state.addOutgoing(clientId: "c2", topic: "t1", text: "and eggs")
        _ = state.apply(
            frame(
                #"{"type":"send_failed","client_id":"c1","reason":"machine_stopped","message":"groceries is stopped."}"#))
        _ = state.apply(frame(#"{"type":"send_failed","client_id":"c2","message":"Unknown topic"}"#))
        let refused = state.messages["t1"]?.first { $0.clientId == "c1" }
        XCTAssertEqual(refused?.delivery, .failed)
        XCTAssertEqual(refused?.error, "groceries is stopped.")
        XCTAssertEqual(refused?.refusal, .stopped)
        XCTAssertEqual(refused?.offersSendAgain, false)
        let failed = state.messages["t1"]?.first { $0.clientId == "c2" }
        XCTAssertNil(failed?.refusal)
        XCTAssertEqual(failed?.offersSendAgain, true)
    }
}
