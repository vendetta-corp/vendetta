import VendettaKit
import SwiftUI

/// Vendetta's native schedules. Failed or uncertain runs block a schedule
/// until the owner checks the agent and starts it again; nothing is retried.
/// Shown as a day agenda: what needs a check on top, then the coming runs by day.
struct SchedulesView: View {
    @Environment(AppModel.self) private var model
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    /// Only this project's schedules, when set.
    var project: String? = nil
    @State private var creating = false
    @State private var confirmStart = false

    var body: some View {
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 0) {
                if let status = model.schedules {
                    if !status.running { stopped }
                    let schedules = status.schedules.filter { project == nil || $0.tmuxSession == project }
                    let paused = schedules.filter(\.recoveryNeeded)
                    let active = schedules.filter(\.isOn)
                    let off = schedules.filter { !$0.recoveryNeeded && (!$0.enabled || $0.consumed) }
                    if schedules.isEmpty {
                        EmptyState("No schedules", "Schedules start or resume an agent with a prompt at set times.") {
                            Button("New schedule") { creating = true }.buttonStyle(QuietButtonStyle(primary: true))
                        }
                        .aloneInScroll()
                    }
                    if !paused.isEmpty {
                        ListLabel("Paused", count: paused.count, tint: Quiet.askInk).padding(.top, Quiet.Metrics.labelAbove)
                        Text("Check the last run, then start it again.").font(Quiet.Fonts.meta).foregroundStyle(Quiet.muted)
                        ForEach(paused) { ScheduleLink(schedule: $0) }
                    }
                    ForEach(ScheduleAgenda.days(active)) { day in
                        ListLabel(ScheduleText.day(day.date)).padding(.top, Quiet.Metrics.labelAbove)
                        ForEach(day.schedules) { ScheduleLink(schedule: $0) }
                    }
                    ForEach(ScheduleAgenda.untimed(active), id: \.title) { group in
                        ListLabel(group.title, count: group.schedules.count).padding(.top, Quiet.Metrics.labelAbove)
                        ForEach(group.schedules) { ScheduleLink(schedule: $0) }
                    }
                    if !off.isEmpty {
                        ListLabel("Off", count: off.count).padding(.top, Quiet.Metrics.labelAbove)
                        ForEach(off) { ScheduleLink(schedule: $0) }
                    }
                } else if let error = model.schedulesError {
                    SchedulesUnavailable(error: error).aloneInScroll()
                } else {
                    ProgressView().frame(maxWidth: .infinity).padding(.top, 40)
                }
            }
            .padding(.horizontal, Quiet.Metrics.side)
            .padding(.bottom, 24)
        }
        .background(Quiet.paper)
        .navigationTitle(project.map { "\($0) schedules" } ?? "Schedules")
        .toolbar {
            ToolbarItem(placement: .primaryAction) {
                Button {
                    creating = true
                } label: {
                    Image(systemName: "plus")
                }
                .accessibilityLabel("New schedule")
                .accessibilityIdentifier("schedule-new")
                .disabled(model.schedules == nil)
            }
        }
        .sheet(isPresented: $creating) { ScheduleEditor(original: nil, project: project) }
        .confirmationDialog("Start the scheduler?", isPresented: $confirmStart, titleVisibility: .visible) {
            Button("Start") { Task { await model.changeSchedule("start", .null, success: "Scheduler started") } }
        } message: {
            Text("Every enabled schedule will run at its time, and enabled one-time schedules that are overdue run once now.")
        }
        .refreshable {
            model.refreshSchedules()
            try? await Task.sleep(nanoseconds: 600_000_000)
        }
        // Read as it opens, and again as the link comes back.
        .task(id: model.isOnline) { model.refreshSchedules() }
        .animation(Quiet.motion(reduceMotion), value: model.schedules)
        .accessibilityIdentifier("schedules-list")
    }

    /// The scheduler does not run: nothing here will, until it starts.
    private var stopped: some View {
        HStack(alignment: .center, spacing: 10) {
            VStack(alignment: .leading, spacing: 2) {
                TintedStatus(state: .exited, text: "Scheduler stopped")
                Text("Nothing runs automatically until it starts.")
                    .font(Quiet.Fonts.meta)
                    .foregroundStyle(Quiet.muted)
            }
            .accessibilityElement(children: .combine)
            Spacer()
            Button("Start") { confirmStart = true }.buttonStyle(QuietButtonStyle())
        }
        .padding(.top, 8)
    }
}

/// The coming runs grouped by the day they fall on, soonest first.
enum ScheduleAgenda {
    struct Day: Identifiable {
        var date: Date
        var schedules: [Schedule]
        var id: Date { date }
    }

    /// Those with no time ahead: the ones run by hand or a webhook, then any whose hours never come.
    static func untimed(_ schedules: [Schedule]) -> [(title: String, schedules: [Schedule])] {
        let untimed = schedules.filter { $0.nextRun == nil }
        return [("On demand", untimed.filter(\.onDemand)), ("No next run", untimed.filter { !$0.onDemand })].filter { !$0.1.isEmpty }
    }

    static func days(_ schedules: [Schedule], calendar: Calendar = .current) -> [Day] {
        let timed = schedules.compactMap { schedule in schedule.nextRun.map { (schedule, $0) } }
            .sorted { $0.1 < $1.1 }
        var days: [Day] = []
        for (schedule, next) in timed {
            let day = calendar.startOfDay(for: next)
            if days.last?.date == day {
                days[days.count - 1].schedules.append(schedule)
            } else {
                days.append(Day(date: day, schedules: [schedule]))
            }
        }
        return days
    }
}

struct ScheduleLink: View {
    let schedule: Schedule

    var body: some View {
        // Pushes within the current stack, so on wide screens the list stays behind it.
        NavigationLink(value: Route.schedule(schedule.id)) {
            ScheduleRow(schedule: schedule)
        }
        .buttonStyle(.plain)
        .accessibilityIdentifier("schedule-\(schedule.id)")
    }
}

/// One schedule: when it runs next, its name and how its last run ended, then how it repeats and where.
struct ScheduleRow: View {
    let schedule: Schedule
    @ScaledMetric(relativeTo: .footnote) private var scale: CGFloat = 1
    @Environment(\.dynamicTypeSize) private var typeSize

    private var timeColumn: CGFloat { Quiet.timeColumn * scale }
    private var off: Bool { !schedule.recoveryNeeded && (!schedule.enabled || schedule.consumed) }

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 12) {
            // Every name starts on one edge, whether or not a time stands before it.
            Group {
                if schedule.recoveryNeeded {
                    OutcomeSign(status: schedule.lastOutcome?.status == .failed ? .failed : .uncertain)
                } else {
                    Text(schedule.nextRun?.formatted(.dateTime.hour().minute()) ?? "")
                        .font(Quiet.Fonts.time)
                        .foregroundStyle(Quiet.ink2)
                        .lineLimit(1)
                        .minimumScaleFactor(0.7)
                }
            }
            .frame(width: timeColumn, alignment: .leading)
            VStack(alignment: .leading, spacing: Quiet.Metrics.lineGap) {
                // Beneath the name where large text leaves no room beside it.
                AdaptiveStack(alignment: .firstTextBaseline, spacing: typeSize.isAccessibilitySize ? Quiet.Metrics.lineGap : 8) {
                    Text(schedule.title)
                        .font(Quiet.Fonts.rowTitle)
                        .foregroundStyle(off ? Quiet.muted : Quiet.ink)
                        .lineLimit(1)
                        .frame(maxWidth: .infinity, alignment: .leading)
                    if let outcome = schedule.lastOutcome {
                        OutcomeLabel(status: outcome.status, sign: !schedule.recoveryNeeded)
                            .font(Quiet.Fonts.meta)
                            .fixedSize()
                    }
                }
                MetaLine(facts)
            }
        }
        .padding(.vertical, Quiet.Metrics.rowPad)
        .frame(maxWidth: .infinity, minHeight: Quiet.Metrics.taskRow, alignment: .leading)
        .rowRule(leading: timeColumn + 12)
        .contentShape(Rectangle())
        .accessibilityElement(children: .combine)
        .accessibilityHint(schedule.file == nil ? "" : "From vendetta.toml, read-only")
    }

    private var facts: [String?] {
        [ScheduleText.rule(schedule), schedule.target == .reuse ? "Same agent" : nil, schedule.tmuxSession,
         schedule.file == nil ? nil : "vendetta.toml"]
    }
}

/// How a run ended, as a sign: in colour only when it failed or nobody knows.
struct OutcomeSign: View {
    let status: RunStatus

    var body: some View {
        Image(systemName: ScheduleText.icon(status))
            .symbolSize(14)
            .foregroundStyle(status == .failed ? Quiet.alarm : status == .uncertain ? Quiet.ask : Quiet.muted)
            .accessibilityHidden(true)
    }
}

struct OutcomeLabel: View {
    let status: RunStatus
    var sign = true

    var body: some View {
        HStack(spacing: 5) {
            if sign { OutcomeSign(status: status) }
            Text(status.label)
        }
        .foregroundStyle(ScheduleText.color(status))
        .accessibilityElement(children: .combine)
    }
}

enum ScheduleText {
    /// When it runs, in the server's words.
    static func timing(_ schedule: Schedule) -> String {
        if let cron = schedule.cron { return schedule.description ?? "Cron \(cron)" }
        if let once = schedule.once { return "Once, \(HubTimeText.within(when(once)))" }
        if schedule.onDemand { return "On demand" }
        return schedule.at ?? ""
    }

    /// The zone a repeating schedule's hours are in.
    static func zone(_ schedule: Schedule) -> String? {
        schedule.cron == nil ? nil : schedule.timezone ?? "UTC"
    }

    /// When it runs, as its row says it: beside a time on the viewer's clock, hours on another one say whose.
    static func rule(_ schedule: Schedule, now: Date = .now, viewer: TimeZone = .current) -> String {
        guard let zone = zone(schedule), otherClock(zone, now: now, viewer: viewer) else { return timing(schedule) }
        return "\(timing(schedule)), \(zone)"
    }

    /// Whether clocks in this zone read otherwise than the viewer's now.
    static func otherClock(_ zone: String, now: Date = .now, viewer: TimeZone = .current) -> Bool {
        guard let there = TimeZone(identifier: zone) else { return true }
        return there.secondsFromGMT(for: now) != viewer.secondsFromGMT(for: now)
    }

    /// A day's heading: "Today · Tue, 22 Dec".
    static func day(_ date: Date) -> String {
        let named = date.formatted(.dateTime.weekday(.abbreviated).day().month(.abbreviated))
        if Calendar.current.isDateInToday(date) { return "Today · \(named)" }
        if Calendar.current.isDateInTomorrow(date) { return "Tomorrow · \(named)" }
        return named
    }

    static func when(_ date: Date) -> String {
        let calendar = Calendar.current
        let time = date.formatted(.dateTime.hour().minute())
        if calendar.isDateInToday(date) { return "Today \(time)" }
        if calendar.isDateInTomorrow(date) { return "Tomorrow \(time)" }
        if calendar.isDateInYesterday(date) { return "Yesterday \(time)" }
        return date.formatted(.dateTime.weekday(.abbreviated).day().month(.abbreviated).hour().minute())
    }

    static func icon(_ status: RunStatus) -> String {
        switch status {
        case .succeeded, .submitted: return "checkmark.circle.fill"
        case .suppressed: return "minus.circle.fill"
        case .failed: return "xmark.circle.fill"
        case .uncertain: return "questionmark.circle.fill"
        case .other: return "circle"
        }
    }

    /// Only a run that needs the owner is tinted: failure in the alarm tone, unknown in the ask tone.
    static func color(_ status: RunStatus) -> Color {
        switch status {
        case .failed: return Quiet.alarmInk
        case .uncertain: return Quiet.askInk
        default: return Quiet.muted
        }
    }
}

/// No list of schedules came yet: why, and another try.
private struct SchedulesUnavailable: View {
    @Environment(AppModel.self) private var model
    let error: String

    var body: some View {
        EmptyState("Schedules unavailable", error) {
            Button("Try again") { model.refreshSchedules() }.buttonStyle(QuietButtonStyle(primary: true))
        }
    }
}

struct ScheduleDetailView: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    let id: String
    @State private var runs: [ScheduleRun]?
    /// The conversation a reusing schedule's runs prompt, as history lists it.
    @State private var conversation = WorkedOut<Conversation, HistoryEntry?>()

    private struct Conversation: Equatable {
        var key: String, history: [HistoryEntry]
    }

    @State private var historyError: String?
    /// Why runs are missing, a sentence for each worker that did not answer.
    @State private var missing: [String] = []
    @State private var editing = false
    @State private var busy: String?
    @State private var confirm: Confirmation?

    enum Confirmation: String, Identifiable {
        case run, delete, startAgain
        var id: String { rawValue }
    }

    private var schedule: Schedule? { model.schedules?.schedules.first { $0.id == id } }
    /// A file schedule by its id in the file.
    private var name: String { schedule?.title ?? id }
    /// A one-time schedule that already ran: checking its run turns nothing on.
    private var over: Bool { schedule?.consumed == true }
    /// What starting it again does.
    private var startsAgain: String {
        if over { return "It already ran, so it stays off." }
        return schedule?.onDemand == true ? "It runs again when you or a webhook run it." : "It runs again at its next time."
    }

    var body: some View {
        Group {
            if let schedule {
                form(schedule)
            } else if model.schedules != nil {
                EmptyState("Schedule removed")
            } else if let error = model.schedulesError {
                SchedulesUnavailable(error: error)
            } else {
                ProgressView()
            }
        }
        .navigationTitle(name)
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            // A file's schedule changes only in its file.
            if let schedule, !schedule.readOnly {
                ToolbarItem(placement: .primaryAction) {
                    Button("Edit") { editing = true }.disabled(busy != nil)
                }
            }
        }
        .sheet(isPresented: $editing) {
            if let schedule { ScheduleEditor(original: schedule) }
        }
        // The runs are read with the list: as it opens, as the link comes back, on a pull, and after a change made here.
        .task(id: model.isOnline) { model.refreshSchedules() }
        .onChange(of: model.schedulesRead) { loadHistory() }
        .task(id: schedule?.conversation?.conversationKey) {
            // History names the reused agent's chat.
            if schedule?.conversation != nil { await model.refreshHistory() }
        }
        .refreshable {
            model.refreshSchedules()
            try? await Task.sleep(nanoseconds: 600_000_000)
        }
        .confirmationDialog(title(confirm), isPresented: confirming, titleVisibility: .visible) {
            switch confirm {
            case .run: Button("Run now") { perform("run", ["id": .string(id)], "Prompt sent") }
            case .delete:
                Button("Delete", role: .destructive) {
                    perform("delete", ["id": .string(id)], "Schedule deleted") { dismiss() }
                }
            case .startAgain:
                Button(over ? "Mark as checked" : "Start again") {
                    perform("enable", ["id": .string(id), "acknowledge_uncertain": true], over ? "Checked" : "Started again")
                }
            case nil: EmptyView()
            }
        } message: {
            switch confirm {
            case .run:
                Text("Starts or resumes the agent and sends the prompt once now, even if the schedule is off. A sent prompt means the agent received it, not that the work is done.")
            case .delete:
                Text("The schedule is removed. Its run history stays.")
            case .startAgain:
                Text("\(startsAgain) The last prompt is not sent again.")
            case nil: EmptyView()
            }
        }
    }

    private var confirming: Binding<Bool> {
        Binding(get: { confirm != nil }, set: { if !$0 { confirm = nil } })
    }

    private func title(_ kind: Confirmation?) -> String {
        switch kind {
        case .run: return "Run \(name) now?"
        case .delete: return "Delete \(name)?"
        case .startAgain: return over ? "Mark \(name) as checked?" : "Start \(name) again?"
        case nil: return ""
        }
    }

    private func form(_ schedule: Schedule) -> some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 0) {
                if schedule.recoveryNeeded {
                    VStack(alignment: .leading, spacing: 8) {
                        Label("Paused: check the last run", systemImage: "exclamationmark.triangle")
                            .font(Quiet.Fonts.heading)
                            .foregroundStyle(Quiet.askInk)
                        Text(recoveryText(schedule))
                            .secondFont()
                            .foregroundStyle(Quiet.ink2)
                            .fixedSize(horizontal: false, vertical: true)
                        Button("I checked it") { confirm = .startAgain }
                            .buttonStyle(QuietButtonStyle())
                            .disabled(busy != nil)
                            .padding(.top, 2)
                    }
                    .quietInset()
                    .padding(.top, 12)
                }
                if let file = schedule.file {
                    ListLabel("Project file").padding(.top, Quiet.Metrics.labelAbove)
                    RuledTable {
                        RuledRow("From", "vendetta.toml", mono: true)
                        RuledRow("Folder", file.folder, mono: true, divider: file.agent != nil)
                        if let agent = file.agent { RuledRow("Prompts", "Declared agent \(agent)", divider: false) }
                    }
                    note("Kept in step with the file: edit the file to change or remove it. You can pause it and run it now here.\n\nInternal id: \(schedule.id)")
                }
                ListLabel("When").padding(.top, Quiet.Metrics.labelAbove)
                RuledTable {
                    RuledRow(label: "Runs") {
                        Text(ScheduleText.timing(schedule))
                            + Text(ScheduleText.zone(schedule).map { ", \($0)" } ?? "").foregroundStyle(Quiet.muted)
                    }
                    if let cron = schedule.cron { RuledRow(label: "Cron") { Text(cron).font(Quiet.Fonts.code) } }
                    if let next = schedule.nextRun {
                        RuledRow("Next run", ScheduleText.when(next))
                    } else if schedule.consumed {
                        RuledRow("Next run", "Already ran")
                    } else if schedule.onDemand {
                        RuledRow("Next run", "When run by hand or a webhook")
                    }
                    RuledRow(label: "Enabled", divider: false) {
                        Toggle("Enabled", isOn: enabledBinding(schedule))
                            .labelsHidden()
                            .disabled(busy != nil || (schedule.consumed && !schedule.recoveryNeeded))
                    }
                }
                ListLabel("Agent").padding(.top, Quiet.Metrics.labelAbove)
                RuledTable {
                    RuledRow("Conversation", schedule.target == .session ? "Resumes one conversation" : schedule.target.label)
                    if schedule.target == .reuse { reused(schedule) }
                    RuledRow(label: "Harness") {
                        if let provider = schedule.provider {
                            HStack(spacing: 5) {
                                ProviderIcon(provider: provider).accessibilityHidden(true)
                                Text(model.harnessName(provider))
                            }
                        } else {
                            Text("Default")
                        }
                    }
                    if let session = schedule.sessionId { RuledRow("Session", session, mono: true) }
                    RuledRow("Project", schedule.tmuxSession)
                    RuledRow("Folder", schedule.cwd, mono: true, divider: false)
                }
                ListLabel("Prompt").padding(.top, Quiet.Metrics.labelAbove)
                Text(schedule.prompt)
                    .secondFont()
                    .foregroundStyle(Quiet.ink)
                    .textSelection(.enabled)
                    .fixedSize(horizontal: false, vertical: true)
                    .quietInset()
                    .padding(.top, 8)
                HStack(spacing: 20) {
                    Button {
                        confirm = .run
                    } label: {
                        HStack(spacing: 6) {
                            Label("Run now", systemImage: "play")
                            if busy == "run" { ProgressView() }
                        }
                        .frame(minWidth: 44, minHeight: 44)
                        .contentShape(Rectangle())
                    }
                    .disabled(busy != nil || schedule.recoveryNeeded)
                    if !schedule.readOnly {
                        Button(role: .destructive) { confirm = .delete } label: {
                            Label("Delete", systemImage: "trash").foregroundStyle(Quiet.alarmInk)
                                .frame(minWidth: 44, minHeight: 44)
                                .contentShape(Rectangle())
                        }
                            .disabled(busy != nil)
                    }
                    Spacer()
                }
                .secondFont(.medium)
                .padding(.top, 8)
                if schedule.recoveryNeeded { note("It runs again once you have checked the last run.") }
                ListLabel("History").padding(.top, Quiet.Metrics.labelAbove)
                history
            }
            .padding(.horizontal, Quiet.Metrics.side)
            .padding(.bottom, 24)
        }
        .background(Quiet.paper)
    }

    @ViewBuilder
    private var history: some View {
        if let runs {
            ForEach(missing, id: \.self) { said in
                Text(said).secondFont().foregroundStyle(Quiet.muted).padding(.vertical, 10)
                    .fixedSize(horizontal: false, vertical: true)
            }
            if runs.isEmpty && missing.isEmpty {
                Text("No runs yet.").secondFont().foregroundStyle(Quiet.muted).padding(.vertical, 10)
            }
            ForEach(runs) { run in
                VStack(spacing: 0) {
                    if let topic = run.topic, model.listing.topics[topic] != nil {
                        Button { model.push(.topic(topic)) } label: {
                            RunRow(run: run).contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                        .accessibilityHint("Opens the chat this run started")
                    } else {
                        RunRow(run: run)
                    }
                    if run.id != runs.last?.id { Hairline() }
                }
            }
        } else if let historyError {
            Text(historyError).secondFont().foregroundStyle(Quiet.muted).padding(.vertical, 10)
        } else {
            ProgressView().padding(.vertical, 10)
        }
    }

    private func note(_ text: String) -> some View {
        Text(text)
            .font(Quiet.Fonts.meta)
            .foregroundStyle(Quiet.muted)
            .fixedSize(horizontal: false, vertical: true)
            .padding(.top, 8)
    }

    /// The agent a reusing schedule's runs prompt, opening its chat when the app has one.
    @ViewBuilder
    private func reused(_ schedule: Schedule) -> some View {
        if let agent = schedule.conversation {
            let entry = conversation(Conversation(key: agent.conversationKey, history: model.history)) { asked in
                asked.history.first { $0.conversationKey == asked.key }
            }
            if let topic = entry?.topic, model.listing.topics[topic] != nil {
                Button { model.push(.topic(topic)) } label: {
                    RuledRow(label: "Agent") {
                        HStack(spacing: 4) {
                            Text(model.listing.displayName(topic))
                            Image(systemName: "arrow.up.right").imageScale(.small).foregroundStyle(Quiet.muted)
                        }
                    }
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityIdentifier("schedule-agent")
                .accessibilityHint("Opens the chat of the agent every run prompts")
            } else {
                RuledRow("Agent", entry?.title ?? agent.sessionId, mono: entry == nil)
            }
            RuledRow("Since", ScheduleText.when(agent.since))
        } else {
            RuledRow("Agent", "The first run starts it")
        }
    }

    private func recoveryText(_ schedule: Schedule) -> String {
        guard let outcome = schedule.lastOutcome else {
            return "The last run did not finish cleanly. Check whether its prompt reached the agent."
        }
        let when = HubTimeText.within(ScheduleText.when(outcome.at))
        switch outcome.status {
        case .failed:
            return "The last run (\(when)) failed. Check the agent before you go on."
        default:
            return "The last run (\(when)) may or may not have reached the agent. Check the agent's conversation before you go on."
        }
    }

    private func enabledBinding(_ schedule: Schedule) -> Binding<Bool> {
        Binding(
            get: { schedule.enabled && !schedule.recoveryNeeded },
            set: { on in
                if schedule.recoveryNeeded { return confirm = .startAgain }
                perform(on ? "enable" : "disable", ["id": .string(id)], on ? "Enabled" : "Disabled")
            })
    }

    private func perform(_ action: String, _ args: JSON, _ success: String, then: (() -> Void)? = nil) {
        busy = action
        Task {
            let outcome = await model.changeSchedule(action, args, success: success)
            busy = nil
            if case .done = outcome { then?() }
        }
    }

    private func loadHistory() {
        Task {
            switch await model.request("schedule", "history", ["id": .string(id)]) {
            case .done(let value):
                runs = ScheduleRun.list(value)
                missing = ScheduleRun.missing(value)
                historyError = nil
            case .failed(let message), .uncertain(let message):
                historyError = message
            }
        }
    }
}

struct RunRow: View {
    let run: ScheduleRun

    var body: some View {
        VStack(alignment: .leading, spacing: Quiet.Metrics.lineGap) {
            HStack(alignment: .firstTextBaseline) {
                if run.finished == nil && run.status == .uncertain {
                    Text("Started, outcome unknown").foregroundStyle(Quiet.askInk)
                } else {
                    OutcomeLabel(status: run.status)
                }
                Spacer()
                Text(ScheduleText.when(run.started))
                    .font(Quiet.Fonts.time)
                    .monospacedDigit()
                    .foregroundStyle(Quiet.muted)
            }
            .secondFont()
            MetaLine(run.manual ? "Run by hand" : nil, run.trigger.map { "Run by \($0)" }, run.tmuxSession)
            if let reason = run.replacedReason {
                Text("Started a new agent: the last one \(reason)")
                    .font(Quiet.Fonts.meta).foregroundStyle(Quiet.askInk)
            }
            if let error = run.error {
                Text(error).font(Quiet.Fonts.meta).foregroundStyle(Quiet.alarmInk).lineLimit(4)
            }
        }
        .padding(.vertical, Quiet.Metrics.rowPad)
        .frame(maxWidth: .infinity, alignment: .leading)
        .accessibilityElement(children: .combine)
    }
}

/// Creates a schedule or replaces one's configuration.
struct ScheduleEditor: View {
    @Environment(AppModel.self) private var model
    @Environment(\.colorScheme) private var scheme
    @Environment(\.dismiss) private var dismiss
    let original: Schedule?
    /// The project a new schedule starts in, as from its schedules screen.
    var project: String? = nil

    enum Repeat: String, CaseIterable, Identifiable {
        case daily = "Every day", weekdays = "Weekdays", weekly = "Weekly", hourly = "Hourly", custom = "Custom"
        var id: Self { self }
    }


    enum Timing: String, CaseIterable, Identifiable {
        case repeating = "Repeatedly", once = "Once", onDemand = "On demand"
        var id: Self { self }
    }

    @State private var id = ""
    @State private var when = Timing.repeating
    private var once: Bool { when == .once }
    @State private var repeatKind = Repeat.daily
    @State private var time = Calendar.current.date(bySettingHour: 9, minute: 0, second: 0, of: Date()) ?? Date()
    @State private var weekday = 2
    @State private var cron = "0 9 * * *"
    @State private var timezone = TimeZone.current.identifier
    @State private var at = Date().addingTimeInterval(3600)
    @State private var target = ScheduleTarget.new
    @State private var provider = ""
    @State private var sessionId = ""
    @State private var sessionFile: String?
    @State private var cwd = ""
    @State private var tmuxSession = ""
    /// A folder the form filled in follows the project; one typed by hand stays.
    @State private var filled = false
    @State private var prompt = ""
    @State private var saving = false
    /// The projects to run it in, by name.
    @State private var projects = WorkedOut<[String], [String]>()
    /// The scheduler's reading of the draft's cron and zone.
    @State private var preview: Result<TimingPreview, AppModel.PreviewProblem>?

    /// What the form holds, kept as a link closes it.
    private struct Fields: Equatable {
        var id: String
        var when: Timing
        var repeatKind: Repeat
        var time: Date
        var weekday: Int
        var cron, timezone: String
        var at: Date
        var target: ScheduleTarget
        var provider, sessionId, cwd, tmuxSession, prompt: String
        var filled: Bool
    }

    private var fields: Fields {
        get {
            Fields(
                id: id, when: when, repeatKind: repeatKind, time: time, weekday: weekday, cron: cron, timezone: timezone, at: at,
                target: target, provider: provider, sessionId: sessionId, cwd: cwd, tmuxSession: tmuxSession, prompt: prompt, filled: filled)
        }
        nonmutating set {
            (id, when, repeatKind, time, weekday) = (newValue.id, newValue.when, newValue.repeatKind, newValue.time, newValue.weekday)
            (cron, timezone, at, target) = (newValue.cron, newValue.timezone, newValue.at, newValue.target)
            (provider, sessionId, cwd) = (newValue.provider, newValue.sessionId, newValue.cwd)
            (tmuxSession, prompt, filled) = (newValue.tmuxSession, newValue.prompt, newValue.filled)
        }
    }

    /// What it opened with: anything else was typed or picked here.
    @State private var opened: Fields?

    /// Something was typed or picked, other than the folder the form fills in.
    private var typed: Bool {
        guard var opened else { return false }
        if filled { opened.cwd = cwd }
        return opened != fields
    }

    private var draftName: String { original.map { "schedule \($0.id)" } ?? "new schedule \(project ?? "")" }

    /// While recovery is needed, only timing and prompt may change.
    private var pinned: Bool { original?.recoveryNeeded == true }

    var body: some View {
        NavigationStack {
            Form {
                Group {
                    if original == nil {
                        Section {
                            TextField("Name", text: $id)
                                .textInputAutocapitalization(.never)
                                .autocorrectionDisabled()
                                .accessibilityIdentifier("schedule-id")
                        } footer: {
                            Text("A unique ID, such as daily-health-check.")
                        }
                    }
                    timing
                    agent
                    Section(label: "Prompt") {
                        TextField("What the agent should do", text: $prompt, axis: .vertical)
                            .lineLimit(4...12)
                            .accessibilityIdentifier("schedule-prompt")
                    }
                }
                .quietFormRows()
            }
            .quietForm()
            .task(id: "\(when) \(builtCron) \(timezone)") { await checkTiming() }
            .navigationTitle(original == nil ? "New schedule" : "Edit schedule")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() } }
                ToolbarItem(placement: .confirmationAction) {
                    if saving {
                        ProgressView()
                    } else {
                        Button(original == nil ? "Add" : "Save", action: save)
                            .disabled(problem != nil)
                            .accessibilityIdentifier("schedule-save")
                    }
                }
            }
            .interactiveDismissDisabled(saving)
            .onAppear {
                guard opened == nil else { return }
                load()
                opened = fields
                if let kept = model.forms.take(draftName, as: Fields.self) { fields = kept }
            }
            .keepsDraft(draftName) { typed ? fields : nil }
            .onChange(of: tmuxSession) { fillFolder() }
            .onChange(of: target) { _, target in
                // Each choice offers its own providers; one it lacks falls back.
                let offered = target.providers
                if !offered.contains(provider) && !(target == .new && provider.isEmpty) {
                    let fallback = model.launchOptions?.defaultProvider ?? ""
                    provider = target == .new ? "" : offered.contains(fallback) ? fallback : offered.first ?? ""
                }
            }
            .onChange(of: model.projects) { fillFolder() }
        }
    }

    private var timing: some View {
        Section {
            Picker("Runs", selection: $when) {
                ForEach(Timing.allCases) { Text($0.rawValue).tag($0) }
            }
            .pickerStyle(.segmented)
            .accessibilityIdentifier("schedule-timing")
            if once {
                DatePicker("At", selection: $at, in: Date()...)
            } else if when == .repeating {
                Picker("Repeat", selection: $repeatKind) {
                    ForEach(Repeat.allCases) { Text($0.rawValue).tag($0) }
                }
                if repeatKind == .weekly {
                    Picker("Day", selection: $weekday) {
                        ForEach(1...7, id: \.self) { Text(Calendar.current.weekdaySymbols[$0 - 1]).tag($0) }
                    }
                }
                if repeatKind == .custom {
                    TextField("Minute hour day month weekday", text: $cron)
                        .font(.body.monospaced())
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()
                } else if repeatKind == .hourly {
                    Stepper("At :\(String(format: "%02d", minute))", value: minuteBinding, in: 0...59)
                } else {
                    DatePicker("Time", selection: $time, displayedComponents: .hourAndMinute)
                }
                TextField("Time zone", text: $timezone)
                    .textInputAutocapitalization(.never)
                    .autocorrectionDisabled()
            }
        } header: {
            ListLabel("When")
        } footer: {
            if let problem = timingProblem {
                Text(problem).foregroundStyle(Quiet.alarmInk)
            } else if when == .repeating, case .success(let preview) = preview, let next = preview.next {
                Text("Next run: \(ScheduleText.when(next)). Missed runs while the scheduler is stopped are skipped.")
            } else if once {
                Text("Runs once. If the scheduler is stopped then, it runs once when it starts.")
            } else if when == .onDemand {
                Text("No time of its own: it runs when you choose Run now, or when a webhook calls it.")
            }
        }
    }

    private var agent: some View {
        Section {
            Picker("Conversation", selection: $target) {
                ForEach(ScheduleTarget.allCases, id: \.self) { Text($0.label).tag($0) }
            }
            .accessibilityIdentifier("schedule-conversation")
            Picker("Harness", selection: $provider) {
                if target == .new { Text("Default").tag("") }
                ForEach(target.providers, id: \.self) { ProviderIcon.item($0, in: model).tag($0) }
            }
            .id(model.logos.generation)
            .task(id: model.harnesses) { model.logos.want(model.harnesses, dark: scheme == .dark) }
            if target == .session {
                TextField("Session ID", text: $sessionId)
                    .font(.body.monospaced())
                    .textInputAutocapitalization(.never)
                    .autocorrectionDisabled()
            }
            HStack {
                TextField("Project (tmux session)", text: $tmuxSession)
                    .textInputAutocapitalization(.never)
                    .autocorrectionDisabled()
                let projects = projects(ownProjects + model.projects.map(\.name)) { Set($0).sorted() }
                if !projects.isEmpty && !pinned {
                    Menu {
                        ForEach(projects, id: \.self) { name in Button(name) { tmuxSession = name } }
                    } label: {
                        Image(systemName: "chevron.up.chevron.down")
                    }
                    .accessibilityLabel("Choose project")
                }
            }
            TextField(
                "Folder",
                text: Binding(
                    get: { cwd },
                    set: {
                        cwd = $0
                        filled = false
                    }))
                .font(.body.monospaced())
                .textInputAutocapitalization(.never)
                .autocorrectionDisabled()
        } header: {
            ListLabel("Agent")
        } footer: {
            if pinned {
                Text("The agent is locked until you check its last run, so it stays with the original conversation.")
            } else if target == .reuse {
                // Panes and terminals only where the person has them.
                let terminal = model.speaksTerminal(tmuxSession.isEmpty ? nil : tmuxSession)
                Text(
                    (forgetsAgent ? "Changing the harness or folder starts a new agent at the next run. " : "")
                        + "The first run starts an agent; later runs prompt that same one, resuming it if it exited."
                        + (terminal ? " Approvals still need you at the terminal." : ""))
            } else if model.speaksTerminal(tmuxSession.isEmpty ? nil : tmuxSession) {
                Text("New and resumed agents open in the project's Agents window. Approvals still need you at the terminal.")
            } else {
                Text("Each run starts an agent in the project, or resumes one.")
            }
        }
        .disabled(pinned)
    }

    /// The agent a reusing schedule keeps goes once its provider or folder changes.
    private var forgetsAgent: Bool {
        guard let original, original.target == .reuse, original.conversation != nil else { return false }
        return provider != (original.provider ?? "") || cwd.trimmingCharacters(in: .whitespaces) != original.cwd
    }

    private var minute: Int { Calendar.current.component(.minute, from: time) }

    private var minuteBinding: Binding<Int> {
        Binding(
            get: { minute },
            set: { time = Calendar.current.date(bySetting: .minute, value: $0, of: time) ?? time })
    }

    private var builtCron: String {
        let calendar = Calendar.current
        let (h, m) = (calendar.component(.hour, from: time), calendar.component(.minute, from: time))
        switch repeatKind {
        case .daily: return "\(m) \(h) * * *"
        case .weekdays: return "\(m) \(h) * * 1-5"
        case .weekly: return "\(m) \(h) * * \(weekday - 1)"
        case .hourly: return "\(m) * * * *"
        case .custom: return cron.trimmingCharacters(in: .whitespaces)
        }
    }

    private var draft: Schedule {
        var schedule = original ?? Schedule(id: id.trimmingCharacters(in: .whitespaces))
        schedule.enabled = true
        schedule.recoveryNeeded = false
        schedule.onDemand = when == .onDemand
        if when == .onDemand {
            schedule.cron = nil
            schedule.at = nil
            schedule.timezone = nil
        } else if once {
            schedule.cron = nil
            schedule.timezone = nil
            // Keep an unchanged one-time value exactly, so a metadata edit does not rearm it.
            if let previous = original?.once, abs(previous.timeIntervalSince(at)) < 1, let text = original?.at {
                schedule.at = text
            } else {
                schedule.at = HubTime.stamp(at)
            }
        } else {
            schedule.at = nil
            schedule.cron = builtCron
            let zone = timezone.trimmingCharacters(in: .whitespaces)
            schedule.timezone = zone.isEmpty ? nil : zone
        }
        schedule.target = target
        schedule.provider = provider.isEmpty ? nil : provider
        schedule.sessionId = target == .session ? sessionId.trimmingCharacters(in: .whitespaces) : nil
        schedule.sessionFile = target == .session ? sessionFile : nil
        schedule.cwd = cwd.trimmingCharacters(in: .whitespaces)
        schedule.tmuxSession = tmuxSession.trimmingCharacters(in: .whitespaces)
        schedule.prompt = prompt
        return schedule
    }

    private var timingProblem: String? {
        if when != .repeating { return nil }
        if case .failure(let problem) = preview { return problem.message }
        return nil
    }

    /// Asks the scheduler about the draft's cron and zone as they are typed.
    private func checkTiming() async {
        // The scheduler previews only a cron; on demand has no time to check.
        guard when == .repeating else {
            preview = nil
            return
        }
        try? await Task.sleep(for: .milliseconds(250))
        guard !Task.isCancelled else { return }
        var args: [String: JSON] = ["cron": .string(builtCron)]
        let zone = timezone.trimmingCharacters(in: .whitespaces)
        if !zone.isEmpty { args["timezone"] = .string(zone) }
        let result = await model.previewSchedule(.object(args))
        if !Task.isCancelled { preview = result }
    }

    private var problem: String? {
        if saving { return "saving" }
        if original == nil && id.trimmingCharacters(in: .whitespaces).isEmpty { return "id" }
        if let timingProblem { return timingProblem }
        if prompt.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { return "prompt" }
        if cwd.trimmingCharacters(in: .whitespaces).isEmpty || tmuxSession.trimmingCharacters(in: .whitespaces).isEmpty {
            return "place"
        }
        if target == .session && (provider.isEmpty || sessionId.trimmingCharacters(in: .whitespaces).isEmpty) { return "session" }
        if target == .reuse && !target.providers.contains(provider) { return "provider" }
        if let original, draft.config == original.config { return "unchanged" }
        return nil
    }

    /// Another person's shared projects run no schedules of this one's.
    private var ownProjects: [String] { model.listing.roll.own }

    /// The chosen project's folder, while the folder is one the form filled in.
    private func fillFolder() {
        let name = tmuxSession.trimmingCharacters(in: .whitespaces)
        guard filled, let folder = model.projects.first(where: { $0.name == name })?.cwd else { return }
        cwd = folder
    }

    private func load() {
        guard let original else {
            filled = true
            if tmuxSession.isEmpty, let first = project ?? ownProjects.first {
                tmuxSession = first
            }
            if model.projects.isEmpty {
                Task { await model.refreshProjects() }
            }
            fillFolder()
            return
        }
        id = original.id
        target = original.target
        provider = original.provider ?? ""
        sessionId = original.sessionId ?? ""
        sessionFile = original.sessionFile
        cwd = original.cwd
        tmuxSession = original.tmuxSession
        prompt = original.prompt
        if let date = original.once {
            when = .once
            at = date
        } else if original.onDemand {
            when = .onDemand
        } else if let text = original.cron {
            timezone = original.timezone ?? ""
            cron = text
            load(cron: text)
        }
    }

    /// Shows a simple cron with the matching controls, and anything else as text.
    private func load(cron text: String) {
        let fields = text.split(separator: " ").map(String.init)
        repeatKind = .custom
        guard fields.count == 5, let m = Int(fields[0]), fields[2] == "*", fields[3] == "*" else { return }
        let calendar = Calendar.current
        if fields[1] == "*" && fields[4] == "*" {
            repeatKind = .hourly
            time = calendar.date(bySettingHour: 0, minute: m, second: 0, of: Date()) ?? time
            return
        }
        guard let h = Int(fields[1]) else { return }
        time = calendar.date(bySettingHour: h, minute: m, second: 0, of: Date()) ?? time
        switch fields[4] {
        case "*": repeatKind = .daily
        case "1-5": repeatKind = .weekdays
        case let day where Int(day).map({ (0...6).contains($0) }) == true:
            repeatKind = .weekly
            weekday = Int(day)! + 1
        default: repeatKind = .custom
        }
    }

    private func save() {
        saving = true
        let config = draft.config
        let going = model.forms.send(draftName)
        Task {
            let outcome = await model.changeSchedule(
                original == nil ? "create" : "update", config, success: original == nil ? "Schedule added" : "Saved")
            saving = false
            guard case .done = outcome else { return model.forms.settle(going, taken: false) }
            model.forms.settle(going, taken: true)
            dismiss()
        }
    }
}

/// A label and its value on one row, or stacked when they do not fit.
struct InfoRow: View {
    let label: String
    let value: String
    var monospaced = false

    init(_ label: String, _ value: String, monospaced: Bool = false) {
        self.label = label
        self.value = value
        self.monospaced = monospaced
    }

    var body: some View {
        ViewThatFits(in: .horizontal) {
            HStack(alignment: .firstTextBaseline) {
                Text(label)
                Spacer(minLength: 12)
                valueText.multilineTextAlignment(.trailing)
            }
            VStack(alignment: .leading, spacing: 2) {
                Text(label)
                valueText
            }
        }
        .accessibilityElement(children: .combine)
    }

    private var valueText: some View {
        Text(value)
            .font(monospaced ? .callout.monospaced() : .body)
            .foregroundStyle(Quiet.ink2)
            .textSelection(.enabled)
    }
}
