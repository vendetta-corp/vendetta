import Foundation

/// A new agent's start as its chat shows it, worded by the shared kit (`start_view`).
public struct StartView: Equatable, Sendable {
    public enum Tone: String, Sendable {
        /// Starting: a quiet spinner.
        case quiet
        /// A dialog in its terminal waits for the owner.
        case attention
        /// It did not start.
        case error
    }

    /// `launching`, `waiting`, `needs_you`, or `failed`.
    public var phase: String
    /// The line beside the spinner or warning.
    public var title: String
    /// The sentence under it, if any.
    public var detail: String?
    public var tone: Tone
    public var spinner: Bool
    /// Offer Retry (`agents retry {topic}`).
    public var retry: Bool
    /// The composer adds to the chat's queue instead of sending.
    public var queues: Bool

    public var failed: Bool { phase == "failed" }

    init(kit view: KitStartView) {
        phase = view.phase
        title = view.title
        detail = view.detail
        tone = Tone(rawValue: view.tone) ?? .quiet
        spinner = view.spinner
        retry = view.retry
        queues = view.queues
    }

    /// A start as the chat shows it at `now`; nil when the kit cannot read it.
    public init?(_ start: WireStart, now: Date = Date()) {
        guard let data = try? JSONEncoder().encode(start),
            let view = startView(start: String(decoding: data, as: UTF8.self), nowMs: Int64(now.timeIntervalSince1970 * 1000))
        else { return nil }
        self.init(kit: view)
    }
}

extension Topic {
    /// Its start as the chat shows it at `now`, while the agent starts.
    public func startView(at now: Date = Date()) -> StartView? {
        start.flatMap { StartView($0, now: now) }
    }

    /// The agent is starting: nothing is sent to it yet, so the composer
    /// queues, and it cannot be stopped or interrupted; it can be deleted.
    public var starting: Bool { start != nil }
}
