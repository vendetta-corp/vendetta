import SwiftUI
import VendettaKit

/// The files a turn edits, one bordered group: each file's name, its folder, and its lines added and
/// removed. A tap opens the file in Changes; the chevron shows its lines in place.
struct LiveEditCards: View {
    let edits: [WireLiveEdit]
    let link: String?
    /// The files whose lines were opened or closed here: in All they start open.
    @State private var turned: Set<String> = []
    @AppStorage(ChatViewMode.key) private var modeSetting = ChatViewMode.normal.rawValue
    @Environment(\.openURL) private var openURL
    @Environment(\.chatScroll) private var scroll
    @Environment(\.chatRowID) private var rowID

    private struct Row: Identifiable {
        var id: String
        var file: WireEditFile
        var status: WireEditStatus
    }

    private var rows: [Row] {
        edits.flatMap { edit in
            (edit.files ?? []).enumerated().map { Row(id: "\(edit.key)/\($0)", file: $1, status: edit.status) }
        }
    }

    var body: some View {
        let all = modeSetting == ChatViewMode.all.rawValue
        let rows = rows
        let digits = LinesChanged.Digits(rows.map { (Int($0.file.added), Int($0.file.removed)) })
        VStack(alignment: .leading, spacing: 6) {
            if !rows.isEmpty {
                VStack(alignment: .leading, spacing: 0) {
                    ForEach(rows) { row in
                        if row.id != rows.first?.id { Hairline() }
                        LiveEditCard(file: row.file, status: row.status, digits: digits, open: turned.contains(row.id) != all) {
                            Haptics.select()
                            scroll?.openFile?(EditedFile(file: row.file, status: row.status))
                        } toggle: {
                            Haptics.select()
                            scroll?.holdPlace(in: rowID)
                            withAnimation(.quietMotion) { turned.formSymmetricDifference([row.id]) }
                        }
                    }
                }
                .chatCard(Quiet.paper)
            }
            if let link, let url = URL(string: link) {
                Button {
                    openURL(url)
                } label: {
                    HStack(spacing: 4) {
                        Text("Uncommitted changes")
                        Image(systemName: "chevron.right").symbolSize(10, .semibold)
                    }
                    .font(.footnote)
                    .foregroundStyle(Quiet.ink2)
                    .frame(minHeight: 44)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                // Drawn 32 tall, tapped 44.
                .padding(.vertical, -6)
                .accessibilityIdentifier("live-edits-link")
            }
        }
        .accessibilityElement(children: .contain)
    }
}

/// One file's change: its line always, its changed lines once opened.
struct LiveEditCard: View {
    let file: WireEditFile
    let status: WireEditStatus
    let digits: LinesChanged.Digits
    let open: Bool
    let show: () -> Void
    let toggle: () -> Void

    private var name: String { FileChange.name(file.path) }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 0) {
                Button(action: show) {
                    EditedFile(file: file, status: status).line(digits: digits)
                    .padding(.leading, 12)
                    .frame(minHeight: 44)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                // On the line itself: a row's own identifier overrides a container's.
                .accessibilityIdentifier("live-edit-card-\(name)")
                .accessibilityLabel("\(file.path), \(file.added) added, \(file.removed) removed\(status == .applied ? "" : ", \(status.rawValue)")")
                .accessibilityHint("Opens the file in Changes")
                Button(action: toggle) {
                    Image(systemName: "chevron.down")
                        .symbolSize(10, .semibold)
                        .foregroundStyle(Quiet.muted)
                        .rotationEffect(.degrees(open ? 180 : 0))
                        .frame(width: 44, height: 44)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel(open ? "Hide the lines of \(name)" : "Show the lines of \(name)")
                .accessibilityIdentifier("live-edit-lines-\(name)")
            }
            if open {
                Hairline()
                LiveEditLines(file: file)
            }
        }
        .accessibilityElement(children: .contain)
    }

    enum Drawn {
        case hunk(String)
        case line(HunkLine)
    }

    /// The wire's lines (`+`, `-`, space, `@`) as the diff page draws them.
    static func lines(_ lines: [String]) -> [Drawn] {
        lines.enumerated().compactMap { index, line in
            guard let first = line.first else { return .line(HunkLine(index: index, op: .context, text: "")) }
            let rest = String(line.dropFirst())
            switch first {
            case "@": return .hunk(rest.trimmingCharacters(in: .whitespaces))
            case "+": return .line(HunkLine(index: index, op: .added, text: rest))
            case "-": return .line(HunkLine(index: index, op: .removed, text: rest))
            default: return .line(HunkLine(index: index, op: .context, text: rest))
            }
        }
    }
}

/// A file as an edit card holds it: its counts and changed lines, which the chat has
/// whether or not the diff plugin does.
struct EditedFile {
    var file: WireEditFile
    var status: WireEditStatus

    func line(digits: LinesChanged.Digits = .init(), weight: Font.Weight = .regular) -> FileChange {
        FileChange(
            path: file.path, added: Int(file.added), removed: Int(file.removed), dimmed: status == .failed,
            note: status == .pending ? ("Writing", Quiet.ink2) : status == .failed ? ("Failed", Quiet.alarmInk) : nil,
            digits: digits, weight: weight)
    }
}

/// An edit's changed lines.
struct LiveEditLines: View {
    let file: WireEditFile
    private let scale = CodeScale()

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            ForEach(Array(LiveEditCard.lines(file.lines).enumerated()), id: \.offset) { _, line in
                switch line {
                case .hunk(let heading):
                    Text(heading.isEmpty ? "⋯" : heading)
                        .font(scale.font)
                        .foregroundStyle(Quiet.muted)
                        .lineLimit(1)
                        .padding(.horizontal, 12)
                        .padding(.vertical, 2)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .background(lineTint(nil), in: Rectangle())
                case .line(let line):
                    Code(line: line)
                        .padding(.leading, 12)
                        .background(lineTint(line.op), in: Rectangle())
                }
            }
            if file.truncated == true {
                Text(file.new_file == true ? "Start of the new file" : "Start of the change")
                    .font(Quiet.Fonts.meta)
                    .foregroundStyle(Quiet.muted)
                    .padding(.horizontal, 12)
                    .padding(.vertical, 6)
            }
        }
    }
}
