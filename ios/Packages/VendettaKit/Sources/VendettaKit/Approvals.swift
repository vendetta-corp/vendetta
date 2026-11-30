import Foundation

/// A provider's permission dialog as the chat's card shows it, from the
/// shared kit: its headline, folded command or edit, and how it ended.
public enum Approvals {
    /// The card a message's permission dialog shows; nil for any other message.
    public static func card(_ message: Message) -> ApprovalCard? {
        message.approval.flatMap(card)
    }

    public static func card(_ approval: WireApproval) -> ApprovalCard? {
        guard let data = try? JSONEncoder().encode(approval) else { return nil }
        return approvalCard(approval: String(decoding: data, as: UTF8.self))
    }

    /// How a question or approval can still be answered, or why not, once its
    /// buttons went without an answer from here; nil while it can be answered.
    public static func note(_ answerable: WireAnswerable?) -> String? {
        guard let answerable, let data = try? JSONEncoder().encode(answerable) else { return nil }
        return answerableNote(answerable: String(decoding: data, as: UTF8.self))
    }

    /// Where each message sits among the approvals next to it.
    public static func places(_ messages: [Message]) -> [GroupPlace] {
        places(messages.map { $0.approval != nil })
    }

    /// The same, from which messages in the order shown are approvals.
    public static func places(_ approvals: [Bool]) -> [GroupPlace] {
        approvalGroupPlaces(approvals: approvals)
    }
}
