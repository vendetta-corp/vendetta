import SwiftUI
import VendettaKit

private let uncertainHint = "It may have happened; check the chat before trying again."

/// Moves a chat to another of the owner's linked computers: computer picker,
/// confirmation of what stays behind (with "Move now" mid-turn), Move anyway, and project picker.
struct MoveChatSheet: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    let topic: String

    private enum Step {
        case pick
        case confirm(KitMoveTarget)
        case working(KitMoveTarget, String)
        case confirmCopy(KitMoveTarget, knowing: String, message: String, project: String?, stop: String?)
        case pickProject(KitMoveTarget, message: String, knowing: String?, stop: String?)
        case failed(String)
    }

    @State private var step: Step = .pick
    @State private var moveTask: Task<Void, Never>?

    private var info: Topic? {
        model.state.topics[topic]
    }

    private var inTurn: Bool {
        guard let state = info?.state else { return false }
        switch state {
        case .running, .question, .approval, .starting: return true
        default: return false
        }
    }

    private var targets: [KitMoveTarget] {
        ChatMove.targets(workers: model.workers, topicWorkerId: info?.worker?.id, selfWorker: model.pairedWorker)
    }

    private var fromComputer: String? {
        ChatMove.currentComputer(
            workers: model.workers, topicWorkerId: info?.worker?.id, topicWorkerName: info?.worker?.name, selfWorker: model.pairedWorker)
    }

    var body: some View {
        NavigationStack {
            content
                .navigationTitle("Move to another computer")
                .navigationBarTitleDisplayMode(.inline)
                .toolbar {
                    ToolbarItem(placement: .cancellationAction) {
                        Button("Cancel") { dismiss() }
                    }
                }
        }
        .presentationDetents([.medium, .large])
        .onChange(of: info == nil, initial: true) { _, gone in
            if gone { dismiss() }
        }
        .onDisappear { moveTask?.cancel() }
    }

    @ViewBuilder private var content: some View {
        switch step {
        case .pick:
            List(targets, id: \.id) { target in
                Button { choose(target) } label: {
                    Label(target.name, systemImage: target.os == "macos" ? "laptopcomputer" : "desktopcomputer")
                }
                .accessibilityIdentifier("move-target-\(target.name)")
            }
        case .confirm(let target):
            VStack(alignment: .leading, spacing: 16) {
                Text(ChatMove.confirmSentence(to: target.name, inTurn: inTurn))
                    .foregroundStyle(Quiet.ink)
                HStack(spacing: 12) {
                    Button("Cancel") { dismiss() }
                        .buttonStyle(.bordered)
                    if inTurn {
                        Button("Move now") { startMove(target, stop: "now") }
                            .buttonStyle(.bordered)
                            .accessibilityIdentifier("move-now")
                    }
                    Button(inTurn ? "Move when done" : "Move") { startMove(target) }
                        .buttonStyle(.borderedProminent)
                        .accessibilityIdentifier("move-confirm")
                }
                Spacer()
            }
            .padding()
        case .working(_, let label):
            VStack(spacing: 12) {
                ProgressView()
                Text(label).foregroundStyle(Quiet.ink2)
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        case .confirmCopy(let target, let knowing, let message, let project, let stop):
            VStack(alignment: .leading, spacing: 16) {
                Text(message).foregroundStyle(Quiet.ink)
                HStack(spacing: 12) {
                    Button("Cancel") { dismiss() }
                        .buttonStyle(.bordered)
                    Button("Move anyway") {
                        startMove(target, knowing: knowing, project: project, stop: stop)
                    }
                    .buttonStyle(.borderedProminent)
                    .accessibilityIdentifier("move-anyway")
                }
                Spacer()
            }
            .padding()
        case .pickProject(let target, let message, let knowing, let stop):
            List {
                Section(message) {
                    ForEach(model.projects.compactMap { p -> (String, String)? in
                        guard let id = p.record else { return nil }
                        return (id, p.name)
                    }, id: \.0) { id, name in
                        Button(name) {
                            startMove(target, knowing: knowing, project: id, stop: stop)
                        }
                    }
                }
            }
        case .failed(let message):
            VStack(alignment: .leading, spacing: 16) {
                Text(message).foregroundStyle(Quiet.ink)
                Button("Close") { dismiss() }
                    .buttonStyle(.bordered)
                Spacer()
            }
            .padding()
        }
    }

    private func choose(_ target: KitMoveTarget) {
        if case .working = step { return }
        step = .confirm(target)
    }

    private func startMove(
        _ target: KitMoveTarget, knowing: String? = nil, project: String? = nil, stop: String? = nil
    ) {
        if case .working = step { return }
        step = .working(target, "Moving to \(target.name)…")
        moveTask?.cancel()
        moveTask = Task { await attempt(target, knowing: knowing, project: project, stop: stop) }
    }

    private func attempt(
        _ target: KitMoveTarget, knowing: String? = nil, project: String? = nil, stop: String? = nil
    ) async {
        step = .working(target, "Moving to \(target.name)…")
        switch await model.moveAgent(
            topic: topic, to: target.name, from: fromComputer, knowing: knowing, project: project,
            stop: stop)
        {
        case .done:
            dismiss()
        case .uncertain(let message):
            guard !Task.isCancelled else { return }
            step = .failed("\(message) \(uncertainHint)")
            _ = await model.moveAgent(topic: topic, from: fromComputer)
        case .failed(let reason, let message):
            guard !Task.isCancelled else { return }
            let decision = ChatMove.decide(reason: reason, message: message)
            switch decision.kind {
            case "confirmCopy":
                step = .confirmCopy(
                    target, knowing: decision.knowing ?? "copy_lacks", message: decision.message,
                    project: project, stop: stop)
            case "pickProject":
                if model.projects.isEmpty { _ = await model.refreshProjects() }
                step = .pickProject(target, message: decision.message, knowing: knowing, stop: stop)
            default:
                step = .failed(decision.message)
            }
        }
    }
}
