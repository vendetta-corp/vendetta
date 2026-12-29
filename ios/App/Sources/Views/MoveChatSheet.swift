import SwiftUI
import VendettaKit

private let uncertainHint = "It may have happened; check the chat before trying again."

/// Moves a chat to another of the owner's linked computers: computer picker,
/// server-driven stop confirmation on `chat_runs`, 20 s retry, Move anyway, and project picker.
struct MoveChatSheet: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    let topic: String

    private enum Step {
        case pick
        case confirmStop(KitMoveTarget)
        case working(KitMoveTarget, String)
        case confirmCopy(KitMoveTarget, knowing: String, message: String, project: String?)
        case pickProject(KitMoveTarget, message: String, knowing: String?)
        case failed(String)
    }

    @State private var step: Step = .pick
    @State private var moveTask: Task<Void, Never>?

    private var info: Topic? {
        model.state.topics[topic]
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
        case .confirmStop(let target):
            VStack(alignment: .leading, spacing: 16) {
                Text(ChatMove.stopSentence(to: target.name))
                    .foregroundStyle(Quiet.ink)
                HStack(spacing: 12) {
                    Button("Cancel") { dismiss() }
                        .buttonStyle(.bordered)
                    Button("Yes") { startStopAndMove(target) }
                        .buttonStyle(.borderedProminent)
                        .accessibilityIdentifier("move-confirm-stop")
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
        case .confirmCopy(let target, let knowing, let message, let project):
            VStack(alignment: .leading, spacing: 16) {
                Text(message).foregroundStyle(Quiet.ink)
                HStack(spacing: 12) {
                    Button("Cancel") { dismiss() }
                        .buttonStyle(.bordered)
                    Button("Move anyway") {
                        startMove(target, knowing: knowing, project: project)
                    }
                    .buttonStyle(.borderedProminent)
                    .accessibilityIdentifier("move-anyway")
                }
                Spacer()
            }
            .padding()
        case .pickProject(let target, let message, let knowing):
            List {
                Section(message) {
                    ForEach(model.projects.compactMap { p -> (String, String)? in
                        guard let id = p.record else { return nil }
                        return (id, p.name)
                    }, id: \.0) { id, name in
                        Button(name) {
                            startMove(target, knowing: knowing, project: id)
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
        startMove(target)
    }

    private func startStopAndMove(_ target: KitMoveTarget) {
        if case .working = step { return }
        guard let live = info else {
            dismiss()
            return
        }
        switch live.state {
        case .running, .question, .approval, .starting:
            step = .failed("Move once the turn has ended")
            return
        default:
            break
        }
        step = .working(target, "Stopping agent…")
        moveTask?.cancel()
        moveTask = Task { await stopAndMove(target) }
    }

    private func startMove(_ target: KitMoveTarget, knowing: String? = nil, project: String? = nil) {
        if case .working = step { return }
        step = .working(target, "Moving to \(target.name)…")
        moveTask?.cancel()
        moveTask = Task { await attempt(target, knowing: knowing, project: project) }
    }

    private func stopAndMove(_ target: KitMoveTarget) async {
        switch await model.stop(topic: topic) {
        case .done, .alreadyStopping:
            guard !Task.isCancelled else { return }
            await attempt(target, stoppedJustNow: true, startedAt: Date())
        case .failed(let message):
            guard !Task.isCancelled else { return }
            step = .failed(message)
        case .uncertain(let message):
            guard !Task.isCancelled else { return }
            step = .failed("\(message) \(uncertainHint)")
            _ = await model.moveAgent(topic: topic, from: fromComputer)
        }
    }

    private func attempt(
        _ target: KitMoveTarget, knowing: String? = nil, project: String? = nil,
        stoppedJustNow: Bool = false, startedAt: Date = Date()
    ) async {
        step = .working(target, "Moving to \(target.name)…")
        switch await model.moveAgent(
            topic: topic, to: target.name, from: fromComputer, knowing: knowing, project: project)
        {
        case .done:
            dismiss()
        case .uncertain(let message):
            guard !Task.isCancelled else { return }
            step = .failed("\(message) \(uncertainHint)")
            _ = await model.moveAgent(topic: topic, from: fromComputer)
        case .failed(let reason, let message):
            guard !Task.isCancelled else { return }
            let elapsed = UInt32(max(0, Date().timeIntervalSince(startedAt) * 1000))
            let decision = ChatMove.decide(
                reason: reason, message: message, stoppedJustNow: stoppedJustNow, elapsedMs: elapsed)
            switch decision.kind {
            case "confirmStop":
                step = .confirmStop(target)
            case "retry":
                try? await Task.sleep(nanoseconds: ChatMove.copyLacksPollNs)
                guard !Task.isCancelled else { return }
                await attempt(
                    target, knowing: knowing, project: project, stoppedJustNow: stoppedJustNow, startedAt: startedAt)
            case "confirmCopy":
                step = .confirmCopy(target, knowing: decision.knowing ?? "copy_lacks", message: decision.message, project: project)
            case "pickProject":
                if model.projects.isEmpty { _ = await model.refreshProjects() }
                step = .pickProject(target, message: decision.message, knowing: knowing)
            default:
                step = .failed(decision.message)
            }
        }
    }
}
