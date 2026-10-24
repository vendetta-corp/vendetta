import Foundation
import MuxscopeKit
import UIKit

/// Launch with `-UITestScenario paired|unpaired` to run against an in-process
/// server that speaks the real protocol. Never active in normal launches.
struct UITestScenario {
    var paired: Bool

    static var current: UITestScenario? {
        let arguments = ProcessInfo.processInfo.arguments
        guard let index = arguments.firstIndex(of: "-UITestScenario"), index + 1 < arguments.count else { return nil }
        return UITestScenario(paired: arguments[index + 1] == "paired")
    }

    @MainActor
    func makeModel() -> AppModel {
        let base = FileManager.default.temporaryDirectory.appendingPathComponent("uitest-\(UUID().uuidString)")
        let credentials = paired
            ? StoredCredentials(server: URL(string: "wss://mock.invalid/v1")!, token: MockServer.token, device: "mock-device")
            : nil
        return AppModel(
            factory: MockServer(), keychain: MemoryCredentialStore(credentials),
            persistence: StatePersistence(url: base.appendingPathComponent("state.json")),
            blobs: BlobCache(directory: base.appendingPathComponent("blobs")))
    }
}

final class MockServer: SocketFactory, @unchecked Sendable {
    static let token = "mock-token"
    static let code = "ABCDEFGHJKLMNPQRSTUV"

    func connect(_ url: URL) async throws -> SocketConnection { MockSocket() }
}

final class MockSocket: SocketConnection, @unchecked Sendable {
    private let lock = NSLock()
    private var outbox: [String] = []
    private var waiter: CheckedContinuation<String, Error>?
    private var closed = false
    private var seq: UInt64 = 10
    private var nextId: UInt64 = 2_000_000

    func send(_ text: String) async throws {
        guard let frame = try? JSON.parse(text) else { return }
        switch frame["type"].string {
        case "hello":
            if frame["token"].string == MockServer.token {
                push(snapshot())
            } else {
                push(["type": "error", "code": "unauthorized", "message": "This device is not paired"])
            }
        case "pair":
            if PairingLink.normalize(frame["code"].string ?? "") == MockServer.code {
                push(["type": "paired", "device": "mock-device", "token": .string(MockServer.token)])
                push(snapshot())
            } else {
                push(["type": "error", "code": "pairing", "message": "Invalid pairing code"])
            }
        case "send":
            let id = next()
            let topic = frame["topic"]
            let client = frame["client_id"]
            push(["type": "sent", "client_id": client, "id": .string(id)])
            var message: [String: JSON] = [
                "id": .string(id), "topic": topic, "from": "owner", "ts": now(), "client_id": client,
                "text": frame["text"].isNull ? "" : frame["text"], "format": "plain", "kind": "text",
            ]
            if let attachments = frame["attachments"].array, !attachments.isEmpty {
                let blobs: [JSON] = attachments.enumerated().map { index, attachment in
                    ["id": .string("b\(id)x\(index)"), "mime": attachment["mime"], "size": 1, "duration": attachment["duration"]]
                }
                let kind = attachments.first?["kind"].string
                message["kind"] = attachments.count > 1 ? "album" : kind == "voice" ? "voice" : kind == "photo" ? "image" : "document"
                message[attachments.count > 1 ? "blobs" : "blob"] = attachments.count > 1 ? .array(blobs) : blobs[0]
            }
            event(["type": "message", "message": .object(message)])
            event(["type": "delivered", "id": .string(id)])
            event(["type": "outcome", "topic": topic, "id": .string(id), "outcome": "accepted"])
            if message["kind"] == "voice" {
                // Like the server: the confirmed transcription lands on the voice note.
                message["transcript"] = "Please check why the scheduler retries twice"
                message["outcome"] = "accepted"
                event(["type": "edit", "message": .object(message)])
            }
            let text = frame["text"].string ?? "voice"
            // Router commands answer with notices, like the real server.
            let reply: (text: String, format: String) =
                switch text {
                case "/status": ("Agent is running.", "plain")
                case "/todo": ("Todo — 1/3 done\n✓ Reproduce\n▶ Fix race\n○ Verify", "styled")
                case "/read":
                    ("Terminal snapshot (untrusted; read-only, not a completed assistant reply):\n$ swift test\nBuilding for debugging...\n[12/12] Testing SchedulerTests\nTest Suite 'All tests' passed.", "plain")
                default: ("Got it: **\(text)**", "markdown")
                }
            event(["type": "message", "message": [
                "id": .string(next()), "topic": topic, "from": "agent", "ts": now(), "kind": "text",
                "format": .string(reply.format), "text": .string(reply.text),
            ]])
        case "press":
            let topic = frame["topic"]
            push(["type": "toast", "text": "Answer sent"])
            event(["type": "edit", "message": [
                "id": frame["message"], "topic": topic, "from": "agent", "ts": now(), "kind": "text",
                "format": "plain", "text": "Question answered", "edited": now(),
            ]])
            event(["type": "topic", "topic": ["id": "t-question", "name": "muxscope / Refactor", "state": "running", "group": "g-mux"]])
        case "fetch":
            let blob = frame["blob"].string ?? ""
            let png = UIGraphicsImageRenderer(size: CGSize(width: 64, height: 48)).pngData { context in
                UIColor.systemTeal.setFill()
                context.fill(CGRect(x: 0, y: 0, width: 64, height: 48))
            }
            push(["type": "blob", "blob": .string(blob), "mime": "image/png", "data": .string(png.base64EncodedString())])
        case "tasks":
            push(["type": "tasks", "available": true, "text": "To-dos\n- Renew passport\n  Due Oct 20 · overdue · Priority: high\n- Plan trip\n  Due Nov 2 · Travel", "bold": [[0, 6]]])
        case "ping":
            push(["type": "pong"])
        default:
            break
        }
    }

    private func now() -> JSON { .number(Date().timeIntervalSince1970 * 1000) }

    private func next() -> String {
        nextId += 1
        return String(UInt64(Date().timeIntervalSince1970 * 1000) * 1000 + nextId % 1000)
    }

    private func event(_ frame: JSON) {
        guard case .object(var object) = frame else { return }
        seq += 1
        object["seq"] = .number(Double(seq))
        push(.object(object))
    }

    private func push(_ frame: JSON) {
        let waiting: CheckedContinuation<String, Error>? = lock.withLock {
            if let waiter {
                self.waiter = nil
                return waiter
            }
            outbox.append(frame.serialized())
            return nil
        }
        waiting?.resume(returning: frame.serialized())
    }

    func receive() async throws -> String {
        try await withCheckedThrowingContinuation { continuation in
            let ready: Result<String, Error>? = lock.withLock {
                if closed { return .failure(SessionError(message: "closed")) }
                if !outbox.isEmpty { return .success(outbox.removeFirst()) }
                waiter = continuation
                return nil
            }
            if let ready { continuation.resume(with: ready) }
        }
    }

    func close() {
        let waiting: CheckedContinuation<String, Error>? = lock.withLock {
            closed = true
            defer { waiter = nil }
            return waiter
        }
        waiting?.resume(throwing: SessionError(message: "closed"))
    }

    private func snapshot() -> JSON {
        let base = Date().timeIntervalSince1970 * 1000 - 600_000
        func message(_ id: Int, _ topic: String?, _ from: String, _ minutes: Double, _ text: String, _ extra: [String: JSON] = [:]) -> JSON {
            var value: [String: JSON] = [
                "id": .string(String(UInt64(base + minutes * 60_000) * 1000 + UInt64(id))),
                "topic": topic.map(JSON.string) ?? .null, "from": .string(from),
                "ts": .number(base + minutes * 60_000), "kind": "text", "format": "plain", "text": .string(text),
            ]
            for (key, item) in extra { value[key] = item }
            return .object(value)
        }
        let question = "Question 1 of 1\nWhich storage backend should the cache use?\n\nChoose one option.\n\n1. SQLite (recommended)\nDurable and simple\n\n2. In-memory\n"
        let groups: [JSON] = [
            ["id": "g-mux", "name": "muxscope"], ["id": "g-shop", "name": "shop"],
            ["id": "g-master", "name": "muxscope-master"],
        ]
        var topics: [JSON] = []
        topics.append(["id": "t-master", "name": "Master", "state": "idle", "group": "g-master", "master": true])
        topics.append(["id": "t-running", "name": "muxscope / Fix flaky tests", "state": "running", "group": "g-mux"])
        topics.append(["id": "t-question", "name": "muxscope / Refactor", "state": "question", "group": "g-mux"])
        topics.append(["id": "t-approval", "name": "shop / Deploy", "state": "approval", "group": "g-shop"])
        let footer: JSON = ["text": "────────\nTodo — 1/3 done\n✓ Reproduce\n▶ Fix race\n○ Verify", "bold": [[9, 24]]]
        var buttons: [JSON] = []
        buttons.append([["text": "1", "data": "q:abc:0:pick-0:0"]])
        buttons.append([["text": "2", "data": "q:abc:0:pick-0:1"]])
        buttons.append([["text": "Other / custom", "data": "q:abc:0:custom-0"]])
        buttons.append([["text": "Cancel", "data": "q:abc:0:cancel-0"]])
        let chart: JSON = ["id": "b-chart", "mime": "image/png", "size": 100, "width": 64, "height": 48]
        let findings = "## Findings\nThe `retry` helper races.\n\n```rust\nfn retry() -> Result<()> {\n    Ok(())\n}\n```\n- one\n- two"
        var messages: [JSON] = []
        messages.append(message(1, "t-master", "agent", 1, "Good morning. Two agents need you.", ["format": "markdown"]))
        messages.append(message(2, "t-running", "owner", 2, "Run the suite and fix flakes"))
        messages.append(message(3, "t-running", "agent", 3, findings, ["format": "markdown"]))
        messages.append(message(4, "t-running", "agent", 4, "> Checking the scheduler\nRunning tests now", ["format": "progress", "footer": footer]))
        messages.append(message(5, "t-question", "agent", 5, question, ["format": "question", "buttons": .array(buttons)]))
        messages.append(message(6, "t-approval", "agent", 6, "Agent needs approval. Review and approve only in its provider terminal; messaging cannot approve or bypass it."))
        messages.append(message(7, "t-running", "agent", 7, "", ["kind": "image", "blob": chart]))
        messages.append(message(8, nil, "agent", 8, "Muxscope is connected."))
        var snapshot: [String: JSON] = ["type": "snapshot", "epoch": "mock", "device": "mock-device", "personal_hub": true]
        snapshot["seq"] = .number(Double(seq))
        snapshot["groups"] = .array(groups)
        snapshot["topics"] = .array(topics)
        snapshot["messages"] = .array(messages)
        snapshot["root_read"] = "0"
        return .object(snapshot)
    }
}
