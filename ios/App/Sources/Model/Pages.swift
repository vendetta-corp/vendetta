import Foundation
import MuxscopeKit

/// An agent's page as a viewer opens it: the content of one blob, under a title.
struct PageRef: Hashable, Identifiable {
    /// The blob holding the content shown; any of a page's blobs names it to the server.
    var blob: String
    var title: String
    /// The page's file name without `.html`, as pins name it, when known.
    var page: String?

    var id: String { blob }

    init(blob: String, title: String, page: String?) {
        self.blob = blob
        self.title = title
        self.page = page
    }

    init(_ blob: Blob) {
        self.init(blob: blob.id, title: blob.fileName.map(PageCard.title) ?? "Page", page: blob.pageName)
    }

    init(_ pin: PagePin) {
        self.init(blob: pin.blob, title: pin.title, page: pin.page)
    }

    /// The blob to load its content with.
    var loadable: Blob {
        Blob(id: blob, mime: "text/html", size: 0, fileName: page.map { "\($0).html" })
    }
}

/// The native side of the page API a page's script calls: `muxscope.send`
/// sends to the chat's agent as the owner, and `muxscope.state` loads and
/// saves the page's value on the server. Each call carries an ID its answer
/// settles. A page may send only shortly after the owner's own tap or key
/// press on it, which the web view reports from a script the page cannot reach.
@MainActor
final class PageBridge {
    /// How long after a tap or key press a page may send.
    static let gestureWindow: TimeInterval = 5
    /// The longest text a page may send.
    static let maxText = 16_000

    weak var model: AppModel?
    let topic: String?
    var page: PageRef
    /// The page's `<title>` once loaded, as the server names it too.
    var documentTitle: () -> String? = { nil }
    /// A message left for the agent, by its client ID, as soon as it shows in the chat.
    var onSent: ((String) -> Void)?
    private(set) var lastGesture: Date?

    init(model: AppModel?, topic: String?, page: PageRef) {
        self.model = model
        self.topic = topic
        self.page = page
    }

    /// The owner tapped or typed on the page.
    func gesture(at date: Date = Date()) {
        lastGesture = date
    }

    /// The answer that settles a call: `value` for `load`, `message` when refused.
    struct Answer: Equatable {
        var id: String
        var ok: Bool
        var value: JSON? = nil
        var message: String? = nil

        /// What the page's script receives.
        var json: JSON {
            var object: [String: JSON] = ["id": .string(id), "ok": .bool(ok)]
            if let value { object["value"] = value }
            if let message { object["message"] = .string(message) }
            return .object(object)
        }
    }

    /// Handles one message a page posted, as `WKScriptMessage.body` has it:
    /// `{muxscope: "send"|"load"|"save", id, …}`, or the older `{reply: text}`.
    /// Returns the answer, or nil for a message that takes none.
    func receive(_ body: Any, now: Date = Date()) async -> Answer? {
        guard let body = body as? [String: Any] else { return nil }
        if let text = body["reply"] as? String {
            // The older reply sends too, under the same rule; its page hears nothing back.
            if case .failure(let message) = await send(text, now: now) {
                model?.toast = .init(text: message, isError: true)
            }
            return nil
        }
        guard let kind = body["muxscope"] as? String, let id = body["id"] as? String else { return nil }
        switch kind {
        case "send":
            switch await send(body["text"] as? String ?? "", now: now) {
            case .success: return Answer(id: id, ok: true)
            case .failure(let message): return Answer(id: id, ok: false, message: message)
            }
        case "load":
            return answer(id, await model?.pageRequest(.load(blob: page.blob)), value: true)
        case "save":
            guard let text = body["value"] as? String, let value = try? JSON.parse(text) else {
                return Answer(id: id, ok: false, message: "muxscope.state.save takes a JSON value")
            }
            guard text.utf8.count <= PageAction.maxState else {
                return Answer(id: id, ok: false, message: "A page saves at most 256 KiB")
            }
            return answer(id, await model?.pageRequest(.save(blob: page.blob, data: value)), value: false)
        default:
            return Answer(id: id, ok: false, message: "Unknown call \(kind)")
        }
    }

    private func answer(_ id: String, _ outcome: AppModel.RequestOutcome?, value: Bool) -> Answer {
        switch outcome {
        case .done(let data):
            // A save answers nothing; JSON's own null is a loaded value.
            return Answer(id: id, ok: true, value: value ? Optional(data) : Optional<JSON>.none)
        case .failed(let message): return Answer(id: id, ok: false, message: message)
        case .uncertain(let message):
            return Answer(id: id, ok: false, message: "\(message) It may or may not have been saved.")
        case nil: return Answer(id: id, ok: false, message: "Muxscope is not available")
        }
    }

    private enum Sent { case success, failure(String) }

    private func send(_ text: String, now: Date) async -> Sent {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return .failure("muxscope.send needs text") }
        guard trimmed.count <= Self.maxText else { return .failure("A page sends at most 16,000 characters") }
        guard let lastGesture, now >= lastGesture, now.timeIntervalSince(lastGesture) <= Self.gestureWindow else {
            return .failure("A page sends only right after you tap or type on it")
        }
        guard let model else { return .failure("Muxscope is not available") }
        let title = documentTitle().flatMap { $0.isEmpty ? nil : $0 } ?? page.title
        let outcome = await model.send(text: trimmed, topic: topic, page: page, title: title) { [weak self] client in
            self?.onSent?(client)
        }
        switch outcome {
        case .accepted: return .success
        case .failed(let message), .uncertain(let message): return .failure(message)
        }
    }
}
