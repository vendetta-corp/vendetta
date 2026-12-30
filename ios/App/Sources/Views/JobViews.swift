import SwiftUI
import VendettaKit

extension KitJob: Identifiable {}

/// Reads background jobs while they show and the app is active.
struct ReadsJobs: ViewModifier {
    @Environment(AppModel.self) private var model
    @Environment(\.scenePhase) private var scenePhase
    let reader: JobsReader
    /// Nothing covers them.
    var shows = true

    func body(content: Content) -> some View {
        let running = model.feed(reader.topic).topic?.runningJobs ?? 0
        // The list is read again at once as their number changes; an open job goes on until it says it ended.
        let count = reader.job == nil ? running : 1
        content.task(id: shows && scenePhase == .active && model.link == .online ? count : 0) {
            guard shows, scenePhase == .active, count > 0 else { return }
            await reader.follow(model)
        }
    }
}

/// One background job: what it is, its kind, and how long it has run.
struct JobRow: View {
    let job: KitJob

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 8) {
            VStack(alignment: .leading, spacing: 2) {
                Text(job.title).secondFont().foregroundStyle(Quiet.ink).lineLimit(1)
                if let kind = job.kind { Text(kind).font(.footnote).foregroundStyle(Quiet.ink2).lineLimit(1) }
            }
            Spacer(minLength: 4)
            if let started = job.startedMs { RunningTime(since: Date(timeIntervalSince1970: Double(started) / 1000)) }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .contentShape(Rectangle())
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier("job-\(job.id)")
    }
}

/// What the list's rows don't say, or that they are being read.
struct JobsNote: View {
    let list: KitJobs?

    var body: some View {
        if let words = list == nil ? "Loading…" : list?.note {
            Text(words).secondFont().foregroundStyle(Quiet.ink2).fixedSize(horizontal: false, vertical: true)
                .accessibilityIdentifier("jobs-note")
        }
    }
}

/// One background job in its own sheet.
struct JobSheet: View {
    let topic: String
    let job: KitJob
    @Environment(\.dismiss) private var dismiss
    @State private var detent = PresentationDetent.large

    var body: some View {
        NavigationStack {
            JobDetail(topic: topic, job: job)
                .toolbar { ToolbarItem(placement: .confirmationAction) { Button("Done") { dismiss() } } }
        }
        .tint(Quiet.ink)
        .presentationDetents([.medium, .large], selection: $detent)
    }
}

/// A job's whole command and its latest output, read again while it shows; once it ended it says so
/// and keeps what it showed.
struct JobDetail: View {
    @State private var reader: JobsReader
    private let job: KitJob
    private let scale = CodeScale()

    init(topic: String, job: KitJob) {
        self.job = job
        _reader = State(initialValue: JobsReader(topic: topic, job: job))
    }

    var body: some View {
        let read = reader.open
        let shown = read?.job ?? job
        ScrollView {
            VStack(alignment: .leading, spacing: 16) {
                VStack(alignment: .leading, spacing: 4) {
                    Text(shown.title).font(Quiet.Fonts.title).foregroundStyle(Quiet.ink)
                        .fixedSize(horizontal: false, vertical: true)
                        .accessibilityIdentifier("job-title")
                    HStack(spacing: 6) {
                        if let kind = shown.kind { Text(kind).secondFont().foregroundStyle(Quiet.ink2) }
                        if let started = shown.startedMs, read?.ended != true {
                            RunningTime(since: Date(timeIntervalSince1970: Double(started) / 1000))
                        }
                    }
                }
                if let command = read?.command {
                    VStack(alignment: .leading, spacing: 4) {
                        Text("Command").font(Quiet.Fonts.meta).foregroundStyle(Quiet.faint)
                        Text(verbatim: command).font(scale.font).foregroundStyle(Quiet.ink).textSelection(.enabled)
                            .frame(maxWidth: .infinity, alignment: .leading)
                        if read?.commandCut == true {
                            Text("The rest is not shown").font(Quiet.Fonts.meta).foregroundStyle(Quiet.faint)
                        }
                    }
                    .padding(8)
                    .chatCard(Quiet.paper2)
                    .accessibilityElement(children: .combine)
                    .accessibilityIdentifier("job-command")
                }
                if let output = read?.output {
                    ToolOutputBlock(text: output, cut: read?.outputCut == true, tall: 320, follows: true).chatCard(Quiet.paper2)
                }
                if let words = read == nil ? "Loading…" : read?.note {
                    Text(words).secondFont().foregroundStyle(Quiet.ink2).fixedSize(horizontal: false, vertical: true)
                        .accessibilityIdentifier("job-note")
                }
            }
            .padding(16)
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .background(Quiet.paper)
        .navigationTitle("Background job")
        .navigationBarTitleDisplayMode(.inline)
        .modifier(ReadsJobs(reader: reader))
    }
}
