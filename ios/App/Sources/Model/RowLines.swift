import Foundation
import Observation
import VendettaKit

/// A chat's newest words, worked out when its newest message, state or current tool changes: rows read them
/// ready and never look into the chat.
struct RowLines: Equatable {
    /// The kit's line for the newest message (`ChatState.rowPreview`): a row's last words.
    var said: String?
    /// What it is doing, else its latest words on one line, for the strip under a page.
    var subtitle = ""
    /// When it was last active (`ChatState.activity`).
    var sinceMs: Int64?

    init() {}

    init(active: Int64?, state: AgentState, tool: CurrentTool?, preview: String? = nil) {
        sinceMs = active
        said = preview
        subtitle = Self.line(state: state, tool: tool, preview: preview)
    }

    private static func line(state: AgentState, tool: CurrentTool?, preview: String?) -> String {
        if state == .running || state == .teamWorking, let call = tool?.call, !call.done {
            return oneLine([call.name, call.detail].compactMap { $0 }.joined(separator: " · "))
        }
        let words = (preview ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        return words.isEmpty ? state.label : oneLine(words)
    }

    /// The text's first lines run together: Markdown marks, fences and runs of blanks gone.
    static func oneLine(_ text: String) -> String {
        // Code fenced off is not a line of prose.
        var fenced = false
        var kept: [String] = []
        for raw in text.split(whereSeparator: \.isNewline) {
            let row = raw.trimmingCharacters(in: .whitespaces)
            if row.hasPrefix("```") {
                fenced.toggle()
            } else if !fenced && !row.isEmpty {
                kept.append(row)
            }
        }
        var line = kept.prefix(2).joined(separator: " · ")
        line = line.replacingOccurrences(of: "**", with: "").replacingOccurrences(of: "`", with: "")
        while line.hasPrefix("#") || line.hasPrefix(">") { line.removeFirst() }
        return String(line.trimmingCharacters(in: .whitespaces).prefix(160))
    }
}

/// One shared tick each minute for every row's time, running only while a screen listing chats shows.
@MainActor
final class MinuteClock {
    /// Runs on each tick: the rows word their wait again.
    var tick: (@MainActor () -> Void)?
    private var task: Task<Void, Never>?
    /// The screens showing rows now.
    private var screens: Set<UUID> = []
    var running: Bool { task != nil }

    /// Screen `id` shows its rows, or no longer does: words them now, then each minute while any shows them.
    func show(_ id: UUID, _ on: Bool) {
        if on { screens.insert(id) } else { screens.remove(id) }
        if on { tick?() }
        guard screens.isEmpty == running else { return }
        task?.cancel()
        task = nil
        guard !screens.isEmpty else { return }
        task = Task { @MainActor [weak self] in
            while !Task.isCancelled {
                let wait = 60 - Date().timeIntervalSince1970.truncatingRemainder(dividingBy: 60)
                try? await Task.sleep(for: .seconds(wait))
                guard !Task.isCancelled else { return }
                self?.tick?()
            }
        }
    }
}
