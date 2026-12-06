import Foundation

/// A sandbox project's sandbox as home shows it: being made, failed to be
/// made, or as it runs.
public enum ProjectStatus: String, Equatable, Sendable {
    case building, failed, running, stopped, unreachable, unavailable, updating, starting

    /// As home shows it: one never finished says so.
    public var label: String { self == .failed ? "not finished" : rawValue }

    public init(project: WireSandboxProject, jobs: Jobs) {
        let job = jobs.latest(.projectCreate, target: project.name).flatMap { $0.person == nil ? $0 : nil }
        // Made again on a new image: neither unfinished nor unavailable while it lasts.
        if project.updating(jobs: jobs, person: nil) {
            self = .updating
            return
        }
        switch project.state {
        // The job's own end is trusted over a list read before the sandbox linked:
        // done is running, not building, until the list catches up.
        // With no create running it was never finished: it failed, or a restart
        // cut it off (the worker finishes those itself); never building for good.
        case .absent:
            switch job?.state {
            case .running: self = .building
            case .done: self = .running
            default: self = .failed
            }
        case _ where job?.state == .running: self = .building
        case .running: self = .running
        case .stopped: self = .stopped
        case .unreachable: self = .unreachable
        case .unavailable: self = .unavailable
        case .updating: self = .updating
        case .starting: self = .starting
        }
    }
}

extension Tree {
    /// Home with every project of this person's that has no agents: their own
    /// sandbox projects, with how each sandbox is, projects shared with them,
    /// and every other project the app knows whose chats are all gone. They
    /// follow the projects with agents, which keep their place. Chats is always
    /// listed, first: with only the Master in it, as an empty project.
    /// `chatGroups` are the groups any chat is in, the Master's included: those
    /// are no project whose chats are all gone.
    /// `received` names the groups of shares this person still receives: a
    /// share that ended leaves its group behind.
    public func withProjects(
        _ sandboxes: [WireSandboxProject], jobs: Jobs, groups: [String: ProjectGroup], received: Set<String> = [],
        filter: String = "", chatGroups: Set<String> = []
    ) -> Tree {
        let query = filter.trimmingCharacters(in: .whitespaces)
        var shown = Set(sections.map(\.title))
        var extra: [TreeSection] = []
        func add(_ section: TreeSection) {
            guard !shown.contains(section.title),
                query.isEmpty || section.title.range(of: query, options: [.caseInsensitive, .diacriticInsensitive]) != nil
            else { return }
            shown.insert(section.title)
            extra.append(section)
        }
        for group in groups.values.sorted(by: { $0.name < $1.name }) where group.sharedBy != nil && received.contains(group.id) {
            add(TreeSection(id: group.id, title: group.name, rows: []))
        }
        let chats = Kit.constants.chats
        var first: [TreeSection] = []
        if !shown.contains(chats), query.isEmpty || chats.range(of: query, options: [.caseInsensitive, .diacriticInsensitive]) != nil {
            let id = groups.values.first { $0.sharedBy == nil && $0.name == chats }?.id ?? "chats"
            shown.insert(chats)
            first.append(TreeSection(id: id, title: chats, rows: []))
        }
        for project in sandboxes where project.name != chats {
            let id = groups.values.first { $0.sharedBy == nil && $0.name == project.name }?.id ?? "sandbox:\(project.name)"
            add(TreeSection(id: id, title: project.name, rows: [], status: ProjectStatus(project: project, jobs: jobs)))
        }
        // A project of one's own whose chats are all gone, as auto-delete leaves
        // it: still there to open, see its history, and start in.
        for group in groups.values.sorted(by: { $0.name < $1.name }) where group.sharedBy == nil && !chatGroups.contains(group.id) {
            add(TreeSection(id: group.id, title: group.name, rows: []))
        }
        // One with agents keeps its sandbox's label too: its group's state, live,
        // else the sandbox projects' list.
        let marked = sections.map { section -> TreeSection in
            guard section.status == nil else { return section }
            var section = section
            if let group = groups[section.id], group.sharedBy == nil, let sandbox = group.sandbox {
                section.status = ProjectStatus(rawValue: sandbox.state.rawValue)
            } else if let project = sandboxes.first(where: { $0.name == section.title }) {
                section.status = ProjectStatus(project: project, jobs: jobs)
            }
            return section
        }
        return Tree(master: master, sections: first + marked + extra)
    }
}

extension Listing {
    /// Every project home lists, in the one order both its layouts list them:
    /// Chats, pinned ones, those with chats by latest activity, exited chats
    /// counted, then those with none (`Tree.withProjects`), then those only
    /// history knows, newest first, then those only a vendetta.toml in `files`
    /// names. Each section holds every chat it has, exited ones included;
    /// those history or a file alone knows hold none.
    public func home(
        pins: Pins, sandboxes: [WireSandboxProject], jobs: Jobs, received: Set<String> = [],
        history: [HistoryEntry] = [], files: ProjectFiles = ProjectFiles(), starting: Set<String> = []
    ) -> Tree {
        pins.arrange(tree(exited: true, starting: starting))
            .withProjects(sandboxes, jobs: jobs, groups: groups, received: received, chatGroups: chatGroups)
            .withKnown(history: history, files: files)
    }
}

extension Tree {
    /// With an empty section after the rest for each project only history
    /// knows, with exited conversations, newest first, then for each only a
    /// vendetta.toml in `files` names.
    public func withKnown(history: [HistoryEntry], files: ProjectFiles = ProjectFiles()) -> Tree {
        var known = Set(sections.map(\.title))
        var tree = self
        for entry in history.sorted(by: { $0.updated > $1.updated }) where entry.exited && !entry.project.isEmpty {
            guard known.insert(entry.project).inserted else { continue }
            tree.sections.append(TreeSection(id: "project:\(entry.project)", title: entry.project, rows: []))
        }
        for file in files.files where known.insert(file.project).inserted {
            tree.sections.append(TreeSection(id: "project:\(file.project)", title: file.project, rows: []))
        }
        return tree
    }

    /// This tree's sections in `home`'s order, with every project of `home`'s
    /// among them: one this tree leaves out, as when its chats have all
    /// exited and exited ones are hidden, is there with no rows. With a
    /// `query`, only those this tree found, and those whose name holds it.
    public func inHomeOrder(_ home: Tree, query: String = "") -> Tree {
        var shown = Dictionary(sections.map { ($0.id, $0) }, uniquingKeysWith: { first, _ in first })
        var ordered: [TreeSection] = []
        for section in home.sections {
            if let found = shown.removeValue(forKey: section.id) {
                ordered.append(found)
            } else if TreeSection.matches(section.title, query) {
                ordered.append(TreeSection(id: section.id, title: section.title, rows: [], status: section.status))
            }
        }
        ordered += sections.filter { shown[$0.id] != nil }
        return Tree(master: master, sections: ordered)
    }
}

extension Tree {
    /// Home lists no project but Chats, empty, which is always there.
    public var listsNothing: Bool {
        sections.allSatisfy { $0.title == Kit.constants.chats && $0.rows.isEmpty }
    }
}

extension Jobs {
    /// Whose sandbox projects to reread: each project job that started or
    /// ended since `before`, by its person (nil for one's own).
    public func changedProjects(since before: Jobs) -> [String?] {
        let kinds: Set<WireJobKind> = [.projectCreate, .projectRemove, .sandboxRecreate, .sandboxesUpdate]
        let was = Dictionary(before.all.map { ($0.id, $0.state) }, uniquingKeysWith: { first, _ in first })
        var seen: [String?] = []
        for job in all where kinds.contains(job.kind) && was[job.id] != job.state && !seen.contains(job.person) {
            seen.append(job.person)
        }
        return seen
    }
}
