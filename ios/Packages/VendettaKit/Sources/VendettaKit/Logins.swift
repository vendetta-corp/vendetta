import Foundation

/// One login a new agent can run on: a login provider (`claude`, `codex`,
/// `google`, or the harness's own, `native`) and where it comes from (`own`,
/// `coordinator`), as the sheet's Login row names it, and why the chosen
/// place refuses it, when it does.
public struct LaunchLogin: Equatable, Hashable, Sendable, Identifiable {
    public var provider: String
    public var source: String
    /// "Claude · This worker", "ChatGPT · Coordinator", "omp's own login".
    public var label: String
    /// Why the chosen place refuses it; nil where it may be picked.
    public var reason: String?

    public init(provider: String, source: String, label: String, reason: String? = nil) {
        self.provider = provider
        self.source = source
        self.label = label
        self.reason = reason
    }

    public var id: String { "\(provider)=\(source)" }
    public var denied: Bool { reason != nil }

    /// `agents create`'s `login`.
    public var wire: JSON { ["provider": .string(provider), "source": .string(source)] }
}

/// A harness's Login row on one place: every login it can run on, in the
/// server's order, those the place refuses with their reason, and the one
/// a start there takes unless another is picked.
public struct LoginRow: Equatable, Sendable {
    public var logins: [LaunchLogin]
    /// The place's default login when it names one, else the harness's;
    /// a refused default gives way to the first login allowed.
    public var preselected: LaunchLogin?

    public init(logins: [LaunchLogin], preselected: LaunchLogin?) {
        self.logins = logins
        self.preselected = preselected
    }

    /// The login a start takes: `picked` (a login's `id`) while the place
    /// allows it, else the preselected one.
    public func login(_ picked: String?) -> LaunchLogin? {
        logins.first { $0.id == picked && !$0.denied } ?? preselected
    }

    /// Whether `picked` must give way, the place refusing it.
    public func refuses(_ picked: String?) -> Bool {
        logins.contains { $0.id == picked && $0.denied }
    }
}

/// How the Login row names a login provider: "Claude", "ChatGPT", "Google".
public func loginProviderName(_ provider: String) -> String {
    switch provider {
    case "claude": "Claude"
    case "codex": "ChatGPT"
    case "google": "Google"
    default: provider
    }
}

/// A login as the Login row says it: "Claude · This worker",
/// "ChatGPT · Coordinator", "omp's own login".
public func launchLoginLabel(harness: String, provider: String, source: String) -> String {
    if provider == "native" { return "\(KnownHarnesses.name(harness))'s own login" }
    return "\(loginProviderName(provider)) · \(source == "coordinator" ? "Coordinator" : "This worker")"
}

extension LaunchOptions {
    /// Why `place` refuses harness `provider` (the empty one is the
    /// default); nil where it may start there, or no place is known.
    public func harnessDenied(_ provider: String, place: String?) -> String? {
        guard let place else { return nil }
        let name = provider.isEmpty ? defaultProvider : provider
        return placement[place][name]["reason"].string
    }

    /// The harness a sheet keeps on `place`: `chosen` while allowed there, else
    /// Default (the empty one) when the default harness is allowed, else the
    /// first allowed; `chosen` when none is.
    public func allowedProvider(_ chosen: String, place: String?) -> String {
        if harnessDenied(chosen, place: place) == nil { return chosen }
        if harnessDenied("", place: place) == nil { return "" }
        return providers.first { harnessDenied($0.provider, place: place) == nil }?.provider ?? chosen
    }

    /// Harness `provider`'s Login row on `place`.
    public func loginRow(_ provider: String, place: String?) -> LoginRow {
        guard let choices = choices(for: provider) else { return LoginRow(logins: [], preselected: nil) }
        let rules = place.map { placement[$0][choices.provider] } ?? .null
        let refused = rules["logins"].array ?? []
        let logins = choices.loginOptions.map { login in
            var login = login
            login.reason = refused.first {
                $0["provider"].string == login.provider && $0["source"].string == login.source
            }.map { $0["reason"].string ?? "Not allowed here" }
            return login
        }
        func named(_ value: JSON) -> LaunchLogin? {
            logins.first { $0.provider == value["provider"].string && $0.source == value["source"].string }
        }
        let preferred = named(rules["default_login"]) ?? choices.defaultLogin.flatMap { id in logins.first { $0.id == id } }
        let preselected = preferred.flatMap { $0.denied ? nil : $0 } ?? logins.first { !$0.denied }
        return LoginRow(logins: logins, preselected: preselected)
    }
}

extension LaunchChoices {
    /// Its models that run on login provider `login`; all of them with none.
    public func models(on login: String?) -> LaunchChoices {
        guard let login else { return self }
        var choices = self
        choices.models = models.filter { modelLogins[$0.id].map { $0 == login } ?? true }
        return choices
    }
}
