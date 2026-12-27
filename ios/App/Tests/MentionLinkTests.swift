import VendettaKit
import UIKit
import XCTest

@testable import Vendetta

/// An owner message's mentions: the text the kit shows, each `@Name` linked to
/// the chat or task it names, and the rest left as plain text with its links.
@MainActor
final class MentionLinkTests: XCTestCase {
    func testNamesLinkToTheirChatOrTask() throws {
        let sent = "@Fix flaky tests is idle, see https://example.com, then @Standup.\n\nVendetta references:\n"
            + "- @Fix flaky tests: Vendetta agent in project vendetta (claude), conversation_key conv-t-running\n"
            + "- @Standup: personal hub task task-standup in project vendetta"
        let shown = try XCTUnwrap(MentionLink.shown(sent))
        XCTAssertEqual(shown.text, "@Fix flaky tests is idle, see https://example.com, then @Standup.")
        let value = Linkify.mentioned(shown.text, shown.mentions)
        XCTAssertEqual(String(value.characters), shown.text)
        let links = value.runs.compactMap { run in run.link.map { (String(value[run.range].characters), $0.absoluteString) } }
        XCTAssertEqual(links.map(\.0), ["@Fix flaky tests", "https://example.com", "@Standup"])
        XCTAssertTrue(links[0].1.hasPrefix("vendetta://conversation/"))
        XCTAssertEqual(links[2].1, "vendetta://task/task-standup")
        // An agent's own link, as its line has it, names that very copy of its session.
        let own = "vendetta://conversation/\(String(repeating: "c", count: 32))"
        let copy = "ask @Deploy\n\nVendetta references:\n- @Deploy: Vendetta agent (codex), link \(own), conversation_key conv-deploy"
        let mention = try XCTUnwrap(MentionLink.shown(copy)?.mentions.first)
        XCTAssertEqual(mention.link, own)
        XCTAssertEqual(mention.id, "conv-deploy")
        // The start of a long message links only the names it holds whole.
        let start = Linkify.mentioned("@Fix flaky tests is idle, see https://example.com, then @Stan…", shown.mentions)
        XCTAssertEqual(start.runs.filter { $0.link?.scheme == "vendetta" }.count, 1)
    }

    /// Plain text's links are the kit's to allow, and a tap opens no link the app acts on.
    func testPlainTextLinksOnlyWhatMayOpen() throws {
        func links(_ value: AttributedString) -> [String] { value.runs.compactMap { $0.link?.absoluteString } }
        let own = "vendetta://conversation/\(String(repeating: "c", count: 32))"
        XCTAssertEqual(
            links(Linkify.plain("🇧🇬 See https://e.x/a, www.e.xy, a@e.xy and \(own).")),
            ["https://e.x/a", "http://www.e.xy", "mailto:a@e.xy", own])
        for text in [
            "vendetta://voice", "vendetta://command", "vendetta://pair?url=wss://e.x&code=a", "javascript://e.x/a",
            "sms://1", "tel:123", "email.md",
        ] {
            XCTAssertEqual(links(Linkify.plain(text)), [], text)
            XCTAssertEqual(links(RenderedMarkdown.inline("[docs](\(text))")), [], text)
            XCTAssertFalse(MessageLink.opens(try XCTUnwrap(URL(string: text))), text)
        }
        XCTAssertFalse(MessageLink.opens(URL(fileURLWithPath: "/a")))
        for text in [own, "vendetta://page/gym/log", "https://e.x", "mailto:a@e.xy"] {
            XCTAssertTrue(MessageLink.opens(try XCTUnwrap(URL(string: text))), text)
        }
        var code = AttributedString("https://e.x")
        code.inlinePresentationIntent = .code
        Linkify.apply(&code)
        XCTAssertEqual(links(code), [])
    }

    /// Holding a link in a chat message lifts the link alone, from where it sits (wrapped, in a list,
    /// in a table scrolled sideways), and closing its menu puts it back there; holding other words
    /// lifts the message.
    func testHoldingALinkLiftsItAlone() throws {
        let long = "what the autumn release changes for projects shared between several people"
        let text = """
            [Notes](https://example.com/notes) came first.

            Before the build, read [\(long)](https://example.com/autumn) and reply.

            - [Checklist](https://example.com/checklist) for the day

            | Run | State |
            |---|---|
            | [Run 12](https://example.com/runs/12) | green |
            """
        func row(_ id: String, _ text: String, day: Date? = nil) throws -> ChatBubble.Row {
            let message = Message(id: id, topic: "t", from: .agent, ts: 1, kind: .text, text: text, format: .markdown)
            return try XCTUnwrap(ChatBubble.Row(
                message: message, look: kitLooks([message])[id]!, day: day, collapsed: false, active: false,
                hidesToolCalls: false, sender: nil))
        }
        let shown = try row("links", text)
        let window = UIWindow(frame: CGRect(x: 0, y: 0, width: 390, height: 844))
        window.isHidden = false
        defer { window.isHidden = true }
        let cell = ChatBubbleCell(frame: CGRect(x: 0, y: 100, width: 390, height: ChatBubble.height(shown, width: 390)))
        window.addSubview(cell)
        cell.show(shown, actions: nil)
        cell.layoutIfNeeded()
        let holder = try XCTUnwrap(cell.contentView.subviews.first)
        let interaction = try XCTUnwrap(holder.interactions.compactMap { $0 as? UIContextMenuInteraction }.first)
        let delegate: any UIContextMenuInteractionDelegate = cell

        struct Lift {
            var at: CGRect
            let menu: UIContextMenuConfiguration
            let preview: UITargetedPreview
            @MainActor func center(in view: UIView) -> CGPoint { preview.target.container.convert(preview.target.center, to: view) }
        }
        /// What lifts wherever the row is held: each link by its words, and how many points lift the message.
        func lifts() -> (links: [String: Lift], message: Int) {
            var links: [String: Lift] = [:]
            var message = 0
            for y in stride(from: 1, to: holder.bounds.height, by: 5) {
                for x in stride(from: 1, to: holder.bounds.width, by: 5) {
                    let point = CGRect(x: x, y: y, width: 0, height: 0)
                    guard let menu = delegate.contextMenuInteraction(interaction, configurationForMenuAtLocation: point.origin) else { continue }
                    guard let preview = delegate.contextMenuInteraction?(
                        interaction, configuration: menu, highlightPreviewForItemWithIdentifier: menu.identifier)
                    else {
                        message += 1
                        continue
                    }
                    let words = preview.view.subviews.compactMap { ($0 as? UILabel)?.text }.joined()
                    links[words, default: Lift(at: point, menu: menu, preview: preview)].at = links[words]?.at.union(point) ?? point
                }
            }
            return (links, message)
        }

        let (links, message) = lifts()
        XCTAssertEqual(Set(links.keys), ["Notes", long, "Checklist", "Run 12"])
        XCTAssertGreaterThan(message, 100, "other words lift the message")
        for (words, lift) in links {
            let center = lift.center(in: holder)
            XCTAssertEqual(center.x, lift.at.midX, accuracy: 8, words)
            XCTAssertEqual(center.y, lift.at.midY, accuracy: 8, words)
            XCTAssertLessThan(lift.preview.size.height, holder.bounds.height / 2, words)
            let closing = try XCTUnwrap(delegate.contextMenuInteraction?(
                interaction, configuration: lift.menu, dismissalPreviewForItemWithIdentifier: lift.menu.identifier), words)
            XCTAssertEqual(closing.target.container.convert(closing.target.center, to: holder), center, words)
        }
        let short = try XCTUnwrap(links["Notes"]), wrapped = try XCTUnwrap(links[long])
        XCTAssertGreaterThan(wrapped.at.height, short.at.height + 10, "it wraps")
        XCTAssertGreaterThan(wrapped.preview.size.height, short.preview.size.height + 10, "all its lines lift")

        // A table scrolled sideways lifts its link from where it shows now.
        let table = try XCTUnwrap(cell.contentView.firstScrollView)
        table.contentOffset.x = 10
        let before = try XCTUnwrap(links["Run 12"]).center(in: holder)
        let after = try XCTUnwrap(lifts().links["Run 12"]).center(in: holder)
        XCTAssertEqual(after.x, before.x - 10, accuracy: 0.5)
        XCTAssertEqual(after.y, before.y, accuracy: 0.5)

        // Cut off by the table's edge, it lifts from the part that shows.
        table.contentOffset.x = 30
        let cut = try XCTUnwrap(lifts().links["Run 12"]).center(in: holder)
        let edge = table.convert(table.bounds, to: holder).minX
        // The first column starts 12 points into the table.
        let end = before.x + (before.x - edge - 12) - 30
        XCTAssertGreaterThan(end, edge)
        XCTAssertEqual(cut.x, (edge + end) / 2, accuracy: 1)

        // The row moving within its cell while the menu is open: it closes to where the link is now.
        table.contentOffset.x = 0
        cell.show(try row("links", text, day: Date(timeIntervalSince1970: 0)), actions: nil)
        let moved = try XCTUnwrap(delegate.contextMenuInteraction?(
            interaction, configuration: short.menu, dismissalPreviewForItemWithIdentifier: short.menu.identifier))
        XCTAssertGreaterThan(moved.target.center.y, short.preview.target.center.y + 10)

        // The table gone from the message: its link, no longer drawn, has nowhere to close to.
        let gone = try XCTUnwrap(links["Run 12"]).menu
        XCTAssertNotNil(delegate.contextMenuInteraction?(
            interaction, configuration: gone, dismissalPreviewForItemWithIdentifier: gone.identifier))
        cell.show(try row("links", text.components(separatedBy: "\n\n| Run")[0]), actions: nil)
        XCTAssertNil(delegate.contextMenuInteraction?(
            interaction, configuration: gone, dismissalPreviewForItemWithIdentifier: gone.identifier))

        // The cell drawing another message holds no link of the one before.
        cell.show(try row("other", text), actions: nil)
        XCTAssertNil(delegate.contextMenuInteraction?(
            interaction, configuration: short.menu, dismissalPreviewForItemWithIdentifier: short.menu.identifier))
    }

    /// A link's text off screen while its menu is open has no preview to close to: one needs a window.
    func testALinkOffScreenHasNoPreview() {
        let view = UITextView(usingTextLayoutManager: false)
        view.frame = CGRect(x: 0, y: 0, width: 300, height: 40)
        view.attributedText = NSAttributedString(string: "Notes", attributes: [.link: URL(string: "https://example.com/notes")!])
        let coordinator = LinkText.Coordinator()
        coordinator.attach(to: view)
        let link = NSValue(range: NSRange(location: 0, length: 5))
        let window = UIWindow(frame: CGRect(x: 0, y: 0, width: 390, height: 844))
        window.addSubview(view)
        XCTAssertNotNil(coordinator.preview(link))
        view.removeFromSuperview()
        XCTAssertNil(coordinator.preview(link))
    }
}

private extension UIView {
    var firstScrollView: UIScrollView? {
        (self as? UIScrollView) ?? subviews.lazy.compactMap(\.firstScrollView).first
    }
}
