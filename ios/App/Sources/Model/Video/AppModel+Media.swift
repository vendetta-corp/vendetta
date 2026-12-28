import Foundation
import VendettaKit

// MARK: Media URLs

extension AppModel {
    static let mediaPrefix = "media:"

    /// A URL to stream a video from: the one this device holds while it has
    /// five minutes left, else a new one. `fresh` asks again regardless, as
    /// after a refused request. Which grants are kept is the kit's.
    func media(_ blob: String, fresh: Bool = false) async -> MediaGrant {
        let now = Int64(Date().timeIntervalSince1970 * 1000)
        let need = mediaGrants.need(endpoint: server?.absoluteString ?? "", epoch: state.epoch, blob: blob, renew: fresh, nowMs: now)
        guard case .ask(let scope) = need else {
            if case .have(let grant) = need { return MediaGrant(grant) }
            return .refused("Offline")
        }
        guard isOnline else { return .refused("Offline") }
        return await withCheckedContinuation { continuation in
            let first = mediaWaiters[blob] == nil
            mediaWaiters[blob, default: []].append(continuation)
            guard first else { return }
            mediaScopes[blob] = scope
            let task = send(["type": "media", "request": .string(Self.mediaPrefix + blob), "blob": .string(blob)])
            Task { [weak self] in
                if await task.value == false {
                    self?.settleMedia(Self.mediaPrefix + blob, .refused("Offline"))
                    return
                }
                try? await Task.sleep(nanoseconds: Self.fetchTimeout)
                self?.settleMedia(Self.mediaPrefix + blob, .refused("Vendetta didn't answer."))
            }
        }
    }

    func settleMedia(_ request: String, _ grant: MediaGrant) {
        guard request.hasPrefix(Self.mediaPrefix) else { return }
        let blob = String(request.dropFirst(Self.mediaPrefix.count))
        guard let waiters = mediaWaiters.removeValue(forKey: blob) else { return }
        mediaGrants.settle(scope: mediaScopes.removeValue(forKey: blob) ?? "", blob: blob, grant: grant.kit)
        refreshGone()
        waiters.forEach { $0.resume(returning: grant) }
    }

    /// Whether Vendetta said a blob's copy was removed: it never comes back.
    func mediaGone(_ blob: String) -> Bool { goneBlobs.contains(blob) }

    /// Reads which blobs are gone from the kit, for the current server and lifetime.
    func refreshGone() {
        goneEpoch = state.epoch
        let now = Set(mediaGrants.gone(endpoint: server?.absoluteString ?? "", epoch: goneEpoch))
        if now != goneBlobs { goneBlobs = now }
    }

    func failMedia() {
        for blob in Array(mediaWaiters.keys) { settleMedia(Self.mediaPrefix + blob, .refused("Offline")) }
    }

    /// Where a video plays from: its kept copy once there is one, with no
    /// request, else the stream Vendetta grants.
    func videoURL(_ blob: Blob) async -> URL? {
        if let file = videoCache.file(blob) { return file }
        return await media(blob.id).url
    }

    /// Whether a blob can be read now: online, or offline from a copy on this device.
    func canRead(_ blob: Blob) -> Bool {
        isOnline || (blob.isVideo || blob.isAudioFile ? videoCache.file(blob) != nil : blobs.url(blob.id) != nil)
    }

    /// Forgets a grant the server no longer honors (a 404), so the next ask is fresh.
    func dropGrant(_ blob: String) {
        mediaGrants.dropUrl(blob: blob)
    }

    // MARK: Mark drafts

    static func loadMarkDrafts(_ defaults: UserDefaults = .standard) -> [String: MarkDraft] {
        guard let data = defaults.object(forKey: markDraftsKey) as? Data,
            let drafts = try? JSONDecoder().decode([String: MarkDraft].self, from: data)
        else { return [:] }
        return drafts
    }

    /// A marked send Vendetta has: its draft and recordings go.
    func settleMarkDraft(_ key: String) {
        guard let draft = markDrafts[key] else { return }
        for clip in draft.clips { blobs.release(clip.id) }
        setMarkDraft(nil, for: key)
    }

    /// Keeps a recording on this device, outside the caches, until its send is settled.
    func keepClip(_ attachment: OutgoingAttachment) -> Blob {
        let id = "local-voice-\(UUID().uuidString)"
        blobs.store(id: id, data: attachment.data, mime: attachment.mime, keep: true)
        return Blob(id: id, mime: attachment.mime, size: attachment.data.count, duration: attachment.duration)
    }

    func setMarkDraft(_ draft: MarkDraft?, for message: String) {
        let value = draft?.isEmpty == true ? nil : draft
        guard markDrafts[message] != value else { return }
        markDrafts[message] = value
        saveMarkDrafts()
    }

    private func saveMarkDrafts() {
        if markDrafts.isEmpty {
            defaults.removeObject(forKey: Self.markDraftsKey)
        } else if let data = try? JSONEncoder().encode(markDrafts) {
            defaults.set(data, forKey: Self.markDraftsKey)
        }
    }

    /// Drops drafts whose message or chat was deleted: the chat is gone, or
    /// it holds messages from before and after the draft's and not it. A
    /// worker's own app lists that worker's chats alone, so there only
    /// `deleted` says a chat is gone: another computer's may be back.
    func pruneMarkDrafts(deleted: Set<String> = []) {
        var changed = false
        for (id, draft) in markDrafts {
            if let topic = draft.topic, state.topics[topic] == nil, deleted.contains(topic) || (synced && pairedWorker == nil) {
                for clip in draft.clips { blobs.release(clip.id) }
                markDrafts[id] = nil
                changed = true
                continue
            }
            let list = state.messages[ChatState.key(draft.topic)] ?? []
            guard let number = UInt64(id), !list.contains(where: { $0.id == id }) else { continue }
            let numbers = list.compactMap { UInt64($0.id) }
            if let oldest = numbers.min(), let newest = numbers.max(), oldest < number, number < newest {
                for clip in draft.clips { blobs.release(clip.id) }
                markDrafts[id] = nil
                changed = true
            }
        }
        if changed { saveMarkDrafts() }
    }
}

