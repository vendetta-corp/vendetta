import Foundation
import VendettaKit
import UIKit

extension AppModel {
    var isOnline: Bool { link == .online }

    /// `held` leaves it unsent in the chat, for the owner to send or drop. `draft`: it is the chat's draft, let go
    /// as the message is kept.
    func send(
        text: String, topic: String?, replyTo: String? = nil, progressItem: ProgressReply? = nil,
        attachments: [OutgoingAttachment] = [], mentions: JSON = [], clientId: String = UUID().uuidString, held: Bool = false,
        draft: Bool = false
    ) {
        // What it brings has a sheet of its own and is never a message.
        if attachments.isEmpty, text.trimmingCharacters(in: .whitespacesAndNewlines) == "/read" { return inspect(topic: topic) }
        post(
            text: text, topic: topic, replyTo: replyTo, progressItem: progressItem, attachments: attachments, mentions: mentions,
            clientId: clientId, held: held, draft: draft)
    }

    /// How a message sent from a page ended: Vendetta took it under its ID,
    /// refused it, or may have; nothing is ever resent.
    enum SendOutcome: Equatable {
        case accepted(String)
        case failed(String)
        case uncertain(String)
    }

    static let sendTimeout: UInt64 = 30_000_000_000

    /// Sends a message from an agent's page, as `vendetta.send` does, and
    /// waits until Vendetta accepts or refuses it. `sending` hears its client
    /// ID as soon as it shows in the chat.
    func send(
        text: String, topic: String?, page: PageRef, title: String, sending: (String) -> Void
    ) async -> SendOutcome {
        let clientId = UUID().uuidString
        return await withCheckedContinuation { continuation in
            sendWaiters[clientId] = continuation
            guard post(text: text, topic: topic, page: (page.blob, title), clientId: clientId) else {
                settleSend(clientId, .failed("Nothing to send"))
                return
            }
            sending(clientId)
            Task { [weak self] in
                try? await Task.sleep(nanoseconds: Self.sendTimeout)
                self?.settleSend(clientId, .uncertain("Vendetta did not confirm it in time. Check the chat before sending again."))
            }
        }
    }

    /// Sends the owner's marks on a plugin page to its chat, with their words;
    /// `outcome(of:)` with the client ID it returns hears whether Vendetta took them.
    func postPageMarks(_ pageMarks: [WirePageMark], shown: [WirePageMarkShown], text: String, topic: String) -> String {
        let clientId = UUID().uuidString
        let words = text.trimmingCharacters(in: .whitespacesAndNewlines)
        if refusedUnreachable(topic) {
            awaitedSends.insert(clientId)
            settleSend(clientId, .failed(toast?.text ?? "Its worker can't be reached."))
            return clientId
        }
        change { $0.addOutgoing(clientId: clientId, topic: topic, text: words, pageMarks: shown) }
        keep(clientId)
        var frame: [String: JSON] = [
            "type": "send", "client_id": .string(clientId), "topic": .string(topic), "page_marks": PageMarks.json(pageMarks),
        ]
        if !words.isEmpty { frame["text"] = .string(words) }
        awaitedSends.insert(clientId)
        Haptics.send()
        holdAwake(clientId)
        sendOwned(.object(frame), clientId: clientId)
        scheduleSave()
        Task { [weak self] in
            try? await Task.sleep(nanoseconds: Self.sendTimeout)
            self?.settleSend(clientId, .uncertain("Vendetta did not confirm the marks in time. Check the chat before sending again."))
        }
        return clientId
    }

    /// How a send `postPageMarks` made ended, once it has.
    func outcome(of clientId: String) async -> SendOutcome {
        if let done = sendOutcomes.removeValue(forKey: clientId) { return done }
        return await withCheckedContinuation { sendWaiters[clientId] = $0 }
    }

    func settleSend(_ clientId: String, _ outcome: SendOutcome) {
        if let waiter = sendWaiters.removeValue(forKey: clientId) {
            awaitedSends.remove(clientId)
            waiter.resume(returning: outcome)
        } else if awaitedSends.remove(clientId) != nil {
            // Answered before anyone waits: kept for `outcome(of:)`.
            sendOutcomes[clientId] = outcome
        }
    }

    /// A chat whose worker this endpoint can't reach takes nothing: a send there would show as
    /// sent and never arrive. True, and the reason in a toast, when `topic`'s is out of reach.
    func refusedUnreachable(_ topic: String?) -> Bool {
        guard let away = unreachableWorker(topic.flatMap { state.topics[$0] }) else { return false }
        toast = Toast(text: unreachableNote(away.name), isError: true)
        return true
    }

    /// Adds the message to its chat and sends it; false when there is nothing to send.
    @discardableResult
    private func post(
        text: String, topic: String?, replyTo: String? = nil, progressItem: ProgressReply? = nil,
        attachments: [OutgoingAttachment] = [], mentions: JSON = [],
        page: (blob: String, title: String)? = nil, clientId: String = UUID().uuidString, held: Bool = false,
        draft: Bool = false
    ) -> Bool {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty || !attachments.isEmpty else { return false }
        guard held || !refusedUnreachable(topic) else { return false }
        guard OutgoingAttachment.uploadBytes(attachments) <= OutgoingAttachment.maxUploadBytes else {
            toast = AttachButton.tooLarge
            return false
        }
        let kind: MessageKind
        switch (attachments.count, attachments.first?.kind) {
        case (0, _): kind = .text
        case (1, .photo): kind = .image
        case (1, .voice): kind = .voice
        case (1, .document): kind = .document
        case (1, .video): kind = .video
        default: kind = .album
        }
        var attachments = attachments
        var local: [Blob] = []
        for (index, attachment) in attachments.enumerated() {
            let id = "local-\(clientId)-\(index)"
            // Named by the send, so a send again resumes, or skips, an upload Vendetta holds.
            if attachment.uploads { attachments[index].upload = Self.uploadId(clientId, index) }
            let size = attachment.size
            // Kept outside the caches until Vendetta has it or the owner discards it.
            if let file = attachment.file {
                // A file sent in pieces is copied (a clone), or moved from where it was staged.
                let ext = attachment.fileName.map { ($0 as NSString).pathExtension }
                guard let kept = blobs.store(
                    id: id, file: file, mime: attachment.mime, ext: ext, keep: true, moving: Staging.contains(file))
                else {
                    toast = Toast(text: "\(attachment.fileName ?? "A file") can't be read.", isError: true)
                    return false
                }
                Staging.remove(file)
                attachments[index].file = kept
            } else {
                blobs.store(id: id, data: attachment.data, mime: attachment.mime, keep: true)
            }
            local.append(Blob(
                id: id, mime: attachment.mime, size: size, width: attachment.width, height: attachment.height,
                fileName: attachment.fileName, duration: attachment.duration, durationMs: attachment.durationMs))
        }
        // Its photo references show as chips while it goes, as Vendetta's copy will.
        let shown = Mention.photoOutgoing(trimmed, mentions: mentions, attachments: attachments.count)
        change {
            $0.addOutgoing(
                clientId: clientId, topic: topic, text: shown, kind: kind, blobs: local, replyTo: replyTo,
                progressItem: progressItem.map { WireProgressItemRef(plan: $0.plan, item: $0.item, text: $0.text) },
                page: page?.title)
        }
        localUploads[clientId] = attachments.isEmpty ? nil : attachments
        var frame: [String: JSON] = [
            "type": "send", "client_id": .string(clientId), "topic": topic.map(JSON.string) ?? .null,
        ]
        if !trimmed.isEmpty { frame["text"] = .string(trimmed) }
        if let page { frame["page"] = .string(page.blob) }
        if mentions != [] { frame["mentions"] = mentions }
        if let replyTo { frame["reply_to"] = .string(state.replied(topic, replyTo)) }
        // One reference at a time: a message or a Progress item.
        if let progressItem { frame["progress_item"] = ["plan": .string(progressItem.plan), "item": .string(progressItem.item)] }
        if !attachments.isEmpty { frame["attachments"] = .array(attachments.map(\.wire)) }
        if held {
            failLocal(clientId: clientId, message: "Not sent: a link opened while you recorded it.")
            scheduleSave()
            return true
        }
        Haptics.send()
        let files = attachments.filter(\.uploads)
        // A page hears at once when it was not sent, and asks again itself.
        if page == nil { change { $0.keepSend(clientId: clientId, frame: .object(frame)) } }
        keep(clientId, draft: draft ? .some(topic) : nil)
        if page == nil {
            if waits(clientId, files: !files.isEmpty) { return true }
        }
        holdAwake(clientId)
        if !files.isEmpty {
            // Its videos and large files first, in pieces; the send once Vendetta holds them all.
            sendAfterUploading(.object(frame), clientId: clientId, files: files, topic: topic)
            scheduleSave()
            return true
        }
        // Offline, nothing went out, and it waits; a write that failed on a live link may
        // have reached Vendetta, so it is unconfirmed.
        sendOwned(.object(frame), clientId: clientId)
        scheduleSave()
        return true
    }

    /// Sends marks on media as a reply, with the pictures that show them and
    /// the recordings that speak for them, all kept on this device until the
    /// agent accepts it.
    @discardableResult
    func postMarks(
        _ send: MarkSend, pictures: [(attachment: OutgoingAttachment, numbers: [Int])], clientId: String = UUID().uuidString
    ) -> Bool {
        guard !send.marks.isEmpty, !refusedUnreachable(send.topic) else { return false }
        var spokenFiles: [JSON] = []
        for voice in send.voices {
            guard let url = blobs.url(voice.clip.id), let data = try? Data(contentsOf: url) else { return false }
            var value: [String: JSON] = [
                "kind": "voice", "mime": .string(voice.clip.mime), "data": .string(data.base64EncodedString()),
            ]
            if let duration = voice.clip.duration { value["duration"] = .number(Double(duration)) }
            if let mark = voice.mark { value["marks"] = [.number(Double(mark))] }
            spokenFiles.append(.object(value))
        }
        for (index, picture) in pictures.enumerated() {
            blobs.store(id: "local-\(clientId)-m\(index)", data: picture.attachment.data, mime: picture.attachment.mime, keep: true)
        }
        markSends[clientId] = send
        saveMarkSends()
        let text = send.sentText
        let spoken = send.voices.map { Spoken(mark: $0.mark, blob: $0.clip, transcript: nil) }
        change {
            $0.addOutgoing(
                clientId: clientId, topic: send.topic, text: text, replyTo: send.replyTo, marks: send.shownMarks,
                marked: send.marked, spoken: spoken.isEmpty ? nil : spoken)
        }
        var frame: [String: JSON] = [
            "type": "send", "client_id": .string(clientId), "topic": send.topic.map(JSON.string) ?? .null,
            "reply_to": .string(send.replyTo), "marks": .array(send.shownMarks.map(\.json)),
        ]
        if !text.isEmpty { frame["text"] = .string(text) }
        let photos: [JSON] = pictures.map { picture in
            [
                "kind": "photo", "mime": .string(picture.attachment.mime),
                "data": .string(picture.attachment.data.base64EncodedString()),
                "marks": .array(picture.numbers.map { .number(Double($0)) }),
            ]
        }
        if !photos.isEmpty || !spokenFiles.isEmpty { frame["attachments"] = .array(photos + spokenFiles) }
        Haptics.send()
        // What it sends is kept with the marks: here, only that it never went.
        change { $0.keepSend(clientId: clientId, frame: [:]) }
        keep(clientId)
        if waits(clientId, files: false) { return true }
        holdAwake(clientId)
        sendOwned(.object(frame), clientId: clientId)
        scheduleSave()
        return true
    }

    /// A marked send the agent turned down, sent again whole as a new send:
    /// marks, pictures, recordings, and words.
    private func resendMarks(_ message: Message) -> Bool {
        guard let client = message.clientId, let send = markSends[client],
            let pictures = savedMarkPictures(client, marks: send.shownMarks, topic: send.topic, audio: send.marked.filter(\.isAudioFile).map(\.id))
        else {
            toast = Toast(text: "Its marked pictures or recordings are no longer on this iPhone.", isError: true)
            return false
        }
        guard postMarks(send, pictures: pictures) else {
            toast = Toast(text: "Its recordings are no longer on this iPhone.", isError: true)
            return false
        }
        // The new send keeps the recordings; the old one's pictures go.
        markSends[client] = nil
        saveMarkSends()
        releaseMarkPictures(client)
        return true
    }

    /// Lets go of what the sends the agent accepted kept: their drafts,
    /// pictures, and recordings.
    func settleAcceptedMarks() {
        for client in MarkSend.accepted(markSends, in: state) {
            guard let send = markSends.removeValue(forKey: client) else { continue }
            releaseMarkPictures(client)
            if let key = send.draft { settleMarkDraft(key) }
            let kept = Set(markDrafts.values.flatMap(\.clips).map(\.id) + markSends.values.flatMap(\.clips).map(\.id))
            for clip in send.clips where !kept.contains(clip.id) { blobs.release(clip.id) }
        }
        saveMarkSends()
    }

    static let markSendsKey = "markSends"

    static func loadMarkSends(_ defaults: UserDefaults = .standard) -> [String: MarkSend] {
        guard let data = defaults.object(forKey: markSendsKey) as? Data,
            let sends = try? JSONDecoder().decode([String: MarkSend].self, from: data)
        else { return [:] }
        return sends
    }

    private func saveMarkSends() {
        if markSends.isEmpty {
            defaults.removeObject(forKey: Self.markSendsKey)
        } else if let data = try? JSONEncoder().encode(markSends) {
            defaults.set(data, forKey: Self.markSendsKey)
        }
    }

    /// A marked message's pictures, as this device kept them.
    private func savedMarkPictures(_ client: String, marks: [Mark], topic: String?, audio: [String]) -> [(attachment: OutgoingAttachment, numbers: [Int])]? {
        // Planned as first sent: audio marks are times, never pictures.
        var draft = MarkDraft(message: "", topic: topic, blobs: [], numbered: marks)
        draft.audio = audio
        let plan = draft.pictures
        var pictures: [(attachment: OutgoingAttachment, numbers: [Int])] = []
        for (index, picture) in plan.enumerated() {
            let id = "local-\(client)-m\(index)"
            guard let url = blobs.url(id), let data = try? Data(contentsOf: url) else { return nil }
            let mime = url.pathExtension == "png" ? "image/png" : "image/jpeg"
            pictures.append((OutgoingAttachment(kind: .photo, mime: mime, data: data), picture.numbers))
        }
        return pictures
    }

    private func releaseMarkPictures(_ client: String) {
        for index in 0..<MarkDraft.maxPictures + 2 { blobs.release("local-\(client)-m\(index)") }
    }

    func failLocal(clientId: String, message: String) {
        unanswered[clientId] = nil
        change { $0.failLocal(clientId: clientId, why: message) }
        keep(clientId)
        Haptics.error()
        letSleep(clientId)
        // A page hears that one nothing confirmed may have gone.
        settleSend(clientId, message == ChatState.unconfirmed ? .uncertain(Self.sendDropped) : .failed(message))
        scheduleSave()
    }

    static let sendDropped = "The connection dropped before Vendetta confirmed it. Check the chat before sending again."

    /// Whether Send again may run a message twice: another server had it and never
    /// confirmed it, or this one would not know it again.
    func mayRunTwice(_ message: Message) -> Bool {
        message.clientId.map { !knownAgain($0) || state.mayRunTwice(clientId: $0) } ?? false
    }

    /// What Send again says first of a send nothing confirmed.
    func sendAgainNote(_ message: Message) -> String {
        mayRunTwice(message) ? Self.words.againTwice : Self.words.againOnce
    }

    /// Keeps the app running in the background until a send is answered, as
    /// long as the system allows.
    func holdAwake(_ clientId: String) {
        // The task ends itself when its time is up, even with the model gone.
        let held = HeldTask()
        held.id = UIApplication.shared.beginBackgroundTask(withName: "Send") { [weak self] in
            MainActor.assumeIsolated {
                self?.sendsOut[clientId] = nil
                if held.id != .invalid { UIApplication.shared.endBackgroundTask(held.id) }
                held.id = .invalid
            }
        }
        if held.id != .invalid { sendsOut[clientId] = held.id }
    }

    /// A background task's identifier, for its own expiration handler.
    private final class HeldTask: @unchecked Sendable {
        var id = UIBackgroundTaskIdentifier.invalid
    }

    func letSleep(_ clientId: String) {
        guard let task = sendsOut.removeValue(forKey: clientId) else { return }
        UIApplication.shared.endBackgroundTask(task)
    }

    /// Sends a failed or refused message again. A failed one goes under its
    /// own client ID, as it first went, so Vendetta runs it at most once,
    /// replacing it only once its copy is on its way: one whose attachments
    /// are gone stays as it was, never dropped. A refused one stays as it
    /// was and goes as a new message.
    func resend(_ message: Message) {
        // One refused for its sandbox says why instead.
        guard message.offersSendAgain else { return }
        switch message.delivery {
        case .failed:
            guard let client = message.clientId else { return }
            if let why = sendAgain(message, client: client) {
                toast = Toast(text: why, isError: true)
            } else if uploadSends[client]?.cancelled == true {
                uploadSends[client]?.cancelled = nil
                saveUploadSends()
            }
        case .rejected where message.marks != nil:
            // The rejected message stays as the server keeps it; the send goes again whole.
            _ = resendMarks(message)
        case .rejected:
            guard let attachments = savedAttachments(message) else {
                toast = Toast(text: "Its attachments are no longer on this iPhone.", isError: true)
                return
            }
            send(
                text: message.text, topic: message.topic, replyTo: replied(message), attachments: attachments,
                mentions: Self.photoMentions(message.text, attachments))
        default:
            return
        }
    }

    /// Sends one of the owner's messages again under its own client ID, as it
    /// first went: its words, reply, marks, and attachments as this device
    /// kept them, with its uploads under the same IDs. Its old copy goes once
    /// the new one is ready. Nil once it is on its way, else why not.
    private func sendAgain(_ message: Message, client: String) -> String? {
        let (topic, replyTo) = (message.topic, replied(message))
        if message.pageMarks != nil { return "Send the marks again from their page." }
        if message.marks != nil { return marksAgain(message, client: client) }
        if message.blobs.isEmpty {
            guard !message.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return "Nothing to send." }
            guard !refusedUnreachable(topic) else { return toast?.text }
            forget(client)
            post(
                text: message.text, topic: topic, replyTo: replyTo, progressItem: Self.progressReply(message),
                mentions: Self.photoMentions(message.text, []), clientId: client)
            return nil
        }
        // Kept on this device until Vendetta passes it on or it is discarded, across launches.
        guard let attachments = localUploads[client] ?? savedAttachments(message) else {
            return "Its attachments are no longer on this iPhone."
        }
        guard !refusedUnreachable(topic) else { return toast?.text }
        forget(client)
        post(
            text: message.text, topic: topic, replyTo: replyTo, progressItem: Self.progressReply(message),
            attachments: attachments, mentions: Self.photoMentions(message.text, attachments), clientId: client)
        return nil
    }

    /// A marked send again whole, under its own client ID: one that waited (`inPlace`) keeps its place in the chat.
    /// Nil once it is on its way, else why not.
    func marksAgain(_ message: Message, client: String, inPlace: Bool = false) -> String? {
        guard var send = markSends[client],
            let pictures = savedMarkPictures(client, marks: send.shownMarks, topic: send.topic, audio: send.marked.filter(\.isAudioFile).map(\.id)),
            send.voices.allSatisfy({ blobs.url($0.clip.id) != nil })
        else { return "Its marked pictures or recordings are no longer on this iPhone." }
        // Its chat now, which another server may have named by another id.
        send.topic = message.topic
        guard !refusedUnreachable(send.topic) else { return toast?.text }
        if !inPlace { forget(client) }
        postMarks(send, pictures: pictures, clientId: client)
        return nil
    }

    /// What a message replied to, as it was sent: drawn from the message log, it names what is on screen.
    private func replied(_ message: Message) -> String? {
        state.find(message.topic, id: message.id)?.replyTo ?? message.replyTo
    }

    /// The Progress item a message replied to, to reply to again.
    static func progressReply(_ message: Message) -> ProgressReply? {
        message.progressItem.map { ProgressReply(plan: $0.plan, item: $0.item, text: $0.text) }
    }

    /// Takes a message out of its chat before it goes again under its client
    /// ID: a failed one is discarded, a sent one first failed here.
    func forget(_ client: String) {
        change { state in
            var changes = Changes()
            if let message = state.messages.values.lazy.compactMap({ $0.last { $0.clientId == client && $0.from == .owner } }).first,
                message.delivery != .failed
            {
                changes = state.applying(.object(["type": "send_failed", "client_id": .string(client), "message": "Not sent"])).changes
            }
            changes.formUnion(state.discard(clientId: client))
            return changes
        }
    }

    /// The sends a restart lost (`lost`), each sent again once under its own
    /// client ID with its attachments; one this device can no longer send
    /// shows as not sent, with why. One already on its way here is left to go,
    /// its files first (`lostUploading`); one whose upload the owner cancelled stays so.
    func takeLost(_ events: [JSON]) {
        var seen: Set<String> = []
        for event in events where event["type"] == "lost" {
            for lost in event["sends"].array ?? [] {
                guard let client = lost["client_id"].string, seen.insert(client).inserted else { continue }
                if uploadTasks[client] != nil {
                    lostUploading.insert(client)
                    continue
                }
                if let send = uploadSends[client], send.cancelled == true {
                    // The chat may show the lost copy again: it stays cancelled, or gone.
                    change { state in
                        var changes = state.failLocal(clientId: client, why: Self.uploadCancelled)
                        if send.uploads.isEmpty { changes.formUnion(state.discard(clientId: client)) }
                        return changes
                    }
                    scheduleSave()
                    continue
                }
                guard unanswered[client] == nil, !lostUnsendable.contains(client),
                    let message = state.sent(clientId: client, in: lost["topic"].string)
                        ?? state.messages.values.lazy.compactMap({ $0.last { $0.clientId == client && $0.from == .owner } }).first
                else { continue }
                guard let why = sendAgain(message, client: client) else { continue }
                lostUnsendable.insert(client)
                change {
                    $0.applying(.object(["type": "send_failed", "client_id": .string(client), "message": "Not sent"])).changes
                }
                toast = Toast(text: "Vendetta restarted before your message reached its agent. \(why)", isError: true)
                scheduleSave()
            }
        }
    }

    /// What a message sent again names of its photos, as it did the first time.
    static func photoMentions(_ text: String, _ attachments: [OutgoingAttachment]) -> JSON {
        Mention.photoReferences(
            text, photos: attachments.enumerated().filter { $0.element.kind == .photo }.map { $0.offset + 1 })
    }

    /// A sent message's attachments, as this device kept them under its
    /// client ID until Vendetta passed it on, or else cached them.
    func savedAttachments(_ message: Message) -> [OutgoingAttachment]? {
        var attachments: [OutgoingAttachment] = []
        for (index, blob) in message.blobs.enumerated() {
            let kept = message.clientId.flatMap { blobs.url("local-\($0)-\(index)") }
            // One sent in pieces goes again from its file; `post` names its upload by the send.
            // A video that couldn't be made one went as a document, and goes so again.
            let video = blob.isVideo && message.kind != .document
            // A photo Vendetta keeps goes again as a photo, never a document.
            let photo = message.kind != .document && blob.mime.hasPrefix("image/") && blob.size <= PhotoPreparation.maxBytes
            if video || (blob.id.hasPrefix("m-") && !photo) || blob.size > DocumentPreparation.maxBytes {
                guard let file = kept ?? blobs.url(blob.id) ?? (video ? videoCache.file(blob) : nil) else { return nil }
                attachments.append(.uploaded(
                    kind: video ? .video : .document, file: file, mime: blob.mime, fileName: blob.fileName,
                    width: blob.width, height: blob.height, durationMs: blob.durationMs))
                continue
            }
            guard let url = kept ?? blobs.url(blob.id), let data = try? Data(contentsOf: url) else { return nil }
            let kind: OutgoingAttachment.Kind =
                message.kind == .voice ? .voice : blob.mime.hasPrefix("image/") ? .photo : .document
            attachments.append(
                OutgoingAttachment(kind: kind, mime: blob.mime, data: data, fileName: blob.fileName, duration: blob.duration))
        }
        return attachments
    }

    /// Whether a dropped prompt can be sent again now: there is text to send,
    /// the app is connected, and its agent takes input, with no question or
    /// approval open, where Vendetta would refuse it.
    func canResend(_ message: Message) -> Bool {
        guard message.resendText != nil, isOnline else { return false }
        // Read from the chat's feed, so rows that ask redraw only with their chat.
        let agent = message.topic.flatMap { feed($0).topic?.state }
        return !(agent?.needsAttention ?? false)
    }

    /// Whether a waiting prompt offers Send now: its agent runs a turn, and
    /// its harness sends what waits once that turn is interrupted.
    func canSendNow(_ message: Message) -> Bool {
        guard message.isOwn, message.receipt == .waiting, isOnline, let topic = message.topic,
            feed(topic).topic?.state == .running,
            let provider = providerByTopic[topic]
        else { return false }
        return harnesses.has(provider, "delivers_now")
    }

    /// Stops the agent's turn so this waiting prompt goes next; a toast says how it went.
    func sendNow(_ message: Message) {
        press(Choice(text: "Send now", data: Self.sendNow), on: message)
    }

    static let sendNow = "n:now"

    /// Whether a waiting prompt offers Cancel: it waits here, or Vendetta can still keep it from the agent.
    func canCancel(_ message: Message) -> Bool {
        message.isHeld || message.isOwn && message.receipt == .waiting && message.cancellable == true && isOnline
    }

    /// Takes a waiting prompt back before the agent has it; a toast says how it went. One that waits here is gone.
    func cancelWaiting(_ message: Message) {
        if message.isHeld { return discard(message) }
        press(Choice(text: "Cancel", data: Self.cancelWaiting), on: message)
    }

    static let cancelWaiting = "n:cancel"

    /// Sends a dropped prompt's text again as a new message, or a voice note's
    /// transcript; the dropped one stays as it was. Nothing is replayed.
    func resendDropped(_ message: Message) {
        guard canResend(message), let text = message.resendText else { return }
        send(text: text, topic: message.topic)
    }

    /// A send refused because its chat's agent is still starting (`reason:
    /// "starting"`) goes to the chat's queue instead, which goes on after the
    /// agent's first turn; its failed copy leaves the chat. Text only: a send
    /// with attachments stays failed, with Resend, as the queue holds text.
    func queueStarting(_ client: String) -> Bool {
        guard let message = state.messages.values.lazy.compactMap({ $0.last { $0.clientId == client && $0.from == .owner } }).first,
            let topic = message.topic, message.blobs.isEmpty, !message.text.isEmpty
        else { return false }
        let text = message.text
        change { $0.discard(clientId: client) }
        keep(client)
        toast = Toast(text: "Queued: it goes once the agent is ready.")
        Task { @MainActor in
            if await queue("add", topic: topic, text: text) == false {
                toast = Toast(text: "It wasn't queued: send it again once the agent is ready.", isError: true)
            }
        }
        return true
    }

    /// Puts a message no chat shows (`unplaced`) in the chat the owner picked, and opens it: it waits there
    /// for Send again or Discard. It is a new message there, with its files: under its old ID Vendetta would answer
    /// with what it did in the other chat.
    func place(_ message: Message, in topic: String) {
        guard let client = message.clientId else { return }
        let next = UUID().uuidString
        for index in message.blobs.indices { rename("local-\(client)-\(index)", "local-\(next)-\(index)") }
        if var send = markSends.removeValue(forKey: client) {
            for index in 0..<MarkDraft.maxPictures + 2 { rename("local-\(client)-m\(index)", "local-\(next)-m\(index)") }
            send.topic = topic
            markSends[next] = send
            saveMarkSends()
        }
        // What went up goes up again, named by the new one.
        stopUploading(client)
        if let send = uploadSends.removeValue(forKey: client) {
            cancelUploads(send.uploads)
            saveUploadSends()
        }
        unanswered[client] = nil
        localUploads[client] = nil
        lostUploading.remove(client)
        forgetAttempt(client)
        change { $0.place(clientId: client, in: topic, as: next) }
        keep(next)
        keep(client)
        scheduleSave()
        sendWaiting()
        push(.topic(topic))
    }

    /// Keeps a file this device holds under another name.
    private func rename(_ id: String, _ name: String) {
        guard let file = blobs.url(id) else { return }
        blobs.store(id: name, file: file, mime: "", ext: file.pathExtension, keep: true)
        blobs.release(id)
    }

    func discard(_ message: Message) {
        guard let client = message.clientId else { return }
        stopUploading(client)
        if let send = uploadSends.removeValue(forKey: client) {
            cancelUploads(send.uploads)
            if send.cancelled == true { uploadSends[client] = UploadSend(topic: send.topic, uploads: [], at: send.at, cancelled: true) }
            saveUploadSends()
        }
        change { $0.discard(clientId: client) }
        keep(client)
        unanswered[client] = nil
        lostUploading.remove(client)
        forgetAttempt(client)
        localUploads[client] = nil
        release(message)
        releaseHeld(client)
        for blob in message.blobs where !blob.id.hasPrefix("local-") { blobs.unkeep(blob.id) }
        scheduleSave()
    }

    /// Kept voice notes beyond the newest few, or older than a week, go to the caches.
    func keepVoiceNotesBounded() {
        for id in KeptVoice.expired(blobs.keptNotes(), now: Date()) { blobs.unkeep(id) }
    }

    /// Lets go of the copies of a message's attachments kept until Vendetta had them.
    private func release(_ message: Message) {
        for blob in message.blobs where blob.id.hasPrefix("local-") { blobs.release(blob.id) }
        // A marked send given up: its pictures go; its draft and recordings stay for the owner.
        if message.marks != nil, let client = message.clientId, let send = markSends.removeValue(forKey: client) {
            releaseMarkPictures(client)
            let kept = Set(markDrafts.values.flatMap(\.clips).map(\.id) + markSends.values.flatMap(\.clips).map(\.id))
            for clip in send.clips where !kept.contains(clip.id) { blobs.release(clip.id) }
            saveMarkSends()
        }
    }

    /// A message's button; `vault` with a secret request's choice, the save's vault the owner saw picked;
    /// `value` with an ask's Send, what the owner typed, kept nowhere but this frame.
    func press(_ button: Choice, on message: Message, vault: String? = nil, value: String? = nil) {
        // A read-only chat takes no answers: its worker would refuse them.
        guard !refusedUnreachable(message.topic) else { return }
        Haptics.select()
        // Its own ID, so Vendetta runs it once however often it arrives.
        var frame: [String: JSON] = [
            "type": "press", "topic": message.topic.map(JSON.string) ?? .null,
            "message": .string(message.id), "data": .string(button.data), "request": .string(UUID().uuidString),
        ]
        if let vault { frame["vault"] = .string(vault) }
        if let value { frame["value"] = .string(value) }
        let task = send(.object(frame), saysLost: true)
        Task { [weak self] in
            if await task.value == false { self?.toast = Toast(text: "Offline. Choice not sent.", isError: true) }
        }
    }

    /// An answer pressed on the lock screen or in the island, the press a question card sends.
    /// Connects if the app has no link yet (iOS may have started it only for this), checks a
    /// link kept while away, then waits for the card to close; the failure's words, or nil
    /// once the agent has it. The caller shows a failure on the status activity.
    func answerFromLiveActivity(topic: String, message id: String, data: String) async -> String? {
        let card = { [self] in state.messages[ChatState.key(topic)]?.last { $0.id == id } }
        let closed = { [self] () -> Bool in
            if cleared.contains(id) { return true }
            guard let held = card() else { return false }
            return held.buttons.isEmpty || held.question?.resolved == true || held.approval?.decision != nil
        }
        guard await linkReady() else { return "Not sent: Vendetta is offline" }
        // Held already answered, in the terminal or on another device: nothing to send.
        if closed() { return nil }
        guard !refusedUnreachable(topic) else { return "Not sent: that agent is unreachable" }
        let before = toast?.id
        let frame: JSON = .object([
            "type": "press", "topic": .string(topic), "message": .string(id), "data": .string(data),
            "request": .string(UUID().uuidString),
        ])
        guard await send(frame, saysLost: true).value else { return "Not sent: Vendetta is offline" }
        for _ in 0..<50 {
            try? await Task.sleep(nanoseconds: 200_000_000)
            if closed() { return nil }
            if let shown = toast, shown.isError, shown.id != before { return String(shown.text.prefix(60)) }
        }
        return "Not confirmed: no reply from Vendetta"
    }

    /// A link to send on. Without a session it connects from the saved pairing; away from the
    /// screen a link that still reads online may be dead from the suspension, so it is replaced
    /// and waited for. False when none came up within ten seconds.
    private func linkReady() async -> Bool {
        var replace = false
        if session == nil {
            guard let credentials = keychain.load() else { return false }
            connect(url: address(credentials), credentials: .token(credentials.token))
        } else if !foreground, isOnline {
            replace = true
        }
        let before = onlineCount
        if replace, let session { await session.reconnect() }
        else if !isOnline, let session { await session.nudge() }
        for _ in 0..<100 {
            if replace ? onlineCount > before : isOnline { return true }
            try? await Task.sleep(nanoseconds: 100_000_000)
        }
        return replace ? onlineCount > before : isOnline
    }

    // MARK: Collapsed messages

}
