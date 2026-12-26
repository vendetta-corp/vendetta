import VendettaKit
import SwiftUI

/// The Master's personal tasks from the hub. Every change goes through the
/// hub's own mutation, so Telegram's task list shows the same thing.
struct TasksView: View {
    @Environment(AppModel.self) private var model
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    /// Only this project's tasks, when set; new tasks are filed under it.
    var project: String? = nil
    /// A task to open in its editor once the list has it, as the overview asks.
    var open: String? = nil
    /// The phone's Tasks tab, whose own title holds the view switch; elsewhere the navigation bar does.
    var tab = false
    /// The phone's Calendar tab: always the calendar, whatever Tasks shows.
    var calendarOnly = false
    @State private var editing: TaskEditor.Target?
    @State private var opened = false
    /// Tasks with a change on its way, shown with a spinner.
    @State private var working: Set<String> = []
    /// Completed here this session, kept visible so they can be reopened.
    @State private var finished: [PersonalTask] = []
    @State private var sections: [TaskSection] = []
    /// When a deadline passes or a snooze ends next, to read the sections again then.
    @State private var boundary: Date?

    /// List or calendar, remembered.
    @AppStorage("tasksCalendar") private var picked = false
    private var calendar: Bool { calendarOnly || picked }

    var body: some View {
        Group {
            if calendar, let tasks = shown, tasks.available {
                TaskCalendar(tasks: tasks) { editing = .edit($0) }
            } else {
                list
            }
        }
        .safeAreaInset(edge: .top, spacing: 0) { if tab { header } }
        .navigationTitle(project.map { "\($0) tasks" } ?? (calendar ? "Calendar" : "Tasks"))
        .navigationBarTitleDisplayMode(.inline)
        .toolbar(tab ? .hidden : .automatic, for: .navigationBar)
        .toolbar {
            if !tab, model.tasks?.available == true {
                ToolbarItem(placement: .primaryAction) {
                    Menu { viewPicker } label: { Image(systemName: calendar ? "calendar" : "checklist") }
                        .accessibilityLabel("View")
                        .accessibilityValue(calendar ? "Calendar" : "List")
                        .accessibilityIdentifier("tasks-view")
                }
                ToolbarItem(placement: .primaryAction) {
                    Button("New task", systemImage: "plus") { editing = .new(project) }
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
        .onChange(of: model.tasks, initial: true) { readSections() }
        .onChange(of: finished) { readSections() }
        .task(id: boundary) {
            guard let boundary else { return }
            try? await Task.sleep(for: .seconds(max(0, boundary.timeIntervalSinceNow) + 0.5))
            if !Task.isCancelled { readSections() }
        }
    }

    /// "Tasks", whose menu switches between the list and the calendar, and a new task.
    private var header: some View {
        HStack(spacing: 10) {
            if calendarOnly {
                Text("Calendar").screenTitle().lineLimit(1).frame(minHeight: 44).accessibilityAddTraits(.isHeader)
            } else {
                viewMenu
            }
            Spacer(minLength: 0)
            if model.tasks?.available == true {
                RoundButton("New task", symbol: "plus") { editing = .new(project) }.accessibilityIdentifier("task-new")
            }
        }
        .padding(.horizontal, Quiet.Metrics.side)
        .padding(.vertical, 4)
        .background(Quiet.paper)
    }

    private var viewMenu: some View {
        Menu { viewPicker } label: {
            HStack(spacing: 6) {
                Text(calendar ? "Calendar" : "Tasks").screenTitle()
                Image(systemName: "chevron.down").font(.system(size: 14, weight: .semibold)).foregroundStyle(Quiet.muted)
                    .padding(.top, 4)
            }
            .lineLimit(1)
            .frame(minHeight: 44)
            .contentShape(Rectangle())
        }
        .disabled(model.tasks?.available != true)
        .accessibilityLabel("Tasks")
        .accessibilityValue(calendar ? "Calendar" : "List")
        .accessibilityAddTraits(.isHeader)
        .accessibilityIdentifier("tasks-view")
    }

    private var viewPicker: some View {
        Picker("View", selection: $picked) {
            Label("List", systemImage: "checklist").tag(false)
            Label("Calendar", systemImage: "calendar").tag(true)
        }
        .pickerStyle(.inline)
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
                    EmptyState("Tasks unavailable", tasks.message ?? "Try again later.") {
                        Button("Try again") { model.refreshTasks() }
                            .buttonStyle(QuietButtonStyle(primary: true))
                    }
                    .aloneInScroll()
                    .quietListRows()
                } else {
                    content(tasks)
                }
            } else {
                ProgressView().frame(maxWidth: .infinity)
            }
        }
        .listStyle(.plain)
        .scrollContentBackground(.hidden)
        .background(Quiet.paper)
        .environment(\.defaultMinListRowHeight, Quiet.Metrics.taskRow)
        .refreshable {
            model.refreshTasks()
            try? await Task.sleep(nanoseconds: 600_000_000)
        }
        .overlay {
            if model.tasksLoading && model.tasks != nil {
                ProgressView().controlSize(.small).padding().frame(maxHeight: .infinity, alignment: .top)
            }
        }
        .animation(Quiet.motion(reduceMotion), value: model.tasks)
        .animation(Quiet.motion(reduceMotion), value: finished)
        .accessibilityIdentifier("tasks-list")
    }

    /// The list's sections, read by the kit when the tasks or those done here change, never while drawing.
    private func readSections() {
        guard var tasks = shown, tasks.available else {
            sections = []
            boundary = nil
            return
        }
        tasks.tasks.removeAll { task in finished.contains { $0.id == task.id } }
        let now = Date()
        sections = tasks.sections(byProject: project == nil, at: now)
        boundary = tasks.nextBoundary(after: now)
    }

    @ViewBuilder
    private func content(_ tasks: TaskList) -> some View {
        if sections.isEmpty && finished.isEmpty {
            EmptyState(project.map { "No active tasks in \($0)" } ?? "No active tasks") {
                Button("New task") { editing = .new(project) }.buttonStyle(QuietButtonStyle(primary: true))
            }
            .aloneInScroll()
            .quietListRows()
        }
        // What is late or due today, then personal tasks and each project's, snoozed ones last; or one project's by when.
        ForEach(sections) { section in
            if let name = section.project {
                Section {
                    Button {
                        model.push(.projectTasks(name))
                    } label: {
                        ListLabel(name, count: section.tasks.count) { RowChevron() }
                    }
                    .buttonStyle(.plain)
                    .accessibilityHint("Shows only this project's tasks")
                    .quietLabelRow()
                    rows(section.tasks)
                }
            } else {
                labelled(section)
            }
        }
        if !finished.isEmpty {
            Section {
                ListLabel("Done", count: finished.count).quietLabelRow()
                ForEach(finished) { task in
                    HStack(spacing: 0) {
                        TaskCheck(done: true)
                        Text(task.title)
                            .font(Quiet.Fonts.rowTitle)
                            .strikethrough(color: Quiet.faint)
                            .foregroundStyle(Quiet.muted)
                        Spacer()
                        Button { reopen(task) } label: {
                            Text("Reopen").secondFont().frame(minWidth: 44, minHeight: 44).contentShape(Rectangle())
                        }
                            .buttonStyle(.borderless)
                            .disabled(working.contains(task.id))
                    }
                    .quietTaskRow()
                }
            }
        }
        if tasks.pending > 0 {
            Section {
                HStack(spacing: Quiet.Metrics.iconGap) {
                    Image(systemName: "tray").frame(width: Quiet.Metrics.icon).accessibilityHidden(true)
                    Text(tasks.pending == 1
                        ? "1 note is waiting for Master to make it a task."
                        : "\(tasks.pending) notes are waiting for Master to make them tasks.")
                }
                    .font(Quiet.Fonts.meta).foregroundStyle(Quiet.ink2)
                    .padding(.top, Quiet.Metrics.labelAbove)
                    .quietLabelRow()
            }
        }
    }

    /// Overdue, Today and the like. Their rows name their project, which the label does not.
    private func labelled(_ section: TaskSection) -> some View {
        Section {
            ListLabel(section.title, count: section.tasks.count, tint: section.overdue ? Quiet.alarmInk : Quiet.muted).quietLabelRow()
            rows(section.tasks, named: project == nil && !section.personal)
        }
    }

    private func rows(_ tasks: [PersonalTask], named: Bool = false) -> some View {
        ForEach(tasks) { task in
            TaskRow(task: task, named: named, busy: working.contains(task.id), complete: { complete(task) }, edit: { editing = .edit(task) })
                .quietTaskRow()
                .swipeActions(edge: .leading) {
                    Button { complete(task) } label: { Label("Done", systemImage: "checkmark") }
                        .tint(Quiet.live)
                }
                .swipeActions(edge: .trailing) {
                    Button { apply(.snooze(task, until: SnoozeChoice.tomorrowMorning.date(zone: zone))) } label: {
                        Label("Tomorrow", systemImage: "moon.zzz")
                    }
                    .tint(Quiet.ink2)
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
        case .hour: return "1 hour"
        case .evening: return "This evening"
        case .tomorrowMorning: return "Tomorrow morning"
        case .nextWeek: return "Next week"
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
                Button("Stop snoozing") { apply(.snooze(task, until: nil)) }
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
            Label("Cancel task", systemImage: "xmark.circle")
        }
    }
}

struct TaskRow: View {
    let task: PersonalTask
    /// Whether it says which project it is in: its section does not.
    var named = false
    var busy = false
    let complete: () -> Void
    let edit: () -> Void

    var body: some View {
        let now = Date()
        let snoozed = task.snoozed(at: now) && !task.overdue(at: now)
        HStack(alignment: .top, spacing: 0) {
            Button(action: complete) {
                TaskCheck(done: false)
                    .opacity(busy ? 0 : 1)
                    .overlay { if busy { ProgressView().controlSize(.small) } }
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .disabled(busy)
            .accessibilityLabel("Mark \(task.title) done")
            .accessibilityIdentifier("task-done-\(task.id)")
            // Its own button, so a tap on the circle never opens the editor.
            Button(action: edit) {
                VStack(alignment: .leading, spacing: Quiet.Metrics.lineGap) {
                    Text(task.title)
                        .font(Quiet.Fonts.rowTitle)
                        .foregroundStyle(Quiet.ink)
                        .fixedSize(horizontal: false, vertical: true)
                    if let line = TaskWords(task: task, now: now, named: named).line {
                        line.secondFont().lineLimit(2)
                    }
                }
                .padding(.vertical, 11)
                .frame(maxWidth: .infinity, minHeight: Quiet.Metrics.taskRow, alignment: .leading)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityIdentifier("task-\(task.id)")
        }
        // Snoozed tasks step back: ink weight shows they are not for now.
        .opacity(snoozed ? 0.55 : 1)
        .accessibilityElement(children: .combine)
    }
}

/// A task's checkbox: a hollow circle, or a filled disc with a check once done, in the room a tap takes:
/// the circle stands in the lists' icon column and on the title's first line, the words where theirs start.
struct TaskCheck: View {
    var done: Bool
    @ScaledMetric(relativeTo: .body) private var size: CGFloat = 20

    var body: some View {
        ZStack {
            if done {
                Circle().fill(Quiet.ink2)
                Image(systemName: "checkmark")
                    .font(.system(size: size * 0.5, weight: .bold))
                    .foregroundStyle(Quiet.paper)
            } else {
                Circle().strokeBorder(Quiet.rule2, lineWidth: 1.5)
            }
        }
        .frame(width: size, height: size)
        .frame(width: size + 22, height: size + 24)
        .accessibilityHidden(true)
    }
}

/// A task's second line: until when it is snoozed, when it is due and starts, how urgent it is, how it
/// stands, its project where its section does not say it, and the first line of its notes.
struct TaskWords {
    let task: PersonalTask
    let now: Date
    var named = false

    var line: Text? {
        let words = words
        guard let first = words.first else { return nil }
        return words.dropFirst().reduce(Text(first.0).foregroundStyle(first.1)) { text, word in
            text + Text(" · ").foregroundStyle(Quiet.faint) + Text(word.0).foregroundStyle(word.1)
        }
    }

    var words: [(String, Color)] {
        var words: [(String, Color)] = []
        if let snoozed = task.snoozedUntil, snoozed > now {
            let until = HubTimeText.moment(snoozed, zone: task.deadline?.zone ?? task.scheduled?.zone)
            words.append(("Snoozed until \(HubTimeText.within(until))", Quiet.ink2))
        }
        if let deadline = task.deadline {
            words.append(("Due \(HubTimeText.within(HubTimeText.describe(deadline)))", task.overdue(at: now) ? Quiet.alarmInk : Quiet.ink2))
        }
        if let scheduled = task.scheduled {
            let past = scheduled.start.map { $0 < Calendar.gregorian(scheduled.timeZone).startOfDay(for: now) } ?? false
            words.append(("\(past ? "Planned" : "Starts") \(HubTimeText.within(HubTimeText.describe(scheduled)))", Quiet.ink2))
        }
        if task.priority >= .high { words.append((task.priority.label, Quiet.askInk)) }
        if task.status == .inProgress { words.append(("In progress", Quiet.liveInk)) }
        if task.status == .blocked { words.append((task.status.label, Quiet.askInk)) }
        if named, let project = task.project { words.append((project, Quiet.ink2)) }
        // Its first line, without a list's dash.
        let notes = task.details.trimmingCharacters(in: .whitespacesAndNewlines).prefix { !$0.isNewline }
            .replacing(#/^[-*]\s+/#, with: "")
        if !notes.isEmpty { words.append((String(notes), Quiet.muted)) }
        return words
    }
}

extension View {
    /// A task row in the list: the side margin, the page's paper, a hairline.
    func quietTaskRow() -> some View {
        listRowInsets(EdgeInsets(top: 0, leading: Quiet.Metrics.side - 12, bottom: 0, trailing: Quiet.Metrics.side))
            .listRowBackground(Quiet.paper)
            .listRowSeparatorTint(Quiet.rule)
            .rowSeparatorToEdge()
    }

    /// A section label set as a list row of its own: no separator.
    func quietLabelRow() -> some View {
        padding(.top, Quiet.Metrics.labelAbove).listRowInsets(EdgeInsets(top: 0, leading: Quiet.Metrics.side, bottom: 0, trailing: Quiet.Metrics.side))
            .listRowBackground(Quiet.paper)
            .listRowSeparator(.hidden)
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

    /// The words inside a sentence: "today 14:00".
    static func within(_ words: String) -> String {
        for day in ["Today", "Tomorrow", "Yesterday"] where words.hasPrefix(day) { return words.prefix(1).lowercased() + words.dropFirst() }
        return words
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
    /// The projects to file it under.
    @State private var projectChoices = WorkedOut<Asked, [String]>()
    @State private var saving = false
    @FocusState private var titleFocused: Bool

    /// What the form holds, kept as a link closes it.
    private struct Draft: Equatable {
        var title, notes, project: String
        var priority: PersonalTask.Priority
        var status: PersonalTask.Status
        var start, deadline: DateChoice
    }

    private var draft: Draft {
        Draft(title: title, notes: notes, project: project, priority: priority, status: status, start: start, deadline: deadline)
    }

    /// What it opened with: anything else was typed or picked here.
    @State private var opened: Draft?

    private var draftName: String {
        if case .new(let project) = target { return "new task \(project ?? "")" }
        return "task \(target.id)"
    }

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
                Group {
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
                            ForEach(projectChoices(asked, Self.choices), id: \.self) { Text($0).tag($0) }
                        }
                        .accessibilityIdentifier("task-project")
                        if target.task != nil {
                            Picker("Status", selection: $status) {
                                ForEach([PersonalTask.Status.open, .inProgress, .blocked], id: \.self) { Text($0.label).tag($0) }
                            }
                        }
                    }
                    Section(label: "Notes") {
                        TextField("", text: $notes, axis: .vertical)
                            .lineLimit(3...16)
                            .accessibilityLabel("Notes")
                            .accessibilityIdentifier("task-notes")
                    }
                    dateSection("Start", systemImage: "calendar", choice: $start)
                    dateSection("Deadline", systemImage: "flag", choice: $deadline)
                    if let task = target.task, let snoozed = task.snoozedUntil, snoozed > Date() {
                        Section {
                            InfoRow("Snoozed until", HubTimeText.moment(snoozed, zone: zone))
                            Button("Stop snoozing") {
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
                .quietFormRows()
            }
            .quietForm()
            .environment(\.timeZone, TimeZone(identifier: zone) ?? .current)
            .environment(\.calendar, Calendar.gregorian(TimeZone(identifier: zone) ?? .current))
            .navigationTitle(target.task == nil ? "New task" : "Edit task")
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
            .keepsDraft(draftName) { opened.flatMap { $0 == draft ? nil : draft } }
        }
    }

    private func dateSection(_ title: String, systemImage: String, choice: Binding<DateChoice>) -> some View {
        Section {
            Toggle(isOn: choice.on) { Label(title, systemImage: systemImage) }
            if choice.wrappedValue.on {
                DatePicker("Day", selection: choice.date, displayedComponents: .date)
                Toggle("At a time", isOn: choice.timed)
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

    private struct Asked: Equatable {
        var chats: Listing.Shown, projects: [ProjectSession], tasks: [PersonalTask], project: String
    }

    private var asked: Asked {
        Asked(chats: model.listing.shown, projects: model.projects, tasks: model.tasks?.tasks ?? [], project: project)
    }

    /// Projects with agents or sessions, and any a task already names.
    private static func choices(_ asked: Asked) -> [String] {
        let names = asked.chats.listing.tree().sections.map(\.title) + asked.projects.map(\.name)
            + asked.tasks.flatMap(\.projectIds) + [asked.project]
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
        guard opened == nil else { return }
        fill()
        opened = draft
        guard let kept = model.forms.take(draftName, as: Draft.self) else { return }
        (title, notes, project) = (kept.title, kept.notes, kept.project)
        (priority, status, start, deadline) = (kept.priority, kept.status, kept.start, kept.deadline)
    }

    private func fill() {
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
        let going = model.forms.send(draftName)
        Task {
            let applied = await model.changeTask(change, success: target.task == nil ? "Task added" : nil)
            model.forms.settle(going, taken: applied != nil)
            saving = false
            guard applied != nil else { return }
            dismiss()
        }
    }
}

/// To-dos across a week and through the hours of the chosen day, in the hub's
/// time zone: a week strip of dots on top, then what is overdue and the day's
/// whole-day items, then the hours on hairlines with timed items as soft blocks.
struct TaskCalendar: View {
    @Environment(AppModel.self) private var model
    let tasks: TaskList
    var edit: (PersonalTask) -> Void
    @State private var day = Date()
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @ScaledMetric(relativeTo: .footnote) private var scale: CGFloat = 1

    /// The shown tasks overdue now, in the order the model read once.
    private func overdueTasks(_ now: Date) -> [PersonalTask] {
        let shown = Set(tasks.tasks.map(\.id))
        return model.tasksOrdered.filter { shown.contains($0.id) && $0.overdue(at: now) }
    }

    /// The time's line, what is due and what is overdue go on while the screen stays open.
    var body: some View { TimelineView(.everyMinute) { content($0.date) } }

    @ViewBuilder private func content(_ now: Date) -> some View {
        let calendar = tasks.calendar
        let agenda = tasks.agenda(on: day, now: now)
        let allDay = agenda.filter { $0.time == nil }
        let timed = agenda.filter { $0.time != nil }
        let overdue = calendar.isDate(day, inSameDayAs: now) ? overdueTasks(now) : []
        VStack(spacing: 0) {
            WeekStrip(tasks: tasks, now: now, day: $day)
            Hairline()
            // Overdue and whole-day items stay in view above the hours.
            if !overdue.isEmpty || !allDay.isEmpty {
                ScrollView {
                    VStack(alignment: .leading, spacing: 0) {
                        if !overdue.isEmpty {
                            Label("\(overdue.count) overdue", systemImage: "exclamationmark.circle")
                                .font(Quiet.Fonts.section)
                                .foregroundStyle(Quiet.alarmInk)
                                .padding(.top, 10)
                            ForEach(overdue) { task in
                                EntryRow(entry: AgendaEntry(task: task, kind: .deadline, time: nil), now: now,
                                         divider: task.id != overdue.last?.id || !allDay.isEmpty) { edit(task) }
                            }
                        }
                        if !allDay.isEmpty {
                            Text("All day")
                                .font(Quiet.Fonts.section)
                                .foregroundStyle(Quiet.muted)
                                .padding(.top, 10)
                            ForEach(allDay) { entry in
                                EntryRow(entry: entry, now: now, divider: entry.id != allDay.last?.id) { edit(entry.task) }
                            }
                        }
                    }
                    .padding(.horizontal, Quiet.Metrics.side)
                    .padding(.bottom, 4)
                    .frame(maxWidth: .infinity, alignment: .leading)
                }
                .frame(maxHeight: 180 * min(max(1, scale), 1.3))
                .fixedSize(horizontal: false, vertical: true)
                Hairline()
            }
            ScrollViewReader { proxy in
                ScrollView {
                    TaskTimeline(entries: timed, calendar: calendar, zone: tasks.timezone, day: day, now: now, edit: edit)
                }
                .onAppear { scroll(proxy, timed, calendar) }
                .onChange(of: day) { _, _ in scroll(proxy, tasks.agenda(on: day).filter { $0.time != nil }, calendar) }
            }
        }
        .background(Quiet.paper)
        .environment(\.timeZone, calendar.timeZone)
        .gesture(
            DragGesture(minimumDistance: 40).onEnded { value in
                guard abs(value.translation.width) > abs(value.translation.height) * 2 else { return }
                withAnimation(Quiet.motion(reduceMotion)) {
                    day = calendar.date(byAdding: .day, value: value.translation.width < 0 ? 1 : -1, to: day) ?? day
                }
            })
    }

    private func scroll(_ proxy: ScrollViewProxy, _ timed: [AgendaEntry], _ calendar: Calendar) {
        let hour = timed.first?.time.map { calendar.component(.hour, from: $0) }
            ?? (calendar.isDateInToday(day) ? calendar.component(.hour, from: Date()) : 8)
        proxy.scrollTo(max(0, hour - 1), anchor: .top)
    }
}

/// The hours with the timed items beside them. Larger text makes both taller, so each title is whole; at the
/// accessibility sizes, or with three side by side at a larger one, items stand between the hours instead.
struct TaskTimeline: View {
    let entries: [AgendaEntry]
    let calendar: Calendar
    let zone: String
    let day: Date
    let now: Date
    var edit: (PersonalTask) -> Void
    @Environment(\.dynamicTypeSize) private var typeSize
    @ScaledMetric(relativeTo: .footnote) private var scale: CGFloat = 1

    var body: some View {
        let entries = Self.byClock(entries, calendar)
        let columns = Self.columns(entries, calendar: calendar)
        let larger = typeSize > .large
        let scale = max(1, scale)
        let between = Self.between(typeSize, columns)
        let hour = 56 * scale
        let twelve = ClockHours.shared.twelve
        let label = Self.labelWidth(typeSize, twelve: twelve)
        let rise = 7 * scale
        DayGrid(hour: hour, lead: label + 8, rise: between ? 0 : rise, itemHeight: larger ? nil : hour * 0.8, between: between) {
            ForEach(0..<24, id: \.self) { hour in
                HStack(alignment: between ? .center : .top, spacing: 8) {
                    Text(Self.label(hour, twelve: twelve))
                        .font(Quiet.Fonts.time).foregroundStyle(Quiet.muted)
                        .fixedSize()
                        .frame(width: between ? nil : label, alignment: .trailing)
                    Hairline(color: Quiet.rule2).padding(.top, between ? 0 : rise)
                }
                .id(hour)
            }
            if calendar.isDate(day, inSameDayAs: now) {
                // Now, across the hours: the only colour on the grid.
                Rectangle().fill(Quiet.alarm).frame(height: 1)
                    .accessibilityHidden(true)
                    .layoutValue(key: DayGrid.Part.self, value: .now(Self.minute(now, calendar)))
            }
            ForEach(entries) { entry in
                let (column, count) = columns[entry.id] ?? (0, 1)
                EntryBlock(entry: entry, zone: zone, now: now, whole: larger) { edit(entry.task) }
                    .layoutValue(key: DayGrid.Part.self, value: .item(minute: Self.minute(entry.time!, calendar), column: column, of: count))
            }
        }
        .padding(.leading, between ? Quiet.Metrics.side : 8)
        .padding(.trailing, Quiet.Metrics.side)
        .padding(.top, 5 + rise)
        .padding(.bottom, 12)
    }

    static func minute(_ time: Date, _ calendar: Calendar) -> Int {
        let parts = calendar.dateComponents([.hour, .minute], from: time)
        return (parts.hour ?? 0) * 60 + (parts.minute ?? 0)
    }

    /// By the clock's minutes, as the grid places them: the hour a day has twice is there once.
    static func byClock(_ entries: [AgendaEntry], _ calendar: Calendar) -> [AgendaEntry] {
        entries.filter { $0.time != nil }.enumerated()
            .sorted { (minute($0.element.time!, calendar), $0.offset) < (minute($1.element.time!, calendar), $1.offset) }
            .map(\.element)
    }

    /// "14:00", or "2 PM" where the device's clock says so.
    static func label(_ hour: Int, twelve: Bool) -> String {
        guard twelve else { return String(format: "%02d:00", hour) }
        return Date(timeIntervalSince1970: Double(hour * 3600)).formatted(Date.FormatStyle(timeZone: .gmt).hour())
    }

    /// The room of the widest one, which takes 36 pt at the default size, or 42 with AM and PM.
    /// It grows as a footnote's letters do, from 13 pt: more than a line's height does (`ScaledMetric`). In the accessibility
    /// sizes, where items stand between the hours, a label takes what it needs.
    static func labelWidth(_ size: DynamicTypeSize, twelve: Bool) -> CGFloat {
        let letters: CGFloat = size <= .large ? 13 : size == .xLarge ? 15 : size == .xxLarge ? 17 : 19
        return max(42, (twelve ? 42 : 36) * letters / 13)
    }

    /// Whether items stand between the hours, not beside them.
    static func between(_ size: DynamicTypeSize, _ columns: [String: (Int, Int)]) -> Bool {
        size.isAccessibilitySize || size > .large && columns.values.contains { $0.1 > 2 }
    }

    /// Side-by-side columns for entries less than an hour apart by the clock, in its order.
    static func columns(_ entries: [AgendaEntry], calendar: Calendar) -> [String: (Int, Int)] {
        var groups: [[AgendaEntry]] = []
        var last: Int?
        for entry in entries {
            guard let time = entry.time else { continue }
            let at = minute(time, calendar)
            if let last, at - last < 60 {
                groups[groups.count - 1].append(entry)
            } else {
                groups.append([entry])
            }
            last = at
        }
        var result: [String: (Int, Int)] = [:]
        for group in groups {
            for (index, entry) in group.enumerated() { result[entry.id] = (index, group.count) }
        }
        return result
    }
}

/// A timed item on the hours: a soft block with its title, and its time with what kind of date it is (due in the alarm tone once overdue).
struct EntryBlock: View {
    let entry: AgendaEntry
    let zone: String
    let now: Date
    /// Its whole title, however many lines, in a block as tall as that takes.
    var whole = false
    var action: () -> Void

    var body: some View {
        Button(action: action) {
            VStack(alignment: .leading, spacing: 2) {
                Text(entry.task.title)
                    .secondFont(.medium)
                    .foregroundStyle(Quiet.ink)
                    .lineLimit(whole ? nil : 2)
                if whole {
                    ViewThatFits(in: .horizontal) {
                        HStack(spacing: 8) { when }
                        VStack(alignment: .leading, spacing: 0) { when }
                    }
                } else {
                    HStack(spacing: 4) { when }.lineLimit(1)
                }
            }
            .padding(.horizontal, 8)
            .padding(.vertical, 6)
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
            .background(Quiet.paper2, in: RoundedRectangle(cornerRadius: Quiet.Metrics.chipRadius, style: .continuous))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityElement(children: .combine)
    }

    @ViewBuilder private var when: some View {
        if let time = entry.time {
            Text(time.formatted(Date.FormatStyle(timeZone: TimeZone(identifier: zone) ?? .current).hour().minute()))
                .font(Quiet.Fonts.time)
                .foregroundStyle(Quiet.ink2)
        }
        Text(entry.kind == .deadline ? "Due" : "Starts")
            .font(Quiet.Fonts.meta)
            .foregroundStyle(entry.kind == .deadline && entry.task.overdue(at: now) ? Quiet.alarmInk : Quiet.muted)
    }
}

/// Seven days, each with dots for how much it holds; arrows and swipes move by week.
struct WeekStrip: View {
    let tasks: TaskList
    let now: Date
    @Binding var day: Date
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @ScaledMetric(relativeTo: .body) private var scale: CGFloat = 1

    /// A seventh of a phone's width holds two digits up to `accessibility1`.
    var body: some View { strip.dynamicTypeSize(...DynamicTypeSize.accessibility1) }

    @ViewBuilder private var strip: some View {
        let calendar = tasks.calendar
        let week = calendar.dateInterval(of: .weekOfYear, for: day)?.start ?? calendar.startOfDay(for: day)
        let load = tasks.load(from: week, days: 7, now: now)
        let circle = 36 * min(max(1, scale), 1.25)
        VStack(spacing: 8) {
            // On a small phone in large letters: the month in short, then the way back to today beneath it.
            ViewThatFits(in: .horizontal) {
                heading(.wide)
                heading(.abbreviated)
                VStack(spacing: 0) {
                    heading(.abbreviated, today: false)
                    today
                }
            }
            .buttonStyle(.borderless)
            HStack(spacing: 4) {
                ForEach(0..<7, id: \.self) { offset in
                    let date = calendar.date(byAdding: .day, value: offset, to: week) ?? week
                    let selected = calendar.isDate(date, inSameDayAs: day)
                    let today = calendar.isDate(date, inSameDayAs: now)
                    Button {
                        Haptics.select()
                        withAnimation(Quiet.motion(reduceMotion)) { day = date }
                    } label: {
                        VStack(spacing: 4) {
                            Text(words(date, .dateTime.weekday(.narrow))).font(Quiet.Fonts.kicker.weight(.medium)).foregroundStyle(Quiet.muted)
                            Text(words(date, .dateTime.day()))
                                .font(.body.weight(today || selected ? .semibold : .regular).monospacedDigit())
                                .foregroundStyle(selected ? Quiet.paper : today ? Quiet.ink : Quiet.ink2)
                                .lineLimit(1).minimumScaleFactor(0.7)
                                .frame(maxWidth: circle, minHeight: circle, maxHeight: circle)
                                .background(selected ? Quiet.ink : Color.clear, in: Circle())
                            HStack(spacing: 2) {
                                ForEach(0..<min(load[offset], 3), id: \.self) { _ in
                                    Circle().fill(Quiet.muted).frame(width: 4, height: 4)
                                }
                            }
                            .frame(height: 4)
                        }
                        .frame(maxWidth: .infinity)
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel("\(words(date, Date.FormatStyle(date: .complete, time: .omitted))), \(load[offset]) items")
                    .accessibilityAddTraits(selected ? .isSelected : [])
                }
            }
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 8)
    }

    private func heading(_ month: Date.FormatStyle.Symbol.Month, today shows: Bool = true) -> some View {
        HStack {
            Button { move(-7) } label: { arrow("chevron.left") }.accessibilityLabel("Previous week")
            Spacer(minLength: 0)
            Text(words(day, .dateTime.month(month).year())).font(Quiet.Fonts.heading).foregroundStyle(Quiet.ink).fixedSize()
            Spacer(minLength: 0)
            if shows { today }
            Button { move(7) } label: { arrow("chevron.right") }.accessibilityLabel("Next week")
        }
    }

    @ViewBuilder private var today: some View {
        if !tasks.calendar.isDate(day, inSameDayAs: now) {
            Button { withAnimation(Quiet.motion(reduceMotion)) { day = Date() } } label: {
                Text("Today").secondFont().fixedSize().frame(minWidth: 44, minHeight: 44).contentShape(Rectangle())
            }
        }
    }

    private func words(_ date: Date, _ style: Date.FormatStyle) -> String { Self.words(date, style, in: tasks.calendar.timeZone) }

    /// A day in the hub's time zone, as its dots and its tasks are.
    static func words(_ date: Date, _ style: Date.FormatStyle, in zone: TimeZone) -> String {
        var style = style
        style.timeZone = zone
        return date.formatted(style)
    }

    private func arrow(_ symbol: String) -> some View {
        Image(systemName: symbol).frame(minWidth: 44, minHeight: 44).contentShape(Rectangle())
    }

    private func move(_ days: Int) {
        Haptics.select()
        withAnimation(Quiet.motion(reduceMotion)) { day = tasks.calendar.date(byAdding: .day, value: days, to: day) ?? day }
    }
}

/// One task above the calendar's hours: its title, and what kind of
/// date it is as a word (due in the alarm tone once overdue).
struct EntryRow: View {
    let entry: AgendaEntry
    let now: Date
    var divider = true
    var action: () -> Void
    @Environment(\.dynamicTypeSize) private var typeSize

    var body: some View {
        Button(action: action) {
            VStack(spacing: 0) {
                HStack(alignment: .firstTextBaseline, spacing: 10) {
                    (Text(entry.task.title).foregroundColor(Quiet.ink)
                        + Text("  ")
                        + Text(word).font(Quiet.Fonts.meta).foregroundColor(tone))
                        .font(Quiet.Fonts.rowTitle)
                        .lineLimit(typeSize.isAccessibilitySize ? nil : 3)
                    Spacer(minLength: 0)
                }
                .padding(.vertical, 11)
                .frame(minHeight: Quiet.Metrics.taskRow, alignment: .leading)
                if divider { Hairline() }
            }
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityElement(children: .combine)
    }

    private var late: Bool { entry.kind == .deadline && entry.task.overdue(at: now) }

    private var word: String {
        if late, let deadline = entry.task.deadline { return "Due \(HubTimeText.within(HubTimeText.describe(deadline)))" }
        if let from = entry.carriedFrom { return "Planned \(HubTimeText.within(HubTimeText.describe(from)))" }
        return entry.kind == .deadline ? "Due" : "Starts"
    }

    private var tone: Color { late ? Quiet.alarmInk : Quiet.muted }
}
