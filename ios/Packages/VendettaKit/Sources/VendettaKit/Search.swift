import Foundation

/// What a search looks through. Each search starts on titles; messages are
/// searched only when the owner picks them.
public enum SearchScope: String, CaseIterable, Sendable {
    case titles = "Titles", messages = "Messages", all = "All"

    /// Where every new search starts: chat and project names.
    public static let initial = SearchScope.titles

    public var findsTitles: Bool { self != .messages }
    public var findsMessages: Bool { self != .titles }
}

/// Messages a search found, and the query they match.
public struct MessageResults: Equatable, Sendable {
    public var query: String
    public var hits: [SearchHit]

    public init(query: String = "", hits: [SearchHit] = []) {
        self.query = query
        self.hits = hits
    }
}

extension ChatState {
    /// How long typing pauses before messages are searched.
    public static let messageSearchDelay = Duration.milliseconds(250)

    /// Whether a query is long enough to search with.
    public static func searchable(_ query: String) -> Bool {
        query.trimmingCharacters(in: .whitespaces).count >= 2
    }

    /// The messages a search in `scope` finds: none unless the scope takes
    /// messages; otherwise, once typing has paused for `delay`, the scan,
    /// away from the main actor. Nil when cancelled, as a newer query or
    /// scope replaces this one.
    @concurrent
    public func messageResults(_ query: String, scope: SearchScope, delay: Duration = messageSearchDelay) async
        -> MessageResults?
    {
        guard scope.findsMessages, Self.searchable(query) else { return MessageResults() }
        if delay > .zero { try? await Task.sleep(for: delay) }
        guard !Task.isCancelled else { return nil }
        let hits = search(query)
        return Task.isCancelled ? nil : MessageResults(query: query, hits: hits)
    }

    /// Messages whose text, transcript, or responses contain the query,
    /// ignoring case and diacritics: those in unmuted chats first, each
    /// newest first, as the kit ranks them. A cancelled task stops early with
    /// what it has.
    public func search(_ query: String, limit: Int = 50) -> [SearchHit] {
        let query = query.trimmingCharacters(in: .whitespaces)
        guard query.count >= 2 else { return [] }
        let matcher = TextMatcher(query)
        var hits: [SearchHit] = []
        for (key, list) in messages {
            if key != Self.rootKey && topics[key] == nil { continue }
            if Task.isCancelled { break }
            for message in list
            where matcher.matches(message.text) || message.transcript.map(matcher.matches) == true
                || message.responses?.contains(where: matcher.matches) == true
            {
                hits.append(SearchHit(topic: key.isEmpty ? nil : key, message: message))
            }
        }
        let order = rankHits(
            times: hits.map { Int64($0.message.ts) }, muted: hits.map { $0.topic.flatMap { topics[$0] }?.muted == true },
            limit: UInt32(max(0, limit)))
        return order.map { hits[Int($0)] }
    }
}

extension Array {
    /// The elements with the muted after the rest, each keeping its order,
    /// as the kit ranks History and searches (owner, 2026-12-08).
    public func mutedLast(_ muted: (Element) -> Bool) -> [Element] {
        unmutedFirst(muted: map(muted)).map { self[Int($0)] }
    }
}

/// A query found in text with case and diacritics ignored, as Foundation
/// finds it, but byte by byte where it can: for an ASCII query, in text
/// without letters or marks that could fold into it. Other text goes through
/// the shared Rust kit's folding (fixtures/kit/search.json), so the two always agree.
struct TextMatcher: Sendable {
    let query: String
    /// The query folded and lowercased, when that is ASCII: `café` searches as `cafe`.
    private let needle: [UInt8]?

    init(_ query: String) {
        self.query = query
        var bytes = Array(query.utf8)
        if !bytes.allSatisfy({ $0 < 0x80 }) { bytes = Array(foldText(text: query).utf8) }
        needle = !bytes.isEmpty && bytes.allSatisfy { $0 < 0x80 } ? bytes.map(Self.lower) : nil
    }

    func matches(_ text: String) -> Bool {
        if let needle, let found = text.utf8.withContiguousStorageIfAvailable({ Self.find(needle, in: $0) }) {
            if let found { return found }
        }
        return foldMatches(query: query, text: text)
    }

    @inline(__always)
    static func lower(_ byte: UInt8) -> UInt8 {
        byte &- 0x41 < 26 ? byte | 0x20 : byte
    }

    /// Whether the needle is in the bytes, ignoring ASCII case; nil when the
    /// text has a scalar that could fold into the needle or join the
    /// character it ends on, which only folding can decide.
    static func find(_ needle: [UInt8], in text: UnsafeBufferPointer<UInt8>) -> Bool? {
        let count = text.count
        let length = needle.count
        guard length > 0 else { return true }
        let first = needle[0]
        var unsure = false
        var index = 0
        while index < count {
            let byte = text[index]
            if byte >= 0x80 {
                if !unsure && byte >= 0xC2 && folds(text, at: index) { unsure = true }
                index += 1
                continue
            }
            if lower(byte) == first && index + length <= count {
                var offset = 1
                while offset < length && lower(text[index + offset]) == needle[offset] { offset += 1 }
                if offset == length {
                    let end = index + length
                    // Followed by a mark, the last character is another one.
                    if end == count || text[end] < 0x80 || !folds(text, at: end) { return true }
                    unsure = true
                }
            }
            index += 1
        }
        return unsure ? nil : false
    }

    /// Whether the scalar starting at `index` may fold to ASCII or combine
    /// with the character before it: Latin letters with diacritics,
    /// combining marks, invisible joiners, letterlike symbols, ligatures,
    /// and variation selectors.
    static func folds(_ text: UnsafeBufferPointer<UInt8>, at index: Int) -> Bool {
        let lead = text[index]
        let next = index + 1 < text.count ? text[index + 1] : 0
        let third = index + 2 < text.count ? text[index + 2] : 0
        switch lead {
        case 0xC2: return next == 0xAD  // soft hyphen
        case 0xC3...0xC9, 0xCC, 0xCD: return true  // U+00C0–U+027F, U+0300–U+037F
        case 0xE1: return next == 0xAA || next == 0xAB || (0xB7...0xBB).contains(next)  // marks, Latin Extended Additional
        case 0xE2:
            return (next == 0x80 && (0x8B...0x8F).contains(third))  // zero-width joiners and marks
                || (next == 0x83 && third >= 0x90) || next == 0x84 || next == 0x85  // symbol marks, letterlike
        case 0xEF: return next == 0xAC || next == 0xB8  // ligatures, variation selectors and half marks
        case 0xF3: return next == 0xA0  // tags and variation selectors
        default: return false
        }
    }
}
