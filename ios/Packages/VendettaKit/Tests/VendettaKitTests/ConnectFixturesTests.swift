import Foundation
import XCTest

@testable import VendettaKit

/// Replays fixtures/kit/connect.json through the shared Rust kit's `KitEndpoints`: which endpoint
/// the app connects to, its paired server or a worker directly, step by step on a scripted clock.
final class ConnectFixturesTests: XCTestCase {
    func testEndpointsFollowTheFixture() throws {
        let url = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
            .appendingPathComponent("../../../../../fixtures/kit/connect.json").standardized
        let fixture = try JSON.parse(String(contentsOf: url, encoding: .utf8))
        let fallback = Int64(fixture["timers"]["fallback_ms"].number!)
        let retry = Int64(fixture["timers"]["retry_ms"].number!)
        let coordinator = fixture["coordinator"].string!
        let cases = fixture["cases"].array ?? []
        XCTAssertFalse(cases.isEmpty)
        for c in cases {
            let name = c["name"].string!
            let workers = Session.workers(c["workers"].isNull ? fixture["workers"] : c["workers"])
            var endpoints = KitEndpoints(coordinator: coordinator, fallbackMs: fallback, retryMs: retry)
            endpoints.workers(workers: workers)
            for (index, step) in (c["steps"].array ?? []).enumerated() {
                let at = Int64(step["at"].number!)
                let expect = step["expect"]
                let what = "\(name), step \(index)"
                switch step["do"].string! {
                case "target":
                    let target = endpoints.target(nowMs: at)
                    XCTAssertEqual(target.url, expect["url"].string, what)
                    XCTAssertEqual(target.worker?.name, expect["worker"].string, what)
                    XCTAssertEqual(target.fresh, expect["fresh"].bool, what)
                case "answered": endpoints.answered(nowMs: at)
                case "failed": endpoints.failed(nowMs: at)
                case "retry": XCTAssertEqual(endpoints.retryDue(nowMs: at), expect.string, what)
                case "back": endpoints.coordinatorAnswered()
                case "alive": endpoints.alive(nowMs: at)
                case "resumed": endpoints.resumed(nowMs: at)
                case "direct": XCTAssertEqual(endpoints.direct()?.name, expect.string, what)
                case "workers": endpoints.workers(workers: Session.workers(step["workers"]))
                case "unreachable": XCTAssertEqual(endpoints.workerUnreachable(worker: step["worker"].string), expect.bool, what)
                case "serving": endpoints.serving(selfWorker: step["worker"].string)
                case "note": XCTAssertEqual(endpoints.unreachableNote(name: step["name"].string ?? ""), expect.string, what)
                case "coordinator": XCTAssertEqual(endpoints.hasWorkers(), expect.bool, what)
                case "reload":
                    let saved = endpoints.save()
                    endpoints = KitEndpoints(coordinator: coordinator, fallbackMs: fallback, retryMs: retry)
                    XCTAssertTrue(endpoints.load(json: saved), what)
                    XCTAssertFalse(
                        KitEndpoints(coordinator: "wss://other/v1", fallbackMs: fallback, retryMs: retry).load(json: saved), what)
                case let other: XCTFail("\(what): unknown step \(other)")
                }
            }
        }
    }
}

/// A coordinator and its worker desk: each connection answers its first frame with a snapshot,
/// the coordinator's naming desk; while `down`, connections to the coordinator fail.
final class FleetFactory: SocketFactory, @unchecked Sendable {
    static let coordinator = URL(string: "wss://coordinator.invalid/v1")!
    static let desk = "wss://desk.invalid/v1"
    let lock = NSLock()
    var down = false
    var connections: [(url: URL, socket: ScriptedSocket)] = []
    /// Each endpoint's snapshot topics, as JSON: the same chats, each endpoint's own ids.
    var coordinatorTopics = "[]"
    var deskTopics = "[]"
    /// The paired server is a worker itself (`self_worker`), still listing desk with its endpoint.
    var pairedWorker = false
    /// Whether the paired server's list has desk linked.
    var deskLinked = true

    func connect(_ url: URL) async throws -> SocketConnection {
        try lock.withLock {
            let worker = url.absoluteString == Self.desk
            if down && !worker { throw SessionError(message: "unavailable") }
            // desk's own app names itself, unlinked while the coordinator is down.
            var workers = worker
                ? #","self_worker":"00112233aabbccdd","workers":[{"id":"00112233aabbccdd","name":"desk","state":"\#(down ? "unreachable" : "linked")"}]"#
                : #","workers":[{"id":"00112233aabbccdd","name":"desk","url":"\#(Self.desk)","state":"\#(deskLinked ? "linked" : "unreachable")"}]"#
            if pairedWorker && !worker { workers += #","self_worker":"8899aabbccddeeff""# }
            let socket = ScriptedSocket(replies: [
                #"{"type":"snapshot","epoch":"e","seq":3,"groups":[],"topics":\#(worker ? deskTopics : coordinatorTopics),"messages":[]\#(workers)}"#
            ])
            connections.append((url, socket))
            return socket
        }
    }

    func setDown(_ value: Bool) {
        let open = lock.withLock {
            down = value
            return connections.filter { $0.url == Self.coordinator }.map(\.socket)
        }
        if value { open.forEach { $0.drop() } }
    }

    /// Each connection's URL and first frame.
    var hellos: [(url: String, hello: JSON)] {
        lock.withLock { connections }.compactMap { connection in
            connection.socket.sentSoFar.first.flatMap { try? JSON.parse($0) }.map { (connection.url.absoluteString, $0) }
        }
    }
}

actor EndpointCount {
    var count = 0
    var seen: [Bool] = []
    func add() { count += 1 }
    func saw(_ unreachable: Bool) { seen.append(unreachable) }
}

/// The servers a send was said to go to.
actor NotedServers {
    var servers: [String?] = []
    func add(_ server: String?) { servers.append(server) }
}

actor DirectRecorder {
    var direct: [String?] = []
    func record(_ worker: KitWorker?) { if direct.last != .some(worker?.name) { direct.append(worker?.name) } }
}

/// What an app holds across endpoints: the snapshot's chats, the open chat, and the drafts.
actor CarriedChat {
    var topics: [KitCarryTopic] = []
    var open: String?
    var drafts: [String: String]
    var opened: [String?] = []
    private let carry = EndpointCarry()
    private var direct: String?

    init(open: String, drafts: [String: String]) {
        self.open = open
        self.drafts = drafts
    }

    func endpoint(_ worker: KitWorker?) {
        guard worker?.id != direct else { return }
        direct = worker?.id
        carry.switched(from: topics)
    }

    func frame(_ frame: JSON) {
        guard frame["type"] == "snapshot" else { return }
        topics = (frame["topics"].array ?? []).map { KitCarryTopic(id: $0["id"].string ?? "", fleetKey: $0["fleet_key"].string) }
        guard let moves = carry.landed(on: topics, drafts: drafts) else { return }
        open = open.flatMap(moves.open)
        drafts = moves.drafts
        opened.append(open)
    }
}

final class SessionFallbackTests: XCTestCase {
    /// QA item B: the coordinator and desk give one chat different ids. The open chat and its
    /// draft move to desk's id when desk serves, and back when the coordinator does again.
    func testTheOpenChatAndItsDraftCarryOverEachEndpointSwitch() async throws {
        let factory = FleetFactory()
        factory.coordinatorTopics = #"[{"id":"t3","fleet_key":"aa"},{"id":"t4","fleet_key":"bb"}]"#
        factory.deskTopics = #"[{"id":"t11","fleet_key":"bb"},{"id":"t12","fleet_key":"aa"}]"#
        let endpoints = KitEndpoints(coordinator: FleetFactory.coordinator.absoluteString, fallbackMs: 300, retryMs: 1_000)
        let app = CarriedChat(open: "t3", drafts: ["t3": "half a thought", "": "to the root"])
        let session = Session(
            factory: factory, url: FleetFactory.coordinator, credentials: .token("secret"), pingInterval: 60,
            resume: { ("e", 3) }, endpoints: endpoints, onEndpoint: { await app.endpoint($0) },
            onFrame: { frame, _ in await app.frame(frame) }, onState: { _ in })
        await session.start()
        let online = await eventually { await session.state == .online && endpoints.hasWorkers() }
        XCTAssertTrue(online)

        factory.setDown(true)
        let onDesk = await eventually { await app.open == "t12" }
        XCTAssertTrue(onDesk)
        let deskDrafts = await app.drafts
        XCTAssertEqual(deskDrafts, ["t12": "half a thought", "": "to the root"])

        factory.setDown(false)
        let back = await eventually(10) { await app.open == "t3" && endpoints.direct() == nil }
        XCTAssertTrue(back)
        let drafts = await app.drafts
        XCTAssertEqual(drafts, ["t3": "half a thought", "": "to the root"])
        let opened = await app.opened
        XCTAssertEqual(opened, ["t12", "t3"])
        await session.stop()
    }

    func testAWorkerServesWhileTheCoordinatorIsDownAndTheAppMovesBack() async throws {
        let factory = FleetFactory()
        let endpoints = KitEndpoints(coordinator: FleetFactory.coordinator.absoluteString, fallbackMs: 300, retryMs: 1_000)
        let recorder = DirectRecorder()
        let session = Session(
            factory: factory, url: FleetFactory.coordinator, credentials: .token("secret"), pingInterval: 60,
            resume: { ("e", 3) }, endpoints: endpoints, onEndpoint: { await recorder.record($0) },
            onFrame: { _, _ in }, onState: { _ in })
        await session.start()
        let online = await eventually { await session.state == .online }
        XCTAssertTrue(online)
        XCTAssertTrue(endpoints.hasWorkers())

        factory.setDown(true)
        let direct = await eventually { await session.state == .online && endpoints.direct()?.name == "desk" }
        XCTAssertTrue(direct)
        let toDesk = try XCTUnwrap(factory.hellos.last)
        XCTAssertEqual(toDesk.url, FleetFactory.desk)
        // Another endpoint: a fresh snapshot, no cursor into the coordinator's log.
        XCTAssertEqual(toDesk.hello["epoch"], "")
        XCTAssertEqual(toDesk.hello["cursor"], "0")
        XCTAssertEqual(toDesk.hello["token"], "secret")

        factory.setDown(false)
        let back = await eventually(10) {
            await session.state == .online && endpoints.direct() == nil
                && factory.hellos.last?.url == FleetFactory.coordinator.absoluteString
        }
        XCTAssertTrue(back)
        // The trial, then the connection that moves back, both fresh.
        let last = factory.hellos.suffix(2)
        XCTAssertEqual(last.map(\.url), [FleetFactory.coordinator.absoluteString, FleetFactory.coordinator.absoluteString])
        XCTAssertEqual(last.map { $0.hello["epoch"] }, ["", ""])
        let shown = await recorder.direct
        XCTAssertEqual(shown, [nil, "desk", nil])
        await session.stop()
    }

    /// QA Stage C (2): the coordinator restarted, its first snapshot named no workers (its app
    /// could not read them yet), and then it accepted connections and never answered. The app
    /// kept the workers it knew, gave up on the silent coordinator, and a worker served.
    func testAWorkerServesWhenTheRestartedCoordinatorNamesNoneAndThenGoesSilent() async throws {
        let factory = RestartingCoordinator()
        let endpoints = KitEndpoints(coordinator: FleetFactory.coordinator.absoluteString, fallbackMs: 1_000, retryMs: 60_000)
        let session = Session(
            factory: factory, url: FleetFactory.coordinator, credentials: .token("secret"), pingInterval: 60,
            resume: { ("e", 3) }, endpoints: endpoints, onFrame: { _, _ in }, onState: { _ in })
        await session.start()
        let online = await eventually { await session.state == .online && endpoints.hasWorkers() }
        XCTAssertTrue(online)
        factory.restart()
        let empty = await eventually {
            let state = await session.state
            return factory.coordinatorConnections == 2 && state == .online
        }
        XCTAssertTrue(empty)
        XCTAssertTrue(endpoints.hasWorkers(), "an empty list keeps the workers known")
        factory.restart()
        let direct = await eventually(LinkHealth.connectTimeout + 10) {
            await session.state == .online && endpoints.direct()?.name == "desk"
        }
        XCTAssertTrue(direct)
        await session.stop()
    }

    /// A worker drops off while the coordinator answers: its `workers` event, alone or in a
    /// batch, reaches the endpoints before the app hears it, and the app is told to look again.
    func testAWorkersEventMarksTheWorkerTheCoordinatorNoLongerHears() async throws {
        let factory = FleetFactory()
        let endpoints = KitEndpoints(coordinator: FleetFactory.coordinator.absoluteString, fallbackMs: 60_000, retryMs: 60_000)
        let told = EndpointCount()
        let session = Session(
            factory: factory, url: FleetFactory.coordinator, credentials: .token("secret"), pingInterval: 60,
            resume: { ("e", 3) }, endpoints: endpoints, onEndpoint: { _ in await told.add() },
            onFrame: { frame, _ in
                // The endpoints have it before the app does.
                if Session.workersEvent(frame) != nil { await told.saw(endpoints.workerUnreachable(worker: "00112233aabbccdd")) }
            }, onState: { _ in })
        await session.start()
        let online = await eventually { await session.state == .online && endpoints.hasWorkers() }
        XCTAssertTrue(online)
        XCTAssertFalse(endpoints.workerUnreachable(worker: "00112233aabbccdd"))
        let before = await told.count
        let socket = try XCTUnwrap(factory.connections.last?.socket)
        let desk = { (state: String) in #"{"type":"workers","workers":[{"id":"00112233aabbccdd","name":"desk","url":"\#(FleetFactory.desk)","state":"\#(state)"}]}"# }
        socket.reply(#"{"type":"events","events":[\#(desk("unreachable"))]}"#)
        let dropped = await eventually { endpoints.workerUnreachable(worker: "00112233aabbccdd") }
        XCTAssertTrue(dropped)
        socket.reply(desk("linked"))
        let linked = await eventually { !endpoints.workerUnreachable(worker: "00112233aabbccdd") }
        XCTAssertTrue(linked)
        let after = await told.count
        XCTAssertEqual(after - before, 2, "each list tells the app")
        let seen = await told.seen
        XCTAssertEqual(seen, [true, false])
        XCTAssertNil(endpoints.direct(), "a worker dropping off is no reason to leave the coordinator")
        await session.stop()
    }

    /// A worker's pairing never moves to another worker, whatever its list names, and another
    /// worker's chats are out of reach only while that worker is unlinked.
    func testAWorkersPairingNeverFallsBack() async throws {
        let factory = FleetFactory()
        factory.pairedWorker = true
        factory.deskLinked = false
        let endpoints = KitEndpoints(coordinator: FleetFactory.coordinator.absoluteString, fallbackMs: 300, retryMs: 1_000)
        let session = Session(
            factory: factory, url: FleetFactory.coordinator, credentials: .token("secret"), pingInterval: 60,
            resume: { ("e", 3) }, endpoints: endpoints, onFrame: { _, _ in }, onState: { _ in })
        await session.start()
        let online = await eventually { await session.state == .online && endpoints.pairedWorker() != nil }
        XCTAssertTrue(online)
        XCTAssertFalse(endpoints.hasWorkers())
        XCTAssertTrue(endpoints.workerUnreachable(worker: "00112233aabbccdd"))
        XCTAssertFalse(endpoints.workerUnreachable(worker: "8899aabbccddeeff"))
        XCTAssertTrue(endpoints.unreachableNote(name: "desk").hasPrefix("desk isn't linked to the coordinator."))

        factory.setDown(true)
        // Well past the fallback: still trying its own server only.
        try await Task.sleep(nanoseconds: 1_500_000_000)
        XCTAssertNil(endpoints.direct())
        XCTAssertEqual(endpoints.target(nowMs: Session.now()).url, FleetFactory.coordinator.absoluteString)
        factory.lock.withLock { factory.deskLinked = true }
        factory.setDown(false)
        let back = await eventually(10) { await session.state == .online }
        XCTAssertTrue(back)
        let linked = await eventually { !endpoints.workerUnreachable(worker: "00112233aabbccdd") }
        XCTAssertTrue(linked, "linked again, desk's chats take input here")
        XCTAssertEqual(Set(factory.hellos.map(\.url)), [FleetFactory.coordinator.absoluteString])
        await session.stop()
    }

    /// The coordinator answered again, and the app is already said to be back on it: a send
    /// written before the worker's link closes still went to the worker.
    func testASendNamesTheServerItsOwnConnectionGoesTo() async throws {
        let factory = FleetFactory()
        // Never due: the test says itself when the coordinator answered.
        let endpoints = KitEndpoints(coordinator: FleetFactory.coordinator.absoluteString, fallbackMs: 300, retryMs: 600_000)
        let session = Session(
            factory: factory, url: FleetFactory.coordinator, credentials: .token("secret"), pingInterval: 60,
            resume: { ("e", 3) }, endpoints: endpoints, onFrame: { _, _ in }, onState: { _ in })
        await session.start()
        let online = await eventually { await session.state == .online && endpoints.hasWorkers() }
        XCTAssertTrue(online)
        let noted = NotedServers()
        let send: JSON = ["type": "send", "client_id": "c1", "text": "hi"]
        let first = await session.sendChecked(send) { await noted.add($0) }
        XCTAssertEqual(first, .written)

        factory.setDown(true)
        let direct = await eventually { await session.state == .online && endpoints.direct()?.name == "desk" }
        XCTAssertTrue(direct)
        endpoints.coordinatorAnswered()
        XCTAssertNil(endpoints.direct())
        let second = await session.sendChecked(send) { await noted.add($0) }
        XCTAssertEqual(second, .written)
        let servers = await noted.servers
        XCTAssertEqual(servers, [nil, "00112233aabbccdd"])
        await session.stop()
    }

    func testAPairingWithoutWorkersStaysOnItsServer() async throws {
        let factory = ScriptedFactory([[#"{"type":"snapshot","epoch":"e","seq":3,"groups":[],"topics":[],"messages":[]}"#]], failures: 0)
        let endpoints = KitEndpoints(coordinator: "wss://example.invalid/v1", fallbackMs: 0, retryMs: 0)
        let session = Session(
            factory: factory, url: URL(string: "wss://example.invalid/v1")!, credentials: .token("t"), pingInterval: 60,
            resume: { ("e", 3) }, endpoints: endpoints, onFrame: { _, _ in }, onState: { _ in })
        await session.start()
        let online = await eventually { await session.state == .online }
        XCTAssertTrue(online)
        XCTAssertFalse(endpoints.hasWorkers())
        XCTAssertNil(endpoints.direct())
        await session.stop()
    }
}

/// A coordinator that restarts: its first connection names desk; after a restart its next
/// names no workers; after another, each is accepted and never answered. Desk always answers.
final class RestartingCoordinator: SocketFactory, @unchecked Sendable {
    let lock = NSLock()
    var restarts = 0
    var open: [ScriptedSocket] = []
    private var coordinator = 0

    var coordinatorConnections: Int { lock.withLock { coordinator } }

    func connect(_ url: URL) async throws -> SocketConnection {
        lock.withLock {
            let snapshot = #"{"type":"snapshot","epoch":"e","seq":3,"groups":[],"topics":[],"messages":[]"#
            guard url.absoluteString != FleetFactory.desk else { return ScriptedSocket(replies: [snapshot + "}"]) }
            coordinator += 1
            let replies: [String] = switch restarts {
            case 0: [snapshot + #","workers":[{"id":"00112233aabbccdd","name":"desk","url":"\#(FleetFactory.desk)","state":"linked"}]}"#]
            case 1: [snapshot + "}"]
            default: []
            }
            let socket = ScriptedSocket(replies: replies)
            open.append(socket)
            return socket
        }
    }

    func restart() {
        let dropped = lock.withLock {
            restarts += 1
            defer { open = [] }
            return open
        }
        dropped.forEach { $0.drop() }
    }
}
