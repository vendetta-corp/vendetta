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
}

/// Every view a start shows as time passes, as the kit words them
/// (`start_views`): asked once as the start changes; a clock's tick picks
/// one without asking the kit.
public struct StartTimeline: Equatable, Sendable {
    public struct Timed: Equatable, Sendable {
        public var from: Int64
        public var view: StartView
    }

    public let views: [Timed]

    /// The start's views; nil when the kit cannot read it.
    public init?(_ start: WireStart) {
        guard let data = try? JSONEncoder().encode(start) else { return nil }
        let views = startViews(start: String(decoding: data, as: UTF8.self)).map { Timed(from: $0.fromMs, view: StartView(kit: $0.view)) }
        guard !views.isEmpty else { return nil }
        self.views = views
    }

    /// The view at `now`.
    public func view(at now: Date = Date()) -> StartView {
        let ms = Int64(now.timeIntervalSince1970 * 1000)
        return views.last { $0.from <= ms }?.view ?? views[0].view
    }
}

extension WireStart {
    /// Where its agent will run, as its chat names it once it does (`start_place`): its computer, its sandbox there,
    /// and the kind of run that computer is, which `workers` tells for one already going.
    public func goes(among workers: [WireWorkerAddress]) -> (host: String?, sandbox: String?, run: WireRunKind?) {
        let json = { (value: any Encodable) in (try? JSONEncoder().encode(value)).map { String(decoding: $0, as: UTF8.self) } ?? "" }
        let to = startPlace(start: json(self), workers: json(workers))
        return (to.host, to.sandbox, to.run.map { WireRunKind(kind: $0.kind, name: $0.name, glyph: $0.glyph, svg: $0.svg, png: $0.png) })
    }
}

extension Topic {
    /// Its start as the chat shows it at `now`, while the agent starts. Views
    /// keep a `StartTimeline` instead, as their chat's model does.
    public func startView(at now: Date = Date()) -> StartView? {
        start.flatMap(StartTimeline.init)?.view(at: now)
    }

    /// The agent is starting: nothing is sent to it yet, so the composer
    /// queues, and it cannot be stopped or interrupted; it can be deleted.
    public var starting: Bool { start != nil }
}
