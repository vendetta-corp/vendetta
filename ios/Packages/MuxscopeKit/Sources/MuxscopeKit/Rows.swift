import Foundation

/// How a chat shows its messages.
public struct RowsOptions: Equatable, Sendable {
    /// How many of the newest rows the window holds.
    public var rows: Int
    public var showThinking: Bool
    public var showToolCalls: Bool
    /// Runs of in-between responses fold into one row; off while searching.
    public var foldResponses: Bool
    /// The chat's agent is running a turn.
    public var running: Bool

    public init(rows: Int, showThinking: Bool, showToolCalls: Bool, foldResponses: Bool, running: Bool = false) {
        self.rows = rows
        self.showThinking = showThinking
        self.showToolCalls = showToolCalls
        self.foldResponses = foldResponses
        self.running = running
    }

    var kit: KitRowsOptions {
        KitRowsOptions(
            rows: UInt32(clamping: rows), showThinking: showThinking, showToolCalls: showToolCalls,
            foldResponses: foldResponses, running: running)
    }
}

/// What a chat draws of its messages, as the kit works it out (`rows::chat_rows`).
public struct ChatRows: Equatable, Sendable {
    /// Where the window starts among the chat's messages.
    public var start: Int
    /// Earlier messages exist: "Show earlier" shows.
    public var earlier: Bool
    /// The messages shown, in order.
    public var shown: [Message]
    public var rows: [ChatRow]
    /// The running turn's status and plan, for the working bar.
    public var status: Message?
    /// Question threads by the shown message each stands in for.
    public var threads: [String: QuestionThread]
    /// The shown messages an "Interrupted" mark goes under.
    public var interrupted: Set<String>
    /// The running turn's folded run.
    public var working: Int?

    init(kit: KitChatRows) {
        start = Int(kit.start)
        earlier = kit.earlier
        let shown = Pack.messages(kit.shown)
        self.shown = shown
        rows = kit.rows.map { row in
            row.folded ? .responses(row.messages.map { shown[Int($0)] }) : .message(shown[Int(row.messages[0])])
        }
        status = kit.status.flatMap { Pack.messages($0).first }
        var threads: [String: QuestionThread] = [:]
        for thread in kit.threads {
            let ending: QuestionThread.Ending =
                switch thread.ending {
                case "answered": .answered
                case "cancelled": .cancelled
                default: .resolved
                }
            threads[thread.id] = QuestionThread(
                menus: Pack.messages(thread.menus), replies: Pack.messages(thread.replies), ending: ending,
                receipt: thread.receipt.flatMap { Pack.messages($0).first })
        }
        self.threads = threads
        interrupted = Set(kit.interrupted)
        working = kit.working.map(Int.init)
    }
}

extension ChatState {
    /// What a chat draws of its messages: the window of its newest
    /// `options.rows` rows, each running turn's responses on their own,
    /// albums, question threads, folded runs, the running turn's status and
    /// working row, and where "Interrupted" marks go.
    public func rows(_ topic: String?, _ options: RowsOptions) -> ChatRows {
        ChatRows(kit: engine.engine.rows(topic: topic, options: options.kit))
    }

    /// How many rows a chat's messages from `index` on draw, as the window counts them.
    public func rowCount(_ topic: String?, from index: Int, _ options: RowsOptions) -> Int {
        Int(engine.engine.rowCount(topic: topic, from: UInt32(clamping: max(0, index)), options: options.kit))
    }
}
