//! agy's screen as it draws it at its prompt, from the bottom: its footer
//! under a rule (`esc to cancel` while a turn runs, `press ctrl+c again to
//! exit` after one Ctrl+C, `N task(s)` while background tasks run), the
//! panel listing those tasks between rules, its prompt box (`> ` and what is
//! typed, between rules), and above it the conversation, prompts as `> `
//! lines, prompts waiting behind the turn as `▸ ` lines, and a spinner while
//! it works. `/tasks` replaces the panel and footer with a list whose
//! selected row starts with `>`. What the worker cannot learn from agy's
//! hooks it reads here: whether anything runs, how an interrupt stops it,
//! and whether a prompt typed into it was taken.
use vendetta_harness::native::{InterruptStep, ScreenStatus, Typed};

/// The lines under the prompt box at most: panels, rules, a footer narrow
/// panes wrap.
const BELOW: usize = 32;
/// What agy draws under a turn it cut short: Esc or Ctrl+C, which runs no hook.
const INTERRUPTED: &str = "Interrupted \u{b7} What should";
/// What its spinner says while it summarizes the conversation, without its blanks.
const COMPACTING: &str = "compactingconversation";
/// The keys line of a view agy draws under its prompt box (`/tasks`, `?`).
const VIEW_KEYS: &str = "Keyboard:";
/// The `/tasks` list's title.
const TASKS_TITLE: &str = "Tasks";
/// How much of a prompt's start is matched on the screen.
const MATCHED: usize = 40;

/// agy at its prompt, as its screen draws it.
pub(crate) struct Shown<'a> {
    above: &'a [&'a str],
    prompt: &'a [&'a str],
    /// Its background tasks still running, as the panel names them.
    running: Vec<String>,
    /// The footer names tasks the panel does not show.
    footer_tasks: bool,
    /// Its footer, its wrapped lines joined.
    footer: String,
}

/// The screen's lines with text, each without trailing blanks.
pub(crate) fn lines(screen: &str) -> Vec<&str> {
    screen
        .lines()
        .map(str::trim_end)
        .filter(|line| !line.trim().is_empty())
        .collect()
}

/// The prompt box: the lowest two rules around a `>` line with nothing under
/// them but panels, rules, and a footer (however narrow the pane wraps them),
/// as the bottom rule and the top one; `None` without one.
fn prompt_box(lines: &[&str]) -> Option<(usize, usize)> {
    let rules: Vec<usize> = (0..lines.len()).filter(|&i| is_rule(lines[i])).collect();
    for pair in rules.windows(2).rev() {
        let (top, bottom) = (pair[0], pair[1]);
        if lines.len() - bottom > BELOW {
            return None;
        }
        if top + 1 < bottom && lines[top + 1].trim_start().starts_with('>') {
            return Some((top, bottom));
        }
    }
    None
}

/// The view agy draws under its prompt box instead of its footer (`/tasks`,
/// the `?` help), by its first line; it takes keys, not text, and Esc closes it.
pub(crate) fn view(lines: &[&str]) -> Option<String> {
    let (_, bottom) = prompt_box(lines)?;
    let below = &lines[bottom + 1..];
    below
        .iter()
        .any(|line| line.trim_start().starts_with(VIEW_KEYS))
        .then(|| {
            below
                .first()
                .map(|title| title.split_whitespace().collect::<Vec<_>>().join(" "))
                .filter(|title| !title.starts_with(VIEW_KEYS))
                .unwrap_or_else(|| "keys".into())
                .chars()
                .take(80)
                .collect()
        })
}

/// agy's prompt layout on `lines`; `None` when its prompt box is not at the
/// bottom (starting, a picker, a view drawn under it).
pub(crate) fn parse<'a>(lines: &'a [&'a str]) -> Option<Shown<'a>> {
    let (top, bottom) = prompt_box(lines)?;
    let below = &lines[bottom + 1..];
    // A view takes the keys; a `>` line under the box is the conversation's,
    // the box gone (a picker in its place).
    if below
        .iter()
        .any(|line| line.trim_start().starts_with(VIEW_KEYS) || line.trim_start().starts_with('>'))
    {
        return None;
    }
    let last = below.iter().rposition(|line| is_rule(line));
    let (panel, footer) = match last {
        Some(last) => (&below[..last], &below[last + 1..]),
        None => (&below[..0], below),
    };
    let footer = footer
        .iter()
        .map(|line| line.trim())
        .collect::<Vec<_>>()
        .join(" ");
    let running: Vec<String> = task_blocks(panel)
        .into_iter()
        .filter(|task| task.ends_with(" running"))
        .map(|task| task_name(&task).to_owned())
        .collect();
    Some(Shown {
        above: &lines[..top],
        prompt: &lines[top + 1..bottom],
        running,
        footer_tasks: panel.is_empty() && compact(&footer).contains("task(s)"),
        footer,
    })
}

/// The task rows among `lines`, each with the lines it wraps onto, joined.
fn task_blocks(lines: &[&str]) -> Vec<String> {
    let mut blocks: Vec<String> = Vec::new();
    for line in lines {
        let row = line.trim_start().strip_prefix('>').unwrap_or(line);
        if is_task(row) {
            blocks.push(line.trim().to_owned());
        } else if let Some(block) = blocks.last_mut().filter(|_| !is_rule(line)) {
            block.push(' ');
            block.push_str(line.trim());
        }
    }
    blocks
}

impl Shown<'_> {
    /// A turn runs: its footer says Esc cancels it, or prompts wait behind
    /// it, or its spinner shows above the prompt.
    fn working(&self) -> bool {
        self.footer.starts_with("esc to cancel")
            // "Press up to edit queued message", whatever their number.
            || compact(&self.footer).contains("editqueuedmessage")
            || self.above.iter().rev().take(4).any(|line| is_spinner(line))
    }

    /// Its spinner says that it summarizes the conversation.
    fn compacting(&self) -> bool {
        self.above
            .iter()
            .rev()
            .take(4)
            .any(|line| is_spinner(line) && compact(line).to_lowercase().contains(COMPACTING))
    }

    fn exit_confirm(&self) -> bool {
        compact(&self.footer).starts_with("pressctrl+cagain")
    }

    fn tasks_running(&self) -> bool {
        !self.running.is_empty() || self.footer_tasks
    }

    /// What is typed into its prompt, without the `>`.
    fn typed(&self) -> String {
        let mut text = String::new();
        for (index, line) in self.prompt.iter().enumerate() {
            let line = if index == 0 {
                line.trim_start().strip_prefix('>').unwrap_or(line)
            } else {
                line
            };
            text.push_str(line.trim());
            text.push(' ');
        }
        text.trim().to_owned()
    }
}

/// What the screen says of agy that no hook does: idle at its prompt once no
/// turn and no background task runs (an interrupt, or tasks it was waiting
/// on stopped, run none), or the background tasks it still runs.
pub(crate) fn screen_status(screen: &str) -> Option<ScreenStatus> {
    let lines = lines(screen);
    let shown = parse(&lines)?;
    if shown.compacting() {
        return Some(ScreenStatus {
            idle: false,
            detail: "Compacting the conversation".into(),
            compacting: true,
        });
    }
    if shown.working() {
        return None;
    }
    if shown.tasks_running() {
        let detail = match shown.running.as_slice() {
            [] => "Background tasks running".to_owned(),
            [one] => format!("Background task: {one}"),
            [one, rest @ ..] => format!("Background task: {one} (+{} more)", rest.len()),
        };
        return Some(ScreenStatus {
            idle: false,
            detail: detail.chars().take(200).collect(),
            compacting: false,
        });
    }
    let interrupted = shown
        .above
        .iter()
        .rev()
        .take(2)
        .any(|line| line.contains(INTERRUPTED));
    Some(ScreenStatus {
        idle: true,
        detail: if interrupted {
            "Interrupted"
        } else {
            "Ready for a prompt"
        }
        .into(),
        compacting: false,
    })
}

/// The next key that stops what agy runs: Esc ends a turn (Ctrl+C would leave
/// it asking to press it again to exit) and clears that question; `/tasks`
/// then kills each background task with `k`, and Esc closes its list.
pub(crate) fn interrupt_step(screen: &str) -> InterruptStep {
    let key = |key: &str| InterruptStep::Key { key: key.into() };
    let lines = lines(screen);
    if let Some(step) = tasks_list_step(&lines) {
        return step;
    }
    let Some(shown) = parse(&lines) else {
        return InterruptStep::Stuck {
            reason: "its screen shows neither its prompt nor its task list".into(),
        };
    };
    if shown.working() || shown.exit_confirm() {
        return key("escape");
    }
    if !shown.tasks_running() {
        return InterruptStep::Done;
    }
    if !shown.typed().is_empty() {
        return InterruptStep::Stuck {
            reason: "its background tasks run, and its prompt holds unsent text".into(),
        };
    }
    InterruptStep::Submit {
        text: "/tasks".into(),
    }
}

/// In the `/tasks` list: `k` on a running task, else the arrow to the next
/// one, else Esc to close it. Any other view under the prompt box closes.
fn tasks_list_step(lines: &[&str]) -> Option<InterruptStep> {
    let title = view(lines)?;
    let key = |key: &str| Some(InterruptStep::Key { key: key.into() });
    if title != TASKS_TITLE {
        return key("escape");
    }
    let (_, bottom) = prompt_box(lines)?;
    let below = &lines[bottom + 1..];
    let keys = below
        .iter()
        .position(|line| line.trim_start().starts_with(VIEW_KEYS))
        .unwrap_or(below.len());
    let rows = task_blocks(&below[..keys]);
    let running = |row: &String| row.ends_with(" running");
    let Some(cursor) = rows.iter().position(|row| row.starts_with('>')) else {
        return key("escape");
    };
    if running(&rows[cursor]) {
        key("k")
    } else if rows[cursor + 1..].iter().any(running) {
        key("down")
    } else if rows[..cursor].iter().any(running) {
        key("up")
    } else {
        key("escape")
    }
}

/// Where `text`, typed into agy's prompt and submitted, is: still in its
/// prompt, queued behind its turn (`▸ `), or its newest prompt (`> `).
pub(crate) fn typed(screen: &str, text: &str) -> Option<Typed> {
    let wanted: String = compact(text.lines().find(|line| !line.trim().is_empty())?)
        .chars()
        .take(MATCHED)
        .collect();
    if wanted.is_empty() {
        return None;
    }
    let lines = lines(screen);
    let shown = parse(&lines)?;
    if compact(&shown.typed()).starts_with(&wanted) {
        return Some(Typed::InPrompt);
    }
    let above = shown.above;
    // A line with `mark`, and the indented lines it wraps onto.
    let starts = |at: usize, mark: &str| {
        let Some(first) = above[at].strip_prefix(mark) else {
            return false;
        };
        let mut text = compact(first);
        for line in above[at + 1..]
            .iter()
            .take_while(|line| line.starts_with("  "))
        {
            if text.len() >= wanted.len() {
                break;
            }
            text.push_str(&compact(line));
        }
        text.starts_with(&wanted)
    };
    let rows = (0..above.len())
        .filter(|&at| queued(above, at, &wanted))
        .count();
    if rows > 0 {
        return Some(Typed::Queued {
            rows: u32::try_from(rows).unwrap_or(u32::MAX),
        });
    }
    let newest = (0..above.len())
        .rev()
        .find(|&at| above[at].starts_with("> "));
    let is_command = text.trim_start().starts_with('/');
    // A command shows its name alone (`> /effort`), its result under it.
    if let Some(name) = text
        .split_whitespace()
        .next()
        .filter(|name| name.starts_with('/'))
    {
        let Some(at) = newest.filter(|&at| above[at][2..].trim() == name || starts(at, "> "))
        else {
            return Some(Typed::Absent);
        };
        return Some(command_result(&above[at + 1..]));
    }
    // Prompts queued behind a turn run as one, joined line by line: this one
    // may follow another in the newest prompt.
    if newest.is_some_and(|at| starts(at, "> ") || (!is_command && joined(above, at, &wanted))) {
        return Some(Typed::Submitted);
    }
    Some(Typed::Absent)
}

/// The words that stand in agy's prompt, where its box shows them for sure: one
/// row that ends well before the pane does. More rows hide whether a line ended
/// or wrapped, and a full one may be cut.
pub(crate) fn standing(screen: &str) -> Option<String> {
    let lines = lines(screen);
    let (top, _) = prompt_box(&lines)?;
    let &[row] = parse(&lines)?.prompt else {
        return None;
    };
    // A character may take two columns.
    let columns: usize = row.chars().map(|c| 2 - usize::from(c.is_ascii())).sum();
    let words = row.trim_start().strip_prefix('>')?.trim();
    let sure = !words.is_empty() && columns + 4 <= lines[top].trim().chars().count();
    sure.then(|| words.to_owned())
}

/// Whether the `▸` row at `at` could be the prompt starting `wanted`: its
/// text, with the lines it wraps onto, starts with it, or, cut short with
/// `...` to fit a narrow pane, is the start of it. A row cut too short to
/// tell prompts apart counts too: the caller compares counts.
fn queued(above: &[&str], at: usize, wanted: &str) -> bool {
    let Some(first) = above[at].strip_prefix("\u{25b8} ") else {
        return false;
    };
    let mut row = compact(first);
    for line in above[at + 1..]
        .iter()
        .take_while(|line| line.starts_with("  "))
    {
        if row.len() >= wanted.len() + 32 {
            break;
        }
        row.push_str(&compact(line));
    }
    if row.starts_with(wanted) {
        return true;
    }
    let shown = row
        .strip_suffix("...")
        .or_else(|| row.strip_suffix('\u{2026}'));
    shown.is_some_and(|shown| !shown.is_empty() && wanted.starts_with(shown))
}

/// Whether one of the lines the newest prompt (`> ` at `at`) wraps onto
/// starts `wanted`, as a prompt joined after another starts there.
fn joined(above: &[&str], at: usize, wanted: &str) -> bool {
    let block: Vec<&str> = above[at + 1..]
        .iter()
        .copied()
        .take_while(|line| line.starts_with("  "))
        .collect();
    (0..block.len()).any(|start| {
        let mut text = String::new();
        for line in &block[start..] {
            if text.len() >= wanted.len() {
                break;
            }
            text.push_str(&compact(line));
        }
        text.starts_with(wanted)
    })
}

/// What agy answered a command, from the lines under it: `⎿  Effort set to
/// medium` takes it, `⎿  Invalid effort "x" (valid: …)` refuses it.
fn command_result(under: &[&str]) -> Typed {
    let Some(answer) = under
        .first()
        .and_then(|line| line.trim_start().strip_prefix('\u{23bf}'))
    else {
        return Typed::Answering;
    };
    let said: String = std::iter::once(answer)
        .chain(under[1..].iter().copied().take_while(|line| {
            line.starts_with("  ") && !line.trim_start().starts_with('\u{23bf}')
        }))
        .flat_map(str::split_whitespace)
        .collect::<Vec<_>>()
        .join(" ");
    if ["Invalid", "Unknown", "Error", "Failed", "Usage"]
        .iter()
        .any(|refusal| said.starts_with(refusal))
        || said.starts_with("Effort isn't adjustable")
    {
        Typed::Rejected(said.chars().take(300).collect())
    } else {
        Typed::Submitted
    }
}

/// Text without its whitespace, which agy's wrapping moves.
fn compact(text: &str) -> String {
    text.chars().filter(|c| !c.is_whitespace()).collect()
}

/// A rule across the screen: box-drawing dashes only.
pub(crate) fn is_rule(line: &str) -> bool {
    let line = line.trim();
    line.chars().count() >= 8 && line.chars().all(|c| c == '\u{2500}')
}

/// A background task's row: `● [time] command state`.
fn is_task(line: &str) -> bool {
    line.trim_start().starts_with("\u{25cf} [")
}

/// A task's command and since when, as its row names them.
fn task_name(line: &str) -> &str {
    let row = line.trim_start().trim_start_matches('\u{25cf}').trim();
    row.strip_suffix("running").unwrap_or(row).trim()
}

/// agy's spinner, a braille glyph before what it does (`⣷  Working...`).
fn is_spinner(line: &str) -> bool {
    let mut chars = line.trim_start().chars();
    chars
        .next()
        .is_some_and(|c| ('\u{2801}'..='\u{28ff}').contains(&c))
        && chars.next().is_some_and(char::is_whitespace)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// As agy 1.6.3 draws `/compact`.
    #[test]
    fn its_spinner_says_that_it_compacts() {
        let compacts = |above: &str| {
            let status = screen_status(&screen(above, ">", &[], "esc to cancel"));
            status.is_some_and(|status| status.compacting && !status.idle)
        };
        assert!(compacts(
            "> /compact\n\n\u{28fd} Compacting conversation\u{2026} (0s \u{b7} esc to cancel)"
        ));
        assert!(!compacts("\u{28fd} Working\u{2026}"));
        assert!(!compacts("> Compacting conversation"));
    }

    const RULE: &str = "────────────────────────────────────────";

    fn screen(above: &str, prompt: &str, tasks: &[&str], footer: &str) -> String {
        let mut screen = format!("{above}\n{RULE}\n{prompt}\n{RULE}\n");
        if !tasks.is_empty() {
            for task in tasks {
                screen.push_str(&format!("  \u{25cf} [01:38:10] {task}\n"));
            }
            screen.push_str(&format!("{RULE}\n"));
        }
        screen.push_str(footer);
        screen.push('\n');
        screen
    }

    const IDLE: &str = "? for shortcuts                         auto · Gemini 4 Hydrogen · low";
    const TASKS: &str = "? for shortcuts       auto · Gemini 4 Hydrogen · low · 1 task(s) · /tasks";
    const WORKING: &str = "esc to cancel     auto · Gemini 4 Hydrogen · low · 1 task(s) · /tasks";
    const CONFIRM: &str =
        "press ctrl+c again to exit     auto · Gemini 4 Hydrogen · low · 1 task(s) · /tasks";

    #[test]
    fn idle_only_with_no_turn_and_no_task() {
        let status = |screen: &str| screen_status(screen).map(|s| (s.idle, s.detail));
        assert_eq!(
            status(&screen("> hi\n  hi", ">", &[], IDLE)),
            Some((true, "Ready for a prompt".into()))
        );
        let interrupted = "> Write an essay\n  \u{23bf}  Interrupted \u{b7} What should Antigravity CLI do instead?";
        assert_eq!(
            status(&screen(interrupted, ">", &[], IDLE)),
            Some((true, "Interrupted".into()))
        );
        // Text typed into the prompt is the owner's: still nothing runs.
        assert!(status(&screen("> hi", "> next", &[], IDLE)).unwrap().0);
        assert_eq!(
            status(&screen("> hi", ">", &["sleep 300 running"], TASKS)),
            Some((false, "Background task: [01:38:10] sleep 300".into()))
        );
        assert_eq!(
            status(&screen(
                "> hi",
                ">",
                &["sleep 300 running", "node x.js running", "ls cancelled"],
                TASKS
            ))
            .unwrap()
            .1,
            "Background task: [01:38:10] sleep 300 (+1 more)"
        );
        // A task done is no work.
        assert!(
            status(&screen("> hi", ">", &["sleep 300 cancelled"], IDLE))
                .unwrap()
                .0
        );
        assert_eq!(
            status(&screen("> essay\n\u{28f7}  Working...", ">", &[], WORKING)),
            None
        );
        assert_eq!(
            status(&screen(
                "> essay\n\u{28bf}  Generating...\n\u{2514} Tip: Press ?\n\u{25b8} more (alt+m to send immediately)",
                ">",
                &[],
                "  Press up to edit queued messages     auto · Gemini 4 Hydrogen · low"
            )),
            None
        );
        assert_eq!(status("Signing in..."), None);
    }

    #[test]
    fn an_interrupt_escapes_a_turn_then_kills_each_task() {
        let key = |key: &str| InterruptStep::Key { key: key.into() };
        assert_eq!(
            interrupt_step(&screen(
                "> essay\n\u{28f7}  Working...",
                ">",
                &["sleep 300 running"],
                WORKING
            )),
            key("escape")
        );
        assert_eq!(
            interrupt_step(&screen("> hi", ">", &["sleep 300 running"], CONFIRM)),
            key("escape")
        );
        assert_eq!(
            interrupt_step(&screen("> hi", ">", &["sleep 300 running"], TASKS)),
            InterruptStep::Submit {
                text: "/tasks".into()
            }
        );
        assert!(matches!(
            interrupt_step(&screen("> hi", "> draft", &["sleep 300 running"], TASKS)),
            InterruptStep::Stuck { .. }
        ));
        assert_eq!(
            interrupt_step(&screen("> hi", ">", &[], IDLE)),
            InterruptStep::Done
        );
        let list = |rows: &[&str]| {
            format!(
                "> hi\n{RULE}\n>\n{RULE}\nTasks\nAgent Backgrounded\n{}\nKeyboard: ↑/↓ Navigate  ←/→ Page  enter View output  k Kill Task  x Remove Task From List\n                 auto · Gemini 4 Hydrogen · low · 1 task(s) · /tasks\n",
                rows.join("\n")
            )
        };
        assert_eq!(
            interrupt_step(&list(&[
                "> ● [01:38:10] sleep 300     running",
                "  ● [01:36:46] sleep 600     running"
            ])),
            key("k")
        );
        assert_eq!(
            interrupt_step(&list(&[
                "> ● [01:38:10] sleep 300     cancelled",
                "  ● [01:36:46] sleep 600     running"
            ])),
            key("down")
        );
        assert_eq!(
            interrupt_step(&list(&[
                "  ● [01:38:10] sleep 300     running",
                "> ● [01:36:46] sleep 600     cancelled"
            ])),
            key("up")
        );
        assert_eq!(
            interrupt_step(&list(&[
                "  ● [01:38:10] sleep 300     cancelled",
                "> ● [01:36:46] sleep 600     cancelled"
            ])),
            key("escape")
        );
        assert!(matches!(
            interrupt_step("Signing in..."),
            InterruptStep::Stuck { .. }
        ));
    }

    /// agy 1.5.30 in narrow panes, as tmux captured it (56 and 34 columns).
    #[test]
    fn a_narrow_pane_reads_the_same() {
        for screen in [
            include_str!("screens/n-tasks.txt"),
            include_str!("screens/n34-tasks.txt"),
        ] {
            let status = screen_status(screen).expect("its prompt");
            assert_eq!(
                (status.idle, status.detail.as_str()),
                (false, "Background task: [02:04:48] sleep 600")
            );
            assert_eq!(
                interrupt_step(screen),
                InterruptStep::Submit {
                    text: "/tasks".into()
                }
            );
            assert_eq!(crate::blocker::blocker(screen), None);
        }
        // The `/tasks` list, its keys line cut short.
        let list = include_str!("screens/n34-list.txt");
        assert_eq!(interrupt_step(list), InterruptStep::Key { key: "k".into() });
        assert_eq!(
            crate::blocker::blocker(list),
            Some(vendetta_harness::native::Blocker::Panel {
                name: "Tasks".into()
            })
        );
        // The `?` help drawn under the box takes keys: a panel Esc closes.
        let help = include_str!("screens/n-help.txt");
        assert!(matches!(
            crate::blocker::blocker(help),
            Some(vendetta_harness::native::Blocker::Panel { .. })
        ));
        assert_eq!(
            interrupt_step(help),
            InterruptStep::Key {
                key: "escape".into()
            }
        );
        assert_eq!(screen_status(help), None);
        // A footer wrapped onto lines of its own still reads.
        let wrapped = screen(
            "> hi",
            ">",
            &["sleep 300 running"],
            "press ctrl+c again to exit\n      auto · Gemini 4 Hydrogen\n      · low · 1 task(s) · /tasks",
        );
        assert_eq!(
            interrupt_step(&wrapped),
            InterruptStep::Key {
                key: "escape".into()
            }
        );
        // A wrapped task row.
        let row = format!(
            "> hi\n{RULE}\n>\n{RULE}\n  \u{25cf} [01:38:10] node scripts/a-very-long-name.js\n    --flag running\n{RULE}\n? for shortcuts\n"
        );
        assert_eq!(
            screen_status(&row).unwrap().detail,
            "Background task: [01:38:10] node scripts/a-very-long-name.js --flag"
        );
    }

    /// agy 1.5.30 at 33 columns, its turn running with prompts queued: its
    /// footer says so, however many queued rows and wrapped tip lines push
    /// its spinner up out of view.
    #[test]
    fn queued_prompts_read_as_working() {
        let two = include_str!("screens/n33-queued-two.txt");
        assert_eq!(screen_status(two), None);
        let three = two.replacen(
            "\u{25b8} second queued question about...",
            "\u{25b8} second queued question about...\n\u{25b8} third queued question about ...",
            1,
        );
        assert_ne!(three, two);
        assert_eq!(screen_status(&three), None);
        let tip = two.replacen(
            "\u{2514} Tip: Use /btw to ask a question",
            "\u{2514} Tip: Use /btw to ask a quick\n  side question without stopping",
            1,
        );
        assert_ne!(tip, two);
        assert_eq!(screen_status(&tip), None);
    }

    /// agy 1.5.30 at 33 columns: prompts queued mid-turn cut short with
    /// `...`, and, as the turn ends, run as one prompt joined line by line.
    #[test]
    fn a_narrow_pane_finds_queued_and_joined_prompts() {
        let one = include_str!("screens/n33-queued-one.txt");
        let two = include_str!("screens/n33-queued-two.txt");
        let first = "first queued question about the weather today";
        let second = "second queued question about voices";
        let queued = |rows| Some(Typed::Queued { rows });
        assert_eq!(typed(one, first), queued(1));
        assert_eq!(typed(one, second), Some(Typed::Absent));
        assert_eq!(typed(two, first), queued(1));
        assert_eq!(typed(two, second), queued(1));
        // A prompt the shown start does not begin is not this one.
        assert_eq!(
            typed(two, "first queued remark about the weather today"),
            Some(Typed::Absent)
        );
        let joined = include_str!("screens/n33-joined.txt");
        assert_eq!(
            typed(joined, "are u using the best voice model number 1"),
            Some(Typed::Submitted)
        );
        assert_eq!(
            typed(joined, "are u using the best voice model number 2"),
            Some(Typed::Submitted)
        );
        assert_eq!(typed(joined, "something never sent"), Some(Typed::Absent));
        // Cut too short to tell apart, at 19 columns: each row that could be
        // it counts, so one more than before the send is it.
        let short = screen(
            "> essay\n\u{28bf}  Generating...\n\u{25b8} One more from ...\n\u{25b8} Also from ...\n\u{25b8} One more ...",
            ">",
            &[],
            "  Press up to edit queued messages",
        );
        assert_eq!(typed(&short, "One more from the owner, add it"), queued(2));
        assert_eq!(typed(&short, "Also from the owner: dead space"), queued(1));
        assert_eq!(typed(&short, "Something else"), Some(Typed::Absent));
        // A long multi-line prompt, queued in a wide pane, wrapped.
        let long = "Please look at the voice model we use for the ad and compare it with the others\nsecond line";
        let wide = screen(
            "> essay\n\u{28bf}  Generating...\n\u{25b8} Please look at the voice model we use for the ad and\n  compare it with the others second line (alt+m to send immediately)",
            ">",
            &[],
            "  Press up to edit queued messages",
        );
        assert_eq!(typed(&wide, long), queued(1));
    }

    #[test]
    fn what_stands_in_its_prompt_is_told_only_where_it_is_sure() {
        let standing = |prompt: &str| standing(&screen("> one", prompt, &[], IDLE));
        assert_eq!(standing("> Say only: two").unwrap(), "Say only: two");
        assert_eq!(standing(">"), None);
        assert_eq!(standing("> Say only:\n  two"), None);
        assert_eq!(standing(&format!("> {}", "a".repeat(38))), None);
        assert_eq!(standing(&format!("> {}", "\u{4e00}".repeat(18))), None);
        assert_eq!(super::standing("Signing in..."), None);
    }

    /// agy 1.5.30's answer to `/model` naming no model: a long list.
    #[test]
    fn an_unknown_model_is_refused() {
        let screen = include_str!("screens/model-invalid.txt");
        let Some(Typed::Rejected(why)) = typed(screen, "/model no-such-model") else {
            panic!("{:?}", typed(screen, "/model no-such-model"));
        };
        assert!(why.starts_with("Invalid model \"no-such-model\""), "{why}");
    }

    #[test]
    fn a_typed_prompt_is_found_where_it_went() {
        let text = "Reply with the word BANANA";
        assert_eq!(
            typed(
                &screen("> hi", "> Reply with the word BANANA", &[], IDLE),
                text
            ),
            Some(Typed::InPrompt)
        );
        assert_eq!(
            typed(
                &screen(
                    "> hi\n> Reply with the word BANANA\n  BANANA",
                    ">",
                    &[],
                    IDLE
                ),
                text
            ),
            Some(Typed::Submitted)
        );
        // An older prompt is not this one.
        assert_eq!(
            typed(
                &screen(
                    "> Reply with the word BANANA\n  BANANA\n> other",
                    ">",
                    &[],
                    IDLE
                ),
                text
            ),
            Some(Typed::Absent)
        );
        assert_eq!(
            typed(
                &screen(
                    "> essay\n\u{28bf}  Generating...\n\u{25b8} Reply with the word BANANA (alt+m to send immediately)",
                    ">",
                    &[],
                    "  Press up to edit queued messages"
                ),
                text
            ),
            Some(Typed::Queued { rows: 1 })
        );
        assert_eq!(
            typed(&screen("> hi", ">", &["sleep 300 running"], CONFIRM), text),
            Some(Typed::Absent)
        );
        // Wrapped and multi-line prompts match by their first line's start.
        let long = "Line one of a multi line message that goes on and on\nline two";
        assert_eq!(
            typed(
                &screen(
                    "> Line one of a multi line\n  message that goes on and on\n  line two",
                    ">",
                    &[],
                    IDLE
                ),
                long
            ),
            Some(Typed::Submitted)
        );
        assert_eq!(typed("Signing in...", text), None);
        // A command shows its name alone, and agy's answer under it.
        let set = screen(
            "> hi\n> /effort\n  \u{23bf}  Effort set to medium",
            ">",
            &[],
            IDLE,
        );
        assert_eq!(typed(&set, "/effort medium"), Some(Typed::Submitted));
        let refused = screen(
            "> hi\n> /model\n  \u{23bf}  Invalid model \"x\" (available: gemini-4-neon-high,\n     gemini-4-neon-low)",
            ">",
            &[],
            IDLE,
        );
        assert_eq!(
            typed(&refused, "/model x"),
            Some(Typed::Rejected(
                "Invalid model \"x\" (available: gemini-4-neon-high, gemini-4-neon-low)".into()
            ))
        );
        assert_eq!(
            typed(
                &screen(
                    "> hi\n> /effort\n  \u{23bf}  Effort isn't adjustable for Orchestrator (Carbon).",
                    ">",
                    &[],
                    IDLE
                ),
                "/effort high"
            ),
            Some(Typed::Rejected(
                "Effort isn't adjustable for Orchestrator (Carbon).".into()
            ))
        );
        assert_eq!(
            typed(&screen("> hi\n> /effort", ">", &[], IDLE), "/effort high"),
            Some(Typed::Answering)
        );
        assert_eq!(
            typed(&screen("> hi", ">", &[], IDLE), "/effort high"),
            Some(Typed::Absent)
        );
        let backslash = r#"added a repo key in "github repo api key"\"#;
        assert_eq!(
            typed(
                &screen("", &format!("> {backslash} "), &[], IDLE),
                backslash
            ),
            Some(Typed::InPrompt)
        );
        assert_eq!(
            typed(
                &screen(&format!("> {backslash} "), ">", &[], IDLE),
                backslash
            ),
            Some(Typed::Submitted)
        );
    }
}
