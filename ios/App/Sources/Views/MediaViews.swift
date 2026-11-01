import MuxscopeKit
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
            .task(id: "\(blob.id) \(model.isOnline)") {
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
            }
    }
}

/// Every image in the open chat, oldest first, for the gallery.
private struct ChatImagesKey: EnvironmentKey {
    static let defaultValue: [Blob] = []
}

extension EnvironmentValues {
    var chatImages: [Blob] {
        get { self[ChatImagesKey.self] }
        set { self[ChatImagesKey.self] = newValue }
    }
}

/// Images in one block: a single image keeps its shape; more share the same
/// box, so a long run of photos never takes more room than a few.
struct ImageGrid: View {
    @Environment(\.chatImages) private var chatImages
    @Environment(\.staticMessages) private var staticMessages
    let blobs: [Blob]
    @State private var viewing: GalleryStart?
    static let width: CGFloat = 280
    static let shown = 9

    var body: some View {
        let images = blobs.filter { $0.mime.hasPrefix("image/") }
        Group {
            if images.count == 1, let blob = images.first {
                tile(blob)
                    .aspectRatio(blob.aspectRatio ?? 4 / 3, contentMode: .fit)
                    .frame(maxWidth: Self.width, maxHeight: 360)
            } else {
                collage(images)
                    .frame(width: Self.width, height: images.count <= 4 ? Self.width * 0.75 : Self.width)
            }
        }
        .clipShape(RoundedRectangle(cornerRadius: 16, style: .continuous))
        .fullScreenCover(item: $viewing) { start in
            GalleryViewer(images: chatImages.contains { $0.id == start.id } ? chatImages : images, start: start.id)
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

    func tile(_ blob: Blob) -> some View {
        BlobLoader(blob: blob, thumbnail: Thumbnails.tile) { url, finished in
            // The image fills an overlay, so its own size never widens the tile.
            Color(uiColor: .secondarySystemBackground)
                .frame(maxWidth: .infinity, maxHeight: .infinity)
                .overlay {
                    // Drawn as a picture, as on the board, only a thumbnail already made: nothing decodes there.
                    if let url, let image = staticMessages ? Thumbnails.cached(url, pixels: Thumbnails.tile) : Thumbnails.image(url, pixels: Thumbnails.tile) {
                        Image(uiImage: image).resizable().scaledToFill()
                            .transition(.opacity)
                    } else if staticMessages {
                        Image(systemName: "photo").font(.title2).foregroundStyle(.secondary)
                    } else if finished {
                        Label("Unavailable", systemImage: "photo.badge.exclamationmark")
                            .font(.caption).foregroundStyle(.secondary)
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
}

/// Swipe through a chat's images; each zooms and pans on its own.
struct GalleryViewer: View {
    @Environment(\.dismiss) private var dismiss
    let images: [Blob]
    @State private var current: String

    init(images: [Blob], start: String) {
        self.images = images
        _current = State(initialValue: start)
    }

    var body: some View {
        NavigationStack {
            ZStack {
                Color.black.ignoresSafeArea()
                TabView(selection: $current) {
                    ForEach(images) { blob in
                        GalleryPage(blob: blob) { dismiss() }
                            .tag(blob.id)
                    }
                }
                .tabViewStyle(.page(indexDisplayMode: .never))
                .ignoresSafeArea()
            }
            .toolbar {
                ToolbarItem(placement: .topBarLeading) {
                    Button("Done") { dismiss() }
                }
                if images.count > 1, let index = images.firstIndex(where: { $0.id == current }) {
                    ToolbarItem(placement: .principal) {
                        Text("\(index + 1) of \(images.count)").font(.headline).foregroundStyle(.white)
                    }
                }
                ToolbarItem(placement: .topBarTrailing) {
                    GalleryShare(blob: images.first { $0.id == current })
                }
            }
            .toolbarBackground(.hidden, for: .navigationBar)
        }
        .preferredColorScheme(.dark)
    }
}

struct GalleryPage: View {
    let blob: Blob
    var close: () -> Void

    var body: some View {
        BlobLoader(blob: blob) { url, finished in
            if let url {
                FullImage(url: url, close: close)
            } else if finished {
                Label("Unavailable", systemImage: "photo.badge.exclamationmark").foregroundStyle(.secondary)
            } else {
                ProgressView()
            }
        }
    }
}

/// A photo at full size, decoded off the main thread before it is shown.
struct FullImage: View {
    let url: URL
    var close: () -> Void
    @State private var image: UIImage?
    @State private var failed = false

    var body: some View {
        Group {
            if let image {
                ZoomableImage(image: image, close: close)
            } else if failed {
                Label("Unavailable", systemImage: "photo.badge.exclamationmark").foregroundStyle(.secondary)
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

struct GalleryShare: View {
    @Environment(AppModel.self) private var model
    let blob: Blob?

    var body: some View {
        // The file itself: decoding it to share would hold up every redraw.
        if let blob, let url = model.blobs.url(blob.id) {
            ShareLink(item: url)
        }
    }
}

/// Every image in a chat as a grid; a tap opens the gallery there.
struct ChatPhotos: View {
    @Environment(\.dismiss) private var dismiss
    let images: [Blob]
    @State private var viewing: GalleryStart?

    var body: some View {
        NavigationStack {
            ScrollView {
                if images.isEmpty {
                    ContentUnavailableView("No Photos", systemImage: "photo.on.rectangle", description: Text("Images sent in this chat appear here."))
                        .padding(.top, 80)
                }
                LazyVGrid(columns: [GridItem(.adaptive(minimum: 100), spacing: 2)], spacing: 2) {
                    ForEach(images.reversed()) { blob in
                        BlobLoader(blob: blob, thumbnail: Thumbnails.grid) { url, _ in
                            Color(uiColor: .secondarySystemBackground)
                                .aspectRatio(1, contentMode: .fit)
                                .overlay {
                                    if let url, let image = Thumbnails.image(url, pixels: Thumbnails.grid) {
                                        Image(uiImage: image).resizable().scaledToFill()
                                    }
                                }
                                .clipped()
                                .contentShape(Rectangle())
                                .onTapGesture { if url != nil { viewing = GalleryStart(id: blob.id) } }
                        }
                        .accessibilityLabel("Photo")
                        .accessibilityAddTraits(.isImage)
                    }
                }
            }
            .navigationTitle("Photos")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .confirmationAction) { Button("Done") { dismiss() } }
            }
            .fullScreenCover(item: $viewing) { GalleryViewer(images: images, start: $0.id) }
        }
    }
}

/// The system's zooming: pinch where the fingers are, pan to every edge, and
/// double-tap to zoom at the tapped point. A swipe down at full size closes.
struct ZoomableImage: UIViewRepresentable {
    let image: UIImage
    var close: () -> Void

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
        context.coordinator.layout(scroll)
    }

    func makeCoordinator() -> Coordinator { Coordinator(close: close) }

    @MainActor
    final class Coordinator: NSObject, UIScrollViewDelegate {
        var close: () -> Void
        weak var imageView: UIImageView?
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
                        Circle().fill(owner ? Color.white : Color.app)
                        // Drawn as a picture, as on the board, never loading: it only shows.
                        if url == nil && !finished && !staticMessages {
                            ProgressView().controlSize(.small).tint(owner ? .app : .white)
                        } else {
                            Image(systemName: playing ? "pause.fill" : "play.fill")
                                .font(.system(size: button * 0.4, weight: .bold))
                                .foregroundStyle(owner ? Color.app : Color.white)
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
                    .font(.caption.monospacedDigit())
                    .opacity(0.8)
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
        let base = owner ? Color.white : Color.app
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
    @State private var preview: URL?

    var body: some View {
        BlobLoader(blob: blob) { url, finished in
            Button {
                preview = url
            } label: {
                HStack(spacing: 10) {
                    Image(systemName: "doc.fill").font(.title2)
                    VStack(alignment: .leading) {
                        Text(blob.fileName ?? "Document").font(.subheadline.weight(.medium)).lineLimit(1)
                        Text(ByteCountFormatter.string(fromByteCount: Int64(blob.size), countStyle: .file))
                            .font(.caption).opacity(0.7)
                    }
                    if url == nil && !finished && !staticMessages { ProgressView().controlSize(.small) }
                }
            }
            .buttonStyle(.plain)
            .disabled(url == nil)
        }
        .quickLookPreview($preview)
    }
}
