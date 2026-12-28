import SwiftUI
import UIKit
import VendettaKit

/// The room between a chat's title and its message box, which its messages have, and a list that opens above the
/// box. What else stands there keeps its place while a row of the list still fits, then gives way, one part after
/// another; the list takes what is left, so nothing goes beneath the title. On a phone's side it gives way to the
/// messages too. What is typed in stands: the message box makes room for a search, and a search for the message.
@MainActor @Observable
final class PickerSpace {
    /// What stands between the title and the box, in the order it gives way.
    enum Part: Int, CaseIterable {
        /// The chat's bars above the message box.
        case bars
        /// The message box's top edge: what its agent does.
        case strip
        /// The bars under the title, the pinned pages among them.
        case titled
        /// The search in the chat.
        case search
        /// The reply quote and the attachments, in the message box.
        case attached
    }

    /// One row, the least that shows of the messages or a list before anything gives way to them.
    static let row: CGFloat = 44

    /// The chat's place on the screen, from the line under its title down to the keyboard (`ChatPlace`).
    var place = CGRect.zero
    /// The top of the message box's text, where a list stands.
    var box: CGFloat?
    /// Something can be written: neither a call nor a note stands in the box's place.
    var written = true
    /// The search in the chat is being typed in.
    var searching = false
    /// A voice note is being recorded in the box.
    var recording = false
    /// How tall each part stands, or would while it is out of the way.
    private var heights: [Part: CGFloat] = [:]
    /// The open list.
    private var list: UUID?

    /// The message box and one row are all that fits: a phone on its side with its keyboard up.
    var short: Bool { place.height > 0 && place.height < 200 }

    /// How tall the text being written may stand in so little room, over 4 points, under 4, and 4 under the box:
    /// an open list keeps its row, and else the message's quote and attachments their place. All else, an open
    /// search too, makes room as it grows.
    var text: CGFloat { short ? place.height - (list == nil ? heights[.attached] ?? 0 : Self.row) - 12 : .infinity }

    /// A search typed in so little room has the place of the box, and of a call or a note there: the messages move
    /// there to what it finds. A voice note being recorded stays in view: at its limit it is sent.
    var boxGivesWay: Bool { short && searching && !recording }

    func givesWay(_ part: Part) -> Bool {
        guard list != nil || short, let least = least(by: part), let room = room(from: part) else { return false }
        return room < least
    }

    /// The least room a part leaves before it gives way; nil while it never does.
    private func least(by part: Part) -> CGFloat? {
        switch part {
        case .bars, .strip, .titled: Self.row
        case .search: searching ? nil : Self.row
        // The message's own: without a list it stands wherever it fits.
        case .attached: list == nil ? 0 : Self.row
        }
    }

    /// How tall the list may be, at most `most`.
    func height(most: CGFloat) -> CGFloat {
        let first = Part.allCases.first { !givesWay($0) }
        guard let room = room(from: first) else { return most }
        return min(most, max(0, room))
    }

    /// What is left with every part before `part` out of the way, all of them without one. A search typed in stands
    /// all the same, and the box takes nothing while it is out of the way, nor do the parts in it.
    private func room(from part: Part?) -> CGFloat? {
        guard let foot = boxGivesWay ? place.maxY : written ? box : nil else { return nil }
        let standing = Part.allCases.filter {
            switch $0 {
            case .search where searching: true
            case .strip where boxGivesWay, .attached where boxGivesWay: false
            default: $0.rawValue >= part?.rawValue ?? .max
            }
        }
        return foot - place.minY - standing.reduce(0) { $0 + (heights[$1] ?? 0) }
    }

    func measured(_ part: Part, _ height: CGFloat) {
        if heights[part] != height { heights[part] = height }
    }

    func opened(_ list: UUID) { self.list = list }

    /// The list closed, unless another has opened since.
    func closed(_ list: UUID) {
        if self.list == list { self.list = nil }
    }
}

private struct PickerSpaceKey: EnvironmentKey {
    static let defaultValue: PickerSpace? = nil
}

extension EnvironmentValues {
    /// The open chat's; nil outside one.
    var pickerSpace: PickerSpace? {
        get { self[PickerSpaceKey.self] }
        set { self[PickerSpaceKey.self] = newValue }
    }
}

/// Lays its content out at the content's own height and takes up no more than `most` of it.
private struct OwnHeight: Layout {
    var most: CGFloat

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let own = subviews.map { $0.sizeThatFits(ProposedViewSize(width: proposal.width, height: nil)) }
        return CGSize(width: own.map(\.width).max() ?? 0, height: min(most, own.map(\.height).max() ?? 0))
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        for view in subviews { view.place(at: bounds.origin, proposal: ProposedViewSize(width: bounds.width, height: nil)) }
    }
}

/// Holds a list above the message box to the room there is, `most` tall at most; without one, a
/// message, which stands at its own height.
struct PickerRoom: ViewModifier {
    @Environment(\.pickerSpace) private var space
    var most: CGFloat?
    @State private var list = UUID()

    func body(content: Content) -> some View {
        let room = space?.height(most: most ?? .infinity) ?? most ?? .infinity
        VStack(spacing: 0) {
            if most != nil {
                // With no room at all it isn't there: SwiftUI would stretch its scroll view under the title.
                if room > 0 { content.frame(maxHeight: room) }
            } else {
                OwnHeight(most: room) { content }.clipped()
            }
        }
        .onAppear { space?.opened(list) }
        .onDisappear { space?.closed(list) }
    }
}

/// Tells `PickerSpace` the chat's place, its top and its height alone: a swipe back moves the chat sideways with the
/// finger, and to say so would lay the message box and its bars out again at each step.
struct ChatPlace: ViewModifier {
    var space: PickerSpace

    func body(content: Content) -> some View {
        content.onGeometryChange(for: CGRect.self) {
            let frame = $0.frame(in: .global)
            return CGRect(x: 0, y: frame.minY + Quiet.Metrics.hairline, width: 0, height: frame.height - Quiet.Metrics.hairline)
        } action: { space.place = $0 }
    }
}

/// Stands between a chat's title and its message box, and gives way as `PickerSpace` says.
struct GivesWay: ViewModifier {
    var part: PickerSpace.Part
    var space: PickerSpace?
    /// As it goes out of the way.
    var gone: () -> Void = {}

    func body(content: Content) -> some View {
        let away = space?.givesWay(part) ?? false
        // It keeps its own height out of the way, so what it reports is always that.
        OwnHeight(most: .infinity) {
            content.onGeometryChange(for: CGFloat.self) { $0.size.height } action: { space?.measured(part, $0) }
        }
        .modifier(Aside(away: away))
        .onChange(of: away) { if away { gone() } }
    }
}

/// The message box and what stands in its place, which give way as `PickerSpace` says.
struct BoxGivesWay: ViewModifier {
    var space: PickerSpace

    func body(content: Content) -> some View { content.modifier(Aside(away: space.boxGivesWay)) }
}

/// Takes no room while it is out of the way, and keeps what it holds; else it changes nothing.
private struct Aside: ViewModifier {
    var away: Bool

    func body(content: Content) -> some View {
        content
            .frame(height: away ? 0 : nil, alignment: .top)
            // VoiceOver leaves out what is clear too. `accessibilityHidden(false)` would bring back what hides within.
            .opacity(away ? 0 : 1)
            .allowsHitTesting(!away)
    }
}

/// Agents and tasks matching the @ word being typed, the chat's project's agents first.
struct MentionPicker: View {
    @Environment(AppModel.self) private var model
    /// The chat it is typed in: a shared one lists its people first.
    var topic: String? = nil
    var term: String
    /// The message's photos, listed first.
    var photos: [(number: Int, preview: UIImage?)] = []
    var pick: (Mention) -> Void
    @State private var worked = WorkedOut<Asked, [Mention]>()

    /// What the matches come from.
    private struct Asked: Equatable {
        var chats: Listing.Shown, history: [HistoryEntry], tasks: TaskList?, people: [WireNotePerson]
        var topic: String?, term: String
    }

    var body: some View {
        let pictures = photos.filter { Mention.photo($0.number).matches(term) }
        let asked = Asked(
            chats: model.listing.shown, history: model.history, tasks: model.tasks, people: model.people(of: topic),
            topic: topic, term: term)
        let matches = worked(asked) { model.mentionChoices(topic: $0.topic, term: $0.term) }
        let none = matches.isEmpty && pictures.isEmpty
        VStack(spacing: 0) {
            if none {
                Text(term.isEmpty ? "No one to mention" : "Nothing matches “\(term)”")
                    .font(.footnote).foregroundStyle(Quiet.ink2)
                    .frame(maxWidth: .infinity, minHeight: PickerSpace.row)
            } else {
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 0) {
                        ForEach(pictures, id: \.number) { photo in
                            let mention = Mention.photo(photo.number)
                            Button { pick(mention) } label: {
                                HStack(spacing: 10) {
                                    Group {
                                        if let preview = photo.preview {
                                            Image(uiImage: preview).resizable().scaledToFill()
                                        } else {
                                            Image(systemName: "photo").foregroundStyle(Quiet.ink2)
                                        }
                                    }
                                    .frame(width: 28, height: 28)
                                    .clipShape(RoundedRectangle(cornerRadius: 4))
                                    Text(mention.name).secondFont(.medium).lineLimit(1)
                                    Spacer(minLength: 0)
                                }
                                .padding(.horizontal, 12)
                                .frame(minHeight: 44)
                                .contentShape(Rectangle())
                            }
                            .buttonStyle(.plain)
                            .accessibilityLabel(mention.name)
                            .accessibilityHint("Names this attached photo for the agent")
                            .accessibilityIdentifier("mention-photo-\(photo.number)")
                        }
                        ForEach(matches, id: \.kindAndId) { mention in
                            Button { pick(mention) } label: {
                                HStack(spacing: 10) {
                                    Image(systemName: mention.symbol)
                                        .foregroundStyle(mention.kind == .person ? AnyShapeStyle(Quiet.ink2) : AnyShapeStyle(Quiet.mine))
                                        .frame(width: 24)
                                    VStack(alignment: .leading, spacing: 1) {
                                        Text(mention.name).secondFont(.medium).lineLimit(1)
                                        if !mention.detail.isEmpty {
                                            Text(mention.detail).font(.caption).foregroundStyle(Quiet.ink2).lineLimit(1)
                                        }
                                    }
                                    Spacer(minLength: 0)
                                }
                                .padding(.horizontal, 14)
                                .frame(minHeight: 44)
                                .contentShape(Rectangle())
                            }
                            .buttonStyle(.plain)
                            .accessibilityHint(mention.hint)
                            .accessibilityIdentifier("mention-\(mention.kind.rawValue)-\(mention.id)")
                        }
                    }
                }
                // Another word's list opens at its first match, wherever this one was scrolled.
                .id(term)
            }
        }
        .modifier(PickerRoom(most: none ? nil : 220))
        .overlay(alignment: .bottom) { Hairline() }
        .task {
            // Chats' conversation keys come from history; tasks from the hub.
            if model.history.isEmpty { await model.refreshHistory() }
            if model.tasks == nil && model.state.personalHub { model.refreshTasks() }
        }
        .accessibilityIdentifier("mention-picker")
    }
}

extension Mention {
    var kindAndId: String { "\(kind.rawValue):\(id)" }

    var symbol: String {
        switch kind {
        case .person: "person.fill"
        case .agent: "person.crop.circle"
        case .task: "checklist"
        case .photo: "photo"
        }
    }

    var hint: String {
        switch kind {
        case .person: "Writes a note to this person; the agent won't see it"
        case .agent: "Mentions this agent"
        case .task: "Mentions this task"
        case .photo: "Names this attached photo for the agent"
        }
    }
}

/// Over the text while the draft names a person: only people see it,
/// and why it cannot go yet when it carries what a note does not.
struct NoteWarning: View {
    var blocked: String?
    /// Beside the text, where one row is all the box may be: in its two lines what keeps it from going, if anything does.
    var beside = false

    static let besideWidth: CGFloat = 280
    /// As large as two lines are in one row.
    static let besideSize = DynamicTypeSize.xxLarge

    var body: some View {
        VStack(alignment: .leading, spacing: 2) {
            if !beside || blocked == nil {
                Label(Mention.noteWarning, systemImage: "person.2")
                    .accessibilityIdentifier("note-warning")
            }
            if let blocked {
                Text(blocked)
                    .foregroundStyle(Quiet.ink2)
                    .accessibilityIdentifier("note-blocked")
            }
        }
        .font(Quiet.Fonts.meta)
        .foregroundStyle(Quiet.muted)
        .lineLimit(beside ? 2 : nil)
        .dynamicTypeSize(...(beside ? Self.besideSize : .accessibility5))
        .frame(width: beside ? Self.besideWidth : nil, alignment: .leading)
        .frame(maxWidth: beside ? nil : .infinity, minHeight: beside ? PickerSpace.row : nil, alignment: .leading)
        .padding(.horizontal, beside ? 0 : 14)
        .padding(.top, beside ? 0 : 10)
        .accessibilityElement(children: .combine)
    }
}

/// An attached photo open in the editor, by its place among the attachments.
struct EditingPhoto: Identifiable {
    var index: Int
    var id: Int { index }
}

extension View {
    /// Opens the attached photo `editing` names in the photo editor; Done puts
    /// the edited photo in its place, so `@Photo` references to it stay.
    func editsPhotos(_ attachments: Binding<[OutgoingAttachment]>, editing: Binding<EditingPhoto?>) -> some View {
        modifier(PhotoEditing(attachments: attachments, editing: editing))
    }
}

private struct PhotoEditing: ViewModifier {
    @Environment(AppModel.self) private var model
    @Binding var attachments: [OutgoingAttachment]
    @Binding var editing: EditingPhoto?

    func body(content: Content) -> some View {
        content.fullScreenCover(item: $editing) { editing in
            if attachments.indices.contains(editing.index), let image = UIImage(data: attachments[editing.index].data) {
                PhotoEditor(image: image, photo: DraftAttachments.fingerprint([attachments[editing.index]])[0]) { edited in replace(editing.index, with: edited) }
                    .environment(model)
            }
        }
    }

    private func replace(_ index: Int, with image: UIImage) {
        guard attachments.indices.contains(index), attachments[index].kind == .photo else { return }
        do {
            attachments[index] = try PhotoPreparation.jpeg(from: image)
        } catch {
            model.toast = .init(text: error.localizedDescription, isError: true)
        }
    }
}

/// The slash commands the chat's agent runs, as their name is typed after a
/// `/`; picking one fills it in, ready for what it takes.
struct CommandPicker: View {
    @Environment(AppModel.self) private var model
    var topic: String
    var query: String
    var pick: (SlashCommand) -> Void

    /// Loading, or with something matching; nothing shows after a failure.
    static func shows(_ commands: AppModel.SlashCommands?, _ query: String) -> Bool {
        switch commands {
        case nil, .loading: true
        case .loaded(let all, _): !SlashCommand.matching(query, in: all).isEmpty
        case .failed: false
        }
    }

    var body: some View {
        let loaded: [SlashCommand]? = if case .loaded(let all, _) = model.slashCommands(topic: topic) { all } else { nil }
        VStack(spacing: 0) {
            if let all = loaded {
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 0) {
                        ForEach(SlashCommand.matching(query, in: all)) { command in
                            Button { pick(command) } label: { row(command) }
                                .buttonStyle(.plain)
                                .accessibilityLabel([command.name, command.hint, command.description].compactMap { $0 }
                                    .filter { !$0.isEmpty }.joined(separator: ", "))
                                .accessibilityHint("Fills in this command")
                        }
                    }
                }
            } else {
                HStack(spacing: 8) {
                    ProgressView()
                    Text("Loading commands…").font(.footnote).foregroundStyle(Quiet.ink2)
                }
                .frame(maxWidth: .infinity, minHeight: PickerSpace.row)
            }
        }
        .modifier(PickerRoom(most: loaded == nil ? nil : 250))
        .overlay(alignment: .bottom) { Hairline() }
        .task(id: topic) { model.loadSlashCommands(topic: topic) }
        .accessibilityIdentifier("command-picker")
    }

    private func row(_ command: SlashCommand) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            HStack(spacing: 6) {
                // One line that takes what the badge leaves; a long hint gives way first.
                (name(command) + Text(command.hint.map { "  " + $0 } ?? "").font(.caption).foregroundColor(Quiet.ink2))
                    .secondFont()
                    .lineLimit(1)
                    .frame(maxWidth: .infinity, alignment: .leading)
                if let label = command.sourceLabel {
                    Text(label)
                        .font(.caption.weight(.medium))
                        .foregroundStyle(Quiet.ink2)
                        .padding(.horizontal, 6)
                        .padding(.vertical, 2)
                        .background(Quiet.paper3, in: RoundedRectangle(cornerRadius: Quiet.Metrics.chipRadius))
                }
            }
            if !command.description.isEmpty {
                Text(command.description).font(.caption).foregroundStyle(Quiet.ink2).lineLimit(1)
            }
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 6)
        .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
        .contentShape(Rectangle())
    }

    /// `/name`, the part typed in bold.
    private func name(_ command: SlashCommand) -> Text {
        guard let range = command.matched(query) else { return Text("/" + command.name) }
        let name = command.name
        return Text("/" + name[..<range.lowerBound]) + Text(name[range]).bold() + Text(name[range.upperBound...])
    }
}

struct AttachmentTray: View {
    @Environment(AppModel.self) private var model
    @Environment(\.pickerSpace) private var space
    @Binding var attachments: [OutgoingAttachment]
    /// A tap on a photo: opens it to edit.
    var edit: ((Int) -> Void)? = nil
    /// After an attachment was removed, at its index.
    var removed: ((Int) -> Void)? = nil

    var body: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 8) {
                ForEach(Array(attachments.enumerated()), id: \.offset) { index, attachment in
                    // Over so low a chip Remove would leave no place to open it: it stands beside it, as a quote's does.
                    let laid = short ? AnyLayout(HStackLayout(spacing: 0)) : AnyLayout(ZStackLayout(alignment: .topTrailing))
                    laid {
                        chip(attachment)
                            .frame(width: 64, height: tall)
                            .background(Quiet.paper3)
                            .clipShape(RoundedRectangle(cornerRadius: Quiet.Metrics.insetRadius))
                            .contentShape(Rectangle())
                            .onTapGesture {
                                guard attachment.kind == .photo, let edit else { return }
                                Haptics.select()
                                edit(index)
                            }
                            .accessibilityElement(children: .ignore)
                            .accessibilityLabel(attachment.kind == .photo ? "Photo \(index + 1)" : attachment.fileName ?? "Attachment")
                            .accessibilityHint(attachment.kind == .photo && edit != nil ? "Opens it to draw on, crop, or turn" : "")
                            .accessibilityAddTraits(attachment.kind == .photo && edit != nil ? .isButton : [])
                            .accessibilityIdentifier("attachment-\(index)")
                        Button {
                            Staging.remove(attachments[index].file)
                            attachments.remove(at: index)
                            removed?(index)
                        } label: {
                            if short {
                                Image(systemName: "xmark").font(.system(size: 13, weight: .semibold)).foregroundStyle(Quiet.ink2)
                                    .frame(width: 36, height: tall)
                                    .contentShape(Rectangle())
                            } else {
                                Image(systemName: "xmark")
                                    .font(.system(size: 11, weight: .semibold))
                                    .foregroundStyle(.white)
                                    .frame(width: 20, height: 20)
                                    .background(Color.black.opacity(0.6), in: RoundedRectangle(cornerRadius: 4))
                                    .padding(4)
                                    // Drawn small, hit as large as a finger.
                                    .contentShape(Rectangle().inset(by: -10))
                            }
                        }
                        .buttonStyle(.plain)
                        .accessibilityLabel("Remove attachment")
                    }
                }
                // A video converting or a file copying, until it joins them.
                ForEach(0..<model.preparing, id: \.self) { _ in
                    VStack(spacing: short ? 0 : 4) {
                        ProgressView().controlSize(.small)
                        Text("Preparing").font(.caption).foregroundStyle(Quiet.muted)
                    }
                    .frame(width: 64, height: tall)
                    .background(Quiet.paper3)
                    .clipShape(RoundedRectangle(cornerRadius: Quiet.Metrics.insetRadius))
                    .accessibilityElement(children: .combine)
                    .accessibilityIdentifier("attachment-preparing")
                }
            }
            .padding(.horizontal, 14)
            .padding(.top, short ? 2 : 12)
        }
    }

    /// The message box is one row: a chip is too.
    private var short: Bool { space?.short == true }
    private var tall: CGFloat { short ? 36 : 64 }

    @ViewBuilder
    private func chip(_ attachment: OutgoingAttachment) -> some View {
        if attachment.kind == .photo, let image = attachment.preview {
            Image(uiImage: image).resizable().scaledToFill()
        } else if attachment.kind == .video {
            VStack(spacing: short ? 0 : 4) {
                if !short || attachment.durationMs == nil { Image(systemName: "video.fill").font(.title2) }
                if let ms = attachment.durationMs {
                    Text(MarkFormat.duration(ms)).font(.caption).monospacedDigit()
                }
            }
            .foregroundStyle(Quiet.ink2)
            .accessibilityLabel("Video")
        } else {
            VStack(spacing: 4) {
                if !short { Image(systemName: "doc.fill").font(.title2) }
                Text(attachment.fileName ?? "File").font(.caption).lineLimit(2)
            }
            .padding(6)
        }
    }
}

struct CameraPicker: UIViewControllerRepresentable {
    var picked: (UIImage) -> Void
    @Environment(\.dismiss) private var dismiss

    func makeUIViewController(context: Context) -> UIImagePickerController {
        let picker = UIImagePickerController()
        picker.sourceType = .camera
        picker.delegate = context.coordinator
        return picker
    }

    func updateUIViewController(_ controller: UIImagePickerController, context: Context) {}

    func makeCoordinator() -> Coordinator { Coordinator(self) }

    final class Coordinator: NSObject, UIImagePickerControllerDelegate, UINavigationControllerDelegate {
        let parent: CameraPicker
        init(_ parent: CameraPicker) { self.parent = parent }

        func imagePickerController(
            _ picker: UIImagePickerController, didFinishPickingMediaWithInfo info: [UIImagePickerController.InfoKey: Any]
        ) {
            if let image = info[.originalImage] as? UIImage { parent.picked(image) }
            parent.dismiss()
        }

        func imagePickerControllerDidCancel(_ picker: UIImagePickerController) { parent.dismiss() }
    }
}

/// Talking with the agent instead of typing.
struct VoiceModeButton: View {
    @Environment(AppModel.self) private var model
    let topic: String?

    var body: some View {
        Button {
            Haptics.select()
            model.startVoiceMode(topic: topic)
        } label: {
            Image(systemName: "waveform")
                .font(.system(size: 16, weight: .medium))
                .foregroundStyle(Quiet.ink2)
                .frame(width: 40, height: 44)
                .tapArea(sides: 2)
        }
        .buttonStyle(.plain)
        .accessibilityLabel("Voice")
        .accessibilityHint("Talk with the agent and hear its replies")
        .accessibilityIdentifier("voice-mode")
    }
}
