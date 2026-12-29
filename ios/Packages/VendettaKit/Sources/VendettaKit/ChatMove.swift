import Foundation

/// Moving a chat to another computer, as the kit decides it (`crates/kit/src/chat_move.rs`).
public enum ChatMove {
    public static let copyLacksPollNs: UInt64 = 2_000_000_000
    public static let movePollNs: UInt64 = 2_000_000_000

    private static func json<T: Encodable>(_ value: T) -> String {
        (try? JSONEncoder().encode(value)).flatMap { String(data: $0, encoding: .utf8) } ?? "[]"
    }

    public static func targets(workers: [WireWorkerAddress], topicWorkerId: String?, selfWorker: String?) -> [KitMoveTarget] {
        chatMoveTargets(workersJson: json(workers), topicWorkerId: topicWorkerId, selfWorker: selfWorker)
    }

    public static func currentComputer(
        workers: [WireWorkerAddress], topicWorkerId: String?, topicWorkerName: String?, selfWorker: String?
    ) -> String? {
        chatMoveCurrentComputer(
            workersJson: json(workers), topicWorkerId: topicWorkerId, topicWorkerName: topicWorkerName, selfWorker: selfWorker)
    }

    public static func harnessMoves(provider: String?, harnesses: [WireHarness]) -> Bool {
        chatMoveHarnessMoves(provider: provider, harnessesJson: json(harnesses))
    }

    public static func stopSentence(to: String) -> String {
        chatMoveStopSentence(to: to)
    }

    public static func banner(to: String, from: String?, trouble: String?) -> KitMoveBanner {
        chatMoveBanner(to: to, from: from, trouble: trouble)
    }

    public static func decide(reason: String?, message: String, stoppedJustNow: Bool, elapsedMs: UInt32) -> KitMoveDecision {
        chatMoveDecide(reason: reason, message: message, stoppedJustNow: stoppedJustNow, elapsedMs: elapsedMs)
    }
}
