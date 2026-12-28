import SwiftUI

/// Under the home header: the computer the app is connected to, and the others to choose from.
struct ComputerLine: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        if let computers = model.computers, !computers.workers.isEmpty {
            Menu { ComputerItems() } label: {
                HStack(spacing: 5) {
                    Image(systemName: "server.rack")
                    Text(computers.name).lineLimit(1)
                    Image(systemName: "chevron.down").symbolSize(9, .semibold)
                    Spacer(minLength: 0)
                }
                .font(Quiet.Fonts.meta)
                .foregroundStyle(Quiet.ink2)
                .padding(.horizontal, Quiet.Metrics.side)
                .padding(.bottom, 6)
                .tapArea(above: 8, below: 8)
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Connected to \(computers.name)")
            .accessibilityHint("Chooses another computer")
            .accessibilityIdentifier("computer-line")
        }
    }
}

/// The computers to choose from, the coordinator first.
struct ComputerItems: View {
    @Environment(AppModel.self) private var model
    /// Offers to try the chosen one again.
    var retry = false

    var body: some View {
        if let computers = model.computers {
            if retry { Button("Try again", systemImage: "arrow.clockwise") { model.reconnectNow() } }
            ForEach(computers.all) { computer in
                Button {
                    Haptics.select()
                    computers.choose(computer)
                } label: {
                    Text(computer.name)
                    if computer.url == nil { Text("No address for this iPhone") }
                    if computers.current.id == computer.id { Image(systemName: "checkmark") }
                }
                .disabled(computer.url == nil)
            }
        }
    }
}
