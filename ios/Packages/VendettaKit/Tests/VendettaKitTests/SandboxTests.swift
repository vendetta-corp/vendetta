import Foundation
import XCTest

@testable import VendettaKit

/// Agents in project sandboxes (docs/sandboxes.md) and the worker's refusals for them.
final class SandboxTests: XCTestCase {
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

    func testAChatNamesItsSandboxAndFollowsItsState() throws {
        XCTAssertNil(chat().sandbox)
        XCTAssertEqual(chat(["sandbox": groceries]).sandbox, WireAgentSandbox(name: "groceries", state: .running))
        var state = ChatState()
        _ = state.apply(["type": "topic", "seq": 1, "topic": topic(["sandbox": groceries])])
        XCTAssertEqual(state.topics["t1"]?.sandbox?.state, .running)
        _ = state.apply([
            "type": "topic", "seq": 2, "topic": topic(["sandbox": ["name": "groceries", "state": "unreachable"]]),
        ])
        XCTAssertEqual(state.topics["t1"]?.sandbox?.state, .unreachable)
        // Saved with the chat, for a resumed connection that sends no topics.
        let saved = try JSONDecoder().decode(ChatState.self, from: JSONEncoder().encode(state))
        XCTAssertEqual(saved.topics["t1"]?.sandbox, WireAgentSandbox(name: "groceries", state: .unreachable))
        // A chat saved without one is local.
        let old = try JSONDecoder().decode(
            Topic.self, from: Data(#"{"id":"t","title":"a","state":"idle","master":false,"read":0,"createdMs":0}"#.utf8))
        XCTAssertNil(old.sandbox)
    }

    func testOnlyARunningSandboxShowsUndimmedAndWithoutAState() {
        let running = WireAgentSandbox(name: "groceries", state: .running)
        XCTAssertFalse(running.dimmed)
        XCTAssertNil(running.stateLabel)
        XCTAssertEqual(running.accessibilityLabel, "In the groceries sandbox")
        for (state, label) in [(WireSandboxState.stopped, "stopped"), (.unreachable, "unreachable"), (.unavailable, "unavailable"), (.updating, "updating")] {
            let sandbox = WireAgentSandbox(name: "groceries", state: state)
            XCTAssertTrue(sandbox.dimmed)
            XCTAssertEqual(sandbox.stateLabel, label)
            XCTAssertEqual(sandbox.accessibilityLabel, "In the groceries sandbox, \(label)")
        }
    }

    func testAHistoryEntryCarriesItsSandboxAndFollowsItsChat() throws {
        let wire = try JSON.object([
            "id": "h1", "title": "cart", "provider": "claude", "project": "groceries", "state": "exited",
            "updated_ms": 0, "topic": "t1", "conversation_key": "k1", "kept": false, "muted": false, "ephemeral": false,
            "sandbox": ["name": "groceries", "state": "stopped"],
        ]).decode(WireHistoryEntry.self)
        let entry = HistoryEntry(wire: wire)
        XCTAssertEqual(entry.sandbox?.state, .stopped)
        // The chat's topic events are newer than the history read.
        XCTAssertEqual(entry.following(chat(["sandbox": groceries])).sandbox?.state, .running)
        XCTAssertEqual(entry.following(nil).sandbox?.state, .stopped)
    }

    func testOverviewAgentsInASandboxHaveNoHostPane() throws {
        let agent: JSON = [
            "id": "a", "title": "A", "provider": "claude", "project": "groceries", "state": "running", "detail": "",
            "updated_ms": 1, "conversation_key": "k", "kept": false, "muted": false, "ephemeral": false, "pid": 0, "pane": "", "session": "",
            "sandbox": ["name": "groceries", "state": "running"],
        ]
        let parsed = try agent.decode(WireOverviewAgent.self)
        XCTAssertEqual(parsed.sandbox?.name, "groceries")
    }

    func testARefusedRequestSaysWhyAndIsNeverUncertain() {
        var state = ChatState()
        let effects = state.apply(
            frame(
                #"{"type":"agents_result","request":"r1","ok":false,"uncertain":true,"reason":"sandbox_stopped","message":"groceries is stopped. Start it, or resume the conversation."}"#
            ))
        guard case .result(let result) = effects.first else { return XCTFail("\(effects)") }
        XCTAssertEqual(result.refusal, .stopped)
        XCTAssertFalse(result.uncertain)
        XCTAssertEqual(result.message, "groceries is stopped. Start it, or resume the conversation.")
        for (type, reason, refusal) in [
            ("schedule_result", "sandbox_unsupported", WireRefusal.unsupported),
            ("task_result", "sandbox_unreachable", .unreachable),
            ("page_result", "sandbox_unavailable", .unavailable),
            ("timer_result", "sandbox_stopped", .stopped),
            ("agents_result", "sandbox_updating", .updating),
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
        // An unknown reason is not a sandbox's.
        guard case .result(let other) = state.apply(
            frame(#"{"type":"agents_result","request":"r3","ok":false,"reason":"other","message":"No"}"#)).first
        else { return XCTFail() }
        XCTAssertNil(other.refusal)
    }

    func testARefusedSendSaysWhyAndIsNotOfferedAgain() {
        var state = ChatState()
        _ = state.apply(["type": "topic", "seq": 1, "topic": topic(["sandbox": ["name": "groceries", "state": "stopped"]])])
        state.addOutgoing(clientId: "c1", topic: "t1", text: "buy milk")
        state.addOutgoing(clientId: "c2", topic: "t1", text: "and eggs")
        _ = state.apply(
            frame(
                #"{"type":"send_failed","client_id":"c1","reason":"sandbox_stopped","message":"groceries is stopped."}"#))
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
