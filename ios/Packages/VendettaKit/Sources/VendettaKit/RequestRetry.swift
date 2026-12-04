/// A request the server refused as busy ran nothing (docs/app-protocol.md):
/// a read is asked again after these pauses; a change never is, the person
/// retries it.
public enum RequestRetry {
    /// Pauses before each new attempt of a read refused as busy: about ten seconds in all.
    public static let busyPauses: [Double] = [0.5, 1, 2, 2.5, 4]

    /// Requests that only read, by kind and action: safe to ask again.
    static let reads: [String: Set<String>] = [
        "agents": ["history", "projects", "options", "project_files", "project_colors", "info", "commands", "team_choices"],
        "schedule": ["list", "history", "preview"],
        "task": ["list"],
        "people": ["list", "overview"],
        "sharing": ["sources", "search"],
        "shares": ["list"],
        "notes": ["people"],
        "projects": ["list", "runtimes"],
        "jobs": ["list"],
        "hosts": ["options", "list"],
        "page": ["open", "load"],
    ]

    public static func isRead(kind: String, action: String = "") -> Bool {
        reads[kind]?.contains(action) ?? false
    }

    /// Whether a frame a client sends only reads.
    public static func isRead(_ fields: [String: JSON]) -> Bool {
        isRead(kind: fields["type"]?.string ?? "", action: fields["action"]?.string ?? "")
    }
}
