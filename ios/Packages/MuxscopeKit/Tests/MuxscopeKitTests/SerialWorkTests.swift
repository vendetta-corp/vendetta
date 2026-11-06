import Foundation
import XCTest

@testable import MuxscopeKit

final class SerialWorkTests: XCTestCase {
    final class Log: @unchecked Sendable {
        private let lock = NSLock()
        private var items: [Int] = []
        func add(_ item: Int) { lock.withLock { items.append(item) } }
        var all: [Int] { lock.withLock { items } }
    }

    func testWorkRunsInOrderOnItsQueueOneAtATime() async {
        let queue = DispatchQueue(label: "test.frames")
        let key = DispatchSpecificKey<Bool>()
        queue.setSpecific(key: key, value: true)
        let work = SerialWork(queue: queue)
        let log = Log()
        let busy = Log()
        // Started together: each still runs alone, on the queue, in the order asked.
        let results = await withTaskGroup(of: (Int, Int?).self) { group in
            for index in 0..<8 {
                group.addTask {
                    (index, await work.run { () -> Int? in
                        XCTAssertEqual(DispatchQueue.getSpecific(key: key), true)
                        busy.add(1)
                        XCTAssertEqual(busy.all.count, log.all.count + 1, "two pieces of work at once")
                        Thread.sleep(forTimeInterval: 0.005)
                        log.add(index)
                        return index * 10
                    })
                }
                // Asked in order: each submit reaches the queue before the next.
                try? await Task.sleep(nanoseconds: 2_000_000)
            }
            var results: [Int: Int?] = [:]
            for await (index, value) in group { results[index] = value }
            return results
        }
        XCTAssertEqual(log.all, Array(0..<8))
        for index in 0..<8 { XCTAssertEqual(results[index] ?? nil, index * 10) }
    }

    func testACallerCancelledBeforeItsTurnNeverRuns() async {
        let queue = DispatchQueue(label: "test.frames.cancel")
        let work = SerialWork(queue: queue)
        let gate = DispatchSemaphore(value: 0)
        let ran = Log()
        // The first holds the queue until let go.
        let first = Task { await work.run { () -> Int? in gate.wait(); ran.add(1); return 1 } }
        try? await Task.sleep(nanoseconds: 20_000_000)
        // A scrub moved on: the second is cancelled while it waits its turn.
        let stale = Task { await work.run { () -> Int? in ran.add(2); return 2 } }
        try? await Task.sleep(nanoseconds: 20_000_000)
        stale.cancel()
        let latest = Task { await work.run { () -> Int? in ran.add(3); return 3 } }
        gate.signal()
        let values = (await first.value, await stale.value, await latest.value)
        XCTAssertEqual(values.0, 1)
        XCTAssertNil(values.1)
        XCTAssertEqual(values.2, 3)
        XCTAssertEqual(ran.all, [1, 3])
    }

    func testAnAlreadyCancelledCallerReturnsAtOnce() async {
        let work = SerialWork(queue: DispatchQueue(label: "test.frames.early"))
        let ran = Log()
        let task = Task {
            withUnsafeCurrentTask { $0?.cancel() }
            return await work.run { () -> Int? in ran.add(1); return 1 }
        }
        let value = await task.value
        XCTAssertNil(value)
        XCTAssertEqual(ran.all, [])
    }
}
