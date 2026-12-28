import Foundation
import XCTest

@testable import VendettaKit

/// Replays fixtures/kit/connect.json through the shared Rust kit's `KitEndpoints`: what the server says of its workers,
/// and which are out of reach.
final class ConnectFixturesTests: XCTestCase {
    func testEndpointsFollowTheFixture() throws {
        let url = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
            .appendingPathComponent("../../../../../fixtures/kit/connect.json").standardized
        let fixture = try JSON.parse(String(contentsOf: url, encoding: .utf8))
        let server = fixture["server"].string!
        let cases = fixture["cases"].array ?? []
        XCTAssertFalse(cases.isEmpty)
        for c in cases {
            let name = c["name"].string!
            var endpoints = KitEndpoints(server: server)
            endpoints.workers(workers: Session.workers(c["workers"].isNull ? fixture["workers"] : c["workers"]))
            for (index, step) in (c["steps"].array ?? []).enumerated() {
                let expect = step["expect"]
                let what = "\(name), step \(index)"
                switch step["do"].string! {
                case "tried": endpoints.tried()
                case "resumed": endpoints.resumed()
                case "workers": endpoints.workers(workers: Session.workers(step["workers"]))
                case "unreachable": XCTAssertEqual(endpoints.workerUnreachable(worker: step["worker"].string), expect.bool, what)
                case "serving": endpoints.serving(selfWorker: step["worker"].string, coordinatorWeb: nil)
                case "note": XCTAssertEqual(endpoints.unreachableNote(name: step["name"].string ?? ""), expect.string, what)
                case "coordinator": XCTAssertEqual(endpoints.hasWorkers(), expect.bool, what)
                case "reload":
                    let saved = endpoints.save()
                    endpoints = KitEndpoints(server: server)
                    XCTAssertTrue(endpoints.load(json: saved), what)
                    XCTAssertFalse(KitEndpoints(server: "wss://other/v1").load(json: saved), what)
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
    private var refusals = 0
    var connections: [(url: URL, socket: ScriptedSocket)] = []
    /// The paired server is a worker itself (`self_worker`), still listing desk with its endpoint.
    var pairedWorker = false
    /// Whether the paired server's list has desk linked.
    var deskLinked = true

    /// How often it was tried while down.
    var refused: Int { lock.withLock { refusals } }

    func connect(_ url: URL) async throws -> SocketConnection {
        try lock.withLock {
            let worker = url.absoluteString == Self.desk
            if down && !worker {
                refusals += 1
                throw SessionError(message: "unavailable")
            }
            // desk's own app names itself, unlinked while the coordinator is down.
            var workers = worker
                ? #","self_worker":"00112233aabbccdd","workers":[{"id":"00112233aabbccdd","name":"desk","state":"\#(down ? "unreachable" : "linked")"}]"#
                : #","workers":[{"id":"00112233aabbccdd","name":"desk","url":"\#(Self.desk)","state":"\#(deskLinked ? "linked" : "unreachable")"}]"#
            if pairedWorker && !worker { workers += #","self_worker":"8899aabbccddeeff""# }
            let socket = ScriptedSocket(replies: [
                #"{"type":"snapshot","epoch":"e","seq":3,"groups":[],"topics":[],"messages":[]\#(workers)}"#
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

final class SessionServerTests: XCTestCase {
    /// However long its server is away, the session tries that one only, and reads on from where it was.
    func testAServerOutOfReachIsWaitedForAndNoWorkerIsTried() async throws {
        let factory = FleetFactory()
        let endpoints = KitEndpoints(server: FleetFactory.coordinator.absoluteString)
        let session = Session(
            factory: factory, url: FleetFactory.coordinator, credentials: .token("secret"), pingInterval: 60,
            resume: { ("e", 3) }, endpoints: endpoints, onFrame: { _, _ in }, onState: { _ in })
        await session.start()
        let online = await eventually { await session.state == .online && endpoints.hasWorkers() }
        XCTAssertTrue(online)
        factory.setDown(true)
        // A coordinator with workers is tried at least every two seconds.
        let tried = await eventually(15) { factory.refused >= 5 }
        XCTAssertTrue(tried)
        XCTAssertFalse(endpoints.workerUnreachable(worker: "00112233aabbccdd"), "nothing says desk is unlinked")
        factory.setDown(false)
        let back = await eventually(5) { await session.state == .online }
        XCTAssertTrue(back)
        XCTAssertEqual(factory.hellos.map(\.url), Array(repeating: FleetFactory.coordinator.absoluteString, count: 2))
        XCTAssertEqual(factory.hellos.last?.hello["epoch"], "e")
        XCTAssertEqual(factory.hellos.last?.hello["cursor"], "3")
        await session.stop()
    }

    /// A worker drops off while the coordinator answers: its `workers` event, alone or in a
    /// batch, reaches the endpoints before the app hears it, and the app is told to look again.
    func testAWorkersEventMarksTheWorkerTheCoordinatorNoLongerHears() async throws {
        let factory = FleetFactory()
        let endpoints = KitEndpoints(server: FleetFactory.coordinator.absoluteString)
        let told = EndpointCount()
        let session = Session(
            factory: factory, url: FleetFactory.coordinator, credentials: .token("secret"), pingInterval: 60,
            resume: { ("e", 3) }, endpoints: endpoints, onWorkers: { await told.add() },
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
        await session.stop()
    }

    /// Paired with a worker, another worker's chats are out of reach only while that worker is unlinked.
    func testAWorkersPairingReachesTheOthersWhileTheyAreLinked() async throws {
        let factory = FleetFactory()
        factory.pairedWorker = true
        factory.deskLinked = false
        let endpoints = KitEndpoints(server: FleetFactory.coordinator.absoluteString)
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
        factory.lock.withLock { factory.deskLinked = true }
        factory.setDown(true)
        factory.setDown(false)
        let linked = await eventually(10) { !endpoints.workerUnreachable(worker: "00112233aabbccdd") }
        XCTAssertTrue(linked, "linked again, desk's chats take input here")
        await session.stop()
    }
}
