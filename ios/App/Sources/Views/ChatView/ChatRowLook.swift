import SwiftUI
import VendettaKit

extension ChatView {
    /// What a row of the chat draws from: an entry whose look is unchanged is never drawn again.
    struct RowLook: Equatable {
        var row: ChatRow
        /// The day it starts on, where the row before it ends on another.
        var day: Date?
        /// A message row starts or ends a run of one sender's messages.
        var first = false
        var last = false
        /// The chat's newest message, when the row holds it.
        var latest: String?
        /// The agent works: its newest message shows so.
        var running = false
        /// How its messages draw, by message, as the kit decides it.
        var looks: [String: MessageLook] = [:]
        var thread: QuestionThread?
        /// Its messages collapsed.
        var collapsed: Set<String> = []
        var shared: WireSharedFrom?
        var readOnly = false
        /// The search match shown among its messages.
        var match: String?
        /// Its message a reference link opened, lit up for a moment.
        var highlighted: String?
        /// Where an app interrupted the turn.
        var marked = false
        /// It never got its row in the message log.
        var unlogged = false
        /// Read aloud now.
        var speaking: String?
        /// Its plan's items still in the chat's current plan: they take a reply.
        var replies: Set<String> = []
        /// Which of its tool calls are open and what they show: opening one changes its height.
        var tools = 0
        /// The routine run this row stands for, and whether it shows its messages.
        var routine: RoutineRun?
        var routineOpen = false
    }

    /// The open tool calls among a row's messages, and how far each is read, as a number.
    static func toolState(_ row: ChatRow, topic: String?, details: ToolDetails) -> Int {
        var hasher = Hasher()
        for message in row.messages {
            for (index, part) in (message.parts ?? []).enumerated() where part.run != nil {
                let id = ToolDetails.id(topic, "run:\(message.id):\(index)")
                if details.isOpen(id) { hasher.combine(id) }
            }
            for part in (message.parts ?? []).flatMap({ $0.run?.parts ?? [$0] }) where part.kind == .tool {
                guard let key = part.key else { continue }
                let id = ToolDetails.id(topic, key)
                guard details.isOpen(id) else { continue }
                hasher.combine(id)
                switch details.entry(id) {
                case .loaded(let detail)?: hasher.combine("\(detail.status)\(detail.input.count)\(detail.output?.count ?? -1)")
                case .unavailable?: hasher.combine("unavailable")
                default: hasher.combine("loading")
                }
            }
        }
        return hasher.finalize()
    }

    /// A row as it draws: without what changes with every edit of its message and shows
    /// nothing, its revision, content keys, and when it was edited, so a streaming turn's
    /// earlier responses are not drawn again as each new one arrives.
    static func steady(_ row: ChatRow) -> ChatRow {
        switch row {
        case .message(let message): .message(steady(message))
        }
    }

    static func steady(_ message: Message) -> Message {
        var message = message
        message.rev = nil
        message.same = nil
        if message.edited != nil { message.edited = 0 }
        return message
    }

    /// What a row's height depends on, as a number: its messages' revisions (before
    /// `steady` drops them) and what they and the row draw. Not what only lights it up,
    /// the search match or a highlight, nor the color scheme: those keep its height.
    static func revision(_ row: ChatRow, _ look: RowLook) -> UInt64 {
        var hasher = Hasher()
        for message in row.messages {
            hasher.combine(message.revision)
            layout(of: message, into: &hasher)
            hasher.combine(look.collapsed.contains(message.id))
            hasher.combine(message.progress == nil ? [] : look.replies.sorted())
            hasher.combine(look.looks[message.id])
        }
        hasher.combine(look.day)
        hasher.combine(look.first)
        hasher.combine(look.last)
        hasher.combine(look.latest != nil && look.running)
        if let thread = look.thread {
            hasher.combine(thread.ending)
            for message in thread.menus + thread.replies {
                hasher.combine(message.id)
                hasher.combine(message.revision)
                layout(of: message, into: &hasher)
            }
        } else {
            hasher.combine(0)
        }
        hasher.combine(look.shared?.by)
        hasher.combine(look.shared?.state)
        hasher.combine(look.readOnly)
        hasher.combine(look.marked)
        hasher.combine(look.unlogged)
        hasher.combine(look.speaking != nil)
        hasher.combine(look.tools)
        hasher.combine(look.routine?.messages.map(\.revision))
        hasher.combine(look.routineOpen)
        return UInt64(bitPattern: Int64(hasher.finalize()))
    }

    /// What of a message changes the height it draws at: its text and parts, cards and
    /// their state, and the lines under it (delivery, receipt, buttons).
    private static func layout(of message: Message, into hasher: inout Hasher) {
        hasher.combine(message.from)
        hasher.combine(message.kind)
        hasher.combine(message.format)
        hasher.combine(message.text)
        hasher.combine(message.responses)
        hasher.combine(message.thinking)
        hasher.combine(message.isThinking)
        hasher.combine(message.step)
        hasher.combine(message.buttons)
        // Cards change the height: which changes, how settled, how many files, and the link.
        for edit in message.edits ?? [] {
            hasher.combine(edit.key)
            hasher.combine(edit.status)
            hasher.combine(edit.files?.count)
        }
        hasher.combine(message.editsLink != nil)
        for part in message.parts ?? [] {
            hasher.combine(part.kind.rawValue)
            hasher.combine(part.key)
            hasher.combine(part.text)
            // A run's line and calls change as its calls go on.
            hasher.combine(part.run?.spoken)
            hasher.combine(part.run?.working)
            hasher.combine(part.run?.parts.count)
        }
        hasher.combine(message.replyPrompt)
        hasher.combine(message.replyTo)
        hasher.combine(message.blobs.count)
        for blob in message.blobs {
            hasher.combine(blob.id)
            hasher.combine(blob.mime)
            hasher.combine(blob.width)
            hasher.combine(blob.height)
        }
        hasher.combine(message.edited != nil)
        hasher.combine(message.delivery)
        hasher.combine(message.receipt)
        hasher.combine(message.cancellable)
        hasher.combine(message.error)
        hasher.combine(message.reason)
        hasher.combine(message.refusal)
        hasher.combine(message.history)
        hasher.combine(message.quiet)
        hasher.combine(message.transcript)
        hasher.combine(message.interrupted)
        if let progress = message.progress {
            hasher.combine(progress.rev)
            hasher.combine(progress.summary.done)
            hasher.combine(progress.summary.total)
            hasher.combine(progress.summary.blocked)
            hasher.combine(progress.phases.count)
            for phase in progress.phases {
                hasher.combine(phase.name)
                hasher.combine(phase.items.count)
                for item in phase.items {
                    hasher.combine(item.id)
                    hasher.combine(item.status)
                    hasher.combine(item.text)
                }
            }
        } else {
            hasher.combine(0)
        }
        if let update = message.progressUpdate {
            hasher.combine(update.plan)
            hasher.combine(update.done)
            hasher.combine(update.total)
            hasher.combine(update.changes.count)
            for change in update.changes {
                hasher.combine(change.kind)
                hasher.combine(change.item.id)
                hasher.combine(change.item.text)
            }
        } else {
            hasher.combine(0)
        }
        hasher.combine(message.progressItem?.text)
        hasher.combine(message.question?.prompt)
        hasher.combine(message.question?.options.count)
        hasher.combine(message.question?.actions.count)
        hasher.combine(message.question?.step)
        hasher.combine(message.question?.review)
        hasher.combine(message.answered?.cancelled)
        hasher.combine(message.answered?.items.count)
        if let approval = message.approval {
            hasher.combine(approval.tool)
            hasher.combine(approval.title)
            hasher.combine(approval.code)
            hasher.combine(approval.path)
            hasher.combine(approval.old)
            hasher.combine(approval.new)
            hasher.combine(approval.reason)
            hasher.combine(approval.decision)
        } else {
            hasher.combine(0)
        }
        if let secret = message.secret {
            hasher.combine(secret.request)
            hasher.combine(secret.reason)
            hasher.combine(secret.items?.count)
            hasher.combine(secret.save != nil)
            hasher.combine(secret.ask != nil)
            hasher.combine(secret.confirm != nil)
            // Its words as stored: asked again as the harnesses change, they may wrap anew.
            hasher.combine(message.secretWords.words)
        } else {
            hasher.combine(0)
        }
        hasher.combine(message.links)
        hasher.combine(message.refs?.count)
        hasher.combine(message.alert)
        hasher.combine(message.page)
        hasher.combine(message.timer != nil)
        hasher.combine(message.origin?.kind)
        hasher.combine(message.origin?.name)
        hasher.combine(message.origin?.topic)
        hasher.combine(message.marks?.count)
        hasher.combine(message.marked?.count)
        hasher.combine(message.spoken?.count)
        hasher.combine(message.pageMarks?.count)
        hasher.combine(message.mentions?.count)
        hasher.combine(message.note?.by.name)
        hasher.combine(message.note?.mentions.count)
        hasher.combine(message.isOwn)
        hasher.combine(message.offersSendAgain)
        hasher.combine(message.isStatus)
        hasher.combine(message.inGroup?.cut)
        hasher.combine(message.inGroup?.withheld?.count)
        hasher.combine(message.inGroup?.linked)
        hasher.combine(message.inGroup?.name)
    }
}
