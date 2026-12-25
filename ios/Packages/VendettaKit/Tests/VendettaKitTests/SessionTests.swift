import Foundation
import XCTest

@testable import VendettaKit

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
    /// Frames of this type are not written until it is nil.
    var held: String?
    /// How many frames it was given to write, held ones too.
    var asked = 0

    init(replies: [String]) { self.replies = replies }

    var sentSoFar: [String] { lock.withLock { sent } }
    var isClosed: Bool { lock.withLock { closed } }

    func send(_ text: String) async throws {
        lock.withLock { asked += 1 }
        while let held = lock.withLock({ held }), text.contains("\"type\":\"\(held)\"") {
            try await Task.sleep(nanoseconds: 5_000_000)
        }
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

    /// The server says something more, such as a pong.
    func reply(_ text: String) {
        lock.withLock { replies.append(text) }
        deliver()
    }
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

    func testAHelloSaysLiveDiffsAreOffOnlyWhenTheyAre() throws {
        let link = KitLink.withToken(token: "t")
        let on = try JSON.parse(link.opened(epoch: "", seq: 0, known: [], stream: false))
        XCTAssertNil(on["live_diffs"].bool)
        link.setLiveDiffs(on: false)
        let off = try JSON.parse(link.opened(epoch: "", seq: 0, known: [], stream: false))
        XCTAssertEqual(off["live_diffs"], false)
        XCTAssertEqual(off["token"], "t")
        XCTAssertEqual(try JSON.parse(linkLiveDiffsFrame(on: true)), ["type": "live_diffs", "on": true])
    }

    func testPairingThenResumeWithTheIssuedToken() async throws {
        let factory = ScriptedFactory([
            [#"{"type":"paired","device":"d1","token":"secret"}"#, #"{"type":"snapshot","epoch":"e","seq":3,"groups":[],"topics":[],"messages":[]}"#],
            [#"{"type":"welcome","epoch":"e","seq":3}"#],
        ])
        let recorder = Recorder()
        let session = Session(
            factory: factory, url: url, credentials: .pairing(code: "CODE", deviceName: "Phone"),
            pingInterval: 60, resume: { ("e", 3) }, known: { ["k1", "k2"] },
            onFrame: { frame, _ in await recorder.frame(frame) }, onState: { await recorder.state($0) })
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
            resume: { ("", 0) }, onFrame: { frame, _ in await recorder.frame(frame) }, onState: { await recorder.state($0) })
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
            resume: { ("e", 0) }, onFrame: { _, _ in }, onState: { _ in })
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
            resume: { ("e", 4) }, onFrame: { _, _ in }, onState: { _ in })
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
            resume: { ("e", 4) }, onFrame: { _, _ in }, onState: { _ in })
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
            resume: { ("e", 0) }, onFrame: { _, _ in }, onState: { _ in })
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
            resume: { ("e", 0) }, onFrame: { _, _ in }, onState: { _ in })
        await session.start()
        let pinged = await eventually { factory.sent.first?.contains(#"{"type":"ping"}"#) == true }
        XCTAssertTrue(pinged)
        let closed = await eventually { factory.firstClosed }
        XCTAssertTrue(closed)
        await session.stop()
    }

    // MARK: Checked sends

    func online(_ factory: ScriptedFactory) async -> Session {
        let session = Session(
            factory: factory, url: url, credentials: .token("t"), pingInterval: 60,
            resume: { ("e", 0) }, onFrame: { _, _ in }, onState: { _ in })
        await session.start()
        _ = await eventually { await session.state == .online }
        return session
    }

    /// A link that spoke lately takes the send at once, with no ping.
    func testAFreshLinkTakesASendAtOnce() async throws {
        let factory = ScriptedFactory([[#"{"type":"welcome","epoch":"e","seq":0}"#]])
        let session = await online(factory)
        let delivery = await session.sendChecked(["type": "send", "client_id": "c1", "text": "hi"])
        XCTAssertEqual(delivery, .written)
        XCTAssertEqual(factory.sent[0].map { try? JSON.parse($0)["type"].string }, ["hello", "send"])
        await session.stop()
    }

    /// Frames are written in the order they are sent, however long one takes: what takes an earlier one back,
    /// such as command mode's off after its on, never passes it.
    func testAFrameNeverPassesTheOneSentBeforeIt() async throws {
        let factory = ScriptedFactory([[#"{"type":"welcome","epoch":"e","seq":0}"#]])
        let session = await online(factory)
        let socket = factory.connections[0]
        socket.lock.withLock { socket.held = "on" }
        let on = Task { await session.send(["type": "on"]) }
        let writes = await eventually { socket.lock.withLock { socket.asked == 2 } }
        XCTAssertTrue(writes, "the hello, then on")
        let off = Task { await session.send(["type": "off"]) }
        let checked = Task { await session.sendChecked(["type": "send", "client_id": "c1", "text": "hi"]) }
        let passed = await eventually(0.5) { factory.sent[0].count > 1 }
        XCTAssertFalse(passed, "\(factory.sent[0])")
        socket.lock.withLock { socket.held = nil }
        let written = await (on.value, off.value, checked.value)
        XCTAssertTrue(written.0 && written.1)
        XCTAssertEqual(written.2, .written)
        let types = try factory.sent[0].map { try JSON.parse($0)["type"].string }
        XCTAssertEqual(types.prefix(2), ["hello", "on"])
        XCTAssertEqual(Set(types.dropFirst(2)), ["off", "send"])
        await session.stop()
    }

    /// A frame that first checks a silent link keeps its place: a message sent after it, and command mode's
    /// off, wait for it.
    func testNothingPassesAFrameThatChecksTheLinkFirst() async throws {
        let factory = ScriptedFactory([[#"{"type":"welcome","epoch":"e","seq":0}"#]])
        let session = await online(factory)
        let pings = { (count: Int) in
            await eventually { factory.sent[0].filter { $0 == #"{"type":"ping"}"# }.count == count }
        }
        let first = Task { await session.sendChecked(["type": "first"], staleAfter: -1, pingWait: 60) }
        let firstWaits = await pings(1)
        XCTAssertTrue(firstWaits)
        let second = Task { await session.sendChecked(["type": "second"], staleAfter: -1, pingWait: 60) }
        let secondWaits = await pings(2)
        XCTAssertTrue(secondWaits, "each checks the link at once, not after the one before")
        // On a link that spoke lately, a message checks nothing.
        let third = Task { await session.sendChecked(["type": "third"], staleAfter: 60) }
        let off = Task { await session.send(["type": "off"]) }
        let passed = await eventually(0.5) { factory.sent[0].count > 3 }
        XCTAssertFalse(passed, "\(factory.sent[0])")
        factory.connections[0].reply(#"{"type":"pong"}"#)
        let written = await (first.value, second.value, third.value, off.value)
        XCTAssertTrue(written == (.written, .written, .written, true), "\(written)")
        let types = try factory.sent[0].map { try JSON.parse($0)["type"].string }
        XCTAssertEqual(types.prefix(5), ["hello", "ping", "ping", "first", "second"])
        XCTAssertEqual(Set(types.dropFirst(5)), ["third", "off"])
        await session.stop()
    }

    /// A request that waits behind a message as its link is replaced is lost with the link: never written to the
    /// next, nor called offline once that one is up, when its caller may have asked again.
    func testARequestInLineIsLostWithItsLink() async throws {
        let welcome = #"{"type":"welcome","epoch":"e","seq":0}"#
        let factory = ScriptedFactory([[welcome], [welcome]])
        let session = await online(factory)
        let message = Task { await session.sendChecked(["type": "message"], staleAfter: -1, pingWait: 60) }
        let pinged = await eventually { factory.sent[0].contains(#"{"type":"ping"}"#) }
        XCTAssertTrue(pinged)
        let before = await session.last
        let request = Task { await session.send(["type": "stop"]) }
        let inLine = await eventually { await session.last != before }
        XCTAssertTrue(inLine)
        let stop = await session.last
        let press = Task { await session.send(["type": "press"], saysLost: true) }
        let pressInLine = await eventually { await session.last != stop }
        XCTAssertTrue(pressInLine)
        await session.reconnect()
        let delivery = await message.value
        XCTAssertEqual(delivery, .written)
        let taken = await request.value
        XCTAssertTrue(taken)
        let pressed = await press.value
        XCTAssertFalse(pressed, "an answer nothing sends again says it was not sent")
        let types = try factory.sent.map { try $0.map { try JSON.parse($0)["type"].string } }
        XCTAssertEqual(types, [["hello", "ping"], ["hello", "message"]])
        await session.stop()
    }

    /// A check that ends unanswered after its link was replaced leaves the new one alone, still connecting.
    func testACheckLeavesALinkReplacedMeanwhileAlone() async throws {
        let welcome = #"{"type":"welcome","epoch":"e","seq":0}"#
        let factory = ScriptedFactory([[welcome], []])
        let session = await online(factory)
        let silent = factory.connections[0]
        silent.lock.withLock { silent.held = "ping" }
        let sending = Task { await session.sendChecked(["type": "message"], staleAfter: -1, pingWait: 0, reconnectWait: 60) }
        let pinged = await eventually { silent.lock.withLock { silent.asked == 2 } }
        XCTAssertTrue(pinged)
        await session.reconnect()
        let replaced = await eventually { factory.sent.count == 2 && factory.sent[1].count == 1 }
        XCTAssertTrue(replaced)
        let next = factory.connections[1]
        silent.lock.withLock { silent.held = nil }
        let closed = await eventually(0.5) { next.isClosed }
        XCTAssertFalse(closed)
        next.reply(welcome)
        let delivery = await sending.value
        XCTAssertEqual(delivery, .written)
        XCTAssertEqual(factory.sent.count, 2)
        await session.stop()
    }

    /// A silent link is pinged first; a pong means it lives, and the send goes on it.
    func testASilentLinkThatAnswersItsPingTakesTheSend() async throws {
        let factory = ScriptedFactory([[#"{"type":"welcome","epoch":"e","seq":0}"#]])
        let session = await online(factory)
        let sending = Task { await session.sendChecked(["type": "send", "client_id": "c1", "text": "hi"], staleAfter: -1) }
        let pinged = await eventually { factory.sent[0].contains(#"{"type":"ping"}"#) }
        XCTAssertTrue(pinged)
        factory.connections[0].reply(#"{"type":"pong"}"#)
        let delivery = await sending.value
        XCTAssertEqual(delivery, .written)
        XCTAssertEqual(factory.connections.count, 1)
        XCTAssertEqual(try JSON.parse(factory.sent[0].last!)["type"], "send")
        await session.stop()
    }

    /// A pong is the link's own: the app hears the frames around it, not the pong.
    func testAPongStaysWithTheLink() async throws {
        let factory = ScriptedFactory([[
            #"{"type":"welcome","epoch":"e","seq":0}"#, #"{"type":"pong"}"#, #"{"type":"toast","text":"Copied"}"#,
        ]])
        let recorder = Recorder()
        let session = Session(
            factory: factory, url: url, credentials: .token("t"), pingInterval: 60,
            resume: { ("e", 0) }, onFrame: { frame, _ in await recorder.frame(frame) }, onState: { _ in })
        await session.start()
        let heard = await eventually { await recorder.frames.contains { $0["type"] == "toast" } }
        XCTAssertTrue(heard)
        let types = await recorder.frames.map { $0["type"].string }
        XCTAssertEqual(types, ["welcome", "toast"])
        await session.stop()
    }

    /// A silent link that does not answer is replaced at once, and the send
    /// goes out once, on the fresh connection.
    func testADeadLinkIsReplacedAndTheSendGoesOnTheNewOne() async throws {
        let welcome = #"{"type":"welcome","epoch":"e","seq":0}"#
        let factory = ScriptedFactory([[welcome], [welcome]])
        let session = await online(factory)
        let delivery = await session.sendChecked(
            ["type": "send", "client_id": "c1", "text": "hi"], staleAfter: -1, pingWait: 0.3, reconnectWait: 3)
        XCTAssertEqual(delivery, .written)
        XCTAssertTrue(factory.firstClosed)
        XCTAssertEqual(factory.connections.count, 2)
        let sends = factory.sent.flatMap { $0 }.filter { (try? JSON.parse($0)["type"].string) == "send" }
        XCTAssertEqual(sends.count, 1, "written once, never again on its own")
        XCTAssertEqual(try JSON.parse(factory.sent[1].last!)["type"], "send")
        await session.stop()
    }

    /// With no network the send fails fast as not sent, never written.
    func testWithNoLinkTheSendFailsFastAsNotSent() async {
        let factory = ScriptedFactory([], failures: 100)
        let session = Session(
            factory: factory, url: url, credentials: .token("t"), pingInterval: 60,
            resume: { ("e", 0) }, onFrame: { _, _ in }, onState: { _ in })
        await session.start()
        let began = Date()
        let delivery = await session.sendChecked(["type": "send", "client_id": "c1"], reconnectWait: 0.5)
        XCTAssertEqual(delivery, .notSent)
        XCTAssertLessThan(Date().timeIntervalSince(began), 2)
        XCTAssertTrue(factory.sent.allSatisfy(\.isEmpty))
        await session.stop()
    }
}

/// A coordinator, a worker switched off for good, listed first, and one that runs: each connection
/// opens or hangs as its host does at the time.
final class SilentFleetFactory: SocketFactory, @unchecked Sendable {
    let lock = NSLock()
    /// Hosts whose connections never open, as a switched-off machine's.
    private var silent: Set<String> = ["off"]
    /// Hosts that refuse at once.
    private var refusing: Set<String> = []
    private var opened: [(host: String, socket: ScriptedSocket)] = []

    func set(silent: Set<String>, refusing: Set<String> = []) {
        lock.withLock { (self.silent, self.refusing) = (silent, refusing) }
    }

    var hosts: [String] { lock.withLock { opened.map(\.host) } }
    func last(_ host: String) -> ScriptedSocket? { lock.withLock { opened.last { $0.host == host }?.socket } }

    static let workers = #"[{"id":"w-off","name":"off","url":"wss://off/v1","state":"linked"},{"id":"w-on","name":"on","url":"wss://on/v1","state":"linked"}]"#

    func connect(_ url: URL) async throws -> SocketConnection {
        let host = url.host ?? ""
        return try lock.withLock {
            if refusing.contains(host) { throw SessionError(message: "refused") }
            let welcome = #"{"type":"welcome","epoch":"\#(host)","seq":0,"workers":\#(Self.workers)}"#
            let socket = ScriptedSocket(replies: silent.contains(host) ? [] : [welcome])
            opened.append((host, socket))
            return socket
        }
    }
}

final class ComingBackTests: XCTestCase {
    /// Online on the coordinator, which then refuses until a worker is tried.
    func leftForAWorker(_ factory: SilentFleetFactory, silent: Set<String>, worker: String, retryMs: Int64 = 30_000) async -> (Session, KitEndpoints) {
        let endpoints = KitEndpoints(coordinator: "wss://hub/v1", fallbackMs: 300, retryMs: retryMs)
        let session = Session(
            factory: factory, url: URL(string: "wss://hub/v1")!, credentials: .token("t"), pingInterval: 60,
            resume: { ("hub", 0) }, endpoints: endpoints, onFrame: { _, _ in }, onState: { _ in })
        await session.start()
        let online = await eventually { await session.state == .online }
        XCTAssertTrue(online)
        factory.set(silent: silent, refusing: ["hub"])
        factory.last("hub")?.drop()
        let moved = await eventually { factory.hosts.last == worker }
        XCTAssertTrue(moved, "\(factory.hosts)")
        return (session, endpoints)
    }

    /// Back while the switched-off worker, listed first, is being tried: the coordinator is tried at once,
    /// not that worker again until it times out.
    func testBackTheCoordinatorIsTriedNotTheWorkerThatIsOff() async {
        let factory = SilentFleetFactory()
        let (session, endpoints) = await leftForAWorker(factory, silent: ["off"], worker: "off")
        factory.set(silent: ["off"])
        let before = factory.hosts.count
        await session.reconnect()
        let back = await eventually(2) { await session.state == .online }
        XCTAssertTrue(back)
        XCTAssertNil(endpoints.direct())
        XCTAssertEqual(Array(factory.hosts.dropFirst(before)), ["hub"])
        await session.stop()
    }

    /// Back while a worker serves, with a connection to the coordinator begun before the app left: that one is as
    /// dead as the link, and a new one is made at once.
    func testBackADeadTryAtTheCoordinatorIsReplaced() async throws {
        let factory = SilentFleetFactory()
        let (session, endpoints) = await leftForAWorker(factory, silent: [], worker: "off", retryMs: 1_000)
        let served = await eventually { await session.state == .online && endpoints.direct()?.name == "off" }
        XCTAssertTrue(served)
        let tries = factory.hosts.filter { $0 == "hub" }.count
        factory.set(silent: ["hub"])
        let tried = await eventually { factory.hosts.filter { $0 == "hub" }.count > tries }
        XCTAssertTrue(tried)
        let dead = try XCTUnwrap(factory.last("hub"))
        factory.set(silent: [])
        await session.reconnect()
        let back = await eventually(2) { await session.state == .online && endpoints.direct() == nil }
        XCTAssertTrue(back, "\(factory.hosts)")
        XCTAssertTrue(dead.isClosed)
        await session.stop()
    }

    /// A try at the coordinator that hangs is no time away: the worker that ends meanwhile makes way for the next,
    /// and no second try begins beside the first.
    func testAHangingTryIsNoTimeAway() async throws {
        let factory = SilentFleetFactory()
        let (session, endpoints) = await leftForAWorker(factory, silent: [], worker: "off", retryMs: 1_000)
        let served = await eventually { await session.state == .online && endpoints.direct()?.name == "off" }
        XCTAssertTrue(served)
        let tries = factory.hosts.filter { $0 == "hub" }.count
        factory.set(silent: ["hub"])
        let tried = await eventually { factory.hosts.last == "hub" }
        XCTAssertTrue(tried)
        // Longer than the gap the endpoints take for time away.
        try await Task.sleep(nanoseconds: 6_500_000_000)
        XCTAssertEqual(factory.hosts.filter { $0 == "hub" }.count, tries + 1)
        factory.last("off")?.drop()
        let next = await eventually { endpoints.direct()?.name == "on" }
        XCTAssertTrue(next, "\(factory.hosts)")
        await session.stop()
    }

    /// Back on screen, a link a call uses, or one just welcomed, stays when it answers; one that does not is
    /// replaced soon, and one neither used nor new at once.
    func testBackALinkInUseOrJustMadeStaysWhileItAnswers() async throws {
        let ping = #"{"type":"ping"}"#
        for (inUse, fresh, answers) in [(true, 0.0, true), (false, 5.0, true), (true, 0.0, false), (false, 0.0, true)] {
            let factory = SilentFleetFactory()
            let session = Session(
                factory: factory, url: URL(string: "wss://hub/v1")!, credentials: .token("t"), pingInterval: 60,
                resume: { ("hub", 0) }, onFrame: { _, _ in }, onState: { _ in })
            await session.start()
            let online = await eventually { await session.state == .online }
            XCTAssertTrue(online)
            let link = try XCTUnwrap(factory.last("hub"))
            let checked = inUse || fresh > 0
            let back = Task { await session.back(inUse: inUse, fresh: fresh, pingWait: answers ? 5 : 0.3) }
            if checked {
                let pinged = await eventually { link.sentSoFar.contains(ping) }
                XCTAssertTrue(pinged)
                // What came before it died says nothing of a link.
                link.reply(answers ? #"{"type":"pong"}"# : #"{"type":"toast","text":"Old"}"#)
            }
            let stayed = await back.value
            XCTAssertEqual(stayed, checked && answers)
            let up = await eventually(2) { await session.state == .online && factory.hosts.count == (stayed ? 1 : 2) }
            XCTAssertTrue(up, "\(factory.hosts)")
            XCTAssertEqual(link.isClosed, !stayed)
            await session.stop()
        }
    }
}

final class LinkHealthTests: XCTestCase {
    /// A send checks the link once the server has been silent for 15 s.
    func testASendChecksALinkSilentForFifteenSeconds() {
        let now = Date()
        XCTAssertFalse(LinkHealth.needsCheck(lastFrame: now.addingTimeInterval(-14), now: now))
        XCTAssertTrue(LinkHealth.needsCheck(lastFrame: now.addingTimeInterval(-16), now: now))
        XCTAssertEqual(LinkHealth.checkAfter, 15)
    }

    /// The network coming back or moving to other interfaces reconnects at
    /// once; the first report, a path going away, or no change does not.
    func testPathChangesThatReconnect() {
        let wifi = NetworkPath(satisfied: true, interfaces: ["en0", "utun3"])
        let cell = NetworkPath(satisfied: true, interfaces: ["pdp_ip0", "utun3"])
        let none = NetworkPath(satisfied: false, interfaces: [])
        XCTAssertFalse(wifi.reconnects(from: nil))
        XCTAssertFalse(wifi.reconnects(from: wifi))
        XCTAssertFalse(NetworkPath(satisfied: true, interfaces: ["utun3", "en0"]).reconnects(from: wifi), "same interfaces")
        XCTAssertTrue(cell.reconnects(from: wifi))
        XCTAssertFalse(none.reconnects(from: wifi))
        XCTAssertTrue(wifi.reconnects(from: none))
    }

    /// A reset backoff starts again from its shortest wait.
    func testAResetBackoffStartsFromTheShortestWait() {
        let link = KitLink.withToken(token: "t")
        for _ in 0..<6 { _ = link.retryDelay(jitter: 1, hasWorkers: false) }
        XCTAssertEqual(link.retryDelay(jitter: 1, hasWorkers: false), 30)
        link.nudged()
        XCTAssertEqual(link.retryDelay(jitter: 1, hasWorkers: false), 0.5)
    }
}
