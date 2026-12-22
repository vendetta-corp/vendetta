import SwiftUI
import UIKit
import VendettaKit

/// What was typed in the forms a link closed, each under its form's name until it opens again
/// or its form is sent. Held while the app runs.
@MainActor
final class FormDrafts {
    private struct Open {
        var form: String
        /// The owner sent or closed it, and it goes from the screen.
        var closing: () -> Bool
        /// What it holds now: nil with nothing typed.
        var draft: () -> Any?
        var sent = false
    }

    private struct Kept {
        /// The form on screen that held it.
        var id = UUID()
        var form: String
        var draft: Any
    }

    /// A send under way: what these forms held is given to no other until it is known whether it went.
    struct Sending {
        fileprivate var ids: Set<UUID>
    }

    private var open: [UUID: Open] = [:]
    /// The newest last.
    private var kept: [Kept] = []
    private var sending: Set<UUID> = []
    /// A link's screens are moving: what goes from the screen now goes with it.
    private(set) var moving = false

    func opened(_ id: UUID, _ form: String, closing: @escaping () -> Bool = { false }, _ draft: @escaping () -> Any?) {
        let sent = open[id].map { $0.form == form && $0.sent } ?? false
        open[id] = Open(form: form, closing: closing, draft: draft, sent: sent)
    }

    func closed(_ id: UUID) { open[id] = nil }

    /// Keeps what the open forms hold.
    func keep() {
        moving = true
        for (id, form) in open where !form.sent && !form.closing() {
            guard let draft = form.draft() else { continue }
            kept.removeAll { $0.id == id }
            kept.append(Kept(id: id, form: form.form, draft: draft))
        }
    }

    /// The link's screens stand. Forgets what it kept of the forms still on screen, which hold it themselves.
    func letStanding() {
        moving = false
        kept.removeAll { open[$0.id]?.closing() == false }
    }

    func keep(_ draft: Any, for form: String) { kept.append(Kept(form: form, draft: draft)) }

    /// What `form` kept last, given once.
    func take<Draft>(_ form: String, as: Draft.Type = Draft.self) -> Draft? {
        guard let at = kept.lastIndex(where: { $0.form == form && !sending.contains($0.id) }) else { return nil }
        return kept.remove(at: at).draft as? Draft
    }

    /// The open `form` is being sent; `settle` says how it ended.
    func send(_ form: String) -> Sending {
        let ids = Set(open.filter { $0.value.form == form && !$0.value.sent }.keys)
        sending.formUnion(ids)
        return Sending(ids: ids)
    }

    /// What was sent went, or it was refused and is given again.
    func settle(_ send: Sending, taken: Bool) {
        sending.subtract(send.ids)
        guard taken else { return }
        kept.removeAll { send.ids.contains($0.id) }
        for id in send.ids { open[id]?.sent = true }
    }

    /// The form of a send is still on screen, to say how it ended.
    func stands(_ send: Sending) -> Bool { send.ids.contains { open[$0] != nil } }
}

/// Stands behind a form while it is on screen, so a link that closes it knows what it holds and
/// whether the owner closed it already.
private struct DraftAnchor: UIViewRepresentable {
    let forms: FormDrafts
    let form: String
    let draft: () -> Any?

    @MainActor
    final class Place {
        let id = UUID()
        var forms: FormDrafts?
    }

    func makeCoordinator() -> Place { Place() }

    func makeUIView(context: Context) -> UIView {
        let view = UIView()
        view.isUserInteractionEnabled = false
        return view
    }

    func updateUIView(_ view: UIView, context: Context) {
        context.coordinator.forms = forms
        forms.opened(context.coordinator.id, form, closing: { [weak view] in view?.closes ?? true }, draft)
    }

    static func dismantleUIView(_ view: UIView, coordinator: Place) {
        coordinator.forms?.closed(coordinator.id)
    }
}

extension UIView {
    /// The sheet it stands in, or one beneath that, goes from the screen.
    fileprivate var closes: Bool {
        var responder: UIResponder? = self
        while let next = responder, !(next is UIViewController) { responder = next.next }
        var screen = responder as? UIViewController
        while let shown = screen {
            if shown.isBeingDismissed { return true }
            screen = shown.parent ?? shown.presentingViewController
        }
        return false
    }
}

private struct KeepsDraft: ViewModifier {
    @Environment(AppModel.self) private var model
    let form: String
    let stands: Bool
    let draft: () -> Any?

    func body(content: Content) -> some View {
        content.background { if stands { DraftAnchor(forms: model.forms, form: form, draft: draft) } }
    }
}

extension View {
    /// A form whose `draft`, nil with nothing typed, is kept when a link closes it. It takes it back
    /// as it opens (`FormDrafts.take`), and brackets its send with `send` and `settle`. An alert's form `stands` while it asks.
    func keepsDraft<Draft>(_ form: String, stands: Bool = true, _ draft: @escaping () -> Draft?) -> some View {
        modifier(KeepsDraft(form: form, stands: stands, draft: draft))
    }

    /// Runs just before a link closes the screen, as to end a recording and keep it.
    func asLinkCloses(_ run: @escaping () -> Void) -> some View {
        keepsDraft("") { () -> String? in
            run()
            return nil
        }
    }
}

/// Asks for words in an alert whose field is `text`: from `start`, or from what a link left typed.
struct AsksWords<Actions: View, Message: View>: ViewModifier {
    @Environment(AppModel.self) private var model
    let title: String
    let form: String
    let start: String
    @Binding var text: String
    @Binding var isPresented: Bool
    @ViewBuilder var actions: () -> Actions
    @ViewBuilder var message: () -> Message
    /// The words it opened with.
    @State private var opened = ""
    /// The alert stands a step after it is asked for: its field shows only the words set before it.
    @State private var asking = false

    func body(content: Content) -> some View {
        content
            .alert(title, isPresented: Binding { asking } set: { shown in
                asking = shown
                if !shown { isPresented = false }
            }, actions: actions, message: message)
            .onChange(of: isPresented, initial: true) { _, shown in
                if shown {
                    opened = start
                    text = model.forms.take(form) ?? start
                }
                asking = shown
            }
            .keepsDraft(form, stands: isPresented) { text == opened ? nil : text }
    }
}

extension UIApplication {
    /// The app's own screens a sheet, a dialog or a picture stands over.
    var coveredRoots: [UIViewController] {
        connectedScenes.compactMap { ($0 as? UIWindowScene)?.keyWindow?.rootViewController }
            .filter { $0.presentedViewController != nil }
    }

    /// Whether a sheet, a dialog or a picture stands over the app's own screen.
    var covered: Bool { !coveredRoots.isEmpty }

    /// Each that stands, the one on top last.
    var covers: [UIViewController] {
        Array(sequence(first: coveredRoots.first?.presentedViewController, next: { $0?.presentedViewController }).compactMap { $0 })
    }
}

extension AppModel {
    /// Closes every sheet, dialog and picture that stands over the app's own screen, then runs `then`,
    /// at once when nothing does. Their forms keep what was typed. Asked again before that, only the
    /// later one's `then` runs.
    func closeCovers(then run: (() -> Void)? = nil) {
        coverings += 1
        let turn = coverings
        let covers = UIApplication.shared.coveredRoots.compactMap(\.presentedViewController)
        // A page of the chats' own stack may go too, as the link shows another.
        forms.keep()
        guard !covers.isEmpty else {
            run?()
            letStandingForms(turn)
            return
        }
        searchOpen = false
        inspection = nil
        newAgentAsk = nil
        forwardAsk = nil
        snoozing = nil
        pageViewAsk = nil
        if command != nil { leaveCommand() }
        Self.close(covers)
        Task {
            // One still coming up closes once it stands.
            for _ in 0..<60 {
                let left = covers.filter { $0.presentingViewController != nil }
                if left.isEmpty { break }
                Self.close(left)
                try? await Task.sleep(for: .milliseconds(50))
            }
            if turn == coverings { run?() }
            letStandingForms(turn)
        }
    }

    /// Once the link's screens have moved, and no later one's move.
    private func letStandingForms(_ turn: Int) {
        Task {
            try? await Task.sleep(for: .seconds(1))
            if turn == coverings { forms.letStanding() }
        }
    }

    private static func close(_ covers: [UIViewController]) {
        for cover in covers where !cover.isBeingPresented && !cover.isBeingDismissed {
            cover.presentingViewController?.dismiss(animated: true)
        }
    }
}
