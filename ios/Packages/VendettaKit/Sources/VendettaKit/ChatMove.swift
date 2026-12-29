import Foundation

extension KitHostOption: Identifiable {}

/// Moving a chat to another computer, as the kit decides it (`crates/kit/src/chat_move.rs`).
public enum ChatMove {
    public static let movePollNs: UInt64 = 2_000_000_000

    private static func json<T: Encodable>(_ value: T) -> String {
        (try? JSONEncoder().encode(value)).flatMap { String(data: $0, encoding: .utf8) } ?? "[]"
    }

    public static func canMoveChat(
        workers: [WireWorkerAddress],
        harnesses: [WireHarness],
        provider: String?,
        topicWorkerId: String?,
        selfWorker: String?,
        master: Bool,
        hasSandbox: Bool,
        declared: Bool,
        shared: Bool,
        starting: Bool,
        moveUnsupported: Bool,
        moving: Bool
    ) -> Bool {
        chatMoveCanMoveChat(
            workersJson: json(workers),
            harnessesJson: json(harnesses),
            provider: provider,
            topicWorkerId: topicWorkerId,
            selfWorker: selfWorker,
            master: master,
            hasSandbox: hasSandbox,
            declared: declared,
            shared: shared,
            starting: starting,
            moveUnsupported: moveUnsupported,
            moving: moving)
    }

    public static func hostOptions(
        workers: [WireWorkerAddress],
        topicWorkerId: String?,
        selfWorker: String?,
        movingTo: String?,
        projectId: String?,
        projectPlaces: [WireProjectPlace]?
    ) -> [KitHostOption] {
        chatMoveHostOptions(
            workersJson: json(workers),
            topicWorkerId: topicWorkerId,
            selfWorker: selfWorker,
            movingTo: movingTo,
            projectId: projectId,
            projectPlacesJson: projectPlaces.map { json($0) })
    }

    public static func hostStatus(state: String?, waiting: String?) -> String {
        chatMoveHostStatus(state: state, waiting: waiting)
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

    public static func confirmSentence(to: String, inTurn: Bool) -> String {
        chatMoveConfirmSentence(to: to, inTurn: inTurn)
    }

    public static func banner(
        to: String, from: String?, state: String? = nil, waiting: String? = nil, trouble: String? = nil
    ) -> KitMoveBanner {
        chatMoveBanner(to: to, from: from, state: state, waiting: waiting, trouble: trouble)
    }

    public static func decide(reason: String?, message: String) -> KitMoveDecision {
        chatMoveDecide(reason: reason, message: message)
    }
}
