import MuxscopeKit
import Photos
import SwiftUI
import UIKit

/// Swipe through a chat's photos and videos; photos zoom and pan, videos play.
/// Mark opens the marks editor on the message the shown item came in.
struct MediaViewer: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    let items: [MediaItem]
    /// Marks to show, from a sent reply; otherwise the draft's.
    var marks: [Mark]? = nil
    @State private var current: String
    @State private var players: [String: VideoPlayback] = [:]
    @State private var controls = true
    @State private var marking: MarkStart?
    @State private var sharing: ShareFile?
    @State private var preparing = false
    private let startTime: Double
    private let startId: String

    private let autoplay: Bool

    init(items: [MediaItem], start: String, time: Double = 0, autoplay: Bool = false, marks: [Mark]? = nil) {
        self.autoplay = autoplay
        self.items = items
        self.marks = marks
        startId = start
        startTime = time
        _current = State(initialValue: start)
    }

    /// The videos that have players: the page shown and its neighbours.
    static func playerWindow(_ items: [MediaItem], around current: String) -> [String] {
        guard let index = items.firstIndex(where: { $0.id == current }) else { return [] }
        return items[max(0, index - 1)...min(items.count - 1, index + 1)].filter(\.blob.isVideo).map(\.id)
    }

    /// Players for the pages near the one shown, made as they come and let go as they leave.
    private func keepPlayers(around id: String) {
        let wanted = Set(Self.playerWindow(items, around: id))
        for (other, player) in players where !wanted.contains(other) {
            player.stop()
            players[other] = nil
        }
        for item in items where wanted.contains(item.id) && players[item.id] == nil {
            players[item.id] = VideoPlayback(blob: item.blob)
        }
        for (other, player) in players where other != id { player.pause() }
    }

    private var item: MediaItem? { items.first { $0.id == current } }

    /// No longer kept: nothing to mark, share, or save.
    private func gone(_ item: MediaItem) -> Bool {
        if item.blob.isGone { return true }
        if case .gone? = players[item.id]?.phase { return true }
        return false
    }

    private func shownMarks(_ item: MediaItem) -> [Mark] {
        (marks ?? model.markDrafts[item.group]?.marks ?? []).filter { $0.blob == item.id }
    }

    var body: some View {
        NavigationStack {
            ZStack {
                Color.black.ignoresSafeArea()
                MediaPager(ids: items.map(\.id), current: $current) { id in
                    if let item = items.first(where: { $0.id == id }) {
                        page(item).environment(model)
                    }
                }
                .ignoresSafeArea()
                if preparing {
                    ProgressView("Preparing…")
                        .tint(.white)
                        .foregroundStyle(.white)
                        .padding(20)
                        .background(.black.opacity(0.7), in: RoundedRectangle(cornerRadius: 14))
                }
            }
            .toolbar {
                ToolbarItem(placement: .topBarLeading) {
                    Button("Done") { dismiss() }
                }
                if items.count > 1, let index = items.firstIndex(where: { $0.id == current }) {
                    ToolbarItem(placement: .principal) {
                        Text("\(index + 1) of \(items.count)").font(.headline).foregroundStyle(.white)
                    }
                }
                if let item, !gone(item) {
                    ToolbarItemGroup(placement: .topBarTrailing) {
                        if marks == nil, !item.message.isEmpty, !item.message.hasPrefix("local-") {
                            Button {
                                players[item.id]?.pause()
                                marking = MarkStart(item: item, time: players[item.id]?.time ?? 0)
                            } label: {
                                let count = model.markDrafts[item.group]?.marks.count ?? 0
                                Label(count > 0 ? "Marks (\(count))" : "Mark", systemImage: "highlighter")
                            }
                            .accessibilityIdentifier("viewer-mark")
                        }
                        Menu {
                            Button { Task { await share(item) } } label: { Label("Share", systemImage: "square.and.arrow.up") }
                            Button { Task { await save(item) } } label: { Label("Save to Photos", systemImage: "square.and.arrow.down") }
                        } label: {
                            Label("More", systemImage: "ellipsis.circle")
                        }
                        .accessibilityIdentifier("viewer-more")
                    }
                }
            }
            .toolbarBackground(.hidden, for: .navigationBar)
            .toolbar(controls ? .visible : .hidden, for: .navigationBar)
        }
        .preferredColorScheme(.dark)
        .onAppear { keepPlayers(around: current) }
        .onChange(of: current) { _, now in keepPlayers(around: now) }
        .onDisappear {
            players.values.forEach { $0.stop() }
            players = [:]
        }
        .fullScreenCover(item: $marking) { start in
            MarkEditor(items: items.filter { $0.group == start.item.group }, start: start.item.id, time: start.time)
                .environment(model)
        }
        .sheet(item: $sharing) { ActivitySheet(items: [$0.url]).presentationDetents([.medium, .large]) }
    }

    @ViewBuilder
    private func page(_ item: MediaItem) -> some View {
        if item.blob.isVideo, players[item.id] == nil {
            ProgressView().tint(.white)
        } else if item.blob.isVideo, let player = players[item.id] {
            VideoPage(
                playback: player, start: item.id == startId ? startTime : 0, autoplay: item.id == startId && autoplay,
                marks: shownMarks(item), controls: $controls)
        } else {
            GalleryPage(blob: item.blob, marks: shownMarks(item)) { dismiss() }
        }
    }

    private func share(_ item: MediaItem) async {
        preparing = true
        defer { preparing = false }
        guard let url = await MediaFiles.local(item.blob, model: model) else {
            model.toast = AppModel.Toast(text: "That can't be shared right now.", isError: true)
            return
        }
        sharing = ShareFile(url: url)
    }

    private func save(_ item: MediaItem) async {
        preparing = true
        defer { preparing = false }
        guard let url = await MediaFiles.local(item.blob, model: model) else {
            model.toast = AppModel.Toast(text: "That can't be saved right now.", isError: true)
            return
        }
        let status = await PHPhotoLibrary.requestAuthorization(for: .addOnly)
        guard status == .authorized || status == .limited else {
            model.toast = AppModel.Toast(text: "Muxscope may not add to Photos. Allow it in Settings.", isError: true)
            return
        }
        do {
            try await PHPhotoLibrary.shared().performChanges {
                if item.blob.isVideo {
                    PHAssetCreationRequest.creationRequestForAssetFromVideo(atFileURL: url)
                } else {
                    PHAssetCreationRequest.creationRequestForAssetFromImage(atFileURL: url)
                }
            }
            Haptics.success()
            model.toast = AppModel.Toast(text: item.blob.isVideo ? "Video saved to Photos" : "Photo saved to Photos")
        } catch {
            model.toast = AppModel.Toast(text: "Not saved: \(error.localizedDescription)", isError: true)
        }
    }
}

struct MarkStart: Identifiable {
    let item: MediaItem
    let time: Double
    var id: String { item.id }
}

struct ShareFile: Identifiable {
    let url: URL
    var id: String { url.path }
}

struct ActivitySheet: UIViewControllerRepresentable {
    let items: [Any]

    func makeUIViewController(context: Context) -> UIActivityViewController {
        UIActivityViewController(activityItems: items, applicationActivities: nil)
    }

    func updateUIViewController(_ controller: UIActivityViewController, context: Context) {}
}

/// Photos and videos as files on this device, for sharing and saving: a
/// photo from the blob cache, a video downloaded whole once.
enum MediaFiles {
    static var videos: URL {
        FileManager.default.urls(for: .cachesDirectory, in: .userDomainMask)[0].appendingPathComponent("videos", isDirectory: true)
    }

    @MainActor
    static func local(_ blob: Blob, model: AppModel) async -> URL? {
        guard blob.isVideo else { return await model.blobURL(blob.id) }
        let ext = blob.mime == "video/quicktime" ? "mov" : "mp4"
        let base = (blob.fileName.map { ($0 as NSString).deletingPathExtension } ?? blob.id)
            .replacingOccurrences(of: "/", with: "-")
        let folder = videos.appendingPathComponent(blob.id, isDirectory: true)
        let target = folder.appendingPathComponent("\(base.isEmpty ? blob.id : base).\(ext)")
        if FileManager.default.fileExists(atPath: target.path) { return target }
        for fresh in [false, true] {
            guard let url = await model.media(blob.id, fresh: fresh).url else { return nil }
            do {
                let (download, response) = try await URLSession.shared.download(from: url)
                guard let http = response as? HTTPURLResponse, http.statusCode == 200 else {
                    model.dropGrant(blob.id)
                    continue
                }
                try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
                try? FileManager.default.removeItem(at: target)
                try FileManager.default.moveItem(at: download, to: target)
                return target
            } catch {
                if url.isFileURL { return url }
                continue
            }
        }
        return nil
    }

    static func clear() { try? FileManager.default.removeItem(at: videos) }
}

/// Pages side by side, swiped like Photos: a paging scroll view of our own,
/// whose swipe never starts on a scrubber, as a scroll view leaves a slider be.
struct MediaPager<Page: View>: UIViewControllerRepresentable {
    let ids: [String]
    @Binding var current: String
    @ViewBuilder var page: (String) -> Page

    static var gap: CGFloat { 12 }

    final class PagerScroll: UIScrollView {
        var onLayout: (() -> Void)?
        var settle: (() -> Void)?

        /// Held still mid-swipe, it lands on a page once let go.
        override var isScrollEnabled: Bool {
            didSet { if isScrollEnabled, !oldValue { settle?() } }
        }

        override func layoutSubviews() {
            super.layoutSubviews()
            onLayout?()
        }

        override func gestureRecognizerShouldBegin(_ recognizer: UIGestureRecognizer) -> Bool {
            if recognizer === panGestureRecognizer {
                var view = hitTest(recognizer.location(in: self), with: nil)
                while let current = view, current !== self {
                    if current is ScrubberView { return false }
                    view = current.superview
                }
            }
            return super.gestureRecognizerShouldBegin(recognizer)
        }
    }

    /// Holds the pages as its children, so each lays out as a screen does.
    final class Container: UIViewController {
        let scroll = PagerScroll()

        override func viewDidLoad() {
            super.viewDidLoad()
            view.backgroundColor = .clear
            scroll.frame = view.bounds
            scroll.autoresizingMask = [.flexibleWidth, .flexibleHeight]
            view.addSubview(scroll)
        }
    }

    func makeUIViewController(context: Context) -> Container {
        let container = Container()
        let scroll = container.scroll
        context.coordinator.container = container
        scroll.isPagingEnabled = true
        scroll.showsHorizontalScrollIndicator = false
        scroll.showsVerticalScrollIndicator = false
        scroll.contentInsetAdjustmentBehavior = .never
        scroll.delaysContentTouches = false
        scroll.backgroundColor = .clear
        scroll.delegate = context.coordinator
        scroll.accessibilityIdentifier = "media-pager"
        context.coordinator.scroll = scroll
        scroll.onLayout = { [weak coordinator = context.coordinator] in coordinator?.layout() }
        scroll.settle = { [weak coordinator = context.coordinator] in coordinator?.snap() }
        return container
    }

    func updateUIViewController(_ container: Container, context: Context) {
        let coordinator = context.coordinator
        coordinator.parent = self
        for (id, host) in coordinator.hosts { host.rootView = AnyView(page(id)) }
        if coordinator.shown != nil, coordinator.shown != current { coordinator.show(current, animated: false) }
    }

    func makeCoordinator() -> Coordinator { Coordinator(parent: self) }

    @MainActor
    final class Coordinator: NSObject, UIScrollViewDelegate {
        var parent: MediaPager
        weak var scroll: PagerScroll?
        weak var container: UIViewController?
        var hosts: [String: UIHostingController<AnyView>] = [:]
        var shown: String?
        private var size: CGSize = .zero

        init(parent: MediaPager) { self.parent = parent }

        private var pageWidth: CGFloat { (scroll?.bounds.width ?? 0) }

        /// Only a new size lays the pages out again: the pages' own layout must not.
        func layout() {
            guard let scroll, scroll.bounds.size != .zero, scroll.bounds.size != size else { return }
            size = scroll.bounds.size
            scroll.contentSize = CGSize(width: size.width * CGFloat(parent.ids.count), height: size.height)
            for (id, host) in hosts { place(host, id) }
            show(shown ?? parent.current, animated: false)
        }

        private func place(_ host: UIHostingController<AnyView>, _ id: String) {
            let index = CGFloat(parent.ids.firstIndex(of: id) ?? 0)
            // A gap between pages, as Photos has, inside each page's width.
            host.view.frame = CGRect(x: index * size.width + MediaPager.gap / 2, y: 0, width: size.width - MediaPager.gap, height: size.height)
        }

        func show(_ id: String, animated: Bool) {
            guard let scroll, let index = parent.ids.firstIndex(of: id), size != .zero else { return }
            shown = id
            scroll.setContentOffset(CGPoint(x: CGFloat(index) * size.width, y: 0), animated: animated)
            load()
        }

        /// The page shown and its neighbors are hosted; the rest are let go.
        private func load() {
            guard let scroll, let shown, let index = parent.ids.firstIndex(of: shown), size != .zero else { return }
            let near = Set(parent.ids[max(0, index - 1)...min(parent.ids.count - 1, index + 1)])
            for (id, host) in hosts where !near.contains(id) {
                host.willMove(toParent: nil)
                host.view.removeFromSuperview()
                host.removeFromParent()
                hosts[id] = nil
            }
            for id in near where hosts[id] == nil {
                let host = UIHostingController(rootView: AnyView(parent.page(id)))
                host.view.backgroundColor = .clear
                host.view.clipsToBounds = true
                host.sizingOptions = []
                hosts[id] = host
                container?.addChild(host)
                place(host, id)
                scroll.addSubview(host.view)
                if let container { host.didMove(toParent: container) }
            }
        }

        func scrollViewDidEndDecelerating(_ scrollView: UIScrollView) { settle() }

        func scrollViewDidEndDragging(_ scrollView: UIScrollView, willDecelerate decelerate: Bool) {
            if !decelerate { settle() }
        }

        /// To the nearest page.
        func snap() {
            guard let scroll, size.width > 0 else { return }
            let index = min(max(0, Int((scroll.contentOffset.x / size.width).rounded())), parent.ids.count - 1)
            scroll.setContentOffset(CGPoint(x: CGFloat(index) * size.width, y: 0), animated: true)
            settle()
        }

        private func settle() {
            guard let scroll, size.width > 0 else { return }
            let index = Int((scroll.contentOffset.x / size.width).rounded())
            guard parent.ids.indices.contains(index) else { return }
            let id = parent.ids[index]
            shown = id
            load()
            if parent.current != id { parent.current = id }
        }
    }
}
