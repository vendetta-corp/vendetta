//! The Master's personal tasks from the hub, as both apps word and order
//! them. Their days and times in the hub's zone stay with each app.

pub fn status_label(status: &str) -> &'static str {
    match status {
        "in_progress" => "In Progress",
        "blocked" => "Blocked",
        "done" => "Done",
        "canceled" => "Canceled",
        _ => "Open",
    }
}

pub const PRIORITIES: [&str; 4] = ["low", "normal", "high", "urgent"];

/// A priority's rank, low to urgent; one the kit does not know is normal.
pub fn priority_rank(priority: &str) -> usize {
    PRIORITIES.iter().position(|p| *p == priority).unwrap_or(1)
}

pub fn priority_label(priority: &str) -> &'static str {
    ["Low", "Normal", "High", "Urgent"][priority_rank(priority)]
}

/// What ordering reads of a task: whether it is overdue now, when it next
/// matters (its deadline's end, else its start), its priority, and its title.
pub struct TaskKey<'a> {
    pub overdue: bool,
    pub due_ms: Option<i64>,
    pub priority: &'a str,
    pub title: &'a str,
}

/// The tasks' order: overdue first, then by deadline or start, then
/// priority, highest first, then title ignoring case; undated last.
pub fn order(tasks: &[TaskKey]) -> Vec<usize> {
    let mut indexes: Vec<usize> = (0..tasks.len()).collect();
    indexes.sort_by(|&a, &b| {
        let (a, b) = (&tasks[a], &tasks[b]);
        b.overdue
            .cmp(&a.overdue)
            .then_with(|| match (a.due_ms, b.due_ms) {
                (Some(x), Some(y)) => x.cmp(&y),
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (None, None) => std::cmp::Ordering::Equal,
            })
            .then_with(|| priority_rank(b.priority).cmp(&priority_rank(a.priority)))
            .then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase()))
    });
    indexes
}
