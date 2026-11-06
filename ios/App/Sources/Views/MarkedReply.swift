import AVFoundation
import MuxscopeKit
import SwiftUI
import UIKit

/// The owner's marks as their reply shows them: each marked photo or frame
/// with its highlights and numbers, then the numbered notes. A tap opens the
/// media there.
struct MarkedReply: View {
    @Environment(\.staticMessages) private var staticMessages
    let message: Message
    let marks: [Mark]
    @State private var viewing: GalleryStart?

    private var plan: [MarkPicture] {
        MarkDraft(message: message.replyTo ?? "", topic: message.topic, blobs: [], numbered: marks).pictures
    }

    private var media: [Blob] { message.marked ?? [] }

    /// What was said for a mark, or for the reply itself (`mark` nil).
    private func spoken(_ mark: Int?) -> Spoken? { message.spoken?.first { $0.mark == mark } }

    /// A recording that plays while Muxscope keeps it, and what it said once transcribed.
    @ViewBuilder
    private func voice(_ spoken: Spoken) -> some View {
        if let blob = spoken.blob, !message.isHistory {
            AudioBubble(blob: blob, owner: true)
        }
        if let transcript = spoken.transcript, !transcript.isEmpty {
            Text(transcript).font(.subheadline)
        } else if message.delivery != .failed && message.delivery != .rejected {
            Text("Transcribing…").font(.caption).opacity(0.75)
        }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            if let reply = spoken(nil) {
                voice(reply)
                    .accessibilityIdentifier("marked-spoken-reply")
            }
            ForEach(Array(plan.enumerated()), id: \.offset) { _, picture in
                if let blob = media.first(where: { $0.id == picture.blob }) {
                    MarkedPictureView(blob: blob, timeMs: picture.timeMs, marks: marks.filter { picture.numbers.contains($0.number) })
                        .onTapGesture { viewing = GalleryStart(id: blob.id, time: Double(picture.timeMs ?? 0) / 1000) }
                }
            }
            // Media with marks but no picture: a video's segments.
            ForEach(media.filter { blob in !plan.contains { $0.blob == blob.id } }) { blob in
                Button {
                    viewing = GalleryStart(id: blob.id)
                } label: {
                    Label(blob.isGone ? "Video no longer kept" : "Video \(blob.fileName ?? "")", systemImage: blob.isGone ? "video.slash" : "video")
                        .font(.caption)
                }
                .buttonStyle(.plain)
                .disabled(blob.isGone)
            }
            VStack(alignment: .leading, spacing: 6) {
                ForEach(marks) { mark in
                    HStack(alignment: .firstTextBaseline, spacing: 8) {
                        Text("\(mark.number)")
                            .font(.caption2.bold().monospacedDigit())
                            .foregroundStyle(.black)
                            .frame(width: 18, height: 18)
                            .background(Color(uiColor: MarkDrawing.ink), in: Circle())
                        VStack(alignment: .leading, spacing: 1) {
                            if !mark.summary.isEmpty, mark.time != nil {
                                Text(mark.summary).font(.caption2).opacity(0.75)
                            }
                            let said = spoken(mark.number)
                            if !mark.note.isEmpty || said == nil {
                                Text(mark.note.isEmpty ? "No note" : mark.note)
                                    .font(.subheadline)
                                    .opacity(mark.note.isEmpty ? 0.7 : 1)
                            }
                            if let said { voice(said) }
                        }
                    }
                    .accessibilityElement(children: .combine)
                    .accessibilityIdentifier("marked-note-\(mark.number)")
                }
            }
        }
        .fullScreenCover(item: $viewing) { start in
            MediaViewer(
                items: media.filter { !$0.isGone }.map { MediaItem(blob: $0, message: "", topic: message.topic) },
                start: start.id, time: start.time, marks: marks)
        }
    }
}

/// One marked photo or video frame, with its marks drawn over it.
struct MarkedPictureView: View {
    @Environment(AppModel.self) private var model
    @Environment(\.staticMessages) private var staticMessages
    let blob: Blob
    let timeMs: Int?
    let marks: [Mark]
    @State private var image: UIImage?
    @State private var failed = false

    static let width: CGFloat = 240

    private var aspect: Double {
        let measured = image.map { $0.size.width / max($0.size.height, 1) } ?? blob.aspectRatio ?? 4 / 3
        return measured.isFinite && measured > 0.05 ? min(measured, 20) : 4 / 3
    }

    static let maxHeight: CGFloat = 300

    private var size: CGSize {
        let width = min(Self.width, Self.maxHeight * aspect)
        return CGSize(width: width, height: width / aspect)
    }

    var body: some View {
        Color.black.opacity(0.25)
            .frame(width: size.width, height: size.height)
            .overlay {
                if let image {
                    Image(uiImage: image).resizable().scaledToFit()
                } else if blob.isGone || failed {
                    Label("No longer available", systemImage: blob.isVideo ? "video.slash" : "photo.badge.exclamationmark")
                        .font(.caption)
                } else if !staticMessages {
                    ProgressView()
                }
            }
            .overlay(alignment: .bottomTrailing) {
                if let timeMs, blob.isVideo {
                    Text(MarkFormat.time(timeMs))
                        .font(.caption2.weight(.semibold).monospacedDigit())
                        .foregroundStyle(.white)
                        .padding(.horizontal, 5)
                        .padding(.vertical, 2)
                        .background(.black.opacity(0.55), in: Capsule())
                        .padding(5)
                }
            }
            .clipShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
            .contentShape(Rectangle())
            .task(id: "\(blob.id)@\(timeMs ?? -1) \(model.isOnline)") {
                guard image == nil, !blob.isGone, !staticMessages, model.isOnline else { return }
                // The picture as sent: its marks drawn in, at the size shown.
                let marks = marks
                if let base = await MarkedFrames.image(blob, timeMs: timeMs, model: model) {
                    image = MarkDrawing.render(base, marks: marks, maxPixels: 720)
                }
                failed = image == nil
            }
            .accessibilityLabel(blob.isVideo ? "Marked frame" : "Marked photo")
            .accessibilityIdentifier("marked-\(blob.id)-\(timeMs ?? 0)")
    }
}

/// Photos and video frames shown under sent marks, kept in memory.
enum MarkedFrames {
    @MainActor private static var cache: [String: UIImage] = [:]

    @MainActor
    static func image(_ blob: Blob, timeMs: Int?, model: AppModel) async -> UIImage? {
        let key = "\(blob.id)@\(timeMs ?? -1)"
        if let hit = cache[key] { return hit }
        var image: UIImage?
        if blob.isVideo {
            guard let url = await model.media(blob.id).url else { return nil }
            image = await Posters.frame(AVURLAsset(url: url), at: Double(timeMs ?? 0) / 1000, maxPixels: 720, exact: true)
        } else if let url = await model.blobURL(blob.id) {
            image = await Thumbnails.load(url, pixels: 720)
        }
        if let found = image, found.size.width < 1 || found.size.height < 1 { image = nil }
        if let image {
            if cache.count > 40 { cache.removeAll() }
            cache[key] = image
        }
        return image
    }
}
