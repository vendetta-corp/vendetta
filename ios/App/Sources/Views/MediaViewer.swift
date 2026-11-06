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
    @State private var players: [String: VideoPlayback]
    @State private var controls = true
    @State private var marking: MarkStart?
    @State private var sharing: ShareFile?
    @State private var preparing = false
    private let startTime: Double
    private let startId: String

    init(items: [MediaItem], start: String, time: Double = 0, marks: [Mark]? = nil) {
        self.items = items
        self.marks = marks
        startId = start
        startTime = time
        _current = State(initialValue: start)
        var players: [String: VideoPlayback] = [:]
        for item in items where item.blob.isVideo { players[item.id] = VideoPlayback(blob: item.blob) }
        _players = State(initialValue: players)
    }

    private var item: MediaItem? { items.first { $0.id == current } }

    /// No longer kept: nothing to mark, share, or save.
    private func gone(_ item: MediaItem) -> Bool {
        if item.blob.isGone { return true }
        if case .gone? = players[item.id]?.phase { return true }
        return false
    }

    private func shownMarks(_ item: MediaItem) -> [Mark] {
        (marks ?? model.markDrafts[item.message]?.marks ?? []).filter { $0.blob == item.id }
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
                                let count = model.markDrafts[item.message]?.marks.count ?? 0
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
        .onChange(of: current) { _, now in
            for (id, player) in players where id != now { player.pause() }
        }
        .onDisappear { players.values.forEach { $0.stop() } }
        .fullScreenCover(item: $marking) { start in
            MarkEditor(items: items.filter { $0.message == start.item.message }, start: start.item.id, time: start.time)
                .environment(model)
        }
        .sheet(item: $sharing) { ActivitySheet(items: [$0.url]).presentationDetents([.medium, .large]) }
    }

    @ViewBuilder
    private func page(_ item: MediaItem) -> some View {
        if item.blob.isVideo, let player = players[item.id] {
            VideoPage(
                playback: player, start: item.id == startId ? startTime : 0, autoplay: item.id == startId && startTime > 0,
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

/// Pages side by side, swiped like Photos: UIKit's pager, whose scroll view a
/// scrubber holds still while it is dragged.
struct MediaPager<Page: View>: UIViewControllerRepresentable {
    let ids: [String]
    @Binding var current: String
    @ViewBuilder var page: (String) -> Page

    func makeUIViewController(context: Context) -> UIPageViewController {
        let pager = UIPageViewController(
            transitionStyle: .scroll, navigationOrientation: .horizontal, options: [.interPageSpacing: 12])
        pager.dataSource = context.coordinator
        pager.delegate = context.coordinator
        pager.view.backgroundColor = .clear
        if let first = context.coordinator.controller(current) {
            pager.setViewControllers([first], direction: .forward, animated: false)
        }
        return pager
    }

    func updateUIViewController(_ pager: UIPageViewController, context: Context) {
        let coordinator = context.coordinator
        coordinator.parent = self
        for (id, host) in coordinator.hosts { host.rootView = AnyView(page(id)) }
        if let shown = pager.viewControllers?.first as? Host, shown.id != current, let next = coordinator.controller(current) {
            let forward = (ids.firstIndex(of: current) ?? 0) > (ids.firstIndex(of: shown.id) ?? 0)
            pager.setViewControllers([next], direction: forward ? .forward : .reverse, animated: false)
        }
    }

    func makeCoordinator() -> Coordinator { Coordinator(parent: self) }

    final class Host: UIHostingController<AnyView> {
        var id = ""
    }

    @MainActor
    final class Coordinator: NSObject, UIPageViewControllerDataSource, UIPageViewControllerDelegate {
        var parent: MediaPager
        var hosts: [String: Host] = [:]

        init(parent: MediaPager) { self.parent = parent }

        func controller(_ id: String) -> Host? {
            guard parent.ids.contains(id) else { return nil }
            if let host = hosts[id] { return host }
            let host = Host(rootView: AnyView(parent.page(id)))
            host.id = id
            host.view.backgroundColor = .clear
            hosts[id] = host
            // Pages far from the one shown are let go.
            if hosts.count > 5, let index = parent.ids.firstIndex(of: id) {
                for (other, _) in hosts where abs((parent.ids.firstIndex(of: other) ?? 0) - index) > 2 { hosts[other] = nil }
            }
            return host
        }

        func pageViewController(_ pager: UIPageViewController, viewControllerBefore controller: UIViewController) -> UIViewController? {
            guard let host = controller as? Host, let index = parent.ids.firstIndex(of: host.id), index > 0 else { return nil }
            return self.controller(parent.ids[index - 1])
        }

        func pageViewController(_ pager: UIPageViewController, viewControllerAfter controller: UIViewController) -> UIViewController? {
            guard let host = controller as? Host, let index = parent.ids.firstIndex(of: host.id), index + 1 < parent.ids.count else {
                return nil
            }
            return self.controller(parent.ids[index + 1])
        }

        func pageViewController(
            _ pager: UIPageViewController, didFinishAnimating finished: Bool, previousViewControllers: [UIViewController],
            transitionCompleted completed: Bool
        ) {
            guard completed, let host = pager.viewControllers?.first as? Host else { return }
            parent.current = host.id
        }
    }
}
