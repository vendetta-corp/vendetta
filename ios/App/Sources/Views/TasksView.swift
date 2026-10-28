import MuxscopeKit
import SwiftUI

/// The Master's personal tasks from the hub. Every change goes through the
/// hub's own mutation, so Telegram's task list shows the same thing.
struct TasksView: View {
    @Environment(AppModel.self) private var model
    /// Only this project's tasks, when set; new tasks are filed under it.
    var project: String? = nil
    /// A task to open in its editor once the list has it, as the overview asks.
    var open: String? = nil
    @State private var editing: TaskEditor.Target?
    @State private var opened = false
    /// Tasks with a change on its way, shown with a spinner.
    @State private var working: Set<String> = []
    /// Completed here this session, kept visible so they can be reopened.
    @State private var finished: [PersonalTask] = []

    /// List or calendar, remembered.
    @AppStorage("tasksCalendar") private var calendar = false

    var body: some View {
        Group {
            if calendar, let tasks = shown, tasks.available {
                TaskCalendar(tasks: tasks) { editing = .edit($0) }
            } else {
                list
            }
        }
        .navigationTitle(project ?? "Tasks")
        .toolbar {
            if model.tasks?.available == true {
                ToolbarItem(placement: .principal) {
                    Picker("View", selection: $calendar) {
                        Image(systemName: "list.bullet").tag(false).accessibilityLabel("List")
                        Image(systemName: "calendar").tag(true).accessibilityLabel("Calendar")
                    }
                    .pickerStyle(.segmented)
                    .frame(width: 120)
                    .accessibilityIdentifier("tasks-view")
                }
                ToolbarItem(placement: .primaryAction) {
                    Button {
                        editing = .new(project)
                    } label: {
                        Image(systemName: "plus")
                    }
                    .accessibilityLabel("New Task")
                    .accessibilityIdentifier("task-new")
                }
            }
        }
        // Both views edit through the same sheet and stay fresh.
        .sheet(item: $editing) { target in
            TaskEditor(target: target, zone: model.tasks?.timezone ?? TimeZone.current.identifier)
        }
        .onAppear { model.refreshTasks() }
        .onChange(of: model.tasks?.tasks.map(\.id), initial: true) { openNamedTask() }
    }

    private func openNamedTask() {
        guard !opened, let open, let task = model.tasks?.tasks.first(where: { $0.id == open }) else { return }
        opened = true
        editing = .edit(task)
    }

    /// The hub's tasks, or one project's.
    private var shown: TaskList? {
        guard var tasks = model.tasks else { return nil }
        if let project { tasks.tasks = tasks.tasks.filter { $0.projectIds.contains(project) } }
        return tasks
    }

    private var list: some View {
        List {
            if let tasks = shown {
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
        .refreshable {
            model.refreshTasks()
            try? await Task.sleep(nanoseconds: 600_000_000)
        }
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
                Text(project.map { "No active tasks in \($0)." } ?? "No active tasks.")
            } actions: {
                Button("New Task") { editing = .new(project) }.buttonStyle(.borderedProminent)
            }
        }
        if project == nil {
            // Every task, by project: personal first, snoozed ones apart.
            let unsnoozed = TaskList(available: true, tasks: ordered.filter { !snoozed.contains($0) }, timezone: tasks.timezone)
            ForEach(unsnoozed.grouped(at: now), id: \.project) { group in
                Section {
                    rows(group.tasks)
                } header: {
                    if let name = group.project {
                        Button {
                            model.show(.projectTasks(name))
                        } label: {
                            HStack(spacing: 4) {
                                Label(name, systemImage: "folder")
                                Image(systemName: "chevron.right").font(.caption2.weight(.bold))
                            }
                        }
                        .buttonStyle(.plain)
                        .accessibilityHint("Shows only this project's tasks")
                    } else {
                        Label("Personal", systemImage: "person")
                    }
                }
            }
        } else {
            if !overdue.isEmpty { Section("Overdue") { rows(overdue) } }
            if !dated.isEmpty { Section(overdue.isEmpty ? "Upcoming" : "Later") { rows(dated) } }
            if !anytime.isEmpty { Section("Anytime") { rows(anytime) } }
        }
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
                    if !task.details.isEmpty {
                        Text(task.details).font(.subheadline).foregroundStyle(.secondary).lineLimit(6)
                    }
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

/// Creates a task or edits one's title, notes, dates, priority, and status.
struct TaskEditor: View {
    enum Target: Identifiable {
        /// A new task, filed under a project when given.
        case new(String?)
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
    @State private var notes = ""
    @State private var priority = PersonalTask.Priority.normal
    @State private var status = PersonalTask.Status.open
    @State private var start = DateChoice()
    @State private var deadline = DateChoice()
    /// The project it's filed under; empty is personal.
    @State private var project = ""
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
                    Picker("Project", selection: $project) {
                        Text("Personal").tag("")
                        ForEach(projectChoices, id: \.self) { Text($0).tag($0) }
                    }
                    .accessibilityIdentifier("task-project")
                    if target.task != nil {
                        Picker("Status", selection: $status) {
                            ForEach([PersonalTask.Status.open, .inProgress, .blocked], id: \.self) { Text($0.label).tag($0) }
                        }
                    }
                }
                Section("Notes") {
                    TextField("Notes", text: $notes, axis: .vertical)
                        .lineLimit(3...16)
                        .accessibilityIdentifier("task-notes")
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
    private var trimmedNotes: String { notes.trimmingCharacters(in: .whitespacesAndNewlines) }

    /// Projects with agents or sessions, and any a task already names.
    private var projectChoices: [String] {
        let names = model.state.tree(filter: "").sections.map(\.title) + model.projects.map(\.name)
            + (model.tasks?.tasks.flatMap(\.projectIds) ?? []) + [project]
        return Set(names.filter { !$0.isEmpty && $0 != "Master" }).sorted {
            $0.localizedCaseInsensitiveCompare($1) == .orderedAscending
        }
    }

    private var projects: [String] {
        guard let task = target.task else { return project.isEmpty ? [] : [project] }
        // Changing the project keeps any further ones the task names.
        let rest = task.projectIds.dropFirst().filter { $0 != project }
        return project.isEmpty ? Array(rest) : [project] + rest
    }

    private var canSave: Bool {
        guard !trimmed.isEmpty, !saving else { return false }
        guard let task = target.task else { return true }
        return trimmed != task.title || trimmedNotes != task.details || priority != task.priority || status != task.status || projects != task.projectIds
            || start.value(zone: zone) != task.scheduled || deadline.value(zone: zone) != task.deadline
    }

    private func load() {
        Task { if model.projects.isEmpty { await model.refreshProjects() } }
        guard let task = target.task else {
            if case .new(let filed?) = target { project = filed }
            titleFocused = true
            start = DateChoice(zone: zone)
            deadline = DateChoice(defaultHour: 17, zone: zone)
            return
        }
        title = task.title
        notes = task.details
        project = task.project ?? ""
        priority = task.priority
        status = task.status
        start = DateChoice(task.scheduled, zone: zone)
        deadline = DateChoice(task.deadline, defaultHour: 17, zone: zone)
    }

    private func save() {
        saving = true
        let change = TaskChange.details(
            target.task, title: trimmed, notes: notes, scheduled: start.value(zone: zone), deadline: deadline.value(zone: zone),
            priority: priority, status: target.task == nil ? nil : status, projects: projects)
        Task {
            let applied = await model.changeTask(change, success: target.task == nil ? "Task added" : nil)
            saving = false
            if applied != nil { dismiss() }
        }
    }
}

/// To-dos across a week and through the hours of the chosen day, in the hub's
/// time zone. Starts are blue, deadlines red; whole-day dates sit on top.
struct TaskCalendar: View {
    let tasks: TaskList
    var edit: (PersonalTask) -> Void
    @State private var day = Date()
    static let hourHeight: CGFloat = 56

    var body: some View {
        let calendar = tasks.calendar
        let agenda = tasks.agenda(on: day)
        let allDay = agenda.filter { $0.time == nil }
        let timed = agenda.filter { $0.time != nil }
        VStack(spacing: 0) {
            WeekStrip(tasks: tasks, day: $day)
            Divider()
            // Overdue and whole-day items stay in view above the hours.
            let overdueCount = calendar.isDateInToday(day) ? tasks.tasks.filter { $0.overdue(at: Date()) }.count : 0
            if overdueCount > 0 || !allDay.isEmpty {
                ScrollView {
                    VStack(alignment: .leading, spacing: 8) {
                        if calendar.isDateInToday(day) {
                            let overdue = tasks.ordered(at: Date()).filter { $0.overdue(at: Date()) }
                            if !overdue.isEmpty {
                                Label("\(overdue.count) overdue", systemImage: "exclamationmark.circle.fill")
                                    .font(.subheadline.weight(.semibold)).foregroundStyle(.red)
                                    .padding(.horizontal, 16).padding(.top, 8)
                                ForEach(overdue) { task in
                                    EntryChip(entry: AgendaEntry(task: task, kind: .deadline, time: nil), zone: tasks.timezone) { edit(task) }
                                        .padding(.horizontal, 16)
                                }
                            }
                        }
                        if !allDay.isEmpty {
                            Text("All day").font(.caption.weight(.semibold)).foregroundStyle(.secondary)
                                .padding(.horizontal, 16).padding(.top, 8)
                            ForEach(allDay) { entry in
                                EntryChip(entry: entry, zone: tasks.timezone) { edit(entry.task) }.padding(.horizontal, 16)
                            }
                        }
                    }
                    .padding(.bottom, 8)
                }
                .frame(maxHeight: 180)
                .fixedSize(horizontal: false, vertical: true)
                Divider()
            }
            ScrollViewReader { proxy in
                ScrollView {
                    timeline(timed, calendar: calendar)
                }
                .onAppear { scroll(proxy, timed, calendar) }
                .onChange(of: day) { _, _ in scroll(proxy, tasks.agenda(on: day).filter { $0.time != nil }, calendar) }
            }
        }
        .environment(\.timeZone, calendar.timeZone)
        .gesture(
            DragGesture(minimumDistance: 40).onEnded { value in
                guard abs(value.translation.width) > abs(value.translation.height) * 2 else { return }
                withAnimation(.snappy) {
                    day = calendar.date(byAdding: .day, value: value.translation.width < 0 ? 1 : -1, to: day) ?? day
                }
            })
    }

    private func timeline(_ entries: [AgendaEntry], calendar: Calendar) -> some View {
        let columns = Self.columns(entries, calendar: calendar)
        return ZStack(alignment: .topLeading) {
            VStack(spacing: 0) {
                ForEach(0..<24, id: \.self) { hour in
                    HStack(alignment: .top, spacing: 8) {
                        Text(String(format: "%02d:00", hour))
                            .font(.caption2.monospacedDigit()).foregroundStyle(.secondary)
                            .frame(width: 42, alignment: .trailing)
                        VStack { Divider() }
                    }
                    .frame(height: Self.hourHeight, alignment: .top)
                    .id(hour)
                }
            }
            if calendar.isDateInToday(day) {
                let now = Date()
                Rectangle().fill(Color.red).frame(height: 1.5)
                    .padding(.leading, 50)
                    .offset(y: Self.offset(now, calendar))
                    .accessibilityHidden(true)
            }
            GeometryReader { geometry in
                let width = geometry.size.width - 58
                ForEach(entries) { entry in
                    let (column, count) = columns[entry.id] ?? (0, 1)
                    EntryChip(entry: entry, zone: tasks.timezone, compact: true) { edit(entry.task) }
                        .frame(width: width / CGFloat(count) - 4, height: Self.hourHeight * 0.8)
                        .offset(x: 54 + width / CGFloat(count) * CGFloat(column), y: Self.offset(entry.time!, calendar))
                }
            }
        }
        .frame(height: Self.hourHeight * 24)
        .padding(.horizontal, 8)
        .padding(.vertical, 8)
    }

    static func offset(_ time: Date, _ calendar: Calendar) -> CGFloat {
        let parts = calendar.dateComponents([.hour, .minute], from: time)
        return (CGFloat(parts.hour ?? 0) + CGFloat(parts.minute ?? 0) / 60) * hourHeight
    }

    /// Side-by-side columns for entries less than an hour apart.
    static func columns(_ entries: [AgendaEntry], calendar: Calendar) -> [String: (Int, Int)] {
        var groups: [[AgendaEntry]] = []
        for entry in entries {
            if let last = groups.last?.last, let a = last.time, let b = entry.time, b.timeIntervalSince(a) < 3600 {
                groups[groups.count - 1].append(entry)
            } else {
                groups.append([entry])
            }
        }
        var result: [String: (Int, Int)] = [:]
        for group in groups {
            for (index, entry) in group.enumerated() { result[entry.id] = (index, group.count) }
        }
        return result
    }

    private func scroll(_ proxy: ScrollViewProxy, _ timed: [AgendaEntry], _ calendar: Calendar) {
        let hour = timed.first?.time.map { calendar.component(.hour, from: $0) }
            ?? (calendar.isDateInToday(day) ? calendar.component(.hour, from: Date()) : 8)
        proxy.scrollTo(max(0, hour - 1), anchor: .top)
    }
}

/// Seven days with how much each holds; arrows and swipes move by week.
struct WeekStrip: View {
    let tasks: TaskList
    @Binding var day: Date

    var body: some View {
        let calendar = tasks.calendar
        let week = calendar.dateInterval(of: .weekOfYear, for: day)?.start ?? calendar.startOfDay(for: day)
        let load = tasks.load(from: week, days: 7)
        VStack(spacing: 8) {
            HStack {
                Button { move(-7) } label: { Image(systemName: "chevron.left") }.accessibilityLabel("Previous week")
                Spacer()
                Text(day.formatted(.dateTime.month(.wide).year())).font(.headline)
                Spacer()
                if !calendar.isDateInToday(day) {
                    Button("Today") { withAnimation(.snappy) { day = Date() } }.font(.subheadline)
                }
                Button { move(7) } label: { Image(systemName: "chevron.right") }.accessibilityLabel("Next week")
            }
            .buttonStyle(.borderless)
            HStack(spacing: 4) {
                ForEach(0..<7, id: \.self) { offset in
                    let date = calendar.date(byAdding: .day, value: offset, to: week) ?? week
                    let selected = calendar.isDate(date, inSameDayAs: day)
                    let today = calendar.isDateInToday(date)
                    Button {
                        Haptics.select()
                        withAnimation(.snappy) { day = date }
                    } label: {
                        VStack(spacing: 4) {
                            Text(date.formatted(.dateTime.weekday(.narrow))).font(.caption2).foregroundStyle(.secondary)
                            Text(date.formatted(.dateTime.day()))
                                .font(.body.weight(today || selected ? .bold : .regular).monospacedDigit())
                                .foregroundStyle(selected ? Color.white : today ? Color.app : Color.primary)
                                .frame(width: 36, height: 36)
                                .background(selected ? Color.app : Color.clear, in: Circle())
                            HStack(spacing: 2) {
                                ForEach(0..<min(load[offset], 3), id: \.self) { _ in
                                    Circle().fill(Color.secondary).frame(width: 4, height: 4)
                                }
                            }
                            .frame(height: 4)
                        }
                        .frame(maxWidth: .infinity)
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel("\(date.formatted(date: .complete, time: .omitted)), \(load[offset]) items")
                    .accessibilityAddTraits(selected ? .isSelected : [])
                }
            }
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 8)
    }

    private func move(_ days: Int) {
        Haptics.select()
        withAnimation(.snappy) { day = tasks.calendar.date(byAdding: .day, value: days, to: day) ?? day }
    }
}

/// One task on the calendar: what kind of date it is, its time, and its title.
struct EntryChip: View {
    let entry: AgendaEntry
    let zone: String
    var compact = false
    var action: () -> Void

    var body: some View {
        let color: Color = entry.kind == .deadline ? .red : .app
        Button(action: action) {
            HStack(alignment: .top, spacing: 6) {
                RoundedRectangle(cornerRadius: 2).fill(color).frame(width: 3)
                VStack(alignment: .leading, spacing: 2) {
                    Text(entry.task.title).font(.subheadline.weight(.medium)).lineLimit(compact ? 2 : 3)
                        .foregroundStyle(Color.primary)
                    HStack(spacing: 4) {
                        Image(systemName: entry.kind == .deadline ? "flag.fill" : "calendar")
                        if let time = entry.time {
                            Text(time.formatted(Date.FormatStyle(timeZone: TimeZone(identifier: zone) ?? .current).hour().minute()))
                        }
                        if let from = entry.carriedFrom {
                            Text("Planned \(HubTimeText.describe(from))")
                        } else {
                            Text(entry.kind == .deadline ? "Due" : "Start")
                        }
                    }
                    .font(.caption2).foregroundStyle(color)
                }
                Spacer(minLength: 0)
            }
            .padding(6)
            .frame(maxWidth: .infinity, maxHeight: compact ? .infinity : nil, alignment: .topLeading)
            .background(color.opacity(0.12), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityElement(children: .combine)
    }
}
