import Foundation

/// A pure kit call's results by input. List rows ask the kit the same few
/// questions on every redraw (a row's status line from its status and
/// detail); a hit costs a lock and a hash, where the call crosses into Rust
/// and back with each string copied (~0.2–1 µs). Bounded: it starts over past `limit`.
final class KitMemo<Key: Hashable, Value>: @unchecked Sendable {
    private let lock = NSLock()
    private var values: [Key: Value] = [:]
    private let limit: Int

    init(limit: Int = 512) {
        self.limit = limit
    }

    func callAsFunction(_ key: Key, _ make: (Key) -> Value) -> Value {
        lock.lock()
        if let value = values[key] {
            lock.unlock()
            return value
        }
        lock.unlock()
        let value = make(key)
        lock.lock()
        if values.count >= limit { values.removeAll(keepingCapacity: true) }
        values[key] = value
        lock.unlock()
        return value
    }
}
