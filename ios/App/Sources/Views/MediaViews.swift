import AVFoundation
import VendettaKit
import QuickLook
import SwiftUI
import UIKit

/// Loads a blob from the cache or the server. With `thumbnail`, a photo is
/// ready once its thumbnail of that many pixels is too (see `Thumbnails`).
struct BlobLoader<Content: View>: View {
    @Environment(AppModel.self) private var model
    @Environment(\.staticMessages) private var staticMessages
    let blob: Blob
    var thumbnail: Int? = nil
    @ViewBuilder var content: (URL?, Bool) -> Content
    @State private var url: URL?
    @State private var finished = false

    /// Pauses before each try; a chat opened from a notification asks while
    /// still reconnecting, and one failed fetch fails every pending one.
    static var retries: [UInt64] { [0, 1, 3] }

    var body: some View {
        // Drawn as a picture, as on the board, no task runs first: what the cache has, at once.
        let cached = staticMessages && url == nil ? model.blobs.url(blob.id) : nil
        content(url ?? cached, finished || cached != nil)
            // Given up, it fetches again when the model offers it: a picture refused while a worker restarted shows without a reload.
            .task(id: "\(blob.id) \(model.isOnline) \(model.fetchRounds[blob.id] ?? 0)") {
                if let cached = model.blobs.url(blob.id) {
                    if let thumbnail { _ = await Thumbnails.load(cached, pixels: thumbnail) }
                    url = cached
                    finished = true
                    return
                }
                // Offline, it keeps loading until the connection returns.
                guard model.isOnline else { return }
                for pause in Self.retries {
                    try? await Task.sleep(nanoseconds: pause * 1_000_000_000)
                    if Task.isCancelled { return }
                    if let loaded = await model.blobURL(blob.id) {
                        if let thumbnail { _ = await Thumbnails.load(loaded, pixels: thumbnail) }
                        url = loaded
                        finished = true
                        return
                    }
                }
                finished = true
                model.gaveUpFetch(blob.id)
            }
    }
}

/// A photo or video in a chat, with the message it came in: marks reply to that message.
struct MediaItem: Identifiable, Equatable {
    let blob: Blob
    let message: String
    let topic: String?
    /// The first message of the reply it came in (see `MarkGroups`): a marks
    /// session holds that one reply's photos and videos.
    var group: String
    var id: String { blob.id }

    init(blob: Blob, message: String, topic: String?, group: String? = nil) {
        self.blob = blob
        self.message = message
        self.topic = topic
        self.group = group ?? message
    }

    /// It came in a message of a chat that takes marks: not one still on its way, nor one of the message log.
    var takesMarks: Bool { !message.isEmpty && !message.hasPrefix("local-") && !blob.id.hasPrefix("log:") }

    /// Every photo, video, and audio file of `messages`, oldest first, each once.
    static func list(_ messages: [Message]) -> [MediaItem] {
        var seen: Set<String> = []
        var items: [MediaItem] = []
        let groups = MarkGroups.groups(messages)
        for message in messages {
            let group = groups[message.id] ?? message.id
            // A video still on its way up plays once Vendetta has it.
            for blob in message.blobs
            where blob.isMarkable && !seen.contains(blob.id) && !(blob.isVideo && blob.id.hasPrefix("local-")) {
                seen.insert(blob.id)
                items.append(MediaItem(blob: blob, message: message.id, topic: message.topic, group: group))
            }
        }
        return items
    }
}

/// Every photo and video in the open chat, oldest first, for the gallery.
private struct ChatMediaKey: EnvironmentKey {
    static let defaultValue: [MediaItem] = []
}

extension EnvironmentValues {
    var chatMedia: [MediaItem] {
        get { self[ChatMediaKey.self] }
        set { self[ChatMediaKey.self] = newValue }
    }
}

/// Images in one block: a single image keeps its shape; more share the same
/// box, so a long run of photos never takes more room than a few.
struct ImageGrid: View {
    @Environment(\.chatMedia) private var chatMedia
    @Environment(\.staticMessages) private var staticMessages
    let blobs: [Blob]
    /// The message they came in, which marks reply to.
    var message: Message? = nil
    @State private var viewing: GalleryStart?
    static let width: CGFloat = 280
    /// How tall a single one stands at most.
    static let tallest: CGFloat = 360
    static let shown = 9

    var body: some View {
        let images = blobs.filter(\.isMedia)
        Group {
            if images.count == 1, let blob = images.first {
                // No wider than its shape is at its tallest: its height follows from its width alone.
                let shape = blob.aspectRatio ?? 4 / 3
                tile(blob)
                    .aspectRatio(shape, contentMode: .fit)
                    .frame(maxWidth: min(Self.width, Self.tallest * shape))
            } else {
                collage(images)
                    .frame(width: Self.width, height: images.count <= 4 ? Self.width * 0.75 : Self.width)
            }
        }
        .chatCard()
        .fullScreenCover(item: $viewing) { start in
            MediaViewer(
                items: chatMedia.contains { $0.id == start.id }
                    ? chatMedia : images.map { MediaItem(blob: $0, message: message?.id ?? "", topic: message?.topic) },
                start: start.id, time: start.time, autoplay: start.autoplay, playback: start.playback)
        }
    }

    @ViewBuilder
    private func collage(_ images: [Blob]) -> some View {
        let spacing: CGFloat = 3
        if images.count == 3 {
            HStack(spacing: spacing) {
                tile(images[0])
                VStack(spacing: spacing) { tile(images[1]); tile(images[2]) }
            }
        } else {
            VStack(spacing: spacing) {
                ForEach(Array(Self.rows(images.count).enumerated()), id: \.offset) { _, row in
                    HStack(spacing: spacing) {
                        ForEach(row, id: \.self) { index in
                            let hidden = images.count - Self.shown
                            if index == Self.shown - 1 && hidden > 0 {
                                tile(images[index])
                                    .overlay {
                                        ZStack {
                                            Color.black.opacity(0.45)
                                            Text("+\(hidden + 1)").font(.title2.bold()).foregroundStyle(.white)
                                        }
                                        .allowsHitTesting(false)
                                    }
                            } else {
                                tile(images[index])
                            }
                        }
                    }
                }
            }
        }
    }

    /// Image indexes per row: two per row up to four, then rows of up to three.
    static func rows(_ count: Int) -> [[Int]] {
        let count = min(count, shown)
        if count <= 4 { return stride(from: 0, to: count, by: 2).map { Array($0..<min($0 + 2, count)) } }
        let rows = (count + 2) / 3
        var result: [[Int]] = []
        var next = 0
        for row in 0..<rows {
            // Fuller rows last, so the first row's photos are the largest.
            let size = (count - next) / (rows - row)
            result.append(Array(next..<next + size))
            next += size
        }
        return result
    }

    @ViewBuilder
    func tile(_ blob: Blob) -> some View {
        if blob.isVideo && blob.id.hasPrefix("local-") {
            // The owner's own, on its way up: played once Vendetta has it.
            LocalVideoTile(blob: blob)
        } else if blob.isVideo {
            VideoTile(blob: blob, inline: blobs.filter(\.isMedia).count == 1) { viewing = GalleryStart(id: blob.id, time: $0, autoplay: $1, playback: $2) }
        } else {
            photoTile(blob)
        }
    }

    func photoTile(_ blob: Blob) -> some View {
        BlobLoader(blob: blob, thumbnail: Thumbnails.tile) { url, finished in
            // The image fills an overlay, so its own size never widens the tile.
            Quiet.paper2
                .frame(maxWidth: .infinity, maxHeight: .infinity)
                .overlay {
                    // Drawn as a picture, as on the board, only a thumbnail already made: nothing decodes there.
                    if let url, let image = staticMessages ? Thumbnails.cached(url, pixels: Thumbnails.tile) : Thumbnails.image(url, pixels: Thumbnails.tile) {
                        Image(uiImage: image).resizable().scaledToFill()
                            .transition(.opacity)
                    } else if staticMessages {
                        Image(systemName: "photo").font(.title2).foregroundStyle(Quiet.ink2)
                    } else if finished {
                        Label("Unavailable", systemImage: "photo.badge.exclamationmark")
                            .font(.caption).foregroundStyle(Quiet.ink2)
                    } else {
                        ProgressView()
                    }
                }
                .clipped()
            .contentShape(Rectangle())
            .onTapGesture { if url != nil { viewing = GalleryStart(id: blob.id) } }
        }
        .accessibilityLabel("Photo")
        .accessibilityAddTraits(.isImage)
        .accessibilityIdentifier("photo-\(blob.id)")
    }
}

struct GalleryStart: Identifiable {
    let id: String
    var time: Double = 0
    /// Goes on playing: opened from a video playing in place. Opening at a
    /// mark or from a still never plays by itself.
    var autoplay = false
    /// The inline tile's player, handed to the viewer as it is.
    var playback: VideoPlayback? = nil
}

struct GalleryPage: View {
    let blob: Blob
    var marks: [Mark] = []
    var close: () -> Void

    var body: some View {
        BlobLoader(blob: blob) { url, finished in
            if let url {
                FullImage(url: url, marks: marks, close: close)
            } else if finished {
                Label("Unavailable", systemImage: "photo.badge.exclamationmark").foregroundStyle(Quiet.ink2)
            } else {
                ProgressView()
            }
        }
    }
}

/// A photo at full size, decoded off the main thread before it is shown.
struct FullImage: View {
    let url: URL
    var marks: [Mark] = []
    var close: () -> Void
    @State private var image: UIImage?
    @State private var failed = false

    var body: some View {
        Group {
            if let image {
                ZoomableImage(image: image, marks: marks, close: close)
            } else if failed {
                Label("Unavailable", systemImage: "photo.badge.exclamationmark").foregroundStyle(Quiet.ink2)
            } else {
                ProgressView()
            }
        }
        .task(id: url) {
            let path = url.path
            let loaded = await Task.detached(priority: .userInitiated) {
                UIImage(contentsOfFile: path)?.preparingForDisplay()
            }.value
            image = loaded
            failed = loaded == nil
        }
    }
}

/// Photos decoded at the size they are shown, off the main thread, and kept
/// in memory: a tile never decodes a camera-sized image.
enum Thumbnails {
    private static let cache: NSCache<NSString, UIImage> = {
        let cache = NSCache<NSString, UIImage>()
        cache.totalCostLimit = 96 * 1024 * 1024
        return cache
    }()

    private static func key(_ url: URL, _ pixels: Int) -> NSString { "\(pixels) \(url.path)" as NSString }

    /// Long sides, in pixels, of a photo in a chat and in the chat's photo grid.
    static let tile = 900
    static let grid = 400

    static func cached(_ url: URL, pixels: Int) -> UIImage? { cache.object(forKey: key(url, pixels)) }

    /// The thumbnail, else the file itself, as when the cache let it go.
    static func image(_ url: URL, pixels: Int) -> UIImage? {
        cached(url, pixels: pixels) ?? UIImage(contentsOfFile: url.path)
    }

    static func load(_ url: URL, pixels: Int) async -> UIImage? {
        if let hit = cached(url, pixels: pixels) { return hit }
        let path = url.path
        let image = await Task.detached(priority: .userInitiated) { () -> UIImage? in
            guard let full = UIImage(contentsOfFile: path) else { return nil }
            return PhotoPreparation.resize(full, maxDimension: CGFloat(pixels)).preparingForDisplay()
        }.value
        if let image {
            cache.setObject(image, forKey: key(url, pixels), cost: Int(image.size.width * image.size.height * image.scale * image.scale) * 4)
        }
        return image
    }
}

/// Every photo and video in a chat as a grid; a tap opens the viewer there.
struct ChatPhotos: View {
    @Environment(\.dismiss) private var dismiss
    @Environment(AppModel.self) private var model
    let items: [MediaItem]
    @State private var viewing: GalleryStart?

    var body: some View {
        NavigationStack {
            ScrollView {
                if items.isEmpty {
                    EmptyState("No media", "Photos and videos sent in this chat appear here.").aloneInScroll()
                }
                LazyVGrid(columns: [GridItem(.adaptive(minimum: 100), spacing: 2)], spacing: 2) {
                    ForEach(items.reversed()) { item in
                        if item.blob.isVideo {
                            VideoGridCell(blob: item.blob)
                                .onTapGesture { viewing = GalleryStart(id: item.id) }
                        } else {
                            BlobLoader(blob: item.blob, thumbnail: Thumbnails.grid) { url, _ in
                                Quiet.paper2
                                    .aspectRatio(1, contentMode: .fit)
                                    .overlay {
                                        if let url, let image = Thumbnails.image(url, pixels: Thumbnails.grid) {
                                            Image(uiImage: image).resizable().scaledToFill()
                                        }
                                    }
                                    .clipped()
                                    .contentShape(Rectangle())
                                    .onTapGesture { if url != nil { viewing = GalleryStart(id: item.id) } }
                            }
                            .accessibilityLabel("Photo")
                            .accessibilityAddTraits(.isImage)
                        }
                    }
                }
            }
            .navigationTitle("Media")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .confirmationAction) { Button("Done") { dismiss() } }
            }
            .fullScreenCover(item: $viewing) { MediaViewer(items: items, start: $0.id).environment(model) }
        }
    }
}

/// A video's square in the media grid: its first frame and length.
struct VideoGridCell: View {
    @Environment(AppModel.self) private var model
    let blob: Blob
    @State private var poster: UIImage?

    private var gone: Bool {
        if blob.isGone { return true }
        return model.mediaGone(blob.id)
    }

    var body: some View {
        Quiet.paper2
            .aspectRatio(1, contentMode: .fit)
            .overlay {
                if let poster = poster ?? Posters.cached(blob.id) {
                    Image(uiImage: poster).resizable().scaledToFill()
                } else {
                    Image(systemName: gone ? "video.slash" : "video").foregroundStyle(Quiet.ink2)
                }
            }
            .clipped()
            .overlay(alignment: .bottomTrailing) {
                if !gone {
                HStack(spacing: 3) {
                    Image(systemName: "play.fill").font(.system(size: 8))
                    Text(MarkFormat.duration(blob.durationMs ?? 0)).font(.caption.weight(.semibold).monospacedDigit())
                }
                .foregroundStyle(.white)
                .padding(.horizontal, 5)
                .padding(.vertical, 2)
                .background(.black.opacity(0.55), in: Capsule())
                .padding(4)
                }
            }
            .contentShape(Rectangle())
            .task(id: "\(blob.id) \(model.isOnline)") {
                guard poster == nil, !blob.isGone, model.isOnline else { return }
                poster = await Posters.poster(blob, model: model)
            }
            .accessibilityLabel("Video, \(MarkFormat.duration(blob.durationMs ?? 0))")
            .accessibilityAddTraits(.isImage)
    }
}

/// The system's zooming: pinch where the fingers are, pan to every edge, and
/// double-tap to zoom at the tapped point. A swipe down at full size closes.
struct ZoomableImage: UIViewRepresentable {
    let image: UIImage
    var marks: [Mark] = []
    var close: () -> Void

    /// Marks over the image, zoomed with it.
    final class MarksOverlay: DrawingView {
        var marks: [Mark] = [] {
            didSet { if marks != oldValue { setNeedsDisplay() } }
        }

        override func draw(_ rect: CGRect) {
            guard let context = UIGraphicsGetCurrentContext() else { return }
            MarkDrawing.draw(marks, in: bounds, context: context)
        }
    }

    /// Fits the image whenever it gets its size. SwiftUI's first update comes
    /// before layout, at zero size, so fitting there alone left full-size photos.
    final class FittingScrollView: UIScrollView {
        var onLayout: ((UIScrollView) -> Void)?

        override func layoutSubviews() {
            super.layoutSubviews()
            onLayout?(self)
        }
    }

    func makeUIView(context: Context) -> UIScrollView {
        let scroll = FittingScrollView()
        scroll.onLayout = { [weak coordinator = context.coordinator] in coordinator?.layout($0) }
        scroll.delegate = context.coordinator
        scroll.maximumZoomScale = 6
        scroll.minimumZoomScale = 1
        scroll.bouncesZoom = true
        scroll.showsHorizontalScrollIndicator = false
        scroll.showsVerticalScrollIndicator = false
        scroll.contentInsetAdjustmentBehavior = .never
        scroll.backgroundColor = .clear
        let view = UIImageView(image: image)
        view.contentMode = .scaleAspectFit
        view.isUserInteractionEnabled = true
        scroll.addSubview(view)
        let overlay = MarksOverlay(frame: view.bounds)
        overlay.autoresizingMask = [.flexibleWidth, .flexibleHeight]
        overlay.marks = marks
        view.addSubview(overlay)
        context.coordinator.overlay = overlay
        context.coordinator.imageView = view
        let doubleTap = UITapGestureRecognizer(target: context.coordinator, action: #selector(Coordinator.doubleTap(_:)))
        doubleTap.numberOfTapsRequired = 2
        scroll.addGestureRecognizer(doubleTap)
        let swipe = UISwipeGestureRecognizer(target: context.coordinator, action: #selector(Coordinator.swipeDown(_:)))
        swipe.direction = .down
        scroll.addGestureRecognizer(swipe)
        return scroll
    }

    func updateUIView(_ scroll: UIScrollView, context: Context) {
        context.coordinator.close = close
        context.coordinator.overlay?.marks = marks
        context.coordinator.layout(scroll)
    }

    func makeCoordinator() -> Coordinator { Coordinator(close: close) }

    @MainActor
    final class Coordinator: NSObject, UIScrollViewDelegate {
        var close: () -> Void
        weak var imageView: UIImageView?
        weak var overlay: MarksOverlay?
        private var laidOutFor: CGSize = .zero

        init(close: @escaping () -> Void) { self.close = close }

        /// Fits the image to the view at zoom 1; later zooms scale from there.
        func layout(_ scroll: UIScrollView) {
            guard let imageView, let image = imageView.image, scroll.bounds.size != .zero,
                scroll.bounds.size != laidOutFor
            else { return }
            laidOutFor = scroll.bounds.size
            scroll.zoomScale = 1
            let bounds = scroll.bounds.size
            let ratio = min(bounds.width / image.size.width, bounds.height / image.size.height)
            imageView.frame = CGRect(origin: .zero, size: CGSize(width: image.size.width * ratio, height: image.size.height * ratio))
            scroll.contentSize = imageView.frame.size
            center(scroll)
        }

        func viewForZooming(in scrollView: UIScrollView) -> UIView? { imageView }

        func scrollViewDidZoom(_ scrollView: UIScrollView) { center(scrollView) }

        /// Keeps a smaller-than-screen image centered instead of pinned to a corner.
        private func center(_ scroll: UIScrollView) {
            let horizontal = max(0, (scroll.bounds.width - scroll.contentSize.width) / 2)
            let vertical = max(0, (scroll.bounds.height - scroll.contentSize.height) / 2)
            scroll.contentInset = UIEdgeInsets(top: vertical, left: horizontal, bottom: vertical, right: horizontal)
        }

        @objc func doubleTap(_ gesture: UITapGestureRecognizer) {
            guard let scroll = gesture.view as? UIScrollView, let imageView else { return }
            if scroll.zoomScale > 1.01 {
                scroll.setZoomScale(1, animated: true)
            } else {
                let point = gesture.location(in: imageView)
                let scale: CGFloat = 3
                let size = CGSize(width: scroll.bounds.width / scale, height: scroll.bounds.height / scale)
                scroll.zoom(to: CGRect(x: point.x - size.width / 2, y: point.y - size.height / 2, width: size.width, height: size.height), animated: true)
            }
        }

        @objc func swipeDown(_ gesture: UISwipeGestureRecognizer) {
            guard let scroll = gesture.view as? UIScrollView, scroll.zoomScale <= 1.01 else { return }
            close()
        }
    }
}

struct AudioBubble: View {
    @Environment(AudioPlayback.self) private var playback
    @Environment(\.staticMessages) private var staticMessages
    let blob: Blob
    var owner: Bool
    @ScaledMetric(relativeTo: .body) private var button: CGFloat = 40
    @ScaledMetric(relativeTo: .body) private var wave: CGFloat = 24

    var body: some View {
        BlobLoader(blob: blob) { url, finished in
            let playing = playback.playing == blob.id
            HStack(spacing: 10) {
                Button {
                    if let url {
                        Haptics.select()
                        playback.toggle(id: blob.id, url: url)
                    }
                } label: {
                    ZStack {
                        Circle().fill(Quiet.ink)
                        // Drawn as a picture, as on the board, never loading: it only shows.
                        if url == nil && !finished && !staticMessages {
                            ProgressView().controlSize(.small).tint(Quiet.paper)
                        } else {
                            Image(systemName: playing ? "pause.fill" : "play.fill")
                                .font(.system(size: button * 0.4, weight: .bold))
                                .foregroundStyle(Quiet.paper)
                                .offset(x: playing ? 0 : 1.5)
                                .contentTransition(.symbolEffect(.replace))
                        }
                    }
                    .frame(width: max(44, button), height: max(44, button))
                }
                .buttonStyle(.plain)
                .disabled(url == nil)
                .accessibilityLabel(playing ? "Pause" : "Play")
                VStack(alignment: .leading, spacing: 4) {
                    VoiceWaveform(seed: blob.id, progress: playing ? playback.progress : 0, owner: owner)
                        .frame(width: wave * 6.25, height: wave)
                    Group {
                        if url == nil && finished {
                            Text("Unavailable")
                        } else if let seconds = blob.duration ?? url.flatMap(AudioPlayback.duration).map({ Int($0.rounded()) }) {
                            Text(Duration.seconds(seconds), format: .time(pattern: .minuteSecond))
                        } else {
                            Text(owner ? "Voice message" : "Spoken reply")
                        }
                    }
                    .font(.footnote.monospacedDigit())
                    .foregroundStyle(Quiet.ink2)
                }
            }
            .padding(.vertical, 2)
        }
        .accessibilityIdentifier("audio-\(blob.id)")
    }
}

/// Bars that fill as the note plays. Notes carry no levels, so the shape is a
/// stable pattern per message rather than the recording's loudness.
struct VoiceWaveform: View {
    var seed: String
    var progress: Double
    var owner: Bool
    static let count = 30

    private var heights: [CGFloat] {
        var value: UInt64 = 0xcbf2_9ce4_8422_2325
        for byte in seed.utf8 { value = (value ^ UInt64(byte)) &* 0x100_0000_01b3 }
        return (0..<Self.count).map { index in
            value = value &* 6_364_136_223_846_793_005 &+ 1_442_695_040_888_963_407
            let noise = CGFloat((value >> 33) % 1000) / 1000
            let envelope = 0.45 + 0.55 * sin(CGFloat(index) / CGFloat(Self.count) * .pi)
            return max(0.15, noise * envelope)
        }
    }

    var body: some View {
        let heights = heights
        let base = Quiet.ink
        Canvas { context, size in
            let step = size.width / CGFloat(heights.count)
            let width = max(2, step * 0.55)
            for (index, height) in heights.enumerated() {
                let barHeight = max(3, height * size.height)
                let rect = CGRect(
                    x: CGFloat(index) * step + (step - width) / 2, y: (size.height - barHeight) / 2,
                    width: width, height: barHeight)
                let played = Double(index) / Double(heights.count) < progress
                context.fill(
                    Path(roundedRect: rect, cornerRadius: width / 2),
                    with: .color(base.opacity(played ? 1 : 0.4)))
            }
        }
        .animation(.linear(duration: 0.1), value: progress)
        .accessibilityHidden(true)
    }
}

struct DocumentBubble: View {
    @Environment(\.staticMessages) private var staticMessages
    let blob: Blob
    /// Its size, as its message's look words it (`MessageLook.sizes`).
    let size: String?
    @State private var preview: URL?

    var body: some View {
        if blob.id.hasPrefix("m-") {
            // Uploaded in pieces: Vendetta streams it through `media`, never `fetch`.
            UploadedDocumentRow(blob: blob, size: size, preview: $preview)
                .quickLookPreview($preview)
        } else {
            BlobLoader(blob: blob) { url, finished in
                Button {
                    preview = url
                } label: {
                    DocumentLabel(blob: blob, size: size, loading: url == nil && !finished && !staticMessages)
                }
                .buttonStyle(.plain)
                .disabled(url == nil)
            }
            .quickLookPreview($preview)
        }
    }
}

/// A document's icon, name, and size.
struct DocumentLabel: View {
    let blob: Blob
    let size: String?
    var loading = false

    var body: some View {
        HStack(spacing: 10) {
            Image(systemName: "doc").font(.system(size: 18)).foregroundStyle(Quiet.ink2)
            VStack(alignment: .leading, spacing: 2) {
                Text(blob.fileName ?? "Document").secondFont(.medium).foregroundStyle(Quiet.ink)
                    .lineLimit(1).truncationMode(.middle)
                if let size { Text(size).font(.footnote).foregroundStyle(Quiet.ink2) }
            }
            if loading { ProgressView().controlSize(.small) }
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 8)
        .frame(minHeight: 44)
        .chatCard(Quiet.paper)
        .contentShape(Rectangle())
    }
}

/// An uploaded document: opened from this device's copy, else downloaded
/// once when tapped, never just because it shows.
struct UploadedDocumentRow: View {
    @Environment(AppModel.self) private var model
    @Environment(\.staticMessages) private var staticMessages
    let blob: Blob
    let size: String?
    @Binding var preview: URL?
    @State private var loading = false

    var body: some View {
        Button {
            guard !loading else { return }
            loading = true
            Task {
                switch await model.uploadedDocument(blob) {
                case .success(let url): preview = url
                case .failure(let error): model.toast = .init(text: error.localizedDescription, isError: true)
                }
                loading = false
            }
        } label: {
            DocumentLabel(blob: blob, size: size, loading: loading)
        }
        .buttonStyle(.plain)
        .disabled(staticMessages)
        .accessibilityIdentifier("document-\(blob.id)")
    }
}

/// A video the owner is sending, from this device's copy: its first frame
/// and length while it uploads or waits to be sent again.
struct LocalVideoTile: View {
    @Environment(AppModel.self) private var model
    let blob: Blob
    @State private var poster: UIImage?

    var body: some View {
        Quiet.paper2
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .overlay {
                if let poster { Image(uiImage: poster).resizable().scaledToFill() }
            }
            .overlay(alignment: .bottomTrailing) {
                if let ms = blob.durationMs { DurationPill(ms: ms).padding(8) }
            }
            .clipped()
            .task(id: blob.id) {
                guard poster == nil, let url = model.blobs.url(blob.id) else { return }
                poster = await Posters.frame(AVURLAsset(url: url), at: 0, maxPixels: 900, exact: false)
            }
            .accessibilityElement()
            .accessibilityLabel("Video, \(MarkFormat.duration(blob.durationMs ?? 0))")
            .accessibilityIdentifier("video-\(blob.id)")
    }
}

/// An agent's audio file: its name, the link's text, its length, play and
/// pause, and a scrubber. It streams through a `media` grant on the first
/// play, which also keeps the whole file on the device for every play after.
/// Compact, since a reply may hold twenty.
struct AudioFileRow: View {
    @Environment(AppModel.self) private var model
    @Environment(\.staticMessages) private var staticMessages
    let blob: Blob
    /// The link's text, when it says more than the name.
    let label: String
    var message: Message? = nil
    @Environment(\.chatMedia) private var chatMedia
    @State private var playback: VideoPlayback?
    @State private var marking = false

    /// The reply it came in, which Marks holds; nil where it can't be marked.
    private var markable: [MediaItem]? {
        guard !staticMessages, !blob.isGone, let item = chatMedia.first(where: { $0.id == blob.id }),
            item.takesMarks
        else { return nil }
        return chatMedia.filter { $0.group == item.group }
    }
    @State private var dragging: Double?

    private var duration: Double { max(playback?.duration ?? 0, Double(blob.durationMs ?? 0) / 1000) }
    private var position: Double { dragging ?? playback?.time ?? 0 }
    private var playing: Bool { playback?.playing == true }

    private var problem: String? {
        if blob.isGone { return "No longer kept" }
        switch playback?.phase {
        case .gone(let message)?: return message
        case .failed(let message)?: return message
        default: return nil
        }
    }

    var body: some View {
        HStack(spacing: 8) {
            Button(action: toggle) {
                Image(systemName: blob.isGone ? "waveform.slash" : playing ? "pause.fill" : "play.fill")
                    .font(.system(size: 15, weight: .bold))
                    .foregroundStyle(blob.isGone ? Quiet.ink2 : Quiet.paper)
                    .frame(width: 34, height: 34)
                    .background(blob.isGone ? Quiet.paper3 : Quiet.ink, in: Circle())
                    .frame(width: 44, height: 44)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .disabled(blob.isGone || staticMessages)
            .accessibilityLabel(playing ? "Pause" : "Play")
            .accessibilityIdentifier("audio-play-\(blob.id)")
            VStack(alignment: .leading, spacing: 1) {
                HStack(alignment: .firstTextBaseline, spacing: 6) {
                    Text(blob.fileName ?? "Audio").secondFont(.medium).foregroundStyle(Quiet.ink).lineLimit(1).truncationMode(.middle)
                    Spacer(minLength: 4)
                    Text(problem ?? time)
                        .font(.footnote.monospacedDigit()).foregroundStyle(Quiet.ink2).lineLimit(1)
                }
                if !label.isEmpty { Text(label).font(.footnote).foregroundStyle(Quiet.ink2).lineLimit(1) }
                if !blob.isGone {
                    ThinScrubber(fraction: duration > 0 ? position / duration : 0, enabled: playback?.asset != nil) { fraction, done in
                        dragging = fraction * duration
                        playback?.scrubbing = !done
                        if done {
                            playback?.seek(to: fraction * duration, exact: false)
                            dragging = nil
                        }
                    }
                    .accessibilityIdentifier("audio-scrubber-\(blob.id)")
                }
            }
            if markable != nil {
                Button {
                    playback?.pause()
                    marking = true
                } label: {
                    Image(systemName: "highlighter").font(.system(size: 15)).foregroundStyle(Quiet.ink2).frame(width: 44, height: 44).contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Mark")
                .accessibilityIdentifier("audio-mark-\(blob.id)")
            }
        }
        .padding(.vertical, 6)
        .padding(.leading, 6)
        .padding(.trailing, markable == nil ? 12 : 0)
        .frame(maxWidth: 520, alignment: .leading)
        .chatCard(Quiet.paper)
        .accessibilityIdentifier("audio-\(blob.id)")
        .fullScreenCover(isPresented: $marking) {
            if let markable { MarkEditor(items: markable, start: blob.id).environment(model) }
        }
        .onDisappear {
            playback?.stop()
            playback = nil
        }
    }

    /// Tenths of a second: samples are often shorter than one.
    private var time: String {
        playing || position > 0
            ? "\(MarkFormat.time(Int(position * 1000))) / \(MarkFormat.time(Int(duration * 1000)))"
            : MarkFormat.time(Int(duration * 1000))
    }

    private func toggle() {
        if let playback {
            if case .failed = playback.phase {
                Task { await playback.retry(model: model) }
            } else {
                playback.toggle()
            }
            return
        }
        // Asks for its URL only now, on the first play: a reply of samples asks for nothing until one plays.
        let playback = VideoPlayback(blob: blob)
        self.playback = playback
        Task { await playback.start(model: model, play: true) }
    }
}

/// A slim position bar for compact rows: drag or tap anywhere along it.
struct ThinScrubber: View {
    var fraction: Double
    var enabled: Bool
    /// The fraction dragged to, and whether the drag ended.
    var moved: (Double, Bool) -> Void

    var body: some View {
        GeometryReader { geometry in
            let width = max(geometry.size.width, 1)
            let x = min(max(fraction, 0), 1) * width
            ZStack(alignment: .leading) {
                Capsule().fill(Quiet.rule2).frame(height: 3)
                Capsule().fill(Quiet.ink).frame(width: x, height: 3)
                Circle().fill(Quiet.ink).frame(width: 10, height: 10).offset(x: x - 5)
            }
            .frame(maxHeight: .infinity)
            .contentShape(Rectangle())
            .gesture(
                DragGesture(minimumDistance: 0)
                    .onChanged { moved(min(max($0.location.x / width, 0), 1), false) }
                    .onEnded { moved(min(max($0.location.x / width, 0), 1), true) }
            )
        }
        .frame(height: 22)
        .opacity(enabled ? 1 : 0.5)
        .allowsHitTesting(enabled)
        .accessibilityElement()
        .accessibilityLabel("Position")
        .accessibilityValue("\(Int((fraction * 100).rounded())) percent")
        .accessibilityAdjustableAction { direction in
            moved(min(max(fraction + (direction == .increment ? 0.1 : -0.1), 0), 1), true)
        }
    }
}
