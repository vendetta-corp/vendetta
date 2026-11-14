#if canImport(ActivityKit) && os(iOS)
import ActivityKit

/// The one `ActivityAttributes` type both kinds use; its name is the server's
/// `attributes-type`, and its coded form is `LiveAttributes`'s.
public struct MuxscopeActivity: ActivityAttributes {
    public typealias ContentState = LiveContent

    public var kind: LiveKind
    public var key: String

    public init(kind: LiveKind, key: String) {
        self.kind = kind
        self.key = key
    }
}
#endif
