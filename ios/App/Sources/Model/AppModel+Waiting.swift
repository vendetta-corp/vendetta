import Foundation
import VendettaKit

/// The owner's messages written while the server is away: each waits on this iPhone, however long, and goes once by
/// itself, in its chat, in the order written. The kit keeps them (`chat/held.rs`), over a restart of the app too.
extension AppModel {
    /// Whether a message just put in its chat waits rather than goes: earlier ones of its chat wait, or its server is
    /// away and it has files to upload. Others wait once the link was checked (`write`).
    func waits(_ client: String, files: Bool) -> Bool {
        if files, !isOnline { return waitForServer(client) }
        change { $0.holdBehind(clientId: client) }
        guard state.isHeld(clientId: client) else { return false }
        scheduleSave()
        return true
    }

    /// Has a message wait for its server; false for one that can't, as a page's or one written before.
    func waitForServer(_ client: String) -> Bool {
        change { $0.hold(clientId: client) }
        guard state.isHeld(clientId: client) else { return false }
        unanswered[client] = nil
        letSleep(client)
        scheduleSave()
        return true
    }

    /// The server answers: each chat's waiting messages go, one after another.
    func sendWaiting() {
        guard shown, isOnline else { return }
        for topic in Set(state.held.map(\.topic)) where canReach(topic) && waitingChats.insert(topic).inserted {
            Task { [weak self] in
                await self?.sendWaiting(in: topic)
                self?.waitingChats.remove(topic)
            }
        }
    }

    /// Whether the chat's computer is linked: one away has its messages wait on, until it is back (`workersChanged`).
    private func canReach(_ topic: String?) -> Bool { unreachableWorker(topic.flatMap { state.topics[$0] }) == nil }

    private func sendWaiting(in topic: String?) async {
        while isOnline, shown, canReach(topic), let next = state.held.first(where: { $0.topic == topic }) {
            let client = next.clientId
            // One written earlier may still be going up, or be on its way to the connection.
            let earlier = (state.messages[topic ?? ChatState.rootKey] ?? []).prefix { $0.clientId != client }.compactMap(\.clientId)
            if let first = (earlier + [client]).lazy.compactMap({ self.uploadTasks[$0] ?? self.writes[$0] }).first {
                change { $0.holdNext(clientId: client) }
                await first.value
                continue
            }
            sendWaited(next)
            while let course = uploadTasks[client] ?? writes[client] { await course.value }
            // Not even written: this link is ending, or another has just come.
            if state.isHeld(clientId: client) { try? await Task.sleep(nanoseconds: 1_000_000_000) }
        }
    }

    private func sendWaited(_ held: KitHeld) {
        let client = held.clientId
        guard let message = state.messages[held.topic ?? ChatState.rootKey]?.first(where: { $0.clientId == client }) else { return }
        // One that may have been written after all goes only while its server still knows it.
        guard knownAgain(client) else { return failLocal(clientId: client, message: ChatState.unconfirmed) }
        change { $0.go(clientId: client) }
        if message.marks != nil {
            if let why = marksAgain(message, client: client, inPlace: true) { failLocal(clientId: client, message: why) }
            return
        }
        guard var attachments = message.blobs.isEmpty ? [] : localUploads[client] ?? savedAttachments(message),
            case .object(var frame)? = try? JSON.parse(held.frame)
        else { return failLocal(clientId: client, message: "Its attachments are no longer on this iPhone.") }
        for index in attachments.indices where attachments[index].uploads { attachments[index].upload = Self.uploadId(client, index) }
        if !attachments.isEmpty {
            localUploads[client] = attachments
            frame["attachments"] = .array(attachments.map(\.wire))
        }
        holdAwake(client)
        let files = attachments.filter(\.uploads)
        if files.isEmpty {
            sendOwned(.object(frame), clientId: client)
        } else {
            sendAfterUploading(.object(frame), clientId: client, files: files, topic: held.topic)
        }
    }
}
