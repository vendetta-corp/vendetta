import VendettaKit
import SwiftUI

/// Vendetta's native schedules. Failed or uncertain runs block a schedule
/// until the owner checks the agent and acknowledges; nothing is retried.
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
                    worker(status)
                    let schedules = status.schedules.filter { project == nil || $0.tmuxSession == project }
                    let attention = schedules.filter(\.recoveryNeeded)
                    let active = schedules.filter { !$0.recoveryNeeded && $0.enabled && !$0.consumed }
                    let off = schedules.filter { !$0.recoveryNeeded && (!$0.enabled || $0.consumed) }
                    if schedules.isEmpty {
                        ContentUnavailableView {
                            Label("No Schedules", systemImage: "calendar.badge.clock")
                        } description: {
                            Text("Schedules start or resume an agent with a prompt at set times.")
                        } actions: {
                            Button("New Schedule") { creating = true }.buttonStyle(.borderedProminent)
                        }
                        .padding(.top, 40)
                    }
                    if !attention.isEmpty {
                        SectionLabel(title: "Needs attention")
                        ForEach(attention) { ScheduleLink(schedule: $0, showsTime: false) }
                        Text("A run failed or its outcome is unknown. These stay paused until you check the agent and acknowledge.")
                            .font(Quiet.Fonts.meta)
                            .foregroundStyle(Quiet.muted)
                            .padding(.top, 8)
                    }
                    ForEach(ScheduleAgenda.days(active)) { day in
                        AgendaDayHeader(date: day.date)
                        ForEach(day.schedules) { ScheduleLink(schedule: $0) }
                    }
                    let untimed = active.filter { $0.nextRun == nil }
                    if !untimed.isEmpty {
                        SectionLabel(title: untimed.allSatisfy(\.onDemand) ? "On demand" : "No set time")
                        ForEach(untimed) { ScheduleLink(schedule: $0, showsTime: false) }
                    }
                    if !off.isEmpty {
                        SectionLabel(title: "Off")
                        ForEach(off) { ScheduleLink(schedule: $0, showsTime: false) }
                    }
                } else if let error = model.schedulesError {
                    ContentUnavailableView {
                        Label("Schedules Unavailable", systemImage: "calendar.badge.exclamationmark")
                    } description: {
                        Text(error)
                    } actions: {
                        Button("Try Again") { model.refreshSchedules() }.buttonStyle(.borderedProminent)
                    }
                    .padding(.top, 40)
                } else {
                    ProgressView().frame(maxWidth: .infinity).padding(.top, 40)
                }
            }
            .padding(.horizontal, Quiet.Metrics.gutter)
            .padding(.bottom, 24)
        }
        .background(Quiet.paper)
        .navigationTitle(project ?? "Schedules")
        .toolbar {
            ToolbarItem(placement: .primaryAction) {
                Button {
                    creating = true
                } label: {
                    Image(systemName: "plus")
                }
                .accessibilityLabel("New Schedule")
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
        .onAppear { model.refreshSchedules() }
        .animation(Quiet.motion(reduceMotion), value: model.schedules)
        .accessibilityIdentifier("schedules-list")
    }

    /// The scheduler's own state, one quiet line: running, or stopped with Start.
    private func worker(_ status: SchedulerStatus) -> some View {
        HStack(alignment: .center, spacing: 10) {
            VStack(alignment: .leading, spacing: 2) {
                TintedStatus(state: status.running ? .running : .exited,
                             text: status.running ? "Scheduler running" : "Scheduler stopped")
                if !status.running {
                    Text("Nothing runs automatically until it starts.")
                        .font(Quiet.Fonts.meta)
                        .foregroundStyle(Quiet.muted)
                }
            }
            .accessibilityElement(children: .combine)
            Spacer()
            if !status.running {
                Button("Start") { confirmStart = true }.buttonStyle(.bordered)
            }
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

/// A day's header, as Things sets it: the day's numeral large, the weekday muted beside it.
struct AgendaDayHeader: View {
    var date: Date

    var body: some View {
        VStack(alignment: .leading, spacing: Quiet.Metrics.sectionBelow) {
            // Bottom-aligned with a nudge: isim places mixed-size baselines by their tops.
            HStack(alignment: .bottom, spacing: 8) {
                Text(date.formatted(.dateTime.day()))
                    .font(.largeTitle.weight(.semibold))
                    .monospacedDigit()
                    .foregroundStyle(Quiet.ink)
                Text(weekday)
                    .font(.title3)
                    .foregroundStyle(Quiet.muted)
                    .lineLimit(1)
                    .padding(.bottom, 4)
            }
            Hairline()
        }
        .padding(.top, Quiet.Metrics.sectionAbove)
        .accessibilityElement(children: .combine)
        .accessibilityAddTraits(.isHeader)
    }

    private var weekday: String {
        let calendar = Calendar.current
        if calendar.isDateInToday(date) { return "Today" }
        if calendar.isDateInTomorrow(date) { return "Tomorrow" }
        let sameMonth = calendar.isDate(date, equalTo: .now, toGranularity: .month)
        return sameMonth
            ? date.formatted(.dateTime.weekday(.wide))
            : date.formatted(.dateTime.weekday(.wide).month(.abbreviated))
    }
}

struct ScheduleLink: View {
    let schedule: Schedule
    /// In the agenda the row leads with its run's time; elsewhere the time is in its words.
    var showsTime = true

    var body: some View {
        // Pushes within the current stack, so on wide screens the list stays behind it.
        NavigationLink(value: Route.schedule(schedule.id)) {
            ScheduleRow(schedule: schedule, showsTime: showsTime)
        }
        .buttonStyle(.plain)
        .accessibilityIdentifier("schedule-\(schedule.id)")
    }
}

/// One schedule in the agenda: its run's time in mono, the name, and what it is
/// about in one muted line; a last run that went wrong is tinted beneath.
struct ScheduleRow: View {
    let schedule: Schedule
    var showsTime = true
    @ScaledMetric(relativeTo: .footnote) private var timeColumn: CGFloat = 68

    private var off: Bool { !schedule.recoveryNeeded && (!schedule.enabled || schedule.consumed) }

    var body: some View {
        VStack(spacing: 0) {
            HStack(alignment: .top, spacing: 12) {
                if showsTime, let next = schedule.nextRun {
                    Text(next.formatted(date: .omitted, time: .shortened))
                        .font(Quiet.Fonts.time)
                        .monospacedDigit()
                        .foregroundStyle(Quiet.ink2)
                        .lineLimit(1)
                        .minimumScaleFactor(0.7)
                        .frame(width: timeColumn, alignment: .leading)
                        .padding(.top, 2)
                }
                VStack(alignment: .leading, spacing: Quiet.Metrics.lineGap) {
                    HStack(alignment: .center, spacing: 6) {
                        Text(schedule.title)
                            .font(Quiet.Fonts.rowTitle)
                            .foregroundStyle(off ? Quiet.muted : Quiet.ink)
                            .lineLimit(1)
                        FileMark(file: schedule.file)
                    }
                    MetaLine(meta)
                    if let outcome = schedule.lastOutcome, schedule.recoveryNeeded || outcome.status.needsCheck {
                        OutcomeLabel(status: outcome.status, date: outcome.at)
                            .font(Quiet.Fonts.meta)
                    }
                }
                Spacer(minLength: 0)
            }
            .padding(.vertical, Quiet.Metrics.rowPad)
            .frame(minHeight: Quiet.Metrics.taskRow, alignment: .leading)
            Hairline()
        }
        .contentShape(Rectangle())
        .accessibilityElement(children: .combine)
    }

    /// The project, then its timing in words (with the next run when the time
    /// column does not show it), then the last run when it went fine.
    private var meta: [String?] {
        var parts: [String?] = [schedule.tmuxSession, ScheduleText.timing(schedule)]
        if !showsTime, let next = schedule.nextRun { parts.append("Next \(ScheduleText.when(next))") }
        if schedule.target == .reuse { parts.append("Same agent") }
        if let outcome = schedule.lastOutcome, !schedule.recoveryNeeded, !outcome.status.needsCheck {
            parts.append("\(outcome.status.label) \(ScheduleText.when(outcome.at))")
        }
        return parts
    }
}

/// Marks a schedule a project's vendetta.toml keeps: read-only here.
struct FileMark: View {
    var file: ScheduleSource?

    var body: some View {
        if file != nil {
            TagLabel("vendetta.toml")
                .accessibilityLabel("From vendetta.toml, read-only")
                .accessibilityIdentifier("file-mark")
        }
    }
}

extension RunStatus {
    /// A run the owner should look at: it failed, or may not have arrived.
    var needsCheck: Bool {
        switch self {
        case .failed, .uncertain: return true
        default: return false
        }
    }
}

struct OutcomeLabel: View {
    let status: RunStatus
    var date: Date?

    var body: some View {
        let text = date.map { "\(status.label) · \(ScheduleText.when($0))" } ?? status.label
        HStack(spacing: 5) {
            if status.needsCheck {
                Image(systemName: ScheduleText.icon(status)).imageScale(.small)
            }
            Text(text)
        }
        .foregroundStyle(ScheduleText.color(status))
        .accessibilityElement(children: .combine)
    }
}

enum ScheduleText {
    static func timing(_ schedule: Schedule) -> String {
        if let cron = schedule.cron {
            let zone = schedule.timezone.map { " (\($0))" } ?? " (UTC)"
            return (schedule.description ?? "Cron \(cron)") + zone
        }
        if let once = schedule.once { return "Once, \(when(once))" }
        if schedule.onDemand { return "On demand" }
        return schedule.at ?? ""
    }

    static func when(_ date: Date) -> String {
        let calendar = Calendar.current
        let time = date.formatted(date: .omitted, time: .shortened)
        if calendar.isDateInToday(date) { return "Today \(time)" }
        if calendar.isDateInTomorrow(date) { return "Tomorrow \(time)" }
        if calendar.isDateInYesterday(date) { return "Yesterday \(time)" }
        return date.formatted(.dateTime.weekday(.abbreviated).day().month(.abbreviated).hour().minute())
    }

    static func icon(_ status: RunStatus) -> String {
        switch status {
        case .succeeded, .submitted: return "paperplane"
        case .suppressed: return "forward"
        case .failed: return "xmark.octagon"
        case .uncertain: return "questionmark.circle"
        case .other: return "circle"
        }
    }

    /// Only a run that needs the owner is tinted: failure in the alarm tone, unknown in the ask tone.
    static func color(_ status: RunStatus) -> Color {
        switch status {
        case .failed: return Quiet.alarm
        case .uncertain: return Quiet.ask
        default: return Quiet.muted
        }
    }
}

struct ScheduleDetailView: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    let id: String
    @State private var runs: [ScheduleRun]?
    @State private var historyError: String?
    @State private var editing = false
    @State private var busy: String?
    @State private var confirm: Confirmation?

    enum Confirmation: String, Identifiable {
        case run, delete, acknowledge
        var id: String { rawValue }
    }

    private var schedule: Schedule? { model.schedules?.schedules.first { $0.id == id } }
    /// A file schedule by its id in the file.
    private var name: String { schedule?.title ?? id }

    var body: some View {
        Group {
            if let schedule {
                form(schedule)
            } else if model.schedules == nil {
                ProgressView()
            } else {
                ContentUnavailableView("Schedule Removed", systemImage: "calendar.badge.minus")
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
        .onAppear {
            if model.schedules == nil { model.refreshSchedules() }
            loadHistory()
        }
        .task(id: schedule?.conversation?.conversationKey) {
            // History names the reused agent's chat.
            if schedule?.conversation != nil { await model.refreshHistory() }
        }
        .refreshable {
            model.refreshSchedules()
            loadHistory()
            try? await Task.sleep(nanoseconds: 600_000_000)
        }
        .confirmationDialog(title(confirm), isPresented: confirming, titleVisibility: .visible) {
            switch confirm {
            case .run: Button("Run Now") { perform("run", ["id": .string(id)], "Prompt sent") }
            case .delete:
                Button("Delete", role: .destructive) {
                    perform("delete", ["id": .string(id)], "Schedule deleted") { dismiss() }
                }
            case .acknowledge:
                Button("Acknowledge and Enable") {
                    perform("enable", ["id": .string(id), "acknowledge_uncertain": true], "Acknowledged")
                }
            case nil: EmptyView()
            }
        } message: {
            switch confirm {
            case .run:
                Text("Starts or resumes the agent and sends the prompt once now, even if the schedule is off. A sent prompt means the agent received it, not that the work is done.")
            case .delete:
                Text("The schedule is removed. Its run history stays.")
            case .acknowledge:
                Text("Only do this after checking the agent: did the last prompt arrive? Acknowledging never sends the old prompt again, and the current minute is skipped. A one-time schedule that already ran stays off.")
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
        case .acknowledge: return "Did you check the last run?"
        case nil: return ""
        }
    }

    private func form(_ schedule: Schedule) -> some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 0) {
                if schedule.recoveryNeeded {
                    VStack(alignment: .leading, spacing: 8) {
                        Label("Paused for your check", systemImage: "exclamationmark.triangle")
                            .font(Quiet.Fonts.heading)
                            .foregroundStyle(Quiet.ask)
                        Text(recoveryText(schedule))
                            .font(Quiet.Fonts.rowSecondary)
                            .foregroundStyle(Quiet.ink2)
                            .fixedSize(horizontal: false, vertical: true)
                        Button("I Checked. Acknowledge…") { confirm = .acknowledge }
                            .buttonStyle(.bordered).tint(Quiet.ask)
                            .disabled(busy != nil)
                            .padding(.top, 2)
                    }
                    .quietInset()
                    .padding(.top, 12)
                }
                if let file = schedule.file {
                    SectionLabel(title: "Project file")
                    RuledTable {
                        RuledRow("From", "vendetta.toml", mono: true)
                        RuledRow("Folder", file.folder, mono: true, divider: file.agent != nil)
                        if let agent = file.agent { RuledRow("Prompts", "Declared agent \(agent)", divider: false) }
                    }
                    note("Kept in step with the file: edit the file to change or remove it. You can pause it and run it now here.\n\nInternal id: \(schedule.id)")
                }
                SectionLabel(title: "When")
                RuledTable {
                    RuledRow("Timing", ScheduleText.timing(schedule))
                    if let cron = schedule.cron { RuledRow("Cron", cron, mono: true) }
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
                            .disabled(busy != nil || schedule.recoveryNeeded || schedule.consumed)
                    }
                }
                SectionLabel(title: "Agent")
                RuledTable {
                    RuledRow("Conversation", schedule.target == .session ? "Resumes one conversation" : schedule.target.label)
                    if schedule.target == .reuse { reused(schedule) }
                    RuledRow(label: "Provider") {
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
                SectionLabel(title: "Prompt")
                Text(schedule.prompt)
                    .font(Quiet.Fonts.rowSecondary)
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
                            Label("Run Now", systemImage: "play")
                            if busy == "run" { ProgressView() }
                        }
                    }
                    .disabled(busy != nil || schedule.recoveryNeeded)
                    if !schedule.readOnly {
                        Button(role: .destructive) { confirm = .delete } label: { Label("Delete", systemImage: "trash") }
                            .tint(Quiet.alarm)
                            .disabled(busy != nil)
                    }
                    Spacer()
                }
                .font(Quiet.Fonts.label.weight(.medium))
                .padding(.top, 16)
                if schedule.recoveryNeeded { note("Runs are blocked until the last one is acknowledged.") }
                SectionLabel(title: "History")
                history
            }
            .padding(.horizontal, Quiet.Metrics.gutter)
            .padding(.bottom, 24)
        }
        .background(Quiet.paper)
    }

    @ViewBuilder
    private var history: some View {
        if let runs {
            if runs.isEmpty {
                Text("No runs yet.").font(Quiet.Fonts.rowSecondary).foregroundStyle(Quiet.muted).padding(.vertical, 10)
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
            Text(historyError).font(Quiet.Fonts.rowSecondary).foregroundStyle(Quiet.muted).padding(.vertical, 10)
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
            let entry = model.history.first { $0.conversationKey == agent.conversationKey }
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
            RuledRow("Agent", "Started by the first run")
        }
    }

    private func recoveryText(_ schedule: Schedule) -> String {
        guard let outcome = schedule.lastOutcome else {
            return "The last run did not finish cleanly. Check whether its prompt reached the agent."
        }
        let when = ScheduleText.when(outcome.at)
        switch outcome.status {
        case .failed:
            return "The last run (\(when)) failed. Check the agent before acknowledging."
        default:
            return "The last run (\(when)) may or may not have reached the agent. Check the agent's conversation before acknowledging."
        }
    }

    private func enabledBinding(_ schedule: Schedule) -> Binding<Bool> {
        Binding(
            get: { schedule.enabled },
            set: { on in
                perform(on ? "enable" : "disable", ["id": .string(id)], on ? "Enabled" : "Disabled")
            })
    }

    private func perform(_ action: String, _ args: JSON, _ success: String, then: (() -> Void)? = nil) {
        busy = action
        Task {
            let outcome = await model.changeSchedule(action, args, success: success)
            busy = nil
            if case .done = outcome { then?() }
            loadHistory()
        }
    }

    private func loadHistory() {
        Task {
            switch await model.request("schedule", "history", ["id": .string(id)]) {
            case .done(let value):
                runs = ScheduleRun.list(value)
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
                    Text("Started, outcome unknown").foregroundStyle(Quiet.ask)
                } else {
                    OutcomeLabel(status: run.status)
                }
                Spacer()
                Text(ScheduleText.when(run.started))
                    .font(Quiet.Fonts.time)
                    .monospacedDigit()
                    .foregroundStyle(Quiet.faint)
            }
            .font(Quiet.Fonts.rowSecondary)
            MetaLine(run.manual ? "Run by hand" : nil, run.trigger.map { "Run by \($0)" }, run.tmuxSession)
            if let reason = run.replacedReason {
                Text("Started a new agent: the last one was gone, as \(reason).")
                    .font(Quiet.Fonts.meta).foregroundStyle(Quiet.ask)
            }
            if let error = run.error {
                Text(error).font(Quiet.Fonts.meta).foregroundStyle(Quiet.alarm).lineLimit(4)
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
        case daily = "Every Day", weekdays = "Weekdays", weekly = "Weekly", hourly = "Hourly", custom = "Custom"
        var id: Self { self }
    }


    enum Timing: String, CaseIterable, Identifiable {
        case repeating = "Repeatedly", once = "Once", onDemand = "On Demand"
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
    /// The scheduler's reading of the draft's cron and zone.
    @State private var preview: Result<TimingPreview, AppModel.PreviewProblem>?

    /// While recovery is needed, only timing and prompt may change.
    private var pinned: Bool { original?.recoveryNeeded == true }

    var body: some View {
        NavigationStack {
            Form {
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
                Section("Prompt") {
                    TextField("What the agent should do", text: $prompt, axis: .vertical)
                        .lineLimit(4...12)
                        .accessibilityIdentifier("schedule-prompt")
                }
            }
            .task(id: "\(when) \(builtCron) \(timezone)") { await checkTiming() }
            .navigationTitle(original == nil ? "New Schedule" : "Edit Schedule")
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
            .onAppear(perform: load)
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
                    TextField("Minute Hour Day Month Weekday", text: $cron)
                        .font(.body.monospaced())
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()
                } else if repeatKind == .hourly {
                    Stepper("At :\(String(format: "%02d", minute))", value: minuteBinding, in: 0...59)
                } else {
                    DatePicker("Time", selection: $time, displayedComponents: .hourAndMinute)
                }
                TextField("Time Zone", text: $timezone)
                    .textInputAutocapitalization(.never)
                    .autocorrectionDisabled()
            }
        } header: {
            Text("When")
        } footer: {
            if let problem = timingProblem {
                Text(problem).foregroundStyle(Quiet.alarm)
            } else if when == .repeating, case .success(let preview) = preview, let next = preview.next {
                Text("Next run: \(ScheduleText.when(next)). Missed runs while the scheduler is stopped are skipped.")
            } else if once {
                Text("Runs once. If the scheduler is stopped then, it runs once when it starts.")
            } else if when == .onDemand {
                Text("No time of its own: it runs when you choose Run Now, or when a webhook calls it.")
            }
        }
    }

    private var agent: some View {
        Section {
            Picker("Conversation", selection: $target) {
                ForEach(ScheduleTarget.allCases, id: \.self) { Text($0.label).tag($0) }
            }
            .accessibilityIdentifier("schedule-conversation")
            Picker("Provider", selection: $provider) {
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
                let projects = Set(model.listing.groups.values.map(\.name) + model.projects.map(\.name)).sorted()
                if !projects.isEmpty && !pinned {
                    Menu {
                        ForEach(projects, id: \.self) { name in Button(name) { tmuxSession = name } }
                    } label: {
                        Image(systemName: "chevron.up.chevron.down")
                    }
                    .accessibilityLabel("Choose Project")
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
            Text("Agent")
        } footer: {
            if pinned {
                Text("The agent is locked until the uncertain run is acknowledged, so it stays with the original conversation.")
            } else if target == .reuse {
                // Panes and terminals only where the person has them.
                let terminal = model.speaksTerminal(tmuxSession.isEmpty ? nil : tmuxSession)
                Text(
                    (forgetsAgent ? "Changing the provider or folder starts a new agent at the next run. " : "")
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

    /// The chosen project's folder, while the folder is one the form filled in.
    private func fillFolder() {
        let name = tmuxSession.trimmingCharacters(in: .whitespaces)
        guard filled, let folder = model.projects.first(where: { $0.name == name })?.cwd else { return }
        cwd = folder
    }

    private func load() {
        guard let original else {
            filled = true
            if tmuxSession.isEmpty, let first = project ?? model.listing.groups.values.map(\.name).sorted().first {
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
        Task {
            let outcome = await model.changeSchedule(
                original == nil ? "create" : "update", config, success: original == nil ? "Schedule added" : "Saved")
            saving = false
            if case .done = outcome { dismiss() }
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
            .foregroundStyle(.secondary)
            .textSelection(.enabled)
    }
}
