import SwiftUI
import VendettaKit

private let uncertainHint = "It may have happened; check the chat before trying again."

/// Confirms moving a chat to a chosen computer (opened from Details → Host):
/// what stays behind (with "Move now" mid-turn), Move anyway, and project picker.
struct MoveChatSheet: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    let topic: String
    let target: KitHostOption

    private enum Step {
        case confirm
        case working(String)
        case confirmCopy(knowing: String, message: String, project: String?, stop: String?)
        case pickProject(message: String, knowing: String?, stop: String?)
        case failed(String)
    }

    @State private var step: Step = .confirm
    @State private var moveTask: Task<Void, Never>?

    private var info: Topic? {
        model.state.topics[topic]
    }

    private var inTurn: Bool {
        guard let info, model.unreachableWorker(info) == nil else { return false }
        switch info.state {
        case .running, .question, .approval, .starting: return true
        default: return false
        }
    }

    private var fromComputer: String? {
        ChatMove.currentComputer(
            workers: model.workers, topicWorkerId: info?.worker?.id, topicWorkerName: info?.worker?.name, selfWorker: model.pairedWorker)
    }

    var body: some View {
        NavigationStack {
            content
                .navigationTitle("Move to \(target.name)?")
                .navigationBarTitleDisplayMode(.inline)
                .toolbar {
                    ToolbarItem(placement: .cancellationAction) {
                        Button("Cancel") { dismiss() }
                    }
                }
        }
        .tint(Quiet.ink)
        .presentationDetents([.height(240), .medium])
        .presentationDragIndicator(.visible)
        .onChange(of: info == nil, initial: true) { _, gone in
            if gone { dismiss() }
        }
        .onDisappear { moveTask?.cancel() }
    }

    @ViewBuilder private var content: some View {
        switch step {
        case .confirm:
            VStack(alignment: .leading, spacing: 16) {
                Text(ChatMove.confirmSentence(to: target.name, inTurn: inTurn))
                    .foregroundStyle(Quiet.ink)
                    .fixedSize(horizontal: false, vertical: true)
                HStack(spacing: 12) {
                    if inTurn {
                        Button("Move now") { startMove(stop: "now") }
                            .buttonStyle(.bordered)
                            .accessibilityIdentifier("move-now")
                    }
                    Button { startMove() } label: {
                        Text(inTurn ? "Move when this turn ends" : "Move").foregroundStyle(Quiet.paper)
                    }
                    .buttonStyle(.borderedProminent)
                    .accessibilityIdentifier("move-confirm")
                }
                Spacer()
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding()
        case .working(let label):
            VStack(spacing: 12) {
                ProgressView()
                Text(label).foregroundStyle(Quiet.ink2)
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        case .confirmCopy(let knowing, let message, let project, let stop):
            VStack(alignment: .leading, spacing: 16) {
                Text(message).foregroundStyle(Quiet.ink)
                HStack(spacing: 12) {
                    Button("Cancel") { dismiss() }
                        .buttonStyle(.bordered)
                    Button {
                        startMove(knowing: knowing, project: project, stop: stop)
                    } label: {
                        Text("Move anyway").foregroundStyle(Quiet.paper)
                    }
                    .buttonStyle(.borderedProminent)
                    .accessibilityIdentifier("move-anyway")
                }
                Spacer()
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding()
        case .pickProject(let message, let knowing, let stop):
            List {
                Section(message) {
                    ForEach(model.projects.compactMap { p -> (String, String)? in
                        guard let id = p.record else { return nil }
                        return (id, p.name)
                    }, id: \.0) { id, name in
                        Button(name) {
                            startMove(knowing: knowing, project: id, stop: stop)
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
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding()
        }
    }

    private func startMove(knowing: String? = nil, project: String? = nil, stop: String? = nil) {
        if case .working = step { return }
        step = .working("Moving to \(target.name)…")
        moveTask?.cancel()
        moveTask = Task { await attempt(knowing: knowing, project: project, stop: stop) }
    }

    private func attempt(knowing: String? = nil, project: String? = nil, stop: String? = nil) async {
        step = .working("Moving to \(target.name)…")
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
                    knowing: decision.knowing ?? "copy_lacks", message: decision.message,
                    project: project, stop: stop)
            case "pickProject":
                if model.projects.isEmpty { _ = await model.refreshProjects() }
                step = .pickProject(message: decision.message, knowing: knowing, stop: stop)
            default:
                step = .failed(decision.message)
            }
        }
    }
}
