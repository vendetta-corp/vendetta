import Foundation
import VendettaKit
import ShareQueue
import UniformTypeIdentifiers

/// Shares from the share extension (`ios/Share`): files and a caption it left in
/// the App Group for a chat or a new chat, and the chats it offers, which the
/// app lists for it.
extension AppModel {
    /// Sends what the extension left. A chat's share goes once Vendetta is
    /// online, so it is never failed as offline; a new chat's opens the new
    /// chat screen with its files, caption, and project. Files are prepared
    /// as the composer prepares them: videos as videos, large files uploaded.
    func takeShares() {
        guard hasCredentials, let queue = ShareQueue.shared() else { return }
        queue.prune()
        let from = sharedFrom ?? here()
        var waits = false
        for record in queue.pendingShares() {
            if case .chat = record.target, !isOnline {
                waits = true
                continue
            }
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
                        toast = Toast(text: "\(file.name): \(error.localizedDescription)", isError: true)
                    }
                }
                queue.finish(taken)
                switch record.target {
                case .chat(let id):
                    guard !attachments.isEmpty || !record.caption.isEmpty else { return }
                    send(text: record.caption, topic: id, attachments: attachments)
                    // The owner went elsewhere while its files were prepared.
                    if stayed(from) { show(.topic(id)) }
                case .newChat(let project):
                    sharedProject = project
                    if !record.caption.isEmpty {
                        sharedCaption = [sharedCaption, record.caption].compactMap { $0 }.joined(separator: "\n")
                    }
                    shared = Array(((shared ?? []) + attachments).prefix(ShareQueue.maxFiles))
                }
            }
        }
        if !waits { sharedFrom = nil }
    }

    /// Moves a shared file into a staged folder of its own under the name it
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
        try FileManager.default.moveItem(at: url, to: target)
        return target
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
        let projects = ProjectSession.launchable(projects).map(\.name)
        try? queue.saveTargets(ShareTargets(master: master, recent: recent, projects: projects))
    }
}
