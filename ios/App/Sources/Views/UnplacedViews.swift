import SwiftUI
import VendettaKit

/// Over the list while messages of the owner's wait, or drafts are kept, whose chat the server doesn't list: no chat shows them.
struct UnplacedBanner: View {
    @Environment(AppModel.self) private var model
    @State private var shown = false

    static func words(messages: Int, drafts: Int) -> String {
        let count = messages + drafts
        let what = drafts == 0 ? (count == 1 ? "message" : "messages") : messages == 0 ? (count == 1 ? "draft" : "drafts") : "messages and drafts"
        return count == 1 ? "1 \(what) waits, and its chat isn't listed" : "\(count) \(what) wait, and their chats aren't listed"
    }

    var body: some View {
        let (messages, drafts) = (model.unplaced.count, model.lostDrafts.count)
        // The sheet stays through the last one going.
        ZStack {
            if messages + drafts > 0 {
                Button { shown = true } label: {
                    HStack(spacing: 8) {
                        Image(systemName: "exclamationmark.circle")
                        Text(Self.words(messages: messages, drafts: drafts))
                    }
                    .font(Quiet.Fonts.meta)
                    .foregroundStyle(Quiet.alarmInk)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.horizontal, Quiet.Metrics.side)
                    .padding(.vertical, 6)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityHint("Shows what to do with them")
                .accessibilityIdentifier("unplaced-banner")
            }
        }
        .sheet(isPresented: $shown) { UnplacedSheet().environment(model) }
    }
}

/// Those messages and drafts, each to put in a chat or to discard.
struct UnplacedSheet: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss

    /// A message in words: its text, else what it holds.
    static func words(_ message: Message) -> String {
        let text = message.text.trimmingCharacters(in: .whitespacesAndNewlines)
        return words(text, files: message.blobs.count)
    }

    static func words(_ text: String, files: Int) -> String {
        let count = files == 0 ? "" : files == 1 ? "1 file" : "\(files) files"
        return [text.trimmingCharacters(in: .whitespacesAndNewlines), count].filter { !$0.isEmpty }.joined(separator: " · ")
    }

    var body: some View {
        NavigationStack {
            List {
                Group {
                    if !model.unplaced.isEmpty {
                        Section {
                            ForEach(model.unplaced) { row($0) }
                        } footer: {
                            Text("Put each in a chat, or discard it. One not sent goes by itself once its chat is listed. One not confirmed may have reached an agent all the same, and waits for you there.")
                        }
                    }
                    if !model.lostDrafts.isEmpty {
                        Section {
                            ForEach(model.lostDrafts) { row($0) }
                        } header: {
                            ListLabel("Drafts")
                        } footer: {
                            Text("Put each in a chat's message box, or discard it. Nothing is sent until you send it.")
                        }
                    }
                }
                .quietFormRows()
            }
            .quietForm()
            .navigationTitle("Without a chat")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .confirmationAction) { Button("Done") { dismiss() } }
            }
        }
        .onChange(of: model.unplaced.isEmpty && model.lostDrafts.isEmpty) { _, none in if none { dismiss() } }
    }

    private func row(_ draft: AppModel.LostDraft) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(Self.words(draft.text, files: draft.files)).lineLimit(6)
            HStack(spacing: 20) {
                Button("Put in a chat…") {
                    model.closeCovers { model.forwardAsk = ForwardAsk(draft: Self.words(draft.text, files: draft.files), lost: draft.id) }
                }
                .accessibilityIdentifier("draft-put-\(draft.id)")
                Button("Discard", role: .destructive) { model.discard(draft: draft.id) }
                    .accessibilityIdentifier("draft-discard-\(draft.id)")
                Spacer(minLength: 0)
            }
            .buttonStyle(.borderless)
        }
        .padding(.vertical, 4)
    }

    private func row(_ waiting: ChatState.Unplaced) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            if !waiting.chat.isEmpty { Text(waiting.chat).font(Quiet.Fonts.meta).foregroundStyle(Quiet.ink2) }
            Text(Self.words(waiting.message)).lineLimit(6)
            Text(waiting.message.isHeld ? "Not sent" : "Not confirmed").font(Quiet.Fonts.meta).foregroundStyle(Quiet.muted)
            HStack(spacing: 20) {
                Button("Put in a chat…") {
                    model.closeCovers { model.forwardAsk = ForwardAsk(draft: "", message: waiting.message) }
                }
                .accessibilityIdentifier("unplaced-put-\(waiting.id)")
                Button("Discard", role: .destructive) { model.discard(waiting.message) }
                    .accessibilityIdentifier("unplaced-discard-\(waiting.id)")
                Spacer(minLength: 0)
            }
            .buttonStyle(.borderless)
        }
        .padding(.vertical, 4)
    }
}
