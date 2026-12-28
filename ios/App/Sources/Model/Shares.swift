import Foundation
import VendettaKit
import ShareQueue
import UniformTypeIdentifiers

/// Shares from the share extension (`ios/Share`): files and a caption it left in
/// the App Group for a chat or a new chat, and the chats it offers, which the
/// app lists for it.
extension AppModel {
    /// None in tests, whose next launch would offer again what one left unsent.
    private var shareQueue: ShareQueue? {
        guard let computers else { return .shared() }
        return computers.shares()
    }

    /// Sends what the extension left. A chat's share goes once Vendetta is
    /// online, so it is never failed as offline; a new chat's opens the new
    /// chat screen with its files, caption, and project. Files are prepared
    /// as the composer prepares them: videos as videos, large files uploaded.
    /// Only the computer on screen takes shares: one connected behind it, to answer from the lock screen, has other chats.
    func takeShares(from named: ShareQueue? = nil) {
        guard hasCredentials, shown, let queue = named ?? shareQueue else { return }
        queue.prune()
        if !(computers?.sharesRestored ?? sharesRestored) {
            sharesRestored = true
            computers?.sharesRestored = true
            queue.restore()
        }
        let from = sharedFrom ?? here()
        var waits = false
        for record in queue.pendingShares() {
            // Another computer's: it waits for that one.
            if computers?.keepsShare(record.id, from: self) == true { continue }
            if case .chat = record.target, !isOnline {
                waits = true
                continue
            }
            // Noted first: ended while its files are prepared, the next launch puts it back for this computer.
            computers?.keep([record.id], in: queue, for: self)
            guard let taken = queue.take(record.id) else { continue }
            preparing += 1
            Task {
                defer { preparing -= 1 }
                var attachments: [OutgoingAttachment] = []
                for (file, url) in taken.files {
                    do {
                        let staged = try Self.stageShared(file, at: url)
                        attachments.append(try await FilePreparation.attachment(at: staged, owned: true))
                    } catch {
                        // Said on screen, whichever computer the owner went to meanwhile.
                        (computers?.model ?? self).toast = Toast(text: "\(file.name): \(error.localizedDescription)", isError: true)
                    }
                }
                switch record.target {
                case .chat(let id):
                    defer { queue.finish(taken) }
                    guard !attachments.isEmpty || !record.caption.isEmpty else { return }
                    // Under the share's own ID: sent already as the app ended before `finish`, it goes no second time.
                    if chat.savedSend(record.id) == nil {
                        send(text: record.caption, topic: id, attachments: attachments, clientId: record.id)
                    }
                    // The owner went elsewhere while its files were prepared.
                    if stayed(from) { show(.topic(id)) }
                case .newChat(let project):
                    guard !attachments.isEmpty || !record.caption.isEmpty else { return queue.finish(taken) }
                    if let project { sharedProject = project }
                    if !record.caption.isEmpty {
                        sharedCaption = [sharedCaption, record.caption].compactMap { $0 }.joined(separator: "\n")
                    }
                    sharedTaken.append((queue, taken))
                    shared = (shared ?? []) + attachments
                }
            }
        }
        if !waits { sharedFrom = nil }
    }

    /// Opens the new agent form for what another app shared, over whatever stands; one being filled in takes it itself.
    /// A link goes first: this waits while its screens move (`closeCovers` asks again), or it waits for the server itself.
    /// One asked for that is still to come up takes it as it does: closed for another, it would go with the files.
    func openShared() {
        guard hasCredentials, shared != nil, !forms.moving, !forms.takes(FormDrafts.newAgent) else { return }
        guard pendingPush == nil, asked == nil else { return }
        guard newAgentAsk == nil || forms.holds(FormDrafts.newAgent) else { return }
        closeCovers {
            // A push tapped as those closed, whose chat is not listed yet, takes no turn of its own.
            guard self.shared != nil, self.newAgentAsk == nil, self.pendingPush == nil, self.asked == nil else { return }
            self.newAgentAsk = NewAgentAsk(project: self.sharedProject, draft: nil)
        }
    }

    /// What a link opened closed, or it never will open: what was shared has its turn. A form over voice would hide
    /// that the microphone is on, so it waits until that ends too.
    func openSharedAfterLink() {
        guard shared != nil else { return }
        Task { if !coverAsked, voiceMode == nil, voiceCall == nil { openShared() } }
    }

    /// The first of what waits that fits a message with `room` files and `bytes` of uploads left; the rest waits on.
    func takeShared(room: Int, bytes: Int) -> [OutgoingAttachment] {
        guard let files = shared else { return [] }
        var fit = files.prefix(max(0, room))
        while OutgoingAttachment.uploadBytes(Array(fit)) > max(0, bytes) { fit.removeLast() }
        let left = Array(files.dropFirst(fit.count))
        shared = left.isEmpty ? nil : left
        return Array(fit)
    }

    /// Copies a shared file into a staged folder of its own under the name it
    /// had in the app it came from, with an extension for its type, as
    /// `FilePreparation` reads a file's kind from its name.
    nonisolated static func stageShared(_ file: QueuedFile, at url: URL) throws -> URL {
        var name = (file.name as NSString).lastPathComponent
        if name.isEmpty || name.hasPrefix(".") { name = file.stored }
        if (name as NSString).pathExtension.isEmpty,
            let ext = file.type.flatMap({ UTType($0)?.preferredFilenameExtension })
        {
            name += "." + ext
        }
        let target = try Staging.folder().appendingPathComponent(name)
        try FileManager.default.copyItem(at: url, to: target)
        return target
    }

    /// Lists the Master, the chats most recently active, and the projects a
    /// new chat can start in, for the extension to offer.
    func saveShareTargets() {
        guard hasCredentials, synced, shown, let queue = shareQueue else { return }
        let tree = listing.tree(exited: false)
        let master = tree.master.map { ShareTargets.Chat(id: $0.id, title: "Master") }
        let recent = listing.topics.values
            .filter { !$0.master && $0.state != .exited }
            .sorted { (listing.lastActive($0), $0.id) > (listing.lastActive($1), $1.id) }
            .map { ShareTargets.Chat(id: $0.id, title: $0.title, project: listing.projectName($0)) }
        let projects = offeredProjects.map(\.title)
        try? queue.saveTargets(ShareTargets(master: master, recent: recent, projects: projects))
    }
}
