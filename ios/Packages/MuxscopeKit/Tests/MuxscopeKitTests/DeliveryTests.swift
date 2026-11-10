import XCTest

@testable import MuxscopeKit

/// A message the owner sends is never lost to a dropped connection: one
/// nothing confirmed becomes failed for the owner to send again, and the
/// server's own copy of it always wins over a failure this device feared.
final class DeliveryTests: XCTestCase {
    func voiceNote(_ state: inout ChatState, client: String) {
        state.addOutgoing(
            clientId: client, topic: "t1", text: "", kind: .voice,
            blobs: [Blob(id: "local-\(client)-0", mime: "audio/mp4", size: 3, duration: 2)])
    }

    func echo(_ client: String, id: String, seq: Int) -> JSON {
        messageEvent(
            seq,
            [
                "id": .string(id), "topic": "t1", "from": "owner", "ts": 5, "kind": "voice", "client_id": .string(client),
                "blobs": [["id": .string("b\(id)"), "mime": "audio/mp4", "size": 3]],
            ])
    }

    func testASendNothingConfirmedFailsForTheOwnerToRetry() {
        var state = ChatState()
        voiceNote(&state, client: "c1")
        state.upsert(Message(id: "9", topic: "t1", from: .agent, ts: 1, text: "hi"))
        var accepted = Message(id: "8", topic: "t1", from: .owner, ts: 0, text: "earlier", clientId: "c0")
        accepted.delivery = .accepted
        state.upsert(accepted)
        XCTAssertEqual(state.sent(clientId: "c1", in: "t1")?.delivery, .sending)
        XCTAssertEqual(state.failUnconfirmed(), ["c1"])
        let failed = state.sent(clientId: "c1", in: "t1")
        XCTAssertEqual(failed?.delivery, .failed)
        XCTAssertEqual(failed?.error, ChatState.unconfirmed)
        XCTAssertEqual(failed?.blobs.map(\.id), ["local-c1-0"], "its audio stays with it")
        XCTAssertEqual(state.sent(clientId: "c0", in: "t1")?.delivery, .accepted)
        XCTAssertNil(state.find("t1", id: "9")?.delivery)
        XCTAssertEqual(state.failUnconfirmed(), [], "nothing is failed twice")
    }

    func testTheServersCopyClearsAFailureTheDeviceFeared() {
        var state = ChatState()
        voiceNote(&state, client: "c1")
        state.failUnconfirmed()
        // The server had it after all: a reconnect brings its copy.
        _ = state.apply(echo("c1", id: "300", seq: 1))
        let delivered = state.sent(clientId: "c1", in: "t1")
        XCTAssertEqual(delivered?.id, "300")
        XCTAssertEqual(delivered?.delivery, .queued)
        XCTAssertNil(delivered?.error)
        XCTAssertEqual(state.messages["t1"]?.count, 1)
        // Retrying discards only failed copies, so it can no longer drop it.
        state.discard(clientId: "c1")
        XCTAssertEqual(state.messages["t1"]?.count, 1)
    }

    func testSentAfterAFailureMeansMuxscopeTookIt() {
        var state = ChatState()
        voiceNote(&state, client: "c2")
        _ = state.apply(["type": "send_failed", "client_id": "c2", "message": "Offline. Not sent."])
        XCTAssertEqual(state.sent(clientId: "c2", in: "t1")?.delivery, .failed)
        _ = state.apply(["type": "sent", "client_id": "c2", "id": "301"])
        let sent = state.sent(clientId: "c2", in: "t1")
        XCTAssertEqual(sent?.id, "301")
        XCTAssertEqual(sent?.delivery, .queued)
        XCTAssertNil(sent?.error)
        // A refusal, unlike a failure, is the server's own word and stays.
        var refused = ChatState()
        voiceNote(&refused, client: "c3")
        _ = refused.apply(echo("c3", id: "302", seq: 1))
        _ = refused.apply(["type": "outcome", "seq": 2, "topic": "t1", "id": "302", "outcome": "rejected"])
        _ = refused.apply(echo("c3", id: "302", seq: 3))
        XCTAssertEqual(refused.sent(clientId: "c3", in: "t1")?.delivery, .rejected)
    }
}

/// Why the worker refused an owner message: on the message, and in a second
/// `outcome` after the first said only `rejected`.
final class RefusalReasonTests: XCTestCase {
    func owner(_ id: String, _ fields: [String: JSON] = [:]) -> [String: JSON] {
        var value: [String: JSON] = ["id": .string(id), "topic": "t1", "from": "owner", "ts": 5, "text": "Ship it"]
        for (key, item) in fields { value[key] = item }
        return value
    }

    func outcome(_ seq: Int, _ id: String, _ outcome: String, reason: String? = nil) -> JSON {
        var frame: [String: JSON] = [
            "type": "outcome", "seq": .number(Double(seq)), "topic": "t1", "id": .string(id), "outcome": .string(outcome),
        ]
        if let reason { frame["reason"] = .string(reason) }
        return .object(frame)
    }

    func testTheReasonFollowsTheBareRefusal() {
        var state = ChatState()
        _ = state.apply(messageEvent(1, owner("1")))
        _ = state.apply(outcome(2, "1", "rejected"))
        XCTAssertEqual(state.find("t1", id: "1")?.delivery, .rejected)
        XCTAssertNil(state.find("t1", id: "1")?.reason)
        _ = state.apply(outcome(3, "1", "rejected", reason: "Deploy is waiting for approval.\nNothing was sent."))
        XCTAssertEqual(state.find("t1", id: "1")?.delivery, .rejected)
        XCTAssertEqual(state.find("t1", id: "1")?.reason, "Deploy is waiting for approval.\nNothing was sent.")
        // A copy of it without a reason, as an echo, keeps the one known.
        _ = state.apply(messageEvent(4, owner("1"), type: "edit"))
        XCTAssertEqual(state.find("t1", id: "1")?.reason, "Deploy is waiting for approval.\nNothing was sent.")
    }

    func testALaterOutcomeDropsTheReason() {
        var state = ChatState()
        _ = state.apply(messageEvent(1, owner("1", ["outcome": "rejected", "reason": "The agent exited."])))
        XCTAssertEqual(state.find("t1", id: "1")?.reason, "The agent exited.")
        _ = state.apply(outcome(2, "1", "accepted"))
        XCTAssertEqual(state.find("t1", id: "1")?.delivery, .accepted)
        XCTAssertNil(state.find("t1", id: "1")?.reason)
        // An accepted outcome never carries one, whatever the frame says.
        _ = state.apply(outcome(3, "1", "accepted", reason: "stale"))
        XCTAssertNil(state.find("t1", id: "1")?.reason)
    }

    func testASnapshotCarriesTheReason() {
        var state = ChatState()
        _ = state.apply([
            "type": "snapshot", "epoch": "e1", "seq": 1, "groups": [], "topics": [], "root_read": "0", "queues": [],
            "messages": [
                wire(owner("1", ["outcome": "rejected", "reason": "The agent is waiting on an approval."])),
                wire(owner("2", ["outcome": "accepted", "reason": "ignored"])),
            ],
        ])
        XCTAssertEqual(state.find("t1", id: "1")?.delivery, .rejected)
        XCTAssertEqual(state.find("t1", id: "1")?.reason, "The agent is waiting on an approval.")
        XCTAssertNil(state.find("t1", id: "2")?.reason)
    }
}

/// What became of an accepted prompt, as the server says in its edits.
final class ReceiptTests: XCTestCase {
    func owner(_ id: String, _ fields: [String: JSON] = [:]) -> [String: JSON] {
        var value: [String: JSON] = ["id": .string(id), "topic": "t1", "from": "owner", "ts": 5, "text": "Ship it", "outcome": "accepted"]
        for (key, item) in fields { value[key] = item }
        return value
    }

    func testAnEditCarriesTheReceiptAndOneWithoutItForgetsIt() {
        var state = ChatState()
        _ = state.apply(messageEvent(1, owner("1", ["receipt": "waiting"])))
        XCTAssertEqual(state.find("t1", id: "1")?.receipt, .waiting)
        XCTAssertEqual(state.find("t1", id: "1")?.delivery, .accepted)
        _ = state.apply(messageEvent(2, owner("1", ["receipt": "read"]), type: "edit"))
        XCTAssertEqual(state.find("t1", id: "1")?.receipt, .read)
        _ = state.apply(messageEvent(3, owner("1"), type: "edit"))
        XCTAssertNil(state.find("t1", id: "1")?.receipt, "the server no longer knows: never guessed read")
        // The server's copy of a local send brings its receipt.
        state.addOutgoing(clientId: "c1", topic: "t1", text: "Then deploy")
        XCTAssertNil(state.sent(clientId: "c1", in: "t1")?.receipt)
        _ = state.apply(messageEvent(4, owner("2", ["client_id": "c1", "text": "Then deploy", "receipt": "waiting"])))
        XCTAssertEqual(state.sent(clientId: "c1", in: "t1")?.receipt, .waiting)
        _ = state.apply(messageEvent(5, owner("2", ["client_id": "c1", "text": "Then deploy", "receipt": "dropped"]), type: "edit"))
        XCTAssertEqual(state.sent(clientId: "c1", in: "t1")?.receipt, .dropped)
    }

    func testADroppedPromptResendsItsTextOrItsVoiceNotesTranscript() {
        XCTAssertEqual(Message(id: "1", topic: "t", from: .owner, ts: 1, text: "  Ship it \n").resendText, "Ship it")
        var voice = Message(id: "2", topic: "t", from: .owner, ts: 1, kind: .voice, text: "")
        XCTAssertNil(voice.resendText, "nothing to send before its transcription")
        voice.transcript = "Check the logs"
        XCTAssertEqual(voice.resendText, "Check the logs")
    }
}
