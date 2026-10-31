import MuxscopeKit
import Observation
import SwiftUI

/// The terminal screens the canvas shows, read about once a second for the
/// windows in view. Each window watches its own chat's slot, so a change
/// redraws only that window.
@MainActor
final class ScreenFeed {
    private var store = ScreenStore()
    private var slots: [String: ScreenSlot] = [:]

    func slot(_ topic: String) -> ScreenSlot {
        if let slot = slots[topic] { return slot }
        let slot = ScreenSlot()
        slots[topic] = slot
        return slot
    }

    /// The `screens` request for these chats, with each hash last read.
    func request(_ topics: [String]) -> JSON { store.request(topics) }

    func apply(_ replies: [Screen]) {
        for topic in store.apply(replies) { slot(topic).screen = store[topic] }
    }

    /// Forgets the chats no longer on the board.
    func keep(_ topics: Set<String>) {
        store.keep(topics)
        for topic in slots.keys where !topics.contains(topic) { slots[topic]?.screen = nil }
    }

    func clear() { keep([]) }
}

/// One chat's latest screen, and its rows styled for the theme once per screen.
@MainActor
@Observable
final class ScreenSlot {
    var screen: Screen? {
        didSet { styled = [:] }
    }
    @ObservationIgnored private var styled: [Bool: [ScreenRow]] = [:]

    /// Its rows, each run in its palette's style; the screen's text is only ever shown.
    func rows(dark: Bool) -> [ScreenRow] {
        if let rows = styled[dark] { return rows }
        let palette = dark ? TermPalette.dark : TermPalette.light
        let rows = (screen?.lines ?? []).map { line in
            var text = AttributedString()
            var fills: [ScreenRow.Fill] = []
            var column = 0
            for run in line where !run.t.isEmpty {
                var piece = AttributedString(run.t)
                let style = palette.style(run)
                let width = TermWidth.columns(run.t)
                if let fg = style.fg { piece.foregroundColor = Color(fg) }
                if let bg = style.bg { fills.append(ScreenRow.Fill(column: column, width: width, color: Color(bg))) }
                column += width
                switch (style.bold, style.italic) {
                case (true, true): piece.inlinePresentationIntent = [.stronglyEmphasized, .emphasized]
                case (true, false): piece.inlinePresentationIntent = .stronglyEmphasized
                case (false, true): piece.inlinePresentationIntent = .emphasized
                case (false, false): break
                }
                if style.underline { piece.underlineStyle = .single }
                text += piece
            }
            return ScreenRow(text: text, fills: fills)
        }
        styled[dark] = rows
        return rows
    }
}

/// A screen row: its styled text, and the runs with a background of their
/// own, by column, drawn behind it.
struct ScreenRow {
    struct Fill {
        var column: Int
        var width: Int
        var color: Color
    }

    var text: AttributedString
    var fills: [Fill]
}

extension Color {
    init(_ color: TermColor) {
        self.init(red: Double(color.r) / 255, green: Double(color.g) / 255, blue: Double(color.b) / 255)
    }
}
