import Foundation
import XCTest

@testable import MuxscopeKit

/// A scripted server: each connection gets the next list of replies, sent in
/// response to the client's first frame.
final class ScriptedFactory: SocketFactory, @unchecked Sendable {
    let lock = NSLock()
    var scripts: [[String]]
    var connections: [ScriptedSocket] = []
    var failures = 0

    init(_ scripts: [[String]], failures: Int = 0) {
        self.scripts = scripts
        self.failures = failures
    }

    func connect(_ url: URL) async throws -> SocketConnection {
        try lock.withLock {
            if failures > 0 {
                failures -= 1
                throw SessionError(message: "offline")
            }
            let script = scripts.isEmpty ? [] : scripts.removeFirst()
            let socket = ScriptedSocket(replies: script)
            connections.append(socket)
            return socket
        }
    }

    /// What each connection sent, read under each socket's own lock.
    var sent: [[String]] { lock.withLock { connections }.map(\.sentSoFar) }
    var firstClosed: Bool { lock.withLock { connections.first }?.isClosed == true }
}

final class ScriptedSocket: SocketConnection, @unchecked Sendable {
    let lock = NSLock()
    var replies: [String]
    var sent: [String] = []
    var closed = false
    var waiting: CheckedContinuation<String, Error>?

    init(replies: [String]) { self.replies = replies }

    var sentSoFar: [String] { lock.withLock { sent } }
    var isClosed: Bool { lock.withLock { closed } }

    func send(_ text: String) async throws {
        lock.withLock { sent.append(text) }
        deliver()
    }

    func deliver() {
        let (continuation, reply): (CheckedContinuation<String, Error>?, String?) = lock.withLock {
            guard let waiting, !sent.isEmpty, !replies.isEmpty else { return (nil, nil) }
            self.waiting = nil
            return (waiting, replies.removeFirst())
        }
        if let continuation, let reply { continuation.resume(returning: reply) }
    }

    func receive() async throws -> String {
        try await withCheckedThrowingContinuation { continuation in
            let closed = lock.withLock { () -> Bool in
                if self.closed { return true }
                waiting = continuation
                return false
            }
            if closed {
                continuation.resume(throwing: SessionError(message: "closed"))
            } else {
                deliver()
            }
        }
    }

    func close() {
        let waiting: CheckedContinuation<String, Error>? = lock.withLock {
            closed = true
            defer { self.waiting = nil }
            return self.waiting
        }
        waiting?.resume(throwing: SessionError(message: "closed"))
    }

    /// Simulate the server dropping the connection.
    func drop() { close() }
}

actor Recorder {
    var frames: [JSON] = []
    var states: [LinkState] = []
    func frame(_ value: JSON) { frames.append(value) }
    func state(_ value: LinkState) { states.append(value) }
}

func eventually(_ timeout: Double = 5, _ check: @escaping () async -> Bool) async -> Bool {
    let deadline = Date().addingTimeInterval(timeout)
    while Date() < deadline {
        if await check() { return true }
        try? await Task.sleep(nanoseconds: 20_000_000)
    }
    return false
}

final class SessionTests: XCTestCase {
    let url = URL(string: "wss://example.invalid/v1")!

    func testPairingThenResumeWithTheIssuedToken() async throws {
        let factory = ScriptedFactory([
            [#"{"type":"paired","device":"d1","token":"secret"}"#, #"{"type":"snapshot","epoch":"e","seq":3,"groups":[],"topics":[],"messages":[]}"#],
            [#"{"type":"welcome","epoch":"e","seq":3}"#],
        ])
        let recorder = Recorder()
        let session = Session(
            factory: factory, url: url, credentials: .pairing(code: "CODE", deviceName: "Phone"),
            pingInterval: 60, resume: { ("e", 3) }, known: { ["k1", "k2"] },
            onFrame: { await recorder.frame($0) }, onState: { await recorder.state($0) })
        await session.start()
        let online = await eventually { await session.state == .online }
        XCTAssertTrue(online)
        let first = try JSON.parse(factory.sent[0][0])
        XCTAssertEqual(first["type"], "pair")
        XCTAssertEqual(first["code"], "CODE")
        factory.connections[0].drop()
        let reconnected = await eventually { factory.sent.count == 2 && !factory.sent[1].isEmpty }
        XCTAssertTrue(reconnected)
        let hello = try JSON.parse(factory.sent[1][0])
        XCTAssertEqual(hello["type"], "hello")
        XCTAssertEqual(hello["token"], "secret")
        // A socket that cannot inflate never asks for deflated frames.
        XCTAssertTrue(hello["compress"].isNull)
        // The content keys it holds, so a snapshot leaves out history it has.
        XCTAssertEqual(hello["known"], ["k1", "k2"])
        XCTAssertTrue(try JSON.parse(factory.sent[0][0])["known"].isNull)
        XCTAssertEqual(hello["epoch"], "e")
        XCTAssertEqual(hello["cursor"], "3")
        await session.stop()
    }

    func testRefusedDevicesStopReconnecting() async {
        let factory = ScriptedFactory([[#"{"type":"error","code":"unauthorized","message":"revoked"}"#]])
        let recorder = Recorder()
        let session = Session(
            factory: factory, url: url, credentials: .token("old"), pingInterval: 60,
            resume: { ("", 0) }, onFrame: { await recorder.frame($0) }, onState: { await recorder.state($0) })
        await session.start()
        let refused = await eventually { await session.state == .refused(code: "unauthorized", message: "revoked") }
        XCTAssertTrue(refused)
        try? await Task.sleep(nanoseconds: 700_000_000)
        XCTAssertEqual(factory.sent.count, 1)
    }

    func testOfflineStartsRetryWithBackoffAndNudge() async {
        let factory = ScriptedFactory([[#"{"type":"welcome","epoch":"e","seq":0}"#]], failures: 2)
        let session = Session(
            factory: factory, url: url, credentials: .token("t"), pingInterval: 60,
            resume: { ("e", 0) }, onFrame: { _ in }, onState: { _ in })
        await session.start()
        let waiting = await eventually {
            if case .waiting = await session.state { return true }
            return false
        }
        XCTAssertTrue(waiting)
        await session.nudge()
        await session.nudge()
        let online = await eventually(10) { await session.state == .online }
        XCTAssertTrue(online)
        await session.stop()
    }

    func testReconnectReplacesTheLinkWithoutWaiting() async throws {
        let factory = ScriptedFactory([
            [#"{"type":"welcome","epoch":"e","seq":4}"#],
            [#"{"type":"welcome","epoch":"e","seq":4}"#],
        ])
        let session = Session(
            factory: factory, url: url, credentials: .token("t"), pingInterval: 60,
            resume: { ("e", 4) }, onFrame: { _ in }, onState: { _ in })
        await session.start()
        _ = await eventually { await session.state == .online }
        await session.reconnect()
        XCTAssertTrue(factory.firstClosed)
        // Sooner than the shortest backoff, 0.4 s.
        let replaced = await eventually(0.3) { factory.sent.count == 2 && !factory.sent[1].isEmpty }
        XCTAssertTrue(replaced)
        XCTAssertEqual(try JSON.parse(factory.sent[1][0])["cursor"], "4")
        let online = await eventually { await session.state == .online }
        XCTAssertTrue(online)
        await session.stop()
    }

    func testResyncAsksForTheFullStateOnce() async throws {
        let welcome = #"{"type":"welcome","epoch":"e","seq":4}"#
        let factory = ScriptedFactory([[welcome], [welcome], [welcome]])
        let session = Session(
            factory: factory, url: url, credentials: .token("t"), pingInterval: 60,
            resume: { ("e", 4) }, onFrame: { _ in }, onState: { _ in })
        await session.start()
        _ = await eventually { await session.state == .online }
        await session.resync()
        _ = await eventually { factory.sent.count == 2 && !factory.sent[1].isEmpty }
        let hello = try JSON.parse(factory.sent[1][0])
        XCTAssertEqual(hello["epoch"], "")
        XCTAssertEqual(hello["cursor"], "0")
        // Later connections resume as usual.
        factory.connections[1].drop()
        _ = await eventually(3) { factory.sent.count == 3 && !factory.sent[2].isEmpty }
        XCTAssertEqual(try JSON.parse(factory.sent[2][0])["epoch"], "e")
        await session.stop()
    }

    func testSendRequiresAnOnlineConnection() async throws {
        let factory = ScriptedFactory([[#"{"type":"welcome","epoch":"e","seq":0}"#]])
        let session = Session(
            factory: factory, url: url, credentials: .token("t"), pingInterval: 60,
            resume: { ("e", 0) }, onFrame: { _ in }, onState: { _ in })
        let offline = await session.send(["type": "ping"])
        XCTAssertFalse(offline)
        await session.start()
        _ = await eventually { await session.state == .online }
        let sent = await session.send(["type": "read", "topic": "t1", "upto": "5"])
        XCTAssertTrue(sent)
        XCTAssertEqual(try JSON.parse(factory.sent[0].last!)["type"], "read")
        await session.stop()
    }

    func testSilentLinksArePingedAndClosed() async {
        let factory = ScriptedFactory([[#"{"type":"welcome","epoch":"e","seq":0}"#]])
        let session = Session(
            factory: factory, url: url, credentials: .token("t"), pingInterval: 0.2,
            resume: { ("e", 0) }, onFrame: { _ in }, onState: { _ in })
        await session.start()
        let pinged = await eventually { factory.sent.first?.contains(#"{"type":"ping"}"#) == true }
        XCTAssertTrue(pinged)
        let closed = await eventually { factory.firstClosed }
        XCTAssertTrue(closed)
        await session.stop()
    }
}
