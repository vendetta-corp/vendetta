import Foundation
import MuxscopeKit

/// A draft in a shared chat that names one of its people: it goes to them as
/// a note, never to the agent (docs/app-protocol.md, "Notes between people").
struct NoteDraft: Equatable {
    /// The chat's people it names, in the kit's order.
    var people: [WireNotePerson]
    /// Why it cannot go as it is: a note carries no attachments or reply.
    var blocked: String?

    var mentions: [String] { people.map(\.name) }
}

/// Notes between the people of a shared chat: who else sees it, for @, and
/// sending a note. Nothing here is retried.
extension AppModel {
    /// Whether anyone else sees the chat: another person shares it, or this
    /// person shares it with someone.
    func isSharedChat(_ topic: String?) -> Bool {
        guard let topic, let info = state.topics[topic] else { return false }
        return info.shared != nil || !info.shares.isEmpty
    }

    /// The chat's other people as last listed; none outside a shared chat.
    func people(of topic: String?) -> [WireNotePerson] {
        guard let topic, isSharedChat(topic) else { return [] }
        return chatPeople[topic] ?? []
    }

    /// Asks who else sees a shared chat. A failure leaves them out: @ lists
    /// what it lists elsewhere.
    func refreshChatPeople(_ topic: String) async {
        guard isSharedChat(topic) else { return }
        switch await request("notes", "people", ["topic": .string(topic)]) {
        case .done(let value):
            chatPeople[topic] = (value["people"].array ?? []).compactMap { try? $0.decode(WireNotePerson.self) }
        case .failed, .uncertain:
            chatPeople[topic] = nil
        }
    }

    /// What @ lists in a chat: its people first, then agents and tasks.
    func mentionChoices(topic: String?, term: String) -> [Mention] {
        Mention.listed(people: people(of: topic), others: mentions(), term: term)
    }

    /// The note a draft is, when it names any of the chat's people.
    func noteDraft(topic: String?, text: String, attachments: Int, replying: Bool) -> NoteDraft? {
        let named = Mention.peopleNamed(text, people: people(of: topic))
        guard !named.isEmpty else { return nil }
        let blocked: String? =
            attachments > 0 ? "A note goes without attachments. Remove them to send it."
            : replying ? "A note goes without a reply. Cancel the reply to send it." : nil
        return NoteDraft(people: named, blocked: blocked)
    }

    /// Sends a note to the people it names; true once Muxscope took it. Its
    /// message arrives as any other does.
    func addNote(topic: String, text: String, mentions: [String]) async -> Bool {
        notesSending.insert(topic)
        defer { notesSending.remove(topic) }
        let args: JSON = ["topic": .string(topic), "text": .string(text), "mentions": .array(mentions.map(JSON.string))]
        switch await request("notes", "add", args) {
        case .done:
            Haptics.send()
            return true
        case .failed(let message):
            Haptics.error()
            toast = Toast(text: message, isError: true)
            return false
        case .uncertain(let message):
            Haptics.error()
            toast = Toast(text: "\(message) It may have gone; check the chat before sending it again.", isError: true)
            return false
        }
    }
}
