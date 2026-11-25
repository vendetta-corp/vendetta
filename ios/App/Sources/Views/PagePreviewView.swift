import SwiftUI
import UIKit
import VendettaKit

/// A `page_preview` (docs/dev/plugin-ui.md): a pages-folder page as it looks, small and
/// inert. Opened by name only once it shows, drawn by the page view in preview mode laid
/// out on a phone (390 pt wide) and scaled to its box, then kept as a picture, so a grid
/// of many holds no live web views. A skeleton while it loads, the icon if it cannot.
/// The web's `PagePreview` is the same element.
struct PagePreviewView: View {
    @Environment(AppModel.self) private var model
    @Environment(\.colorScheme) private var scheme
    let preview: UiPagePreview
    /// What shows when the page cannot be had, such as the app's icon.
    var icon: UiIcon? = nil

    @State private var phase: Phase = .waiting

    enum Phase: Equatable {
        case waiting
        case opened(PageRef)
        case drawn(UIImage)
        case failed
    }

    var body: some View {
        GeometryReader { box in
            let width = box.size.width
            ZStack(alignment: .topLeading) {
                Quiet.paper2
                switch phase {
                case .drawn(let image):
                    Image(uiImage: image)
                        .resizable()
                        .scaledToFill()
                        .frame(width: width, height: box.size.height, alignment: .top)
                        .clipped()
                        .transition(.opacity)
                case .opened(let page):
                    // Drawn beneath the skeleton, seen only through its picture.
                    if width > 0 {
                        drawing(page, width: width)
                    }
                    PreviewSkeleton()
                case .failed:
                    fallback
                case .waiting:
                    PreviewSkeleton()
                }
            }
        }
        .aspectRatio(preview.aspect, contentMode: .fit)
        .clipped()
        .allowsHitTesting(false)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(preview.label ?? "Preview")
        .accessibilityAddTraits(.isImage)
        .accessibilityIdentifier("page-preview-\(preview.page)")
        // Opened when it first shows; a picture already taken here is used at once.
        .task(id: TaskKey(page: preview.page, dark: scheme == .dark, online: model.link == .online)) {
            await open()
        }
    }

    private struct TaskKey: Equatable {
        var page: String
        var dark: Bool
        var online: Bool
    }

    /// The picture taken here shows at once; the page is opened to check it is still the
    /// page's current one, and drawn again when it is not.
    private func open() async {
        let dark = scheme == .dark
        if let image = PreviewPictures.shared.image(page: preview.page, dark: dark) {
            phase = .drawn(image)
        }
        guard model.link == .online else { return }
        switch await model.openPage(named: preview.page) {
        case .success(let opened):
            let ref = PageRef(blob: opened.blob, title: opened.title, page: preview.page)
            if let image = PreviewPictures.shared.image(blob: ref.blob, dark: dark) {
                phase = .drawn(image)
            } else {
                phase = .opened(ref)
            }
        case .failure:
            if case .drawn = phase { return }
            phase = .failed
        }
    }

    /// The page drawn once, laid out on a phone and scaled to the box, until its picture
    /// is taken.
    private func drawing(_ page: PageRef, width: CGFloat) -> some View {
        let scale = width / UiPagePreview.width
        let dark = scheme == .dark
        return BlobLoader(blob: page.loadable) { url, finished in
            if let url, let html = try? String(contentsOf: url, encoding: .utf8) {
                PageWebView(
                    html: html, topic: nil, page: page, preview: true,
                    snapshot: (width: width, taken: { image in
                        PreviewPictures.shared.keep(image, page: preview.page, blob: page.blob, dark: dark)
                        withAnimation(.easeOut(duration: 0.2)) { phase = .drawn(image) }
                    })
                )
                .frame(width: UiPagePreview.width, height: preview.layoutHeight)
                .scaleEffect(scale, anchor: .topLeading)
            } else if finished {
                Color.clear.onAppear { phase = .failed }
            }
        }
    }

    @ViewBuilder
    private var fallback: some View {
        if let icon {
            ConnectionIcon(icon: icon, size: 40)
                .frame(maxWidth: .infinity, maxHeight: .infinity)
        } else {
            Color.clear
        }
    }
}

/// A preview's place while it loads: the box, quietly shimmering.
private struct PreviewSkeleton: View {
    @Environment(\.accessibilityReduceMotion) private var still
    @State private var lit = false

    var body: some View {
        Quiet.paper2
            .overlay(
                LinearGradient(
                    colors: [.clear, Quiet.paper.opacity(0.55), .clear], startPoint: .leading, endPoint: .trailing
                )
                .offset(x: lit ? 240 : -240)
                .opacity(still ? 0 : 1)
            )
            .onAppear {
                guard !still else { return }
                withAnimation(.easeInOut(duration: 1.4).repeatForever(autoreverses: false)) { lit = true }
            }
    }
}

/// Pictures of previews taken here, by page and by the blob drawn, light and dark apart;
/// the system lets them go under memory pressure.
@MainActor
final class PreviewPictures {
    static let shared = PreviewPictures()
    private let pictures = NSCache<NSString, UIImage>()
    /// Each page's blob last drawn, so a page published again is drawn again.
    private var blobs: [String: String] = [:]

    init() {
        pictures.countLimit = 120
    }

    private func key(_ blob: String, _ dark: Bool) -> NSString { "\(blob)|\(dark ? "dark" : "light")" as NSString }

    /// A picture of the page as last drawn here; the page's blob is checked again when opened.
    func image(page: String, dark: Bool) -> UIImage? {
        blobs[page].flatMap { image(blob: $0, dark: dark) }
    }

    func image(blob: String, dark: Bool) -> UIImage? {
        pictures.object(forKey: key(blob, dark))
    }

    func keep(_ image: UIImage, page: String, blob: String, dark: Bool) {
        blobs[page] = blob
        pictures.setObject(image, forKey: key(blob, dark))
    }
}
