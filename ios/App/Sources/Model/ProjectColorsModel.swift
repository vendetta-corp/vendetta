import Foundation
import VendettaKit
import SwiftUI

/// A needs-you card answered in place: the message pressed, and when.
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

/// Agent cards on plugin pages answering in place, and project colours.
extension AppModel {
    /// How long a card answered in place waits for its question to close
    /// before it comes back, saying so.
    static let answerPatience: TimeInterval = 10
    /// How long it stays out of Needs you at most while the overview has not moved it.
    static let answerLongest: TimeInterval = 60
    static let notAnswered = "Not answered yet. Open the chat to answer."

    /// What a needs-you card answers in place: the request its chat's words name, and no other. An approval
    /// they don't say all of is answered in its chat.
    func cardAnswer(_ agent: WireOverviewAgent) -> CardAnswer? {
        guard asking(agent) != nil, let feed = agent.topic.map(feed) else { return nil }
        return cardAnswer(feed)
    }

    /// The same of a chat, whatever card asks for it.
    func cardAnswer(_ feed: ChatFeed) -> CardAnswer? {
        guard let id = feed.asking else { return nil }
        let answer = feed.messages.last { $0.id == id }.flatMap(CardAnswer.init)
        if case .approval = answer, !feed.asksWhole { return nil }
        return answer
    }

    /// The message that asks what a needs-you card waits for.
    private func asking(_ agent: WireOverviewAgent) -> String? {
        guard agent.state == .question || agent.state == .approval else { return nil }
        return agent.topic.flatMap { feed($0).asking }
    }

    /// What is left of its approvals only its terminal answers.
    private func waitsInTerminal(_ agent: WireOverviewAgent) -> Bool {
        guard agent.state == .approval, let feed = agent.topic.map(feed) else { return false }
        return feed.asking == nil && feed.asksText != nil
    }

    /// Answers a needs-you card in place with the chat's own button. Once the
    /// press is sent the card collapses out of Needs you until the overview
    /// moves it; a press that cannot go leaves it, with why.
    func answer(_ key: String, _ button: Choice, on message: Message) async {
        guard await answer(asked: key, button, on: message) else { return }
        withAnimation(.cardCollapse) { answered[key] = DashboardAnswer(message: message.id, at: .now) }
        Task { @MainActor [weak self] in
            try? await Task.sleep(nanoseconds: UInt64(Self.answerPatience * 1_000_000_000) + 100_000_000)
            self?.settleAnswers()
        }
    }

    /// Sends the press; one that cannot go says why on the card of `key`.
    func answer(asked key: String, _ button: Choice, on message: Message) async -> Bool {
        answerErrors[key] = nil
        Haptics.select()
        let frame: JSON = [
            "type": "press", "topic": message.topic.map(JSON.string) ?? .null,
            "message": .string(message.id), "data": .string(button.data), "request": .string(UUID().uuidString),
        ]
        guard await send(frame, saysLost: true).value else {
            Haptics.error()
            answerErrors[key] = "Offline. Choice not sent."
            return false
        }
        return true
    }

    /// Brings back the cards answered here that the page moved on, that
    /// ask again, or whose answer was not taken (with why).
    func settleAnswers(now: Date = .now) {
        guard !answered.isEmpty else { return }
        var asking: [String: WireOverviewAgent] = [:]
        for held in uiPages.values {
            for agent in (held.data?.agents.values).map(Array.init) ?? [] where agent.state == .question || agent.state == .approval {
                if asking[agent.cardKey] == nil { asking[agent.cardKey] = agent }
            }
        }
        var next = answered
        var errors = answerErrors
        for (key, answer) in answered {
            guard let agent = asking[key] else {
                next[key] = nil
                continue
            }
            let waited = now.timeIntervalSince(answer.at)
            let open = self.asking(agent)
            if open.map({ $0 != answer.message }) ?? waitsInTerminal(agent) {
                // It asks something new.
                next[key] = nil
            } else if open != nil, waited >= Self.answerPatience {
                next[key] = nil
                errors[key] = Self.notAnswered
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
                updated_ms: agent.updated_ms, topic: agent.topic, conversation_key: agent.conversation_key, muted: chat?.muted ?? false, kept: kept,
                ephemeral: chat?.ephemeral ?? agent.ephemeral, deletes_ms: kept ? nil : chat?.deletesMs ?? agent.deletes_ms,
                sandbox: chat?.sandbox ?? agent.sandbox, declared: agent.declared, shared: agent.shared, avatar: nil))
    }

    // MARK: Colour that means a project or a manager

    /// Each project's colour, 0 to 11, from the last read, by project name;
    /// a project shared with the owner by `project@person`.
    var projectColors: [String: UInt32] { colors?.projectColors ?? [:] }

    /// The project's colour, or nil while the server has given it none.
    func projectColor(_ project: String) -> UInt32? { projectColors[project] }

    /// A project's colour as a list shows it: a shared one's (`group` its
    /// group here) under its sharer's person, apart from a same-named one of the owner's.
    func projectColor(_ project: String, group: String?) -> UInt32? {
        guard let target = colorTarget(project, group: group) else { return nil }
        return projectColors[target.person.map { "\(target.project)@\($0)" } ?? target.project]
    }

    /// What `canvas_color` names for a project as a list shows it: its own
    /// name, or nil for one another person shares.
    func colorTarget(_ project: String, group: String?, in shown: Listing? = nil) -> (project: String, person: String?)? {
        guard group.flatMap({ (shown ?? listing).groups[$0] })?.sharedBy == nil else { return nil }
        return (project, nil)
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
    /// everything drawn in it changes at once, then the colours are read again.
    /// `person` names another person's shared project.
    @discardableResult
    func setProjectColor(_ project: String, person: String? = nil, color: UInt32) async -> Bool {
        if ProjectColor.all.contains(color), let read = colors {
            colors = read.recolored(project, person: person, to: color)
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
        await refreshColors()
        if case .done = outcome { return true }
        return false
    }

    /// Reads the home list's colours when one of `projects` has none yet, at
    /// most once a minute.
    func readColors(for projects: [String]) async {
        guard link == .online else { return }
        let colors = projectColors
        guard self.colors == nil || projects.contains(where: { colors[$0] == nil }) else { return }
        if let read = colorsRead, Date.now.timeIntervalSince(read) < 60 { return }
        colorsRead = .now
        await refreshColors()
    }
}
