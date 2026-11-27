import SwiftUI
import UIKit
import VendettaKit

/// A `page_preview` (docs/dev/plugin-ui.md): a pages-folder page as it looks, small and
/// inert. Opened by name only once it shows, drawn by the page view in preview mode laid
/// out on a phone (390 × 844 pt) and photographed, the picture scaled to its box, so a grid
/// of many holds no live web views. A skeleton while it loads, the icon if it cannot.
/// The web's `PagePreview` is the same element.
struct PagePreviewView: View {
    @Environment(AppModel.self) private var model
    @Environment(\.colorScheme) private var scheme
    let preview: UiPagePreview
    /// What shows when the page cannot be had, such as the app's icon.
    var icon: UiIcon? = nil

    @State private var phase: Phase = .waiting
    /// Holding one of the turns previews take to open and draw their pages.
    @State private var turn = false
    /// Showing a picture taken before the page had its state: drawn again when it next appears.
    @State private var blank = false
    @State private var attempt = 0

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
                    // Already the box's shape: drawn as it is.
                    Image(uiImage: image)
                        .resizable()
                        .frame(width: width, height: box.size.height)
                        .transition(.opacity)
                case .opened(let page):
                    // Drawn beneath the skeleton, seen only through its picture.
                    if width > 0 {
                        drawing(page, width: width)
                    }
                    PreviewSkeleton(lit: true)
                case .failed:
                    fallback
                case .waiting:
                    // Still while it waits its turn: only the pages being drawn shimmer.
                    PreviewSkeleton(lit: turn)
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
        .task(id: TaskKey(page: preview.page, dark: scheme == .dark, online: model.link == .online, attempt: attempt)) {
            await open()
        }
        .onAppear {
            if blank { attempt += 1 }
        }
        .onDisappear { giveTurn() }
    }

    private func giveTurn() {
        guard turn else { return }
        turn = false
        PreviewTurns.shared.give()
    }

    private struct TaskKey: Equatable {
        var page: String
        var dark: Bool
        var online: Bool
        var attempt: Int
    }

    /// The picture taken here shows at once; the page is opened to check it is still the
    /// page's current one, and drawn again when it is not.
    private func open() async {
        let dark = scheme == .dark
        if let image = PreviewPictures.shared.image(page: preview.page, dark: dark) {
            phase = .drawn(image)
            blank = false
        }
        guard model.link == .online else { return }
        // Drawn blank too often this session, as on a slow phone: its icon, not another blank card.
        if PreviewPictures.shared.givenUp(page: preview.page, dark: dark) {
            if case .drawn = phase, !blank { return }
            blank = false
            phase = .failed
            return
        }
        // A grid makes every cell at once: its previews open and draw a few at a time, from
        // the top, so many pages neither time out together nor load side by side.
        giveTurn()
        await PreviewTurns.shared.take()
        // Gone while it waited: the turn passes on at once.
        guard !Task.isCancelled else { return PreviewTurns.shared.give() }
        turn = true
        switch await model.openPage(named: preview.page) {
        case .success(let opened):
            let ref = PageRef(blob: opened.blob, title: opened.title, page: preview.page)
            if let image = PreviewPictures.shared.image(blob: ref.blob, dark: dark) {
                phase = .drawn(image)
                blank = false
                giveTurn()
            } else {
                // The turn is held until its picture is taken.
                phase = .opened(ref)
            }
        case .failure(let failure):
            giveTurn()
            if case .drawn = phase { return }
            NSLog("preview picture %@ failed: %@", preview.page, failure.message)
            phase = .failed
        }
    }

    /// The page drawn once, laid out on a phone and scaled to the box, until its picture
    /// is taken.
    private func drawing(_ page: PageRef, width: CGFloat) -> some View {
        let dark = scheme == .dark
        return BlobLoader(blob: page.loadable) { url, finished in
            if let url, let html = try? String(contentsOf: url, encoding: .utf8) {
                PageWebView(
                    html: html, topic: nil, page: page, preview: true,
                    snapshot: (box: CGSize(width: width, height: width / preview.aspect), taken: { image, complete in
                        PreviewPictures.shared.took(image, page: preview.page, blob: page.blob, dark: dark, complete: complete)
                        blank = !complete
                        giveTurn()
                        withAnimation(.easeOut(duration: 0.2)) { phase = .drawn(image) }
                    }),
                    fixedSize: CGSize(width: UiPagePreview.width, height: preview.layoutHeight)
                )
                // At the phone's own size, unscaled and hidden: only its picture, scaled to
                // the box, is seen.
                .fixedSize()
                .frame(width: UiPagePreview.width, height: preview.layoutHeight, alignment: .topLeading)
            } else if finished {
                Color.clear.onAppear {
                    NSLog("preview picture %@ failed: its page did not load", preview.page)
                    giveTurn()
                    phase = .failed
                }
            }
        }
    }

    @ViewBuilder
    private var fallback: some View {
        if let symbol = icon?.symbol {
            // The app's own symbol, as the plugin UI maps it, on a tile as the web's fallback.
            Image(systemName: UiSymbol.system(symbol))
                .font(.system(size: 26, weight: .medium))
                .foregroundStyle(Quiet.ink2)
                .frame(width: 56, height: 56)
                .background(Quiet.paper, in: RoundedRectangle(cornerRadius: Quiet.Metrics.insetRadius, style: .continuous))
                .frame(maxWidth: .infinity, maxHeight: .infinity)
        } else if let icon {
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
    /// Shimmering, while its page is being drawn.
    var lit = true
    @State private var moving = false

    var body: some View {
        Quiet.paper2
            .overlay(
                LinearGradient(
                    colors: [.clear, Quiet.paper.opacity(0.55), .clear], startPoint: .leading, endPoint: .trailing
                )
                .offset(x: moving ? 240 : -240)
                .opacity(still || !lit ? 0 : 1)
            )
            .task(id: lit) {
                guard lit, !still else { return }
                withAnimation(.easeInOut(duration: 1.4).repeatForever(autoreverses: false)) { moving = true }
            }
    }
}

/// Pictures of previews taken here, by page and by the blob drawn, light and dark apart;
/// the system lets them go under memory pressure.
@MainActor
/// The turns previews take to open and draw their pages: two at once, the rest waiting in
/// the order they asked.
final class PreviewTurns {
    static let shared = PreviewTurns()
    private let limit = 2
    private var held = 0
    private var waiting: [CheckedContinuation<Void, Never>] = []

    func take() async {
        if held < limit {
            held += 1
            return
        }
        await withCheckedContinuation { waiting.append($0) }
    }

    /// A turn given back passes to the next waiting, or frees its place.
    func give() {
        if waiting.isEmpty {
            held = max(0, held - 1)
        } else {
            waiting.removeFirst().resume()
        }
    }
}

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

    /// Pictures taken before their pages had their state, by page and mode, this session.
    private var blanks: [String: Int] = [:]
    /// Blank pictures a page may have before its card keeps its icon.
    static let tries = 3

    /// A picture just taken: kept when its page had what it draws. One taken before (the page
    /// asked for its state and had not had it) shows once and is not kept, so the card draws
    /// again the next time it appears.
    func took(_ image: UIImage, page: String, blob: String, dark: Bool, complete: Bool) {
        let mode = "\(page)|\(dark)"
        guard complete else {
            blanks[mode, default: 0] += 1
            return
        }
        blanks[mode] = nil
        blobs[page] = blob
        pictures.setObject(image, forKey: key(blob, dark))
    }

    /// The page was drawn blank `tries` times this session: its card keeps the icon.
    func givenUp(page: String, dark: Bool) -> Bool {
        (blanks["\(page)|\(dark)"] ?? 0) >= Self.tries
    }
}

/// Every official app's preview in a grid, two across, with one large: the mock's
/// `vendetta://mock-previews`, to see the previews before a page draws them.
struct PreviewGallery: View {
    @Environment(AppModel.self) private var model
    #if DEBUG
    private let ids = MockAppPages.ids
    private func name(_ id: String) -> String { MockAppPages.apps[id]?.name ?? id }
    private func icon(_ id: String) -> String { MockAppPages.apps[id]?.icon ?? "list" }
    #else
    private let ids: [String] = []
    private func name(_ id: String) -> String { id }
    private func icon(_ id: String) -> String { "list" }
    #endif

    var body: some View {
        NavigationStack {
            ScrollView {
                if let first = ids.first(where: { $0 == "meal-log" }) {
                    PagePreviewView(
                        preview: UiPagePreview(page: "preview-vendetta-\(first)", aspect: 390.0 / 844.0, label: "\(name(first)) preview"))
                        .frame(width: 200)
                        .clipShape(RoundedRectangle(cornerRadius: 18))
                        .overlay(RoundedRectangle(cornerRadius: 18).stroke(Quiet.rule2, lineWidth: 1))
                        .padding(.vertical, 12)
                }
                LazyVGrid(columns: [GridItem(.flexible(), spacing: 12), GridItem(.flexible(), spacing: 12)], spacing: 12) {
                    ForEach(ids, id: \.self) { id in
                        VStack(alignment: .leading, spacing: 6) {
                            PagePreviewView(
                                preview: UiPagePreview(page: "preview-vendetta-\(id)", aspect: 4.0 / 3.0, label: "\(name(id)) preview"),
                                icon: UiIcon(symbol: icon(id)))
                                .clipShape(RoundedRectangle(cornerRadius: 10))
                                .overlay(RoundedRectangle(cornerRadius: 10).stroke(Quiet.rule2, lineWidth: 1))
                            Text(name(id)).font(Quiet.Fonts.label.weight(.semibold)).foregroundStyle(Quiet.ink)
                        }
                    }
                }
                .padding(.horizontal, 16)
            }
            .background(Quiet.paper)
            .navigationTitle("Previews")
            .navigationBarTitleDisplayMode(.inline)
            .accessibilityIdentifier("preview-gallery")
        }
    }
}
