import Foundation
import MuxscopeKit
import ShareQueue
import UniformTypeIdentifiers

/// Shares from the share extension (`ios/Share`): files and a caption it left in
/// the App Group for a chat or a new chat, and the chats it offers, which the
/// app lists for it.
extension AppModel {
    /// Sends what the extension left. A chat's share goes once Muxscope is
    /// online, so it is never failed as offline; a new chat's opens the new
    /// chat screen with its files, caption, and project at once.
    func takeShares() {
        guard hasCredentials, let queue = ShareQueue.shared() else { return }
        queue.prune()
        for record in queue.pendingShares() {
            if case .chat = record.target, !isOnline { continue }
            guard let taken = queue.take(record.id) else { continue }
            var attachments: [OutgoingAttachment] = []
            for (file, url) in taken.files {
                do {
                    attachments.append(try Self.shareAttachment(file, at: url))
                } catch {
                    toast = Toast(text: "\(file.name): \(error.localizedDescription)", isError: true)
                }
            }
            queue.finish(taken)
            switch record.target {
            case .chat(let id):
                guard !attachments.isEmpty || !record.caption.isEmpty else { continue }
                send(text: record.caption, topic: id, attachments: attachments)
                show(.topic(id))
            case .newChat(let project):
                sharedProject = project
                if !record.caption.isEmpty {
                    sharedCaption = [sharedCaption, record.caption].compactMap { $0 }.joined(separator: "\n")
                }
                shared = Array(((shared ?? []) + attachments).prefix(ShareQueue.maxFiles))
            }
        }
    }

    /// A shared file as the composer attaches it, named as it was in the app it came from.
    nonisolated static func shareAttachment(_ file: QueuedFile, at url: URL) throws -> OutgoingAttachment {
        let type = file.type.flatMap { UTType($0) } ?? UTType(filenameExtension: (file.name as NSString).pathExtension)
        if let size = try? url.resourceValues(forKeys: [.fileSizeKey]).fileSize, size > DocumentPreparation.maxBytes {
            throw MediaError.tooLarge("20 MB")
        }
        return try DocumentPreparation.attachment(data: Data(contentsOf: url), type: type, fileName: file.name)
    }

    /// Lists the Master, the chats most recently active, and the projects a
    /// new chat can start in, for the extension to offer.
    func saveShareTargets() {
        guard hasCredentials, synced, let queue = ShareQueue.shared() else { return }
        let tree = listing.tree(exited: false)
        let master = tree.master.map { ShareTargets.Chat(id: $0.id, title: "Master") }
        let recent = listing.topics.values
            .filter { !$0.master && $0.state != .exited }
            .sorted { (listing.lastActive($0), $0.id) > (listing.lastActive($1), $1.id) }
            .map { ShareTargets.Chat(id: $0.id, title: $0.title, project: listing.projectName($0)) }
        let projects = ProjectSession.launchable(
            projects, containers: containerProjects[""] ?? [], jobs: jobs, masterProject: listing.masterProject
        ).map(\.name)
        try? queue.saveTargets(ShareTargets(master: master, recent: recent, projects: projects))
    }
}
