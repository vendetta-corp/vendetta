import MuxscopeKit
import SwiftUI
import WebKit

/// An agent's interactive HTML page inside the chat: live and tappable, with
/// a button to open it full screen.
struct PageCard: View {
    let blob: Blob
    let topic: String?
    @State private var full = false
    static let height: CGFloat = 380

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 8) {
                Image(systemName: "doc.richtext").foregroundStyle(.tint)
                Text(blob.fileName.map(Self.title) ?? "Page")
                    .font(.subheadline.weight(.semibold)).lineLimit(1)
                Spacer(minLength: 0)
                Button { full = true } label: {
                    Image(systemName: "arrow.up.left.and.arrow.down.right")
                        .font(.subheadline.weight(.semibold))
                        .frame(minWidth: 44, minHeight: 36)
                }
                .accessibilityLabel("Open page full screen")
            }
            .padding(.leading, 12)
            .padding(.trailing, 4)
            .padding(.vertical, 4)
            Divider()
            BlobLoader(blob: blob) { url, finished in
                ZStack {
                    Color(uiColor: .systemBackground)
                    if let url, let html = try? String(contentsOf: url, encoding: .utf8) {
                        PageWebView(html: html, topic: topic)
                    } else if finished {
                        Label("Page unavailable", systemImage: "exclamationmark.triangle").foregroundStyle(.secondary)
                    } else {
                        ProgressView()
                    }
                }
            }
            .frame(height: Self.height)
        }
        .background(Color(uiColor: .secondarySystemBackground))
        .clipShape(RoundedRectangle(cornerRadius: 18, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 18, style: .continuous).strokeBorder(Color(uiColor: .separator), lineWidth: 0.5))
        .frame(maxWidth: 520)
        .fullScreenCover(isPresented: $full) { PageViewer(blob: blob, topic: topic) }
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Interactive page")
    }

    /// "2026-10-25-tcp-handshake" reads as "Tcp handshake".
    static func title(_ name: String) -> String {
        let words = name.replacingOccurrences(of: #"^\d{4}-\d{2}-\d{2}-"#, with: "", options: .regularExpression)
            .replacingOccurrences(of: "-", with: " ").replacingOccurrences(of: "_", with: " ")
        return words.prefix(1).uppercased() + words.dropFirst()
    }
}

/// A page full screen, still interactive.
struct PageViewer: View {
    @Environment(\.dismiss) private var dismiss
    let blob: Blob
    let topic: String?

    var body: some View {
        NavigationStack {
            BlobLoader(blob: blob) { url, _ in
                if let url, let html = try? String(contentsOf: url, encoding: .utf8) {
                    PageWebView(html: html, topic: topic, onReply: { dismiss() })
                        .ignoresSafeArea(edges: .bottom)
                } else {
                    ProgressView()
                }
            }
            .navigationTitle(blob.fileName.map(PageCard.title) ?? "Page")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .confirmationAction) { Button("Done") { dismiss() } }
            }
        }
    }
}

/// Renders a page offline: every network load is blocked, so a page is only
/// what the agent wrote. A page may hand the owner a reply through the
/// `muxscope` message handler; it lands in the chat's message box.
struct PageWebView: UIViewRepresentable {
    @Environment(AppModel.self) private var model
    let html: String
    let topic: String?
    var onReply: (() -> Void)? = nil

    func makeCoordinator() -> Coordinator { Coordinator() }

    func makeUIView(context: Context) -> WKWebView {
        let configuration = WKWebViewConfiguration()
        configuration.websiteDataStore = .nonPersistent()
        configuration.userContentController.add(context.coordinator, name: "muxscope")
        let view = WKWebView(frame: .zero, configuration: configuration)
        view.isOpaque = false
        view.backgroundColor = .clear
        view.scrollView.contentInsetAdjustmentBehavior = .never
        view.navigationDelegate = context.coordinator
        context.coordinator.reply = { [weak model] text in
            guard let model else { return }
            model.setDraft(text, for: topic)
            model.toast = .init(text: "The page's reply is in the message box")
            Haptics.success()
            onReply?()
        }
        WKContentRuleListStore.default().compileContentRuleList(
            forIdentifier: "muxscope-offline", encodedContentRuleList: Self.offline
        ) { list, _ in
            if let list { configuration.userContentController.add(list) }
            view.loadHTMLString(html, baseURL: nil)
        }
        context.coordinator.loaded = html
        return view
    }

    func updateUIView(_ view: WKWebView, context: Context) {
        guard context.coordinator.loaded != html else { return }
        context.coordinator.loaded = html
        view.loadHTMLString(html, baseURL: nil)
    }

    /// Blocks every load that leaves the page.
    static let offline = #"[{"trigger":{"url-filter":"^(https?|wss?|ftp)://"},"action":{"type":"block"}}]"#

    @MainActor
    final class Coordinator: NSObject, WKScriptMessageHandler, WKNavigationDelegate {
        var reply: ((String) -> Void)?
        var loaded: String?

        func userContentController(_ controller: WKUserContentController, didReceive message: WKScriptMessage) {
            guard let body = message.body as? [String: Any], let text = body["reply"] as? String,
                !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty, text.count <= 16_000
            else { return }
            reply?(text)
        }

        /// Links never navigate the page away; it stays what the agent wrote.
        func webView(
            _ webView: WKWebView, decidePolicyFor action: WKNavigationAction,
            decisionHandler: @escaping @MainActor (WKNavigationActionPolicy) -> Void
        ) {
            let local = action.request.url.map { $0.scheme == "about" || $0.scheme == "data" } ?? true
            decisionHandler(local || action.navigationType == .other ? .allow : .cancel)
        }
    }
}
