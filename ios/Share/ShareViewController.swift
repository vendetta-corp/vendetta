import ImageIO
import ShareQueue
import SwiftUI
import UIKit
import UniformTypeIdentifiers

/// Muxscope in the share sheet: copies what was shared into the App Group,
/// asks where it goes, and opens the app, which sends it (`AppModel.takeShares`).
/// The extension never talks to Muxscope itself: the app holds the pairing and
/// the connection, and sends the share as soon as it is online.
final class ShareViewController: UIViewController {
    private let model = ShareModel()

    override func viewDidLoad() {
        super.viewDidLoad()
        model.finish = { [weak self] in self?.finish($0) }
        let host = UIHostingController(rootView: ShareView().environment(model))
        addChild(host)
        host.view.frame = view.bounds
        host.view.autoresizingMask = [.flexibleWidth, .flexibleHeight]
        view.addSubview(host.view)
        host.didMove(toParent: self)
        let providers = (extensionContext?.inputItems as? [NSExtensionItem] ?? []).flatMap { $0.attachments ?? [] }
        model.load(providers)
    }

    /// Ends the share sheet; a sent share first opens the app on it.
    private func finish(_ sent: String?) {
        guard let sent else {
            extensionContext?.cancelRequest(withError: CocoaError(.userCancelled))
            return
        }
        if !openApp(ShareQueue.link(sent)) {
            // The app sends it the next time it comes to the front.
            model.notice = "Saved. Muxscope sends it the next time you open it."
            DispatchQueue.main.asyncAfter(deadline: .now() + 1.6) { [weak self] in
                self?.extensionContext?.completeRequest(returningItems: nil)
            }
            return
        }
        extensionContext?.completeRequest(returningItems: nil)
    }

    /// Opens the app through the responder chain: extensions have no
    /// `UIApplication.shared`, but the hosting app's application is in the chain.
    private func openApp(_ url: URL) -> Bool {
        var responder: UIResponder? = self
        while let current = responder {
            if let application = current as? UIApplication {
                application.open(url, options: [:], completionHandler: nil)
                return true
            }
            responder = current.next
        }
        return false
    }
}

/// One file in the share, as the sheet lists it.
struct SharedItem: Identifiable, Equatable {
    let id = UUID()
    var name: String
    var symbol: String
    var thumbnail: UIImage?
}

@MainActor
@Observable
final class ShareModel {
    var items: [SharedItem] = []
    /// Files that could not be added, with why.
    var refused: [String] = []
    var caption = ""
    var loading = 0
    var target: ShareTarget?
    var notice: String?
    var failure: String?
    let targets: ShareTargets
    @ObservationIgnored var finish: (String?) -> Void = { _ in }
    @ObservationIgnored private let queue: ShareQueue?
    @ObservationIgnored private var draft: ShareDraft?
    @ObservationIgnored private var sent = false

    static let lastTargetKey = "lastTarget"

    init() {
        queue = ShareQueue.shared()
        targets = queue?.targets() ?? ShareTargets()
        target = Self.lastTarget(in: targets) ?? targets.master.map { .chat(id: $0.id) } ?? .newChat(project: nil)
        do {
            draft = try queue?.begin()
        } catch {
            failure = "Muxscope can't take files right now."
        }
        if queue == nil { failure = "This copy of Muxscope can't take shares: it was signed without its App Group." }
    }

    /// The target chosen last time, while the app still lists it.
    static func lastTarget(in targets: ShareTargets) -> ShareTarget? {
        guard let data = UserDefaults.standard.object(forKey: lastTargetKey) as? Data,
            let target = try? JSONDecoder().decode(ShareTarget.self, from: data)
        else { return nil }
        switch target {
        case .chat(let id):
            let known = targets.master?.id == id || targets.recent.contains { $0.id == id }
            return known ? target : nil
        case .newChat(let project):
            return project.map { targets.projects.contains($0) } ?? true ? target : nil
        }
    }

    var canSend: Bool {
        loading == 0 && draft != nil && target != nil && !sent
            && (!items.isEmpty || !caption.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
    }

    func send() {
        guard canSend, let draft, let target else { return }
        do {
            try draft.commit(target: target, caption: caption)
            sent = true
            UserDefaults.standard.set(try? JSONEncoder().encode(target), forKey: Self.lastTargetKey)
            finish(draft.id)
        } catch {
            failure = error.localizedDescription
        }
    }

    func cancel() {
        draft?.discard()
        finish(nil)
    }

    // MARK: Loading what was shared

    func load(_ providers: [NSItemProvider]) {
        for provider in providers {
            loading += 1
            Task {
                await self.load(provider)
                self.loading -= 1
            }
        }
    }

    private func load(_ provider: NSItemProvider) async {
        // Links and text join the caption; everything else is a file.
        if provider.hasItemConformingToTypeIdentifier(UTType.url.identifier),
            !provider.hasItemConformingToTypeIdentifier(UTType.fileURL.identifier),
            let url = try? await provider.loadItem(forTypeIdentifier: UTType.url.identifier) as? URL
        {
            append(url.absoluteString)
            return
        }
        if let type = Self.fileType(provider) {
            await copy(provider, type: type)
            return
        }
        if provider.hasItemConformingToTypeIdentifier(UTType.plainText.identifier),
            let text = try? await provider.loadItem(forTypeIdentifier: UTType.plainText.identifier) as? String
        {
            append(text)
        }
    }

    private func append(_ text: String) {
        caption = caption.isEmpty ? text : caption + "\n" + text
    }

    /// The type a provider's file is read as: a movie or image first, so a
    /// photo is not taken as its generic data, else the first file type it has.
    static func fileType(_ provider: NSItemProvider) -> UTType? {
        let registered = provider.registeredTypeIdentifiers.compactMap { UTType($0) }
        for kind in [UTType.movie, .image, .pdf] {
            if let found = registered.first(where: { $0.conforms(to: kind) }) { return found }
        }
        return registered.first { $0.conforms(to: .data) && !$0.conforms(to: .plainText) && !$0.conforms(to: .url) }
    }

    /// Copies the provider's file into the share inside the callback, while
    /// the file it hands over still exists, without reading it into memory.
    /// An item offered only as data (a screenshot, a markup) is written out first.
    private func copy(_ provider: NSItemProvider, type: UTType) async {
        let suggested = provider.suggestedName
        guard let draft else { return }
        var result: Result<SharedItem, Error> = await withCheckedContinuation { done in
            _ = provider.loadFileRepresentation(forTypeIdentifier: type.identifier) { url, error in
                guard let url else { return done.resume(returning: .failure(error ?? CocoaError(.fileReadUnknown))) }
                done.resume(returning: Self.add(url, suggested: suggested, type: type, to: draft))
            }
        }
        if case .failure(let error) = result, !(error is ShareError) {
            result = await withCheckedContinuation { done in
                _ = provider.loadDataRepresentation(forTypeIdentifier: type.identifier) { data, error in
                    guard let data else { return done.resume(returning: .failure(error ?? CocoaError(.fileReadUnknown))) }
                    let folder = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
                    let url = folder.appendingPathComponent("item." + (type.preferredFilenameExtension ?? "data"))
                    defer { try? FileManager.default.removeItem(at: folder) }
                    do {
                        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
                        try data.write(to: url)
                        done.resume(returning: Self.add(url, suggested: suggested, type: type, to: draft))
                    } catch {
                        done.resume(returning: .failure(error))
                    }
                }
            }
        }
        switch result {
        case .success(let item): items.append(item)
        case .failure(let error):
            refused.append((error as? ShareError)?.errorDescription ?? "\(suggested ?? "A file") couldn't be read.")
        }
    }

    nonisolated private static func add(_ url: URL, suggested: String?, type: UTType, to draft: ShareDraft) -> Result<SharedItem, Error> {
        Result {
            let added = try draft.add(file: url, name: fileName(suggested: suggested, url: url, type: type), type: type.identifier)
            return item(added, in: url, type: type)
        }
    }

    nonisolated static func fileName(suggested: String?, url: URL, type: UTType) -> String {
        guard let suggested, !suggested.isEmpty else { return url.lastPathComponent }
        if !(suggested as NSString).pathExtension.isEmpty { return suggested }
        let ext = url.pathExtension.isEmpty ? (type.preferredFilenameExtension ?? "") : url.pathExtension
        return ext.isEmpty ? suggested : suggested + "." + ext
    }

    nonisolated private static func item(_ file: QueuedFile, in url: URL, type: UTType) -> SharedItem {
        let symbol =
            type.conforms(to: .movie) ? "film" : type.conforms(to: .image) ? "photo" : type.conforms(to: .pdf) ? "doc.richtext" : "doc"
        return SharedItem(name: file.name, symbol: symbol, thumbnail: type.conforms(to: .image) ? thumbnail(url) : nil)
    }

    /// A small copy of a photo, read without decoding it whole.
    nonisolated private static func thumbnail(_ url: URL) -> UIImage? {
        guard let source = CGImageSourceCreateWithURL(url as CFURL, nil) else { return nil }
        let options: [CFString: Any] = [
            kCGImageSourceCreateThumbnailFromImageAlways: true, kCGImageSourceThumbnailMaxPixelSize: 160,
            kCGImageSourceCreateThumbnailWithTransform: true,
        ]
        return CGImageSourceCreateThumbnailAtIndex(source, 0, options as CFDictionary).map { UIImage(cgImage: $0) }
    }
}
