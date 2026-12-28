import Foundation

/// The pinned plan above the composer: done of total, the step in hand, and the bar's fill
/// (`crates/kit/src/plan_bar.rs`).
/// Where the step in hand stands.
public enum StepStatus: String, Codable, Equatable, Sendable {
    case running
    case blocked
    case pending
}

public struct PlanBar: Codable, Equatable, Sendable {
    public var done: Int
    public var total: Int
    /// The step in progress, else the next one; none when the plan is done.
    public var step: String?
    /// That step's status.
    public var stepStatus: StepStatus?
    /// The step in words, "Plan finished" once there is none.
    public var says: String
    /// Done over total, 0 to 1.
    public var fraction: Double
    public var finished: Bool
    public var blocked: Bool

    public init(done: Int, total: Int, step: String? = nil, stepStatus: StepStatus? = nil, says: String, fraction: Double, finished: Bool, blocked: Bool = false) {
        self.done = done
        self.total = total
        self.step = step
        self.stepStatus = stepStatus
        self.says = says
        self.fraction = fraction
        self.finished = finished
        self.blocked = blocked
    }
}

/// A message sent while the agent works, as the card above the composer shows it
/// (`crates/kit/src/queued.rs`).
public struct QueuedCard: Codable, Equatable, Sendable, Identifiable {
    public enum Waits: String, Codable, Sendable {
        /// Goes after the turn: `queue` requests.
        case queue
        /// The agent's harness has it: `press` on the message.
        case harness
        /// It waits on this device for its server.
        case device
    }

    public enum Action: String, Codable, Sendable {
        /// `press` with `n:now` on a harness card.
        case sendNow = "send_now"
        /// `queue` edit on a queue card.
        case edit
        /// `queue` again on a queue card nobody knows the fate of.
        case again
        /// `queue` remove on a queue card, `press` with `n:cancel` on a harness card.
        case remove
    }

    public var id: String
    public var text: String
    public var waits: Waits
    /// A queue item handed to the agent, whose turn is still going.
    public var sending: Bool
    /// What it waits for, in place of "Queued", where Vendetta knows it.
    public var reason: String?
    public var actions: [Action]

    public init(id: String, text: String, waits: Waits, sending: Bool = false, reason: String? = nil, actions: [Action]) {
        self.id = id
        self.text = text
        self.waits = waits
        self.sending = sending
        self.reason = reason
        self.actions = actions
    }
}

public struct Queued: Codable, Equatable, Sendable {
    public var cards: [QueuedCard]
    /// A refused message stopped the queue: Resume goes on.
    public var paused: Bool

    public init(cards: [QueuedCard], paused: Bool = false) {
        self.cards = cards
        self.paused = paused
    }
}

extension ChatState {
    /// A chat's plan as one bar; none without a plan. Read when the plan changes, not while drawing.
    public func planBar(_ topic: String?) -> PlanBar? {
        engine.engine.planBar(topic: topic).flatMap { try? JSONDecoder().decode(PlanBar.self, from: Data($0.utf8)) }
    }

    /// The cards above a chat's composer: its waiting messages, then its queue.
    /// `deliversNow`: its harness takes Send now. Read when they change, not while drawing.
    public func queued(_ topic: String?, running: Bool, deliversNow: Bool) -> Queued {
        let json = engine.engine.queued(topic: topic, running: running, deliversNow: deliversNow)
        return (try? JSONDecoder().decode(Queued.self, from: Data(json.utf8))) ?? Queued(cards: [], paused: false)
    }
}
