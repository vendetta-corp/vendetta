import VendettaKit
import SwiftUI
import WebKit

/// An agent's interactive HTML page inside the chat: live and tappable, with
/// a menu to pin it to the chat and a button to open it full screen.
struct PageCard: View {
    @Environment(AppModel.self) private var model
    @Environment(\.staticMessages) private var staticMessages
    let blob: Blob
    let topic: String?
    @State private var full = false
    static let height: CGFloat = 380

    var body: some View {
        let page = PageRef(blob)
        let pin = topic.flatMap { model.listing.topics[$0]?.pin(for: blob) }
        VStack(spacing: 0) {
            HStack(spacing: 8) {
                Image(systemName: "doc.richtext").foregroundStyle(.tint)
                Text(page.title)
                    .font(.subheadline.weight(.semibold)).lineLimit(1)
                if pin != nil {
                    Image(systemName: "pin.fill")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .accessibilityLabel("Pinned")
                }
                Spacer(minLength: 0)
                Menu {
                    Button { full = true } label: {
                        Label("Open Full Screen", systemImage: "arrow.up.left.and.arrow.down.right")
                    }
                    if let topic {
                        PinMenuButton(page: page, pin: pin, topic: topic)
                    }
                    if let name = page.page { HomeScreenButton(page: name) }
                } label: {
                    Image(systemName: "ellipsis.circle")
                        .font(.subheadline.weight(.semibold))
                        .frame(minWidth: 40, minHeight: 36)
                }
                .accessibilityLabel("Page actions")
                .accessibilityIdentifier("page-menu")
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
                    if staticMessages {
                        // Shown, never used, as on the board: the chat opens it.
                        Label("Interactive page", systemImage: "macwindow").font(.subheadline).foregroundStyle(.secondary)
                    } else if let url, let html = try? String(contentsOf: url, encoding: .utf8) {
                        PageWebView(html: html, topic: topic, page: page)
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
        .fullScreenCover(isPresented: $full) { PageViewer(page: page, topic: topic).environment(model) }
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Interactive page")
    }

    /// "2026-10-25-tcp-handshake" reads as "Tcp handshake".
    static func title(_ name: String) -> String {
        let words = name.replacingOccurrences(of: #"\.html$"#, with: "", options: .regularExpression)
            .replacingOccurrences(of: #"^\d{4}-\d{2}-\d{2}-"#, with: "", options: .regularExpression)
            .replacingOccurrences(of: "-", with: " ").replacingOccurrences(of: "_", with: " ")
        return words.prefix(1).uppercased() + words.dropFirst()
    }
}

/// Pin to Chat, or Unpin, for a page's menu.
struct PinMenuButton: View {
    @Environment(AppModel.self) private var model
    let page: PageRef
    let pin: PagePin?
    let topic: String

    var body: some View {
        if let pin {
            Button { Task { await model.unpin(pin, topic: topic) } } label: {
                Label("Unpin", systemImage: "pin.slash")
            }
        } else {
            Button { Task { await model.pin(page, topic: topic) } } label: {
                Label("Pin to Chat", systemImage: "pin")
            }
        }
    }
}

/// A page full screen, still interactive. After the page sends, a panel
/// below it shows what was sent and the agent's answer as it comes. A Home
/// Screen pin opens it on its own, with its chat a menu away.
struct PageViewer: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    let page: PageRef
    let topic: String?
    /// Opened from the Home Screen: no chat behind it to pin to or save from.
    var pinned = false
    /// The client ID of the newest message the page sent.
    @State private var sent: String?

    var body: some View {
        let pin = topic.flatMap { model.listing.topics[$0]?.pin(for: page.loadable) }
        NavigationStack {
            VStack(spacing: 0) {
                BlobLoader(blob: page.loadable) { url, finished in
                    ZStack {
                        Color(uiColor: .systemBackground)
                        if let url, let html = try? String(contentsOf: url, encoding: .utf8) {
                            PageWebView(html: html, topic: topic, page: page) { client in
                                withAnimation(.snappy) { sent = client }
                            }
                        } else if finished {
                            Label("Page unavailable", systemImage: "exclamationmark.triangle").foregroundStyle(.secondary)
                        } else {
                            ProgressView()
                        }
                    }
                }
                .frame(maxHeight: .infinity)
                .ignoresSafeArea(edges: sent == nil ? .bottom : [])
                // Below the page, never over it, so none of its own buttons hide.
                if let sent {
                    PageSendPanel(
                        topic: topic, clientId: sent,
                        openChat: {
                            dismiss()
                            model.show(.topic(topic))
                        },
                        close: { withAnimation(.snappy) { self.sent = nil } }
                    )
                    .transition(.move(edge: .bottom).combined(with: .opacity))
                }
            }
            // Below the bar, clear of its buttons; the app's own are under this cover.
            .overlay(alignment: .top) { ToastView() }
            .overlay(alignment: .top) { AlertBannerView(leave: { dismiss() }) }
            .animation(.snappy, value: model.alertNotice?.id)
            .animation(.snappy, value: model.pushNotice?.id)
            .navigationTitle(pin?.title ?? page.title)
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                if pinned {
                    ToolbarItem(placement: .topBarLeading) {
                        Menu {
                            Button {
                                dismiss()
                                model.show(.topic(topic))
                            } label: {
                                Label("Open Chat", systemImage: "bubble.left.and.bubble.right")
                            }
                            .accessibilityIdentifier("pin-open-chat")
                            if let name = page.page { HomeScreenButton(page: name) }
                        } label: {
                            Image(systemName: "ellipsis.circle")
                        }
                        .accessibilityLabel("Page actions")
                        .accessibilityIdentifier("pin-menu")
                    }
                    ToolbarItem(placement: .confirmationAction) {
                        Button("Done") { dismiss() }.accessibilityIdentifier("pin-close")
                    }
                }
                if let topic, !pinned {
                    ToolbarItem(placement: .topBarLeading) {
                        if model.pinning.contains(pin?.blob ?? page.blob) {
                            ProgressView()
                        } else if let pin {
                            // Lit while pinned, as toolbar toggles show their state.
                            Button { Task { await model.unpin(pin, topic: topic) } } label: {
                                Image(systemName: "pin.fill")
                            }
                            .accessibilityLabel("Unpin")
                            .accessibilityIdentifier("page-unpin")
                        } else {
                            Button { Task { await model.pin(page, topic: topic) } } label: {
                                Image(systemName: "pin")
                            }
                            .accessibilityLabel("Pin to Chat")
                            .accessibilityIdentifier("page-pin")
                        }
                    }
                }
                if let name = page.page, !pinned {
                    ToolbarItem(placement: .topBarLeading) {
                        Menu {
                            HomeScreenButton(page: name)
                        } label: {
                            Image(systemName: "ellipsis.circle")
                        }
                        .accessibilityLabel("Page actions")
                        .accessibilityIdentifier("page-viewer-menu")
                    }
                }
                // Save as app: the ask goes to the chat's composer, which shows next.
                if let topic, let name = page.page, !pinned, model.isAppInstance(name) == false {
                    ToolbarItem(placement: .topBarTrailing) {
                        SaveAsAppButton(page: name, title: pin?.title ?? page.title, topic: topic) {
                            dismiss()
                            model.show(.topic(topic))
                        }
                    }
                }
                if !pinned {
                    ToolbarItem(placement: .confirmationAction) { Button("Done") { dismiss() } }
                }
            }
        }
        .onAppear { model.pagesOpen += 1 }
        .onDisappear { model.pagesOpen -= 1 }
        .readsAppsPage(model)
    }
}

/// What a page sent and the agent's answer as it comes, below the page: the
/// sent text as the chat shows the owner's, then the agent working, its
/// question, or its reply.
struct PageSendPanel: View {
    @Environment(AppModel.self) private var model
    let topic: String?
    let clientId: String
    var openChat: () -> Void
    var close: () -> Void

    var body: some View {
        let sent = model.state.sent(clientId: clientId, in: topic)
        let reply = sent.map { PageReply(model.state.replies(after: $0.id, in: topic)) } ?? .waiting
        let info = topic.flatMap { model.listing.topics[$0] }
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 6) {
                Image(systemName: "paperplane.fill").foregroundStyle(.tint).font(.caption)
                Text("Sent to \(model.listing.displayName(topic))")
                    .font(.footnote.weight(.semibold))
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
                Spacer(minLength: 0)
                Button("Open Chat", action: openChat)
                    .font(.footnote.weight(.semibold))
                    .accessibilityIdentifier("page-open-chat")
                Button(action: close) {
                    Image(systemName: "xmark")
                        .font(.caption.weight(.bold))
                        .foregroundStyle(.secondary)
                        .frame(width: 26, height: 26)
                        .background(Color(uiColor: .tertiarySystemFill), in: Circle())
                }
                .frame(minWidth: 36, minHeight: 36)
                .accessibilityLabel("Close")
            }
            if let sent {
                HStack(alignment: .bottom, spacing: 4) {
                    Spacer(minLength: 40)
                    Text(sent.text)
                        .font(.subheadline)
                        .lineLimit(3)
                        .foregroundStyle(Color.onApp)
                        .padding(.horizontal, 11)
                        .padding(.vertical, 7)
                        .background(Color.app, in: RoundedRectangle(cornerRadius: 15, style: .continuous))
                    PanelDelivery(message: sent)
                }
                .accessibilityElement(children: .combine)
                .accessibilityIdentifier("page-sent")
                if let error = sent.error, sent.delivery == .failed {
                    Text(error).font(.caption).foregroundStyle(.red).frame(maxWidth: .infinity, alignment: .trailing)
                }
            }
            answer(reply, sent: sent, running: info?.state == .running, tool: info?.currentTool)
                .accessibilityIdentifier("page-reply")
        }
        .padding(.horizontal, 14)
        .padding(.top, 8)
        .padding(.bottom, 10)
        .background(.bar)
        .overlay(alignment: .top) { Divider() }
        .accessibilityIdentifier("page-send-panel")
    }

    @ViewBuilder
    private func answer(_ reply: PageReply, sent: Message?, running: Bool, tool: (call: ToolCall, others: Int)?) -> some View {
        switch reply {
        case .reply(let message) where message.answered != nil:
            if let answered = message.answered {
                ScrollView { AnsweredCard(answered: answered) }
                    .frame(maxHeight: 160)
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(.trailing, 32)
            }
        case .reply(let message):
            ScrollView {
                MarkdownView(text: message.text)
                    .font(.subheadline)
                    .frame(maxWidth: .infinity, alignment: .leading)
            }
            .frame(maxHeight: 160)
            .fixedSize(horizontal: false, vertical: true)
            .padding(.horizontal, 11)
            .padding(.vertical, 8)
            .background(Color(uiColor: .secondarySystemBackground), in: RoundedRectangle(cornerRadius: 15, style: .continuous))
            .padding(.trailing, 32)
        case .question:
            agentLine {
                Image(systemName: "questionmark.bubble").foregroundStyle(.orange)
                Text("The agent asked you a question").font(.subheadline)
                Spacer(minLength: 0)
                Button("Answer", action: openChat).font(.subheadline.weight(.semibold))
            }
        case .working(let line) where running:
            agentLine {
                WorkingDots().foregroundStyle(.tint)
                if let tool {
                    CurrentToolLine(call: tool.call, others: tool.others)
                } else {
                    Text(line ?? "Working").font(.subheadline).foregroundStyle(line == nil ? .secondary : .primary)
                        .lineLimit(2)
                }
            }
        case .working(let line):
            agentLine {
                Text(line ?? Kit.constants.noReply).font(.subheadline)
                    .foregroundStyle(line == nil ? .secondary : .primary).lineLimit(2)
            }
        case .waiting:
            agentLine {
                if running || sent?.delivery == .sending {
                    WorkingDots().foregroundStyle(.secondary)
                }
                Text(waiting(sent)).font(.subheadline).foregroundStyle(.secondary).lineLimit(3)
            }
        }
    }

    private func waiting(_ sent: Message?) -> String { PageReply.waiting(sent) }

    private func agentLine(@ViewBuilder _ content: () -> some View) -> some View {
        HStack(spacing: 8) { content() }
            .padding(.horizontal, 11)
            .padding(.vertical, 8)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(Color(uiColor: .secondarySystemBackground), in: RoundedRectangle(cornerRadius: 15, style: .continuous))
            .padding(.trailing, 32)
    }
}

/// A sent message's progress as one small mark, without the chat's resend.
private struct PanelDelivery: View {
    let message: Message

    var body: some View {
        Group {
            switch message.delivery {
            case .sending: Image(systemName: "clock").accessibilityLabel("Sending")
            case .queued: Image(systemName: "checkmark").accessibilityLabel("Sent")
            case .delivered: Image(systemName: "checkmark.circle").accessibilityLabel("Delivered")
            case .accepted: Image(systemName: "checkmark.circle.fill").foregroundStyle(.green).accessibilityLabel("Accepted")
            case .rejected: RefusalMark(message: message)
            case .failed: Image(systemName: "exclamationmark.circle.fill").foregroundStyle(.red).accessibilityLabel("Not sent")
            case .none: EmptyView()
            }
        }
        .font(.caption2)
        .foregroundStyle(.secondary)
    }
}

/// Renders a page offline: every network load is blocked and nothing is
/// stored in the browser, so a page is only what the agent wrote. Its script
/// gets `vendetta.send(text)` and `vendetta.state.load()`/`save(value)`/`onchange(callback)`,
/// answered through the `vendetta` message handler; the older
/// `webkit.messageHandlers.vendetta.postMessage({reply})` sends too. A
/// script in its own world, out of the page's reach, reports the owner's taps
/// and key presses, without which a page cannot send.
struct PageWebView: UIViewRepresentable {
    @Environment(AppModel.self) private var model
    let html: String
    let topic: String?
    let page: PageRef
    /// A preview: sending and saving off.
    var preview = false
    /// A message the page sent, by client ID, as it shows in the chat.
    var onSent: ((String) -> Void)? = nil
    /// A picture of the page once drawn, its top cut to `box` and scaled to it: the page
    /// then takes no input and follows no state, a preview's thumbnail (`PagePreviewView`).
    /// A preview's picture: `taken` hears it and whether the page had what it draws.
    var snapshot: (box: CGSize, taken: (UIImage, _ complete: Bool) -> Void)? = nil

    static let world = WKContentWorld.world(name: "vendetta")
    static let gestureHandler = "vendettaGesture"

    func makeCoordinator() -> Coordinator { Coordinator(bridge: PageBridge(model: nil, topic: topic, page: page, preview: preview)) }

    func makeUIView(context: Context) -> WKWebView {
        let configuration = WKWebViewConfiguration()
        configuration.websiteDataStore = .nonPersistent()
        let content = configuration.userContentController
        content.addUserScript(WKUserScript(source: Self.api, injectionTime: .atDocumentStart, forMainFrameOnly: true))
        content.addUserScript(
            WKUserScript(source: Self.gestures, injectionTime: .atDocumentStart, forMainFrameOnly: true, in: Self.world))
        content.add(context.coordinator, name: "vendetta")
        content.add(context.coordinator, contentWorld: Self.world, name: Self.gestureHandler)
        let view = WKWebView(frame: .zero, configuration: configuration)
        view.isOpaque = false
        view.backgroundColor = .clear
        view.scrollView.contentInsetAdjustmentBehavior = .never
        view.navigationDelegate = context.coordinator
        view.uiDelegate = context.coordinator
        let coordinator = context.coordinator
        coordinator.webView = view
        coordinator.bridge.model = model
        coordinator.bridge.onSent = onSent
        coordinator.bridge.documentTitle = { [weak view] in view?.title }
        // Its state followed while it shows; each new value reaches its `onchange` callbacks.
        coordinator.bridge.deliver = { [weak view] value in
            view?.evaluateJavaScript("window.__vendettaState && window.__vendettaState(\(value.serialized()))", completionHandler: nil)
        }
        if let snapshot {
            view.isUserInteractionEnabled = false
            view.scrollView.isScrollEnabled = false
            view.scrollView.showsVerticalScrollIndicator = false
            coordinator.snapshot = snapshot
        } else {
            coordinator.bridge.startWatching()
        }
        WKContentRuleListStore.default().compileContentRuleList(
            forIdentifier: "vendetta-offline", encodedContentRuleList: Self.offline
        ) { list, _ in
            if let list { configuration.userContentController.add(list) }
            view.loadHTMLString(html, baseURL: nil)
        }
        coordinator.loaded = html
        return view
    }

    func updateUIView(_ view: WKWebView, context: Context) {
        context.coordinator.bridge.page = page
        context.coordinator.bridge.onSent = onSent
        guard context.coordinator.loaded != html else { return }
        context.coordinator.loaded = html
        view.loadHTMLString(html, baseURL: nil)
    }

    /// A preview's page keeps its phone's size, whatever its box: only its picture is seen.
    var fixedSize: CGSize? = nil

    func sizeThatFits(_ proposal: ProposedViewSize, uiView: WKWebView, context: Context) -> CGSize? {
        fixedSize
    }

    static func dismantleUIView(_ view: WKWebView, coordinator: Coordinator) {
        coordinator.bridge.stopWatching()
        view.configuration.userContentController.removeAllScriptMessageHandlers()
    }

    /// Blocks every load that leaves the page. WebKit's content-blocker expressions have no
    /// alternation (`a|b` fails to compile, and the page would load unblocked): one rule a scheme.
    static let offline = #"[{"trigger":{"url-filter":"^https?://"},"action":{"type":"block"}},{"trigger":{"url-filter":"^wss?://"},"action":{"type":"block"}},{"trigger":{"url-filter":"^ftp://"},"action":{"type":"block"}}]"#

    /// The page's `vendetta` API, in the page's own world. Each call waits
    /// for the answer that names its ID.
    static let api = """
        (() => {
          if (window.vendetta) return;
          const handler = window.webkit && window.webkit.messageHandlers && window.webkit.messageHandlers.vendetta;
          if (!handler) return;
          const pending = new Map();
          let next = 0;
          const call = (kind, fields) => new Promise((resolve, reject) => {
            const id = String(++next);
            pending.set(id, { resolve, reject });
            try {
              handler.postMessage(Object.assign({ vendetta: kind, id }, fields));
            } catch (error) {
              pending.delete(id);
              reject(error);
            }
          });
          Object.defineProperty(window, '__vendettaSettle', {
            value(answer) {
              const waiting = pending.get(answer.id);
              if (!waiting) return;
              pending.delete(answer.id);
              if (answer.ok) waiting.resolve(answer.value);
              else waiting.reject(new Error(answer.message || 'Vendetta refused it'));
            },
          });
          const listeners = [];
          Object.defineProperty(window, '__vendettaState', {
            value(value) {
              for (const listener of listeners.slice()) {
                try { listener(value === undefined ? null : value); } catch (error) { console.error(error); }
              }
            },
          });
          const state = Object.freeze({
            onchange(listener) {
              if (typeof listener !== 'function') throw new TypeError('vendetta.state.onchange takes a function');
              listeners.push(listener);
              return () => { const at = listeners.indexOf(listener); if (at >= 0) listeners.splice(at, 1); };
            },
            load: () => call('load', {}),
            save(value) {
              let text;
              try { text = JSON.stringify(value); } catch (error) { return Promise.reject(error); }
              if (text === undefined) return Promise.reject(new TypeError('vendetta.state.save takes a JSON value'));
              return call('save', { value: text });
            },
          });
          Object.defineProperty(window, 'vendetta', {
            value: Object.freeze({ send: (text) => call('send', { text: String(text) }), state }),
            enumerable: true,
          });
        })();
        """

    /// Reports the owner's own taps and key presses from a world the page
    /// cannot reach; the page's handlers run after these capturing listeners.
    /// A touch that scrolls ends in `pointercancel`, so scrolling past a page
    /// in the chat never lets it send.
    /// The owner's taps and keys, in a world of Vendetta's own the page cannot reach. Only
    /// trusted events count; a DEBUG build's scenarios (`MUX_SYNTHETIC_TAPS`) also count the
    /// synthetic ones isim's web engine delivers for its taps.
    static var gestures: String {
        #if DEBUG
        let synthetic = ProcessInfo.processInfo.environment["MUX_SYNTHETIC_TAPS"] != nil
        #else
        let synthetic = false
        #endif
        return gestureScript.replacingOccurrences(of: "TRUSTED_ONLY", with: synthetic ? "false" : "true")
    }

    private static let gestureScript = """
        (() => {
          let last = 0;
          const report = (event) => {
            if (TRUSTED_ONLY && !event.isTrusted) return;
            const now = Date.now();
            if (now - last < 200) return;
            last = now;
            window.webkit.messageHandlers.vendettaGesture.postMessage(1);
          };
          for (const type of ['pointerup', 'click', 'keydown'])
            window.addEventListener(type, report, { capture: true, passive: true });
        })();
        """

    @MainActor
    final class Coordinator: NSObject, WKScriptMessageHandler, WKNavigationDelegate, WKUIDelegate {
        let bridge: PageBridge
        weak var webView: WKWebView?
        var loaded: String?
        var snapshot: (box: CGSize, taken: (UIImage, _ complete: Bool) -> Void)?
        /// When the page read its saved state, which it draws from.
        private var stateRead: ContinuousClock.Instant?
        /// The page asked for its state: until it has it, a picture of it is blank.
        private var stateAsked = false
        /// After the page read its state, how long it has to draw it before its picture
        /// is taken; a page that never asks is taken `longest` after loading.
        static let settle: Duration = .milliseconds(300)
        static let longest: Duration = .seconds(10)

        /// Loaded: its picture once it has drawn, for a preview's thumbnail.
        func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) {
            guard let snapshot else { return }
            let page = bridge.page.page ?? ""
            let loaded = ContinuousClock.now
            Task { @MainActor [weak self, weak webView] in
                while let self, self.stateRead == nil, ContinuousClock.now - loaded < Self.longest {
                    try? await Task.sleep(for: .milliseconds(50))
                }
                try? await Task.sleep(for: Self.settle)
                guard let self, let webView else { return }
                // Taken at the page's own size, then scaled to the box here: the page keeps
                // its phone layout whatever the box.
                // A page that asked for its state and has not had it is drawn without it.
                let complete = !self.stateAsked || self.stateRead != nil
                webView.takeSnapshot(with: WKSnapshotConfiguration()) { image, _ in
                    let picture = image.map { Self.cut($0, to: snapshot.box) }
                    #if DEBUG
                    NSLog(
                        "preview picture %@ %@ after load %@, its state read %@", page, picture == nil ? "failed" : "taken",
                        "\(ContinuousClock.now - loaded)", self.stateRead.map { "\($0 - loaded)" } ?? "never")
                    #endif
                    if let picture { snapshot.taken(picture, complete) }
                }
            }
        }

        /// The picture's top, the box's shape, drawn at the box's size and the screen's scale.
        static func cut(_ image: UIImage, to box: CGSize) -> UIImage {
            guard box.width > 0, box.height > 0, image.size.width > 0 else { return image }
            let scale = box.width / image.size.width
            return UIGraphicsImageRenderer(size: box).image { _ in
                image.draw(in: CGRect(x: 0, y: 0, width: box.width, height: image.size.height * scale))
            }
        }

        init(bridge: PageBridge) {
            self.bridge = bridge
        }

        func userContentController(_ controller: WKUserContentController, didReceive message: WKScriptMessage) {
            // Frames inside the page get nothing.
            guard message.frameInfo.isMainFrame else { return }
            if message.name == PageWebView.gestureHandler {
                if message.world == PageWebView.world { bridge.gesture() }
                return
            }
            let body = message.body
            let reads = (body as? [String: Any])?["vendetta"] as? String == "load"
            if reads { stateAsked = true }
            Task { @MainActor [weak self] in
                guard let self, let answer = await self.bridge.receive(body) else { return }
                if reads, self.stateRead == nil { self.stateRead = .now }
                self.webView?.evaluateJavaScript(
                    "window.__vendettaSettle && window.__vendettaSettle(\(answer.json.serialized()))", completionHandler: nil)
            }
        }

        /// Where a page's link may lead outside it: the web, mail, and calls.
        nonisolated static func opensOutside(_ url: URL?) -> Bool {
            ["http", "https", "mailto", "tel"].contains(url?.scheme?.lowercased() ?? "")
        }

        /// Links never navigate the page away; it stays what the agent wrote. The selector
        /// is named so the method binds where WebKit's handler type has no `@MainActor`, as in isim.
        @objc(webView:decidePolicyForNavigationAction:decisionHandler:)
        func webView(
            _ webView: WKWebView, decidePolicyFor action: WKNavigationAction,
            decisionHandler: @escaping @MainActor (WKNavigationActionPolicy) -> Void
        ) {
            // A link the owner taps, `target="_blank"` or not, opens outside the page, in
            // Safari or the app it names; the page itself never navigates away.
            if action.navigationType == .linkActivated, let url = action.request.url, Self.opensOutside(url) {
                if !bridge.preview { UIApplication.shared.open(url) }
                decisionHandler(.cancel)
                return
            }
            let local = action.request.url.map { $0.scheme == "about" || $0.scheme == "data" } ?? true
            decisionHandler(local || action.navigationType == .other ? .allow : .cancel)
        }

        /// `window.open` from a tap opens the address outside the page, as a link does;
        /// the page never gets a window of its own.
        func webView(
            _ webView: WKWebView, createWebViewWith configuration: WKWebViewConfiguration,
            for action: WKNavigationAction, windowFeatures: WKWindowFeatures
        ) -> WKWebView? {
            if let url = action.request.url, Self.opensOutside(url), !bridge.preview { UIApplication.shared.open(url) }
            return nil
        }
    }
}

/// The tool call in flight, on one line: the tool in ink, then what it was
/// given in mono, then how many other calls are in flight. A done call, the
/// last the agent made as it thinks before the next, is dimmed. With
/// `argument`, what it was given takes that width.
struct CurrentToolLine: View {
    var call: ToolCall
    var others: Int
    /// The argument's width, where the line measured it.
    var argument: CGFloat? = nil

    var body: some View {
        HStack(spacing: 6) {
            ToolIcon(name: call.name, done: call.done, live: true)
            Text(call.name)
                .font(.subheadline.weight(.medium))
                .foregroundStyle(call.done ? Quiet.muted : Quiet.ink)
                .lineLimit(1)
                .fixedSize()
            if let detail = call.detail {
                if let argument {
                    Text(detail).font(Quiet.Fonts.time).foregroundStyle(Quiet.muted).lineLimit(1)
                        .frame(width: argument, alignment: .leading)
                } else {
                    Text(detail).font(Quiet.Fonts.time).foregroundStyle(Quiet.muted).lineLimit(1)
                }
            }
            if others > 0 {
                Text("+\(others)").font(Quiet.Fonts.time).monospacedDigit().foregroundStyle(Quiet.muted).fixedSize()
            }
        }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(
            [call.name, call.detail, call.done ? "done" : nil, others > 0 ? "and \(others) more" : nil].compactMap { $0 }
                .joined(separator: ", "))
        .accessibilityIdentifier("working-tool")
    }
}
