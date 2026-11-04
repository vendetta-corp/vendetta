import Foundation

/// A JSON value for frames whose shape varies by type.
public enum JSON: Equatable, Sendable, Codable {
    case null
    case bool(Bool)
    case number(Double)
    case string(String)
    case array([JSON])
    case object([String: JSON])

    public init(from decoder: Decoder) throws {
        let container = try decoder.singleValueContainer()
        if container.decodeNil() {
            self = .null
        } else if let value = try? container.decode(Bool.self) {
            self = .bool(value)
        } else if let value = try? container.decode(Double.self) {
            self = .number(value)
        } else if let value = try? container.decode(String.self) {
            self = .string(value)
        } else if let value = try? container.decode([JSON].self) {
            self = .array(value)
        } else {
            self = .object(try container.decode([String: JSON].self))
        }
    }

    public func encode(to encoder: Encoder) throws {
        var container = encoder.singleValueContainer()
        switch self {
        case .null: try container.encodeNil()
        case .bool(let value): try container.encode(value)
        // Whole numbers stay integers, so integer fields decode from them.
        case .number(let value):
            if let whole = Int64(exactly: value) { try container.encode(whole) } else { try container.encode(value) }
        case .string(let value): try container.encode(value)
        case .array(let value): try container.encode(value)
        case .object(let value): try container.encode(value)
        }
    }

    public subscript(key: String) -> JSON {
        if case .object(let object) = self { return object[key] ?? .null }
        return .null
    }

    public subscript(index: Int) -> JSON {
        if case .array(let array) = self, array.indices.contains(index) { return array[index] }
        return .null
    }

    public var string: String? {
        if case .string(let value) = self { return value }
        return nil
    }

    public var bool: Bool? {
        if case .bool(let value) = self { return value }
        return nil
    }

    public var number: Double? {
        if case .number(let value) = self { return value }
        return nil
    }

    public var int: Int? { number.map { Int($0) } }

    public var array: [JSON]? {
        if case .array(let value) = self { return value }
        return nil
    }

    public var isNull: Bool { self == .null }

    /// A decimal ID that the server may send as a string or a number.
    public var id: String? {
        switch self {
        case .string(let value): return value
        case .number(let value): return String(UInt64(value))
        default: return nil
        }
    }

    /// Parses JSON text as JSONDecoder does, in one pass over its bytes.
    public static func parse(_ text: String) throws -> JSON {
        var text = text
        return try text.withUTF8 { bytes in
            var parser = JSONParser(bytes)
            return try parser.document()
        }
    }

    /// This value as one of the generated wire types, read from the value
    /// itself as JSONDecoder reads its text, without writing it out again.
    public func decode<T: Decodable>(_ type: T.Type) throws -> T {
        try JSONValueDecoder(self).decode(type)
    }

    public func serialized() -> String {
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys, .withoutEscapingSlashes]
        guard let data = try? encoder.encode(self) else { return "null" }
        return String(decoding: data, as: UTF8.self)
    }
}

extension JSON: ExpressibleByStringLiteral, ExpressibleByBooleanLiteral, ExpressibleByIntegerLiteral,
    ExpressibleByDictionaryLiteral, ExpressibleByArrayLiteral, ExpressibleByNilLiteral
{
    public init(stringLiteral value: String) { self = .string(value) }
    public init(booleanLiteral value: Bool) { self = .bool(value) }
    public init(integerLiteral value: Int) { self = .number(Double(value)) }
    public init(dictionaryLiteral elements: (String, JSON)...) {
        self = .object(Dictionary(elements, uniquingKeysWith: { $1 }))
    }
    public init(arrayLiteral elements: JSON...) { self = .array(elements) }
    public init(nilLiteral: ()) { self = .null }
}

/// Reads Decodable types straight from a parsed `JSON` value, as JSONDecoder
/// reads them from text with its default strategies: numbers convert only
/// when exact, and a missing key or a value of the wrong kind throws.
/// Errors carry no coding path.
struct JSONValueDecoder: Decoder {
    let value: JSON
    var codingPath: [CodingKey] { [] }
    var userInfo: [CodingUserInfoKey: Any] { [:] }

    init(_ value: JSON) { self.value = value }

    func decode<T: Decodable>(_ type: T.Type) throws -> T {
        if T.self == JSON.self { return value as! T }
        return try T(from: self)
    }

    func container<Key: CodingKey>(keyedBy type: Key.Type) throws -> KeyedDecodingContainer<Key> {
        guard case .object(let object) = value else { throw Self.mismatch([String: JSON].self, value) }
        return KeyedDecodingContainer(Keyed<Key>(object: object))
    }

    func unkeyedContainer() throws -> UnkeyedDecodingContainer {
        guard case .array(let array) = value else { throw Self.mismatch([JSON].self, value) }
        return Unkeyed(array: array)
    }

    func singleValueContainer() throws -> SingleValueDecodingContainer { Single(value: value) }

    static func mismatch(_ type: Any.Type, _ value: JSON) -> DecodingError {
        let found: String
        switch value {
        case .null: found = "null"
        case .bool: found = "a boolean"
        case .number: found = "a number"
        case .string: found = "a string"
        case .array: found = "an array"
        case .object: found = "an object"
        }
        if case .null = value {
            return .valueNotFound(type, .init(codingPath: [], debugDescription: "Expected \(type) but found null"))
        }
        return .typeMismatch(type, .init(codingPath: [], debugDescription: "Expected \(type) but found \(found)"))
    }

    static func scalar<T>(_ value: JSON, _ type: T.Type) throws -> T {
        switch value {
        case .bool(let bool) where T.self == Bool.self: return bool as! T
        case .string(let string) where T.self == String.self: return string as! T
        case .number(let number):
            if T.self == Double.self { return number as! T }
            if T.self == Float.self { return Float(number) as! T }
            if let exact = exactly(number, type) { return exact }
            throw DecodingError.dataCorrupted(
                .init(codingPath: [], debugDescription: "Number \(number) does not fit in \(type)"))
        default: throw mismatch(type, value)
        }
    }

    static func exactly<T>(_ number: Double, _ type: T.Type) -> T? {
        switch type {
        case is Int.Type: return Int(exactly: number) as? T
        case is Int8.Type: return Int8(exactly: number) as? T
        case is Int16.Type: return Int16(exactly: number) as? T
        case is Int32.Type: return Int32(exactly: number) as? T
        case is Int64.Type: return Int64(exactly: number) as? T
        case is UInt.Type: return UInt(exactly: number) as? T
        case is UInt8.Type: return UInt8(exactly: number) as? T
        case is UInt16.Type: return UInt16(exactly: number) as? T
        case is UInt32.Type: return UInt32(exactly: number) as? T
        case is UInt64.Type: return UInt64(exactly: number) as? T
        default: return nil
        }
    }

    struct Keyed<Key: CodingKey>: KeyedDecodingContainerProtocol {
        let object: [String: JSON]
        var codingPath: [CodingKey] { [] }
        var allKeys: [Key] { object.keys.compactMap { Key(stringValue: $0) } }

        func contains(_ key: Key) -> Bool { object[key.stringValue] != nil }

        func value(_ key: Key) throws -> JSON {
            guard let value = object[key.stringValue] else {
                throw DecodingError.keyNotFound(
                    key, .init(codingPath: [], debugDescription: "No value for key \(key.stringValue)"))
            }
            return value
        }

        func decodeNil(forKey key: Key) throws -> Bool { try value(key) == .null }
        func decode(_ type: Bool.Type, forKey key: Key) throws -> Bool { try JSONValueDecoder.scalar(value(key), type) }
        func decode(_ type: String.Type, forKey key: Key) throws -> String { try JSONValueDecoder.scalar(value(key), type) }
        func decode(_ type: Double.Type, forKey key: Key) throws -> Double { try JSONValueDecoder.scalar(value(key), type) }
        func decode(_ type: Float.Type, forKey key: Key) throws -> Float { try JSONValueDecoder.scalar(value(key), type) }
        func decode(_ type: Int.Type, forKey key: Key) throws -> Int { try JSONValueDecoder.scalar(value(key), type) }
        func decode(_ type: Int8.Type, forKey key: Key) throws -> Int8 { try JSONValueDecoder.scalar(value(key), type) }
        func decode(_ type: Int16.Type, forKey key: Key) throws -> Int16 { try JSONValueDecoder.scalar(value(key), type) }
        func decode(_ type: Int32.Type, forKey key: Key) throws -> Int32 { try JSONValueDecoder.scalar(value(key), type) }
        func decode(_ type: Int64.Type, forKey key: Key) throws -> Int64 { try JSONValueDecoder.scalar(value(key), type) }
        func decode(_ type: UInt.Type, forKey key: Key) throws -> UInt { try JSONValueDecoder.scalar(value(key), type) }
        func decode(_ type: UInt8.Type, forKey key: Key) throws -> UInt8 { try JSONValueDecoder.scalar(value(key), type) }
        func decode(_ type: UInt16.Type, forKey key: Key) throws -> UInt16 { try JSONValueDecoder.scalar(value(key), type) }
        func decode(_ type: UInt32.Type, forKey key: Key) throws -> UInt32 { try JSONValueDecoder.scalar(value(key), type) }
        func decode(_ type: UInt64.Type, forKey key: Key) throws -> UInt64 { try JSONValueDecoder.scalar(value(key), type) }

        func decode<T: Decodable>(_ type: T.Type, forKey key: Key) throws -> T {
            try JSONValueDecoder(value(key)).decode(type)
        }

        func nestedContainer<NestedKey: CodingKey>(keyedBy type: NestedKey.Type, forKey key: Key) throws
            -> KeyedDecodingContainer<NestedKey>
        {
            try JSONValueDecoder(value(key)).container(keyedBy: type)
        }

        func nestedUnkeyedContainer(forKey key: Key) throws -> UnkeyedDecodingContainer {
            try JSONValueDecoder(value(key)).unkeyedContainer()
        }

        func superDecoder() throws -> Decoder { JSONValueDecoder(object["super"] ?? .null) }
        func superDecoder(forKey key: Key) throws -> Decoder { JSONValueDecoder(object[key.stringValue] ?? .null) }
    }

    struct Unkeyed: UnkeyedDecodingContainer {
        let array: [JSON]
        var codingPath: [CodingKey] { [] }
        var count: Int? { array.count }
        var isAtEnd: Bool { currentIndex >= array.count }
        private(set) var currentIndex = 0

        init(array: [JSON]) { self.array = array }

        mutating func next() throws -> JSON {
            guard !isAtEnd else {
                throw DecodingError.valueNotFound(
                    JSON.self, .init(codingPath: [], debugDescription: "Unkeyed container is at end"))
            }
            defer { currentIndex += 1 }
            return array[currentIndex]
        }

        mutating func decodeNil() throws -> Bool {
            guard !isAtEnd else { return try next() == .null }
            if array[currentIndex] == .null {
                currentIndex += 1
                return true
            }
            return false
        }

        mutating func decode(_ type: Bool.Type) throws -> Bool { try JSONValueDecoder.scalar(next(), type) }
        mutating func decode(_ type: String.Type) throws -> String { try JSONValueDecoder.scalar(next(), type) }
        mutating func decode(_ type: Double.Type) throws -> Double { try JSONValueDecoder.scalar(next(), type) }
        mutating func decode(_ type: Float.Type) throws -> Float { try JSONValueDecoder.scalar(next(), type) }
        mutating func decode(_ type: Int.Type) throws -> Int { try JSONValueDecoder.scalar(next(), type) }
        mutating func decode(_ type: Int8.Type) throws -> Int8 { try JSONValueDecoder.scalar(next(), type) }
        mutating func decode(_ type: Int16.Type) throws -> Int16 { try JSONValueDecoder.scalar(next(), type) }
        mutating func decode(_ type: Int32.Type) throws -> Int32 { try JSONValueDecoder.scalar(next(), type) }
        mutating func decode(_ type: Int64.Type) throws -> Int64 { try JSONValueDecoder.scalar(next(), type) }
        mutating func decode(_ type: UInt.Type) throws -> UInt { try JSONValueDecoder.scalar(next(), type) }
        mutating func decode(_ type: UInt8.Type) throws -> UInt8 { try JSONValueDecoder.scalar(next(), type) }
        mutating func decode(_ type: UInt16.Type) throws -> UInt16 { try JSONValueDecoder.scalar(next(), type) }
        mutating func decode(_ type: UInt32.Type) throws -> UInt32 { try JSONValueDecoder.scalar(next(), type) }
        mutating func decode(_ type: UInt64.Type) throws -> UInt64 { try JSONValueDecoder.scalar(next(), type) }

        mutating func decode<T: Decodable>(_ type: T.Type) throws -> T {
            try JSONValueDecoder(next()).decode(type)
        }

        mutating func nestedContainer<NestedKey: CodingKey>(keyedBy type: NestedKey.Type) throws
            -> KeyedDecodingContainer<NestedKey>
        {
            try JSONValueDecoder(next()).container(keyedBy: type)
        }

        mutating func nestedUnkeyedContainer() throws -> UnkeyedDecodingContainer {
            try JSONValueDecoder(next()).unkeyedContainer()
        }

        mutating func superDecoder() throws -> Decoder { try JSONValueDecoder(next()) }
    }

    struct Single: SingleValueDecodingContainer {
        let value: JSON
        var codingPath: [CodingKey] { [] }

        func decodeNil() -> Bool { value == .null }
        func decode(_ type: Bool.Type) throws -> Bool { try JSONValueDecoder.scalar(value, type) }
        func decode(_ type: String.Type) throws -> String { try JSONValueDecoder.scalar(value, type) }
        func decode(_ type: Double.Type) throws -> Double { try JSONValueDecoder.scalar(value, type) }
        func decode(_ type: Float.Type) throws -> Float { try JSONValueDecoder.scalar(value, type) }
        func decode(_ type: Int.Type) throws -> Int { try JSONValueDecoder.scalar(value, type) }
        func decode(_ type: Int8.Type) throws -> Int8 { try JSONValueDecoder.scalar(value, type) }
        func decode(_ type: Int16.Type) throws -> Int16 { try JSONValueDecoder.scalar(value, type) }
        func decode(_ type: Int32.Type) throws -> Int32 { try JSONValueDecoder.scalar(value, type) }
        func decode(_ type: Int64.Type) throws -> Int64 { try JSONValueDecoder.scalar(value, type) }
        func decode(_ type: UInt.Type) throws -> UInt { try JSONValueDecoder.scalar(value, type) }
        func decode(_ type: UInt8.Type) throws -> UInt8 { try JSONValueDecoder.scalar(value, type) }
        func decode(_ type: UInt16.Type) throws -> UInt16 { try JSONValueDecoder.scalar(value, type) }
        func decode(_ type: UInt32.Type) throws -> UInt32 { try JSONValueDecoder.scalar(value, type) }
        func decode(_ type: UInt64.Type) throws -> UInt64 { try JSONValueDecoder.scalar(value, type) }
        func decode<T: Decodable>(_ type: T.Type) throws -> T { try JSONValueDecoder(value).decode(type) }
    }
}

/// RFC 8259 JSON text to `JSON`, byte by byte: what JSONDecoder accepts, a
/// trailing comma included, and the same values, without its error per
/// guess at each value's kind.
struct JSONParser {
    let bytes: UnsafeBufferPointer<UInt8>
    var index = 0
    var depth = 0
    static let maxDepth = 512

    init(_ bytes: UnsafeBufferPointer<UInt8>) { self.bytes = bytes }

    struct Failure: Error, CustomStringConvertible {
        var description: String
    }

    func fail(_ reason: String) -> Failure { Failure(description: "\(reason) at byte \(index)") }

    mutating func document() throws -> JSON {
        let value = try self.value()
        skipSpace()
        guard index == bytes.count else { throw fail("Unexpected text after the value") }
        return value
    }

    mutating func skipSpace() {
        while index < bytes.count {
            switch bytes[index] {
            case 0x20, 0x09, 0x0A, 0x0D: index += 1
            default: return
            }
        }
    }

    mutating func value() throws -> JSON {
        skipSpace()
        guard index < bytes.count else { throw fail("Unexpected end") }
        switch bytes[index] {
        case UInt8(ascii: "{"): return try object()
        case UInt8(ascii: "["): return try array()
        case UInt8(ascii: "\""): return .string(try string())
        case UInt8(ascii: "t"): return try literal("true", .bool(true))
        case UInt8(ascii: "f"): return try literal("false", .bool(false))
        case UInt8(ascii: "n"): return try literal("null", .null)
        case UInt8(ascii: "-"), UInt8(ascii: "0")...UInt8(ascii: "9"): return .number(try number())
        default: throw fail("Unexpected character")
        }
    }

    mutating func literal(_ word: StaticString, _ value: JSON) throws -> JSON {
        let count = word.utf8CodeUnitCount
        guard index + count <= bytes.count else { throw fail("Unexpected end") }
        for offset in 0..<count where bytes[index + offset] != word.utf8Start[offset] {
            throw fail("Unexpected character")
        }
        index += count
        return value
    }

    mutating func nest() throws {
        depth += 1
        if depth > Self.maxDepth { throw fail("Too deeply nested") }
    }

    mutating func object() throws -> JSON {
        try nest()
        index += 1
        var object: [String: JSON] = [:]
        skipSpace()
        if index < bytes.count, bytes[index] == UInt8(ascii: "}") {
            index += 1
            depth -= 1
            return .object(object)
        }
        while true {
            skipSpace()
            if !object.isEmpty, index < bytes.count, bytes[index] == UInt8(ascii: "}") {
                index += 1
                depth -= 1
                return .object(object)
            }
            guard index < bytes.count, bytes[index] == UInt8(ascii: "\"") else { throw fail("Expected a key") }
            let key = try string()
            skipSpace()
            guard index < bytes.count, bytes[index] == UInt8(ascii: ":") else { throw fail("Expected ':'") }
            index += 1
            object[key] = try value()
            skipSpace()
            guard index < bytes.count else { throw fail("Unexpected end") }
            switch bytes[index] {
            case UInt8(ascii: ","): index += 1
            case UInt8(ascii: "}"):
                index += 1
                depth -= 1
                return .object(object)
            default: throw fail("Expected ',' or '}'")
            }
        }
    }

    mutating func array() throws -> JSON {
        try nest()
        index += 1
        var array: [JSON] = []
        skipSpace()
        if index < bytes.count, bytes[index] == UInt8(ascii: "]") {
            index += 1
            depth -= 1
            return .array(array)
        }
        while true {
            skipSpace()
            if !array.isEmpty, index < bytes.count, bytes[index] == UInt8(ascii: "]") {
                index += 1
                depth -= 1
                return .array(array)
            }
            array.append(try value())
            skipSpace()
            guard index < bytes.count else { throw fail("Unexpected end") }
            switch bytes[index] {
            case UInt8(ascii: ","): index += 1
            case UInt8(ascii: "]"):
                index += 1
                depth -= 1
                return .array(array)
            default: throw fail("Expected ',' or ']'")
            }
        }
    }

    /// A string from its opening quote; text without escapes is taken as it is.
    mutating func string() throws -> String {
        index += 1
        let start = index
        while index < bytes.count {
            let byte = bytes[index]
            if byte == UInt8(ascii: "\"") {
                let text = String(decoding: UnsafeBufferPointer(rebasing: bytes[start..<index]), as: UTF8.self)
                index += 1
                return text
            }
            if byte == UInt8(ascii: "\\") { return try escaped(from: start) }
            if byte < 0x20 { throw fail("Unescaped control character in a string") }
            index += 1
        }
        throw fail("Unterminated string")
    }

    mutating func escaped(from start: Int) throws -> String {
        var utf8 = Array(UnsafeBufferPointer(rebasing: bytes[start..<index]))
        while index < bytes.count {
            let byte = bytes[index]
            switch byte {
            case UInt8(ascii: "\""):
                index += 1
                return String(decoding: utf8, as: UTF8.self)
            case UInt8(ascii: "\\"):
                index += 1
                guard index < bytes.count else { throw fail("Unterminated string") }
                let code = bytes[index]
                index += 1
                switch code {
                case UInt8(ascii: "\""), UInt8(ascii: "\\"), UInt8(ascii: "/"): utf8.append(code)
                case UInt8(ascii: "b"): utf8.append(0x08)
                case UInt8(ascii: "f"): utf8.append(0x0C)
                case UInt8(ascii: "n"): utf8.append(0x0A)
                case UInt8(ascii: "r"): utf8.append(0x0D)
                case UInt8(ascii: "t"): utf8.append(0x09)
                case UInt8(ascii: "u"):
                    var scalar = try hex4()
                    if 0xD800...0xDBFF ~= scalar {
                        // A high surrogate needs its low one next.
                        guard index + 1 < bytes.count, bytes[index] == UInt8(ascii: "\\"), bytes[index + 1] == UInt8(ascii: "u")
                        else { throw fail("Unpaired surrogate") }
                        index += 2
                        let low = try hex4()
                        guard 0xDC00...0xDFFF ~= low else { throw fail("Unpaired surrogate") }
                        scalar = 0x10000 + ((scalar - 0xD800) << 10) + (low - 0xDC00)
                    } else if 0xDC00...0xDFFF ~= scalar {
                        throw fail("Unpaired surrogate")
                    }
                    guard let unicode = Unicode.Scalar(scalar) else { throw fail("Invalid escape") }
                    utf8.append(contentsOf: UTF8.encode(unicode)!)
                default: throw fail("Invalid escape")
                }
            default:
                if byte < 0x20 { throw fail("Unescaped control character in a string") }
                utf8.append(byte)
                index += 1
            }
        }
        throw fail("Unterminated string")
    }

    mutating func hex4() throws -> UInt32 {
        guard index + 4 <= bytes.count else { throw fail("Unterminated escape") }
        var value: UInt32 = 0
        for _ in 0..<4 {
            let byte = bytes[index]
            let digit: UInt8
            switch byte {
            case UInt8(ascii: "0")...UInt8(ascii: "9"): digit = byte - UInt8(ascii: "0")
            case UInt8(ascii: "a")...UInt8(ascii: "f"): digit = byte - UInt8(ascii: "a") + 10
            case UInt8(ascii: "A")...UInt8(ascii: "F"): digit = byte - UInt8(ascii: "A") + 10
            default: throw fail("Invalid escape")
            }
            value = value << 4 | UInt32(digit)
            index += 1
        }
        return value
    }

    /// A number as JSON writes it; whole numbers of up to 15 digits are read
    /// exactly, others as Double reads their text.
    mutating func number() throws -> Double {
        let start = index
        var negative = false
        if bytes[index] == UInt8(ascii: "-") {
            negative = true
            index += 1
        }
        func digits() -> Int {
            let from = index
            while index < bytes.count, bytes[index] &- UInt8(ascii: "0") < 10 { index += 1 }
            return index - from
        }
        let integerStart = index
        let integer = digits()
        guard integer > 0 else { throw fail("Expected a digit") }
        if integer > 1, bytes[integerStart] == UInt8(ascii: "0") { throw fail("Leading zero") }
        var whole = true
        if index < bytes.count, bytes[index] == UInt8(ascii: ".") {
            index += 1
            guard digits() > 0 else { throw fail("Expected a digit") }
            whole = false
        }
        if index < bytes.count, bytes[index] | 0x20 == UInt8(ascii: "e") {
            index += 1
            if index < bytes.count, bytes[index] == UInt8(ascii: "+") || bytes[index] == UInt8(ascii: "-") { index += 1 }
            guard digits() > 0 else { throw fail("Expected a digit") }
            whole = false
        }
        if whole && integer <= 15 {
            var value: Int64 = 0
            for offset in integerStart..<index { value = value * 10 + Int64(bytes[offset] - UInt8(ascii: "0")) }
            return negative ? -Double(value) : Double(value)
        }
        let text = String(decoding: UnsafeBufferPointer(rebasing: bytes[start..<index]), as: UTF8.self)
        guard let value = Double(text), value.isFinite else { throw fail("Number out of range") }
        return value
    }
}
