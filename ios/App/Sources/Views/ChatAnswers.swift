import SwiftUI
import UIKit

/// The answers of a request in a chat, held still as `AnswerGuard` does: since they were first drawn, their request
/// changed, or the chat moved them on the screen by itself. The reader's scrolling holds none. Nil holds nothing.
struct ChatAnswers<Answers: View>: View {
    let request: String?
    let answers: Answers
    @Environment(\.chatScroll) private var scroll
    @Environment(\.chatRowID) private var row

    init(request: String?, @ViewBuilder answers: () -> Answers) {
        self.request = request
        self.answers = answers()
    }

    var body: some View {
        // Further than a card is tall, so no move within it undoes one of the chat's.
        let shifted = CGFloat(row.flatMap { scroll?.answers.shifts[$0] } ?? 0) * AnswerRows.shift
        AnswerGuard(request: request) { answers }
            .environment(\.cardsTop, shifted)
            .environment(\.answerStands, scroll?.answers.stands)
    }
}

/// How often the rows with answers came to stand somewhere else without the reader scrolling them there.
@MainActor @Observable final class AnswerRows {
    /// What a shift adds to where the answers stand in their row.
    static let shift: CGFloat = 100_000
    /// By row, of those the chat still asks in.
    private(set) var shifts: [String: Int] = [:]
    @ObservationIgnored let stands = AnswerStands()
    /// Where each last stood; none for one out of sight.
    @ObservationIgnored private var places: [String: CGFloat] = [:]

    /// How far below the top of `row` its answers begin, once they take a press where it stands now.
    func ready(in row: String) -> CGFloat? {
        let top = stands.ready[row].map { $0.place - CGFloat(shifts[row] ?? 0) * Self.shift }
        return top.flatMap { (0..<Self.shift).contains($0) ? $0 : nil }
    }

    /// The list placed its rows. `place` says where one in sight stands, the reader's own scrolling taken out;
    /// `reading` that the reader scrolls now, which alone explains one coming into sight.
    func placed(_ rows: Set<String>, reading: Bool, _ place: (String) -> CGFloat?) {
        // One that stops asking is forgotten, and where the answers stood with it: asked again, they wait again.
        if shifts.keys.contains(where: { !rows.contains($0) }) {
            shifts = shifts.filter { rows.contains($0.key) }
            stands.ready = stands.ready.filter { rows.contains($0.key) }
        }
        var now: [String: CGFloat] = [:]
        for row in rows {
            guard let at = place(row) else { continue }
            now[row] = at
            if places[row].map({ abs($0 - at) >= 1 }) ?? !reading { shifts[row, default: 0] += 1 }
        }
        places = now
    }
}

extension ChatScroll {
    /// The reader's drag or its glide. A finger that only rests on the list moves nothing.
    var reading: Bool { view.map { $0.isDragging || $0.isDecelerating } ?? false }

    /// The rows whose answers take a press and are all in sight, from their top to the row's end: between the bars,
    /// the message box and its keyboard, with nothing over the chat.
    var asksInSight: [String] {
        guard let view, !covered, onTop else { return [] }
        let shown = view.bounds.inset(by: view.adjustedContentInset)
        return asks.filter { row in
            guard let top = answers.ready(in: row), let frame = layout.frame(of: row) else { return false }
            return frame.minY + top >= shown.minY - 1 && frame.maxY <= shown.maxY + 1
        }
    }

    /// Whether the list is on the screen the window presents last: no sheet, dialog or picture stands over it.
    private var onTop: Bool {
        guard let view, var top = view.window?.rootViewController else { return false }
        while let next = top.presentedViewController { top = next }
        return top.viewIfLoaded.map(view.isDescendant(of:)) ?? false
    }

    func placedAnswers() {
        guard let view else { return }
        let shown = view.bounds.inset(by: view.adjustedContentInset)
        answers.placed(asks, reading: reading) { row in
            guard let frame = layout.frame(of: row), frame.intersects(shown) else { return nil }
            return frame.minY - view.contentOffset.y + readerMoved
        }
    }

    /// How much grew below a request in sight since the chat last came to its end: it rests that far short of the
    /// end, so the request stays where it is. None once no request is in sight. Asked as the list places its rows (`ChatLayout.grown`).
    func grown(room: CGFloat) -> CGFloat {
        let growth = kept.flatMap { kept in layout.below(kept.id).map { max($0 - kept.below, 0) } } ?? 0
        // Scrolled up, nothing under the reader moves.
        guard following else { return growth }
        guard !asks.isEmpty, let id = layout.ids.last(where: { asks.contains($0) && (layout.below($0) ?? room) - growth < room }),
            let below = layout.below(id)
        else {
            kept = nil
            return 0
        }
        if id != kept?.id {
            // Only once what is below it has its height: settling is not growing.
            guard kept != nil || layout.measuredBelow(id) else { return 0 }
            kept = (id, below - growth)
        }
        return growth
    }

    /// At the very end again, whatever grew: what grows from now on counts anew.
    func reachedEnd() {
        kept = nil
        written = 0
        layout.grown = 0
        layout.invalidateLayout()
    }
}
