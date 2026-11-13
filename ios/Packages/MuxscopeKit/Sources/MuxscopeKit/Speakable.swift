import Foundation

/// What a reply sounds like read aloud, derived when it is read: its prose
/// only. Code, tables, quotes, and tool lines are left out; links read as
/// their text and bare addresses as "link"; each heading, paragraph, and list
/// item ends as a sentence. The shared Rust kit derives it, as the server's
/// narration does; fixtures/kit/speakable.json holds cases.
public enum Speakable {
    public static func text(_ markdown: String) -> String {
        speakable(markdown: markdown)
    }
}
