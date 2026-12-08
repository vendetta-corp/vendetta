import SwiftUI
import VendettaKit

/// A pages-folder page opened by name (`page_view`), as the Apps page opens an app in use:
/// the page with its chat beside it on an iPad or a wide window, and on an iPhone the page
/// full screen with the chat folded under it, opening as a sheet. A preview runs with
/// sending and saving off and no chat. The web's `PageScreen` is the same screen.
struct AppPageScreen: View {
    @Environment(AppModel.self) private var model
    let view: PageView
    @State private var opened: Result<PageView.Opened, PageOpenFailure>?
    @State private var chatOpen = false
    /// The chat sheet opens tall enough for the last few messages and the composer.
    @State private var detent: PresentationDetent = .large

    /// The page's chat: `open`'s, else the one messaging named on the route; none in a preview.
    private var chat: String? {
        guard !view.preview, case .success(let page)? = opened else { return nil }
        let topic = page.topic ?? view.topic
        return topic.flatMap { model.listing.topics[$0] == nil ? nil : $0 }
    }

    var body: some View {
        NavigationStack {
            Group {
                switch opened {
                case .success(let page): content(page)
                case .failure(let failure):
                    Label(failure.message, systemImage: "exclamationmark.triangle")
                        .foregroundStyle(Quiet.muted)
                        .frame(maxWidth: .infinity, maxHeight: .infinity)
                        .accessibilityIdentifier("page-view-failed")
                case nil:
                    ProgressView().frame(maxWidth: .infinity, maxHeight: .infinity)
                }
            }
            .background(Quiet.paper)
            .overlay(alignment: .top) { ToastView() }
            .navigationTitle(title)
            .navigationBarTitleDisplayMode(.inline)
            .toolbar { toolbar }
        }
        // Opened again whenever the link comes back before it opened.
        .task(id: model.link == .online) {
            guard model.link == .online, (try? opened?.get()) == nil else { return }
            opened = await model.openPage(named: view.page)
        }
        .onAppear { model.pagesOpen += 1 }
        .onDisappear {
            model.pagesOpen -= 1
            model.pageViewChat = nil
        }
        .onChange(of: showing, initial: true) { _, topic in
            model.pageViewChat = topic
            if let topic { model.markRead(topic) }
        }
        .sheet(isPresented: $chatOpen) { chatSheet }
        .readsAppsPage(model)
    }

    private var title: String {
        if case .success(let page)? = opened { return page.title }
        return PageCard.title(view.page)
    }

    /// The chat read as on screen: beside the page, or as the open sheet.
    private var showing: String? { model.wide || chatOpen ? chat : nil }

    @ViewBuilder
    private func content(_ page: PageView.Opened) -> some View {
        let ref = PageRef(blob: page.blob, title: page.title, page: view.page)
        if let chat, model.wide {
            HStack(spacing: 0) {
                frame(ref)
                Rectangle().fill(Quiet.rule).frame(width: 1)
                NavigationStack { ChatView(topic: chat).id(chat) }
                    .frame(width: 400)
                    .accessibilityIdentifier("page-view-chat")
            }
        } else {
            VStack(spacing: 0) {
                frame(ref)
                if let chat {
                    ChatPeek(topic: chat) {
                        detent = .large
                        chatOpen = true
                    }
                }
            }
        }
    }

    private func frame(_ ref: PageRef) -> some View {
        VStack(spacing: 0) {
            if view.preview {
                Text("Preview: what you do here is not sent or saved")
                    .font(Quiet.Fonts.meta)
                    .foregroundStyle(Quiet.muted)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.horizontal, 16)
                    .padding(.vertical, 8)
                    .accessibilityIdentifier("page-view-preview")
            }
            BlobLoader(blob: ref.loadable) { url, finished in
                ZStack {
                    Color(uiColor: .systemBackground)
                    if let url, let html = try? String(contentsOf: url, encoding: .utf8) {
                        PageWebView(html: html, topic: chat, page: ref, preview: view.preview)
                    } else if finished {
                        Label("Page unavailable", systemImage: "exclamationmark.triangle").foregroundStyle(.secondary)
                    } else {
                        ProgressView()
                    }
                }
            }
            .frame(maxHeight: .infinity)
        }
    }

    @ToolbarContentBuilder
    private var toolbar: some ToolbarContent {
        // No slot at all while it does not show: an empty one draws as a bare circle.
        if let chat, case .success(let page)? = opened, model.isAppInstance(view.page) == false {
            ToolbarItem(placement: .topBarLeading) {
                SaveAsAppButton(page: view.page, title: page.title, topic: chat) {
                    if !model.wide { chatOpen = true }
                }
            }
        }
        // An app in use, or any page, goes on the Home Screen; a preview is no page of the owner's.
        if !view.preview, case .success? = opened {
            ToolbarItem(placement: .topBarTrailing) {
                Menu {
                    HomeScreenButton(page: view.page)
                } label: {
                    Image(systemName: "ellipsis.circle")
                }
                .accessibilityLabel("Page actions")
                .accessibilityIdentifier("page-view-menu")
            }
        }
        ToolbarItem(placement: .confirmationAction) {
            Button("Done") { model.pageViewAsk = nil }.accessibilityIdentifier("page-view-done")
        }
    }

    /// The chat as a sheet: a header of its own (Open Chat, the agent, Hide) over the chat,
    /// whose bar it replaces, so nothing stands between the grabber and the header.
    private var chatSheet: some View {
        VStack(spacing: 0) {
            if let chat {
                ZStack {
                    Text(model.listing.displayName(chat))
                        .font(Quiet.Fonts.label.weight(.semibold))
                        .foregroundStyle(Quiet.ink)
                        .lineLimit(1)
                        .padding(.horizontal, 120)
                    HStack {
                        Button("Open Chat") {
                            chatOpen = false
                            model.pageViewAsk = nil
                            model.show(.topic(chat))
                        }
                        .font(Quiet.Fonts.label.weight(.semibold))
                        .accessibilityIdentifier("page-view-open-chat")
                        Spacer(minLength: 0)
                        Button { chatOpen = false } label: {
                            Image(systemName: "chevron.down").frame(minWidth: 44, minHeight: 44)
                        }
                        .accessibilityLabel("Hide Chat")
                        .accessibilityIdentifier("page-view-hide-chat")
                    }
                }
                .padding(.horizontal, 16)
                .padding(.top, 14)
                .padding(.bottom, 4)
                .background(Quiet.paper)
                // No navigation of its own: the header above stands for the chat's bar.
                ChatView(topic: chat).id(chat)
            }
        }
        .background(Quiet.paper)
        .presentationDetents([.medium, .large], selection: $detent)
        .presentationDragIndicator(.visible)
    }
}

/// An iPhone's chat, folded under the page: its agent and newest line; a tap opens it.
struct ChatPeek: View {
    @Environment(AppModel.self) private var model
    let topic: String
    var open: () -> Void

    var body: some View {
        let info = model.listing.topics[topic]
        let line = info.flatMap { info in model.feed(topic).latest.flatMap { _ in model.rowPreview(topic, state: info.state) } }
        Button(action: open) {
            HStack(spacing: 12) {
                VStack(alignment: .leading, spacing: 2) {
                    Text(model.listing.displayName(topic))
                        .font(Quiet.Fonts.label.weight(.semibold))
                        .foregroundStyle(Quiet.ink)
                    if let line {
                        Text(line)
                            .font(Quiet.Fonts.rowSecondary)
                            .foregroundStyle(Quiet.ink2)
                            .lineLimit(1)
                    }
                }
                Spacer(minLength: 0)
                Image(systemName: "chevron.up").foregroundStyle(Quiet.muted)
            }
            .padding(.horizontal, 16)
            .padding(.vertical, 10)
            .frame(maxWidth: .infinity, minHeight: 52)
            .background(Quiet.paper2)
            .overlay(alignment: .top) { Rectangle().fill(Quiet.rule2).frame(height: 1) }
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityElement(children: .combine)
        .accessibilityLabel("Chat with \(model.listing.displayName(topic))")
        .accessibilityIdentifier("page-view-peek")
    }
}

/// Save as app, for a page with a chat that is no app's instance: puts the ask to make
/// it an app in that chat's composer, never sending it. Its screen reads the Apps page
/// while it shows (`readsAppsPage`); nothing shows until that page has come, as on the web.
struct SaveAsAppButton: View {
    @Environment(AppModel.self) private var model
    let page: String
    let title: String
    let topic: String
    var saved: () -> Void = {}

    var body: some View {
        if model.isAppInstance(page) == false {
            Button {
                model.saveAsApp(page: page, title: title, topic: topic)
                saved()
            } label: {
                Label("Save as App", systemImage: "square.and.arrow.down.on.square")
            }
            .accessibilityIdentifier("page-save-as-app")
        }
    }
}

extension View {
    /// Reads the Apps page while this shows, so Save as app knows the apps in use.
    func readsAppsPage(_ model: AppModel) -> some View {
        onAppear { if let apps = model.appsNavPage { model.openUiPage("apps", apps) } }
            .onDisappear { if let apps = model.appsNavPage { model.closeUiPage("apps", apps) } }
    }
}
