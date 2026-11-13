import ShareQueue
import SwiftUI

/// The share sheet: what is being sent, where it goes, and a caption.
struct ShareView: View {
    @Environment(ShareModel.self) private var model
    @FocusState private var captionFocused: Bool

    var body: some View {
        @Bindable var model = model
        NavigationStack {
            List {
                if !model.items.isEmpty || model.loading > 0 {
                    Section { files }
                }
                if !model.refused.isEmpty {
                    Section {
                        ForEach(model.refused, id: \.self) { Text($0).font(.footnote).foregroundStyle(.red) }
                    }
                }
                Section {
                    TextField("Add a message", text: $model.caption, axis: .vertical)
                        .lineLimit(1...6)
                        .focused($captionFocused)
                }
                Section {
                    destinations
                } header: {
                    Text("Send to")
                } footer: {
                    if model.targets.master == nil && model.targets.recent.isEmpty {
                        Text("Open Muxscope once and its chats show here.")
                    }
                }
            }
            .navigationTitle("Muxscope")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Cancel") { model.cancel() }
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button("Send") { model.send() }
                        .fontWeight(.semibold)
                        .disabled(!model.canSend)
                }
            }
            .safeAreaInset(edge: .bottom) {
                if let message = model.failure ?? model.notice {
                    Text(message)
                        .font(.footnote)
                        .foregroundStyle(model.failure != nil ? Color.red : Color.secondary)
                        .padding(.horizontal, 16)
                        .padding(.vertical, 10)
                        .frame(maxWidth: .infinity)
                        .background(.bar)
                }
            }
        }
    }

    private var files: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 8) {
                ForEach(model.items) { item in
                    VStack(spacing: 4) {
                        Group {
                            if let thumbnail = item.thumbnail {
                                Image(uiImage: thumbnail).resizable().scaledToFill()
                            } else {
                                Image(systemName: item.symbol).font(.title2).foregroundStyle(.secondary)
                            }
                        }
                        .frame(width: 64, height: 64)
                        .background(Color(.secondarySystemBackground))
                        .clipShape(RoundedRectangle(cornerRadius: 8, style: .continuous))
                        Text(item.name).font(.caption2).foregroundStyle(.secondary).lineLimit(1).frame(width: 64)
                    }
                }
                if model.loading > 0 {
                    ProgressView().frame(width: 64, height: 64)
                }
            }
            .padding(.vertical, 4)
        }
    }

    @ViewBuilder
    private var destinations: some View {
        if let master = model.targets.master {
            row(.chat(id: master.id), title: master.title, detail: nil, symbol: "sparkles")
        }
        ForEach(model.targets.recent) { chat in
            row(.chat(id: chat.id), title: chat.title, detail: chat.project, symbol: "bubble.left")
        }
        newChat
    }

    private func row(_ target: ShareTarget, title: String, detail: String?, symbol: String) -> some View {
        Button {
            model.target = target
        } label: {
            HStack(spacing: 12) {
                Image(systemName: symbol).foregroundStyle(.secondary).frame(width: 22)
                VStack(alignment: .leading, spacing: 2) {
                    Text(title).foregroundStyle(.primary).lineLimit(1)
                    if let detail, !detail.isEmpty {
                        Text(detail).font(.footnote).foregroundStyle(.secondary).lineLimit(1)
                    }
                }
                Spacer()
                if model.target == target {
                    Image(systemName: "checkmark").fontWeight(.semibold).foregroundStyle(.tint)
                }
            }
            .contentShape(Rectangle())
        }
        .accessibilityAddTraits(model.target == target ? .isSelected : [])
    }

    /// A new chat, in the project picked from the menu beside it.
    private var newChat: some View {
        let chosenProject: String? = {
            if case .newChat(let project) = model.target { return project }
            return nil
        }()
        let selected: Bool = {
            if case .newChat = model.target { return true }
            return false
        }()
        return HStack(spacing: 12) {
            Button {
                model.target = .newChat(project: chosenProject)
            } label: {
                HStack(spacing: 12) {
                    Image(systemName: "plus.bubble").foregroundStyle(.secondary).frame(width: 22)
                    Text("New chat").foregroundStyle(.primary)
                    Spacer()
                }
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            if !model.targets.projects.isEmpty {
                Menu {
                    Button("Default project") { model.target = .newChat(project: nil) }
                    ForEach(model.targets.projects, id: \.self) { project in
                        Button(project) { model.target = .newChat(project: project) }
                    }
                } label: {
                    Text(chosenProject ?? "Default project").font(.footnote).lineLimit(1)
                }
            }
            if selected {
                Image(systemName: "checkmark").fontWeight(.semibold).foregroundStyle(.tint)
            }
        }
        .accessibilityAddTraits(selected ? .isSelected : [])
    }
}
