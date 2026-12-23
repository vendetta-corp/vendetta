import Foundation

extension TreeSection {
    /// The host its sandbox is on, where that is another computer and no row beneath says so: one put away or
    /// ended and read is only its title.
    public func sandboxHost(folded: Bool, unread: (String) -> Bool) -> String? {
        let said = !folded && topics.contains { $0.sandbox?.host != nil && $0.settled == nil && ($0.state != .exited || unread($0.id)) }
        return said ? nil : sandbox?.host
    }
}

extension Tree {
    /// Each section with how its own group's sandbox is, live.
    /// The server's list holds every project home shows, so none is added.
    public func withStatuses(groups: [String: ProjectGroup]) -> Tree {
        var tree = self
        for index in tree.sections.indices {
            if let group = groups[tree.sections[index].id], group.sharedBy == nil, let sandbox = group.sandbox {
                tree.sections[index].sandbox = sandbox
            }
        }
        return tree
    }
}

extension Listing {
    /// Every project home lists, in the server's order, each with every chat
    /// it has, exited ones included, and how its sandbox is.
    public func home(starting: Set<String> = []) -> Tree {
        tree(exited: true, starting: starting).withStatuses(groups: groups)
    }
}

extension Tree {
    /// Home lists no project but Chats, empty, which is always there.
    public var listsNothing: Bool {
        sections.allSatisfy { $0.title == Kit.constants.chats && $0.rows.isEmpty }
    }
}
