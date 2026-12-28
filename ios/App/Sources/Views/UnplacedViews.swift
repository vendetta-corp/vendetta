import SwiftUI
import VendettaKit

/// Over the list while messages of the owner's wait whose chat the server doesn't list: no chat shows them.
struct UnplacedBanner: View {
    @Environment(AppModel.self) private var model
    @State private var shown = false

    var body: some View {
        let count = model.unplaced.count
        // The sheet stays through the last one going.
        ZStack {
            if count > 0 {
                Button { shown = true } label: {
                    HStack(spacing: 8) {
                        Image(systemName: "exclamationmark.circle")
                        Text(count == 1 ? "1 message was not confirmed, and its chat isn't listed" : "\(count) messages were not confirmed, and their chats aren't listed")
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

/// Those messages, each to put in a chat or to discard.
struct UnplacedSheet: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss

    /// A message in words: its text, else what it holds.
    static func words(_ message: Message) -> String {
        let text = message.text.trimmingCharacters(in: .whitespacesAndNewlines)
        let files = message.blobs.isEmpty ? "" : message.blobs.count == 1 ? "1 file" : "\(message.blobs.count) files"
        return [text, files].filter { !$0.isEmpty }.joined(separator: " · ")
    }

    var body: some View {
        NavigationStack {
            List {
                Group {
                    Section {
                        ForEach(model.unplaced) { row($0) }
                    } footer: {
                        Text("Vendetta didn't confirm them: an agent may have one all the same. Put each in a chat, or discard it. If Vendetta knows its chat again, a message goes back there and waits for you.")
                    }
                }
                .quietFormRows()
            }
            .quietForm()
            .navigationTitle("Not confirmed")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .confirmationAction) { Button("Done") { dismiss() } }
            }
        }
        .onChange(of: model.unplaced.isEmpty) { _, none in if none { dismiss() } }
    }

    private func row(_ waiting: ChatState.Unplaced) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            if !waiting.chat.isEmpty { Text(waiting.chat).font(Quiet.Fonts.meta).foregroundStyle(Quiet.ink2) }
            Text(Self.words(waiting.message)).lineLimit(6)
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
