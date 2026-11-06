import Foundation

/// Work done one piece at a time on one queue, in the order asked: a caller
/// cancelled before its turn gets nil and its work never runs, so a stale
/// request (a scrubbed-past frame) costs nothing.
public final class SerialWork: @unchecked Sendable {
    private let queue: DispatchQueue

    public init(queue: DispatchQueue) {
        self.queue = queue
    }

    public func run<T: Sendable>(_ work: @escaping @Sendable () -> T?) async -> T? {
        let skip = Flag()
        return await withTaskCancellationHandler {
            await withCheckedContinuation { continuation in
                queue.async {
                    continuation.resume(returning: skip.isSet ? nil : work())
                }
            }
        } onCancel: {
            skip.set()
        }
    }

    private final class Flag: @unchecked Sendable {
        private let lock = NSLock()
        private var value = false
        var isSet: Bool { lock.withLock { value } }
        func set() { lock.withLock { value = true } }
    }
}
