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

/// A harness's Login row on one place (the kit's `logins::row`): every login
/// it can run on, in the server's order, those the place refuses with their
/// reason, and the one a start there takes unless another is picked.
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

extension LaunchOptions {
    /// The kit's place: none chosen is this worker's host.
    private func kitPlace(_ place: String?) -> String { place ?? "" }

    /// The harness a choice names: the empty one is the default.
    private func harness(_ provider: String) -> String { provider.isEmpty ? defaultProvider : provider }

    /// Why `place` refuses harness `provider` (the empty one is the
    /// default); nil where it may start there.
    public func harnessDenied(_ provider: String, place: String?) -> String? {
        guard let verdict = placementVerdict(options: json, place: kitPlace(place), provider: harness(provider)),
            verdict.denied
        else { return nil }
        return verdict.reason ?? "Not allowed here"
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
        let entries = loginsRow(options: json, place: kitPlace(place), provider: harness(provider))
        let logins = entries.map { entry in
            LaunchLogin(
                provider: entry.provider, source: entry.source, label: entry.label,
                reason: entry.allowed ? nil : (entry.reason ?? "Not allowed here"))
        }
        let selected = entries.firstIndex(where: \.selected).map { logins[$0] }
        return LoginRow(logins: logins, preselected: selected)
    }

    /// What the place refuses, one line each, shown under the new agent's
    /// choices: "Codex can't start here: Codex stays off the GPU box", then
    /// for harness `provider`, "Claude · This worker can't be used here: …".
    /// `name` names a harness.
    public func placementNotes(_ provider: String, place: String?, name: (String) -> String) -> [String] {
        let harnesses = providers.compactMap { choices in
            harnessDenied(choices.provider, place: place).map { "\(name(choices.provider)) can't start here: \($0)" }
        }
        guard harnessDenied(provider, place: place) == nil else { return harnesses }
        let logins = loginRow(provider, place: place).logins.compactMap { login in
            login.reason.map { "\(login.label) can't be used here: \($0)" }
        }
        return harnesses + logins
    }

    /// Harness `provider`'s choices with only the models `login` runs; all
    /// of them with none.
    public func choices(for provider: String, on login: LaunchLogin?) -> LaunchChoices? {
        guard var choices = choices(for: provider) else { return nil }
        guard let login else { return choices }
        let offered = loginsModels(options: json, provider: choices.provider, login: login.provider, source: login.source)
        choices.models = offered.compactMap { index in
            choices.models.indices.contains(Int(index)) ? choices.models[Int(index)] : nil
        }
        return choices
    }
}
