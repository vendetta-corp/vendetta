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
