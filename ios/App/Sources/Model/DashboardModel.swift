import Foundation
import MuxscopeKit
import SwiftUI

/// A needs-you card answered from the dashboard: the message pressed, and when.
struct DashboardAnswer: Equatable {
    var message: String
    var at: Date
}

extension Animation {
    /// Cards moving between lanes and in their lane, the same feel as the web's.
    static let dashboardMove = Animation.spring(response: 0.38, dampingFraction: 0.86)
    /// An answered card leaving Needs you.
    static let cardCollapse = Animation.easeOut(duration: 0.25)
}

extension WireOverviewAgent {
    /// Its dashboard card's key: the conversation, as the kit keys it.
    var cardKey: String { conversation_key.isEmpty ? id : conversation_key }
}

/// The dashboard: its lanes, answering cards in place, and project colours.
extension AppModel {
    /// How long a card answered in place waits for its question to close
    /// before it comes back, saying so.
    static let answerPatience: TimeInterval = 10
    /// How long it stays out of Needs you at most while the overview has not moved it.
    static let answerLongest: TimeInterval = 60

    /// The dashboard for the overview and `filter`, laid out again only when either changed.
    func dashboard(_ filter: DashboardFilter) -> Dashboard {
        guard let wire = overview?.wire else { return Dashboard() }
        let filter = filter.following(listing.topics)
        if let laidOut, laidOut.filter == filter, laidOut.overview == wire { return laidOut.dashboard }
        let dashboard = Dashboard.read(wire, filter: filter)
        laidOut = (wire, filter, dashboard)
        return dashboard
    }

    /// Narrows the dashboard to a manager and its whole team, as its card's Show Team does.
    func showTeam(_ manager: String) {
        Haptics.select()
        guard !dashboardFilter.managers.contains(manager) else { return }
        withAnimation(.dashboardMove) { dashboardFilter.managers.append(manager) }
    }

    /// Drops one active part of the dashboard's filter.
    func removeFilter(_ chip: DashboardFilter.Chip) {
        Haptics.select()
        withAnimation(.dashboardMove) { dashboardFilter = dashboardFilter.removing(chip) }
    }

    /// Drops every part of the dashboard's filter.
    func clearFilters() {
        Haptics.select()
        withAnimation(.dashboardMove) { dashboardFilter = DashboardFilter() }
    }

    /// A team chip's or menu's name: its manager's title.
    func teamName(_ manager: String) -> String { listing.topics[manager]?.title ?? manager }

    /// A lane's cards as shown: Needs you without those just answered here.
    func shown(_ lane: DashboardLane, in dashboard: Dashboard) -> [DashboardCard] {
        let cards = dashboard.cards(lane)
        guard lane == .needs, !answered.isEmpty else { return cards }
        return cards.filter { answered[$0.key] == nil }
    }

    /// What a needs-you card answers in place, from its chat's newest open menu.
    func cardAnswer(_ agent: WireOverviewAgent) -> CardAnswer? {
        guard agent.state == .question || agent.state == .approval, let topic = agent.topic else { return nil }
        return CardAnswer.of(state.messages[topic] ?? [])
    }

    /// Answers a needs-you card in place with the chat's own button. Once the
    /// press is sent the card collapses out of Needs you until the overview
    /// moves it; a press that cannot go leaves it, with why.
    func answer(_ key: String, _ button: Choice, on message: Message) async {
        answerErrors[key] = nil
        Haptics.select()
        let frame: JSON = [
            "type": "press", "topic": message.topic.map(JSON.string) ?? .null,
            "message": .string(message.id), "data": .string(button.data),
        ]
        guard await send(frame).value else {
            Haptics.error()
            answerErrors[key] = "Offline. Choice not sent."
            return
        }
        withAnimation(.cardCollapse) { answered[key] = DashboardAnswer(message: message.id, at: .now) }
        Task { @MainActor [weak self] in
            try? await Task.sleep(nanoseconds: UInt64(Self.answerPatience * 1_000_000_000) + 100_000_000)
            self?.settleAnswers()
        }
        await refreshOverview()
    }

    /// Brings back the cards answered here that the overview moved on, that
    /// ask again, or whose answer was not taken (with why).
    func settleAnswers(now: Date = .now) {
        guard !answered.isEmpty else { return }
        let asking = Dictionary(
            (overview?.wire.attention ?? []).map { ($0.cardKey, $0) }, uniquingKeysWith: { first, _ in first })
        var next = answered
        var errors = answerErrors
        for (key, answer) in answered {
            guard let agent = asking[key] else {
                next[key] = nil
                continue
            }
            let waited = now.timeIntervalSince(answer.at)
            let open = cardAnswer(agent)
            if let open, open.message.id != answer.message {
                // It asks something new.
                next[key] = nil
            } else if open != nil, waited >= Self.answerPatience {
                next[key] = nil
                errors[key] = "Not answered yet. Open the chat to answer."
            } else if waited >= Self.answerLongest {
                next[key] = nil
            }
        }
        guard next != answered || errors != answerErrors else { return }
        withAnimation(.dashboardMove) {
            answered = next
            answerErrors = errors
        }
    }

    /// The history entry an ended card resumes.
    func endedEntry(_ agent: WireOverviewAgent) -> HistoryEntry? {
        guard agent.state == .exited, !agent.id.isEmpty else { return nil }
        let chat = agent.topic.flatMap { listing.topics[$0] }
        let kept = chat?.kept ?? agent.kept
        return HistoryEntry(
            wire: WireHistoryEntry(
                id: agent.id, title: agent.title, provider: agent.provider, project: agent.project, state: agent.state,
                updated_ms: agent.updated_ms, topic: agent.topic, conversation_key: agent.conversation_key, kept: kept,
                ephemeral: chat?.ephemeral ?? agent.ephemeral, deletes_ms: kept ? nil : chat?.deletesMs ?? agent.deletes_ms,
                machine: chat?.machine ?? agent.machine, declared: agent.declared, shared: agent.shared))
    }

    // MARK: Colour that means a project or a manager

    /// Each project's colour, 0 to 11, from the overview's last read, by
    /// project name; a project shared with the owner by `project@person`.
    var projectColors: [String: UInt32] { overview?.wire.projectColors ?? [:] }

    /// The project's colour, or nil while the overview has given it none.
    func projectColor(_ project: String) -> UInt32? { projectColors[project] }

    /// A project's colour as a list shows it: a shared one's (`group` its
    /// group here) under its sharer's person, apart from a same-named one of the owner's.
    func projectColor(_ project: String, group: String?) -> UInt32? {
        guard let target = colorTarget(project, group: group) else { return nil }
        return projectColors[target.person.map { "\(target.project)@\($0)" } ?? target.project]
    }

    /// What `canvas_color` names for a project as a list shows it: its own
    /// name, or for one another person shares (`group` its group here) its
    /// name and their person, nil until the share says who.
    func colorTarget(_ project: String, group: String?) -> (project: String, person: String?)? {
        guard let group = group.flatMap({ listing.groups[$0] }), group.sharedBy != nil else { return (project, nil) }
        guard let share = shares?.received(group: group.id) else { return nil }
        return (share.project, share.person)
    }

    /// A manager's own colour, the same on every device: from its chat id,
    /// which the server gives the conversation once and keeps across resumes.
    func managerColor(_ topic: Topic) -> UInt32? {
        guard topic.manager else { return nil }
        return ManagerColor.index(key: topic.id, projectColor: projectColor(listing.projectName(topic), group: topic.group))
    }

    /// The colour of the manager `id`, for a member's reference and the team rail.
    func managerColor(id: String?) -> UInt32? {
        id.flatMap { listing.topics[$0] }.flatMap(managerColor)
    }

    /// Gives a project, live or not, another of the 12 colours for every app;
    /// everything drawn in it changes at once, then the overview is read again.
    /// `person` names another person's shared project.
    @discardableResult
    func setProjectColor(_ project: String, person: String? = nil, color: UInt32) async -> Bool {
        if ProjectColor.all.contains(color), let wire = overview?.wire {
            overview = Overview(wire: wire.recolored(project, person: person, to: color))
        }
        var args: [String: JSON] = ["project": .string(project), "color": .number(Double(color))]
        if let person { args["person"] = .string(person) }
        let outcome = await request("agents", "canvas_color", .object(args), timeout: 20)
        switch outcome {
        case .done: Haptics.select()
        case .failed(let message):
            Haptics.error()
            toast = Toast(text: message, isError: true)
        case .uncertain(let message):
            Haptics.error()
            toast = Toast(text: "\(message) Its color may have changed.", isError: true)
        }
        await refreshOverview()
        if case .done = outcome { return true }
        return false
    }

    /// Reads the overview for the home list's colours when one of `projects`
    /// has none yet, at most once a minute; the dashboard keeps its own rereads.
    func readColors(for projects: [String]) async {
        guard link == .online else { return }
        let colors = projectColors
        guard overview == nil || projects.contains(where: { colors[$0] == nil }) else { return }
        if let read = colorsRead, Date.now.timeIntervalSince(read) < 60 { return }
        colorsRead = .now
        await refreshOverview()
    }
}
