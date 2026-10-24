import MuxscopeKit
import SwiftUI

/// The Master's personal tasks from the hub. Every change goes through the
/// hub's own mutation, so Telegram's task list shows the same thing.
struct TasksView: View {
    @Environment(AppModel.self) private var model
    @State private var editing: TaskEditor.Target?
    /// Tasks with a change on its way, shown with a spinner.
    @State private var working: Set<String> = []
    /// Completed here this session, kept visible so they can be reopened.
    @State private var finished: [PersonalTask] = []

    var body: some View {
        List {
            if let tasks = model.tasks {
                if !tasks.available {
                    ContentUnavailableView {
                        Label("Tasks Unavailable", systemImage: "checklist")
                    } description: {
                        Text(tasks.message ?? "Try again later.")
                    } actions: {
                        Button("Try Again") { model.refreshTasks() }
                            .buttonStyle(.borderedProminent)
                    }
                } else {
                    content(tasks)
                }
            } else {
                ProgressView().frame(maxWidth: .infinity)
            }
        }
        .navigationTitle("Tasks")
        .toolbar {
            if model.tasks?.available == true {
                ToolbarItem(placement: .primaryAction) {
                    Button {
                        editing = .new
                    } label: {
                        Image(systemName: "plus")
                    }
                    .accessibilityLabel("New Task")
                    .accessibilityIdentifier("task-new")
                }
            }
        }
        .sheet(item: $editing) { target in
            TaskEditor(target: target, zone: model.tasks?.timezone ?? TimeZone.current.identifier)
        }
        .refreshable {
            model.refreshTasks()
            try? await Task.sleep(nanoseconds: 600_000_000)
        }
        .onAppear { model.refreshTasks() }
        .overlay {
            if model.tasksLoading && model.tasks != nil {
                ProgressView().controlSize(.small).padding().frame(maxHeight: .infinity, alignment: .top)
            }
        }
        .animation(.snappy, value: model.tasks)
        .animation(.snappy, value: finished)
        .accessibilityIdentifier("tasks-list")
    }

    @ViewBuilder
    private func content(_ tasks: TaskList) -> some View {
        let now = Date()
        let ordered = tasks.ordered(at: now).filter { task in !finished.contains { $0.id == task.id } }
        let snoozed = ordered.filter { $0.snoozed(at: now) && !$0.overdue(at: now) }
        let overdue = ordered.filter { $0.overdue(at: now) }
        let dated = ordered.filter { !$0.overdue(at: now) && !$0.snoozed(at: now) && ($0.deadline ?? $0.scheduled) != nil }
        let anytime = ordered.filter { !$0.snoozed(at: now) && $0.deadline == nil && $0.scheduled == nil }
        if ordered.isEmpty && finished.isEmpty {
            ContentUnavailableView {
                Label("All Clear", systemImage: "checkmark.seal")
            } description: {
                Text("No active tasks.")
            } actions: {
                Button("New Task") { editing = .new }.buttonStyle(.borderedProminent)
            }
        }
        if !overdue.isEmpty { Section("Overdue") { rows(overdue) } }
        if !dated.isEmpty { Section(overdue.isEmpty ? "Upcoming" : "Later") { rows(dated) } }
        if !anytime.isEmpty { Section("Anytime") { rows(anytime) } }
        if !snoozed.isEmpty { Section("Snoozed") { rows(snoozed) } }
        if !finished.isEmpty {
            Section("Done") {
                ForEach(finished) { task in
                    HStack(spacing: 12) {
                        Image(systemName: "checkmark.circle.fill").font(.title2).foregroundStyle(.green)
                        Text(task.title).strikethrough().foregroundStyle(.secondary)
                        Spacer()
                        Button("Reopen") { reopen(task) }
                            .buttonStyle(.borderless)
                            .disabled(working.contains(task.id))
                    }
                }
            }
        }
        if tasks.pending > 0 {
            Section {
                Label(
                    tasks.pending == 1 ? "1 capture is waiting for Master." : "\(tasks.pending) captures are waiting for Master.",
                    systemImage: "tray")
                    .font(.footnote).foregroundStyle(.secondary)
            }
        }
    }

    private func rows(_ tasks: [PersonalTask]) -> some View {
        ForEach(tasks) { task in
            TaskRow(task: task, busy: working.contains(task.id), complete: { complete(task) }, edit: { editing = .edit(task) })
                .swipeActions(edge: .leading) {
                    Button { complete(task) } label: { Label("Done", systemImage: "checkmark") }
                        .tint(.green)
                }
                .swipeActions(edge: .trailing) {
                    Button { apply(.snooze(task, until: SnoozeChoice.tomorrowMorning.date(zone: zone))) } label: {
                        Label("Tomorrow", systemImage: "moon.zzz")
                    }
                    .tint(.indigo)
                }
                .contextMenu { TaskMenu(task: task, zone: zone, apply: apply, edit: { editing = .edit(task) }) }
                .accessibilityAction(named: "Done") { complete(task) }
                .accessibilityAction(named: "Edit") { editing = .edit(task) }
        }
    }

    private var zone: String { model.tasks?.timezone ?? TimeZone.current.identifier }

    private func complete(_ task: PersonalTask) {
        guard !working.contains(task.id) else { return }
        working.insert(task.id)
        Task {
            if let result = await model.changeTask(.status(task, .done)) {
                var done = task
                done.status = .done
                // Completed tasks leave the active list, so keep the version to reopen.
                done.hash = result["hash"].string ?? task.hash
                finished.append(done)
            }
            working.remove(task.id)
        }
    }

    private func reopen(_ task: PersonalTask) {
        working.insert(task.id)
        Task {
            if await model.changeTask(.status(task, .open)) != nil {
                finished.removeAll { $0.id == task.id }
            }
            working.remove(task.id)
        }
    }

    private func apply(_ change: TaskChange) {
        guard let id = change.id, !working.contains(id) else { return }
        working.insert(id)
        Task {
            await model.changeTask(change)
            working.remove(id)
        }
    }
}

/// Snooze times in the hub's time zone.
enum SnoozeChoice: CaseIterable, Identifiable {
    case hour, evening, tomorrowMorning, nextWeek

    var id: Self { self }

    var title: String {
        switch self {
        case .hour: return "1 Hour"
        case .evening: return "This Evening"
        case .tomorrowMorning: return "Tomorrow Morning"
        case .nextWeek: return "Next Week"
        }
    }

    func date(zone: String, now: Date = Date()) -> Date {
        let calendar = Calendar.gregorian(TimeZone(identifier: zone) ?? .current)
        let today = calendar.startOfDay(for: now)
        func at(_ day: Date, _ hour: Int) -> Date { calendar.date(bySettingHour: hour, minute: 0, second: 0, of: day) ?? now }
        switch self {
        case .hour:
            return now.addingTimeInterval(3600)
        case .evening:
            let evening = at(today, 18)
            return evening > now.addingTimeInterval(900) ? evening : at(calendar.date(byAdding: .day, value: 1, to: today)!, 18)
        case .tomorrowMorning:
            return at(calendar.date(byAdding: .day, value: 1, to: today)!, 9)
        case .nextWeek:
            let monday = calendar.nextDate(after: today, matching: DateComponents(weekday: 2), matchingPolicy: .nextTime) ?? today
            return at(monday, 9)
        }
    }
}

struct TaskMenu: View {
    let task: PersonalTask
    let zone: String
    let apply: (TaskChange) -> Void
    let edit: () -> Void

    var body: some View {
        Button { apply(.status(task, .done)) } label: { Label("Done", systemImage: "checkmark.circle") }
        Button(action: edit) { Label("Edit", systemImage: "pencil") }
        Menu {
            ForEach(SnoozeChoice.allCases) { choice in
                Button(choice.title) { apply(.snooze(task, until: choice.date(zone: zone))) }
            }
            if task.snoozedUntil != nil {
                Button("Stop Snoozing") { apply(.snooze(task, until: nil)) }
            }
        } label: {
            Label("Snooze", systemImage: "moon.zzz")
        }
        Menu {
            ForEach(PersonalTask.Priority.allCases.reversed(), id: \.self) { priority in
                Button {
                    apply(.priority(task, priority))
                } label: {
                    if priority == task.priority { Label(priority.label, systemImage: "checkmark") } else { Text(priority.label) }
                }
            }
        } label: {
            Label("Priority", systemImage: "flag")
        }
        Menu {
            ForEach([PersonalTask.Status.open, .inProgress, .blocked], id: \.self) { status in
                Button {
                    apply(.status(task, status))
                } label: {
                    if status == task.status { Label(status.label, systemImage: "checkmark") } else { Text(status.label) }
                }
            }
        } label: {
            Label("Status", systemImage: "circle.dashed")
        }
        Button(role: .destructive) { apply(.status(task, .canceled)) } label: {
            Label("Cancel Task", systemImage: "xmark.circle")
        }
    }
}

struct TaskRow: View {
    let task: PersonalTask
    var busy = false
    let complete: () -> Void
    let edit: () -> Void

    var body: some View {
        let now = Date()
        let overdue = task.overdue(at: now)
        HStack(alignment: .firstTextBaseline, spacing: 12) {
            Button(action: complete) {
                ZStack {
                    if busy {
                        ProgressView()
                    } else {
                        Image(systemName: "circle")
                            .font(.title2)
                            .foregroundStyle(task.priority >= .high ? Color.orange : Color.secondary)
                    }
                }
                .frame(width: 28, height: 28)
                .frame(minWidth: 44, minHeight: 44)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .disabled(busy)
            .accessibilityLabel("Mark \(task.title) done")
            .accessibilityIdentifier("task-done-\(task.id)")
            .alignmentGuide(.firstTextBaseline) { $0[VerticalAlignment.center] + 6 }
            // Its own button, so a tap on the circle never opens the editor.
            Button(action: edit) {
                VStack(alignment: .leading, spacing: 4) {
                    Text(task.title).font(.body).foregroundStyle(Color.primary)
                    ViewThatFits(in: .horizontal) {
                        HStack(spacing: 10) { details(overdue: overdue, now: now) }
                        VStack(alignment: .leading, spacing: 3) { details(overdue: overdue, now: now) }
                    }
                    .font(.caption)
                }
                .padding(.vertical, 6)
                .frame(maxWidth: .infinity, alignment: .leading)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityIdentifier("task-\(task.id)")
        }
        .accessibilityElement(children: .combine)
    }

    @ViewBuilder
    private func details(overdue: Bool, now: Date) -> some View {
        if let deadline = task.deadline {
            Label("Due \(HubTimeText.describe(deadline))", systemImage: "flag.fill")
                .foregroundStyle(overdue ? Color.red : Color.secondary)
        }
        if let scheduled = task.scheduled {
            Label(HubTimeText.describe(scheduled), systemImage: "calendar").foregroundStyle(.secondary)
        }
        if let snoozed = task.snoozedUntil, snoozed > now {
            Label("Until \(HubTimeText.moment(snoozed, zone: task.deadline?.zone ?? task.scheduled?.zone))", systemImage: "moon.zzz")
                .foregroundStyle(Color.indigo)
        }
        if task.status == .inProgress || task.status == .blocked {
            Label(task.status.label, systemImage: task.status == .blocked ? "hand.raised" : "play.circle")
                .foregroundStyle(task.status == .blocked ? Color.orange : Color.blue)
        }
        if task.priority >= .high {
            Label(task.priority.label, systemImage: "exclamationmark").foregroundStyle(.orange)
        }
    }
}

/// Compact dates in the task's own time zone: "Today 14:00", "Fri 30 Oct".
enum HubTimeText {
    static func describe(_ time: HubTime) -> String {
        switch time {
        case .day(_, let zone):
            return time.start.map { day($0, zone: zone) } ?? ""
        case .moment(let date, let zone):
            return moment(date, zone: zone)
        }
    }

    static func moment(_ date: Date, zone: String?) -> String {
        let timeZone = zone.flatMap { TimeZone(identifier: $0) } ?? .current
        let time = date.formatted(Date.FormatStyle(timeZone: timeZone).hour().minute())
        return "\(day(date, zone: zone)) \(time)"
    }

    static func day(_ date: Date, zone: String?) -> String {
        let timeZone = zone.flatMap { TimeZone(identifier: $0) } ?? .current
        let calendar = Calendar.gregorian(timeZone)
        if calendar.isDateInToday(date) { return "Today" }
        if calendar.isDateInTomorrow(date) { return "Tomorrow" }
        if calendar.isDateInYesterday(date) { return "Yesterday" }
        var style = Date.FormatStyle(timeZone: timeZone).weekday(.abbreviated).day().month(.abbreviated)
        if !calendar.isDate(date, equalTo: Date(), toGranularity: .year) { style = style.year() }
        return date.formatted(style)
    }
}

/// Creates a task or edits one's title, dates, priority, and status.
struct TaskEditor: View {
    enum Target: Identifiable {
        case new
        case edit(PersonalTask)

        var id: String {
            if case .edit(let task) = self { return task.id }
            return "new"
        }

        var task: PersonalTask? {
            if case .edit(let task) = self { return task }
            return nil
        }
    }

    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    let target: Target
    let zone: String
    @State private var title = ""
    @State private var priority = PersonalTask.Priority.normal
    @State private var status = PersonalTask.Status.open
    @State private var start = DateChoice()
    @State private var deadline = DateChoice()
    @State private var saving = false
    @FocusState private var titleFocused: Bool

    /// An optional day, with or without a time.
    struct DateChoice: Equatable {
        var on = false
        var timed = false
        var date = Date()

        init(_ time: HubTime? = nil, defaultHour: Int = 9, zone: String = TimeZone.current.identifier) {
            guard let time, let start = time.start else {
                let calendar = Calendar.gregorian(TimeZone(identifier: zone) ?? .current)
                date = calendar.date(bySettingHour: defaultHour, minute: 0, second: 0, of: Date()) ?? Date()
                return
            }
            on = true
            timed = time.hasTime
            if time.hasTime {
                date = start
            } else {
                let calendar = Calendar.gregorian(TimeZone(identifier: time.zone) ?? .current)
                date = calendar.date(bySettingHour: defaultHour, minute: 0, second: 0, of: start) ?? start
            }
        }

        func value(zone: String) -> HubTime? {
            guard on else { return nil }
            return timed ? .moment(date, zone: zone) : HubTime.day(of: date, zone: zone)
        }
    }

    var body: some View {
        NavigationStack {
            Form {
                Section {
                    TextField("Title", text: $title, axis: .vertical)
                        .lineLimit(1...5)
                        .focused($titleFocused)
                        .accessibilityIdentifier("task-title")
                    Picker("Priority", selection: $priority) {
                        ForEach(PersonalTask.Priority.allCases, id: \.self) { Text($0.label).tag($0) }
                    }
                    if target.task != nil {
                        Picker("Status", selection: $status) {
                            ForEach([PersonalTask.Status.open, .inProgress, .blocked], id: \.self) { Text($0.label).tag($0) }
                        }
                    }
                }
                dateSection("Start", systemImage: "calendar", choice: $start)
                dateSection("Deadline", systemImage: "flag", choice: $deadline)
                if let task = target.task, let snoozed = task.snoozedUntil, snoozed > Date() {
                    Section {
                        InfoRow("Snoozed Until", HubTimeText.moment(snoozed, zone: zone))
                        Button("Stop Snoozing") {
                            Task {
                                await model.changeTask(.snooze(task, until: nil))
                                dismiss()
                            }
                        }
                    } footer: {
                        Text("Snoozing only pauses reminders. It never moves the deadline.")
                    }
                }
            }
            .environment(\.timeZone, TimeZone(identifier: zone) ?? .current)
            .navigationTitle(target.task == nil ? "New Task" : "Edit Task")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Cancel") { dismiss() }
                }
                ToolbarItem(placement: .confirmationAction) {
                    if saving {
                        ProgressView()
                    } else {
                        Button(target.task == nil ? "Add" : "Save", action: save)
                            .disabled(!canSave)
                            .accessibilityIdentifier("task-save")
                    }
                }
            }
            .interactiveDismissDisabled(saving)
            .onAppear(perform: load)
        }
    }

    private func dateSection(_ title: String, systemImage: String, choice: Binding<DateChoice>) -> some View {
        Section {
            Toggle(isOn: choice.on) { Label(title, systemImage: systemImage) }
            if choice.wrappedValue.on {
                DatePicker("Day", selection: choice.date, displayedComponents: .date)
                Toggle("At a Time", isOn: choice.timed)
                if choice.wrappedValue.timed {
                    DatePicker("Time", selection: choice.date, displayedComponents: .hourAndMinute)
                }
            }
        } footer: {
            if title == "Deadline" && choice.wrappedValue.on && !choice.wrappedValue.timed {
                Text("Due by the end of the day.")
            }
        }
        .animation(.snappy, value: choice.wrappedValue)
    }

    private var trimmed: String { title.trimmingCharacters(in: .whitespacesAndNewlines) }

    private var canSave: Bool {
        guard !trimmed.isEmpty, !saving else { return false }
        guard let task = target.task else { return true }
        return trimmed != task.title || priority != task.priority || status != task.status
            || start.value(zone: zone) != task.scheduled || deadline.value(zone: zone) != task.deadline
    }

    private func load() {
        guard let task = target.task else {
            titleFocused = true
            start = DateChoice(zone: zone)
            deadline = DateChoice(defaultHour: 17, zone: zone)
            return
        }
        title = task.title
        priority = task.priority
        status = task.status
        start = DateChoice(task.scheduled, zone: zone)
        deadline = DateChoice(task.deadline, defaultHour: 17, zone: zone)
    }

    private func save() {
        saving = true
        let change = TaskChange.details(
            target.task, title: trimmed, scheduled: start.value(zone: zone), deadline: deadline.value(zone: zone),
            priority: priority, status: target.task == nil ? nil : status)
        Task {
            let applied = await model.changeTask(change, success: target.task == nil ? "Task added" : nil)
            saving = false
            if applied != nil { dismiss() }
        }
    }
}
