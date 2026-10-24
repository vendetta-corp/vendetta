import MuxscopeKit
import QuickLook
import SwiftUI

/// Loads a blob from the cache or the server.
struct BlobLoader<Content: View>: View {
    @Environment(AppModel.self) private var model
    let blob: Blob
    @ViewBuilder var content: (URL?, Bool) -> Content
    @State private var url: URL?
    @State private var finished = false

    var body: some View {
        content(url, finished)
            .task(id: blob.id) {
                url = model.blobs.url(blob.id)
                if url == nil { url = await model.blobURL(blob.id) }
                finished = true
            }
            .onChange(of: model.isOnline) { _, online in
                if online && url == nil {
                    Task { url = await model.blobURL(blob.id) }
                }
            }
    }
}

struct ImageGrid: View {
    let blobs: [Blob]
    @State private var viewing: Blob?

    var body: some View {
        let images = blobs.filter { $0.mime.hasPrefix("image/") }
        Group {
            if images.count == 1, let blob = images.first {
                tile(blob)
                    .aspectRatio(blob.aspectRatio ?? 4 / 3, contentMode: .fit)
                    .frame(maxWidth: 280, maxHeight: 360)
            } else {
                LazyVGrid(columns: [GridItem(.flexible(), spacing: 3), GridItem(.flexible(), spacing: 3)], spacing: 3) {
                    ForEach(images) { blob in
                        tile(blob).aspectRatio(1, contentMode: .fill)
                    }
                }
                .frame(maxWidth: 280)
            }
        }
        .clipShape(RoundedRectangle(cornerRadius: 16, style: .continuous))
        .fullScreenCover(item: $viewing) { blob in ImageViewer(blob: blob) }
    }

    func tile(_ blob: Blob) -> some View {
        BlobLoader(blob: blob) { url, finished in
            ZStack {
                Color(uiColor: .secondarySystemBackground)
                if let url, let image = UIImage(contentsOfFile: url.path) {
                    Image(uiImage: image).resizable().scaledToFill()
                        .transition(.opacity)
                } else if finished {
                    Label("Unavailable", systemImage: "photo.badge.exclamationmark")
                        .font(.caption).foregroundStyle(.secondary)
                } else {
                    ProgressView()
                }
            }
            .clipped()
            .contentShape(Rectangle())
            .onTapGesture { if url != nil { viewing = blob } }
        }
        .accessibilityLabel("Photo")
        .accessibilityAddTraits(.isImage)
    }
}

struct ImageViewer: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    let blob: Blob
    @State private var scale: CGFloat = 1
    @State private var offset: CGSize = .zero

    var body: some View {
        NavigationStack {
            ZStack {
                Color.black.ignoresSafeArea()
                if let url = model.blobs.url(blob.id), let image = UIImage(contentsOfFile: url.path) {
                    Image(uiImage: image)
                        .resizable()
                        .scaledToFit()
                        .scaleEffect(scale)
                        .offset(offset)
                        .gesture(MagnifyGesture().onChanged { scale = max(1, $0.magnification) }.onEnded { _ in
                            withAnimation(.snappy) { if scale < 1.1 { scale = 1; offset = .zero } }
                        })
                        .simultaneousGesture(DragGesture().onChanged { value in
                            if scale > 1 { offset = value.translation }
                        }.onEnded { value in
                            if scale <= 1 && value.translation.height > 120 { dismiss() }
                        })
                        .onTapGesture(count: 2) { withAnimation(.snappy) { scale = scale > 1 ? 1 : 2.5; offset = .zero } }
                        .toolbar {
                            ToolbarItem(placement: .topBarTrailing) {
                                ShareLink(item: Image(uiImage: image), preview: SharePreview("Image", image: Image(uiImage: image)))
                            }
                        }
                }
            }
            .toolbar {
                ToolbarItem(placement: .topBarLeading) {
                    Button("Done") { dismiss() }
                }
            }
            .toolbarBackground(.hidden, for: .navigationBar)
        }
        .preferredColorScheme(.dark)
    }
}

struct AudioBubble: View {
    @Environment(AudioPlayback.self) private var playback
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
                        Circle().fill(owner ? Color.white : Color.accentColor)
                        if url == nil && !finished {
                            ProgressView().controlSize(.small).tint(owner ? .accentColor : .white)
                        } else {
                            Image(systemName: playing ? "pause.fill" : "play.fill")
                                .font(.system(size: button * 0.4, weight: .bold))
                                .foregroundStyle(owner ? Color.accentColor : Color.white)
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
        let base = owner ? Color.white : Color.accentColor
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
                    if url == nil && !finished { ProgressView().controlSize(.small) }
                }
            }
            .buttonStyle(.plain)
            .disabled(url == nil)
        }
        .quickLookPreview($preview)
    }
}
