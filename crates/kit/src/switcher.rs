//! The jump dialog's list as both apps rank it: agents and projects by name,
//! fuzzily, or with nothing typed the ones last visited on this device first,
//! as Alt+Tab orders windows (owner, 2026-11-23). Every search, and History,
//! puts muted agents after the rest (owner, 2026-12-08).

/// One entry: an agent, or a project, which ranks by its newest agent.
#[derive(Clone, Copy, Debug, Default)]
pub struct Choice<'a> {
    pub title: &'a str,
    /// An agent's project; none for a project, or an agent in none.
    pub project: Option<&'a str>,
    /// Where an agent runs (`place::full`); none when unnamed.
    pub place: Option<&'a str>,
    /// When it was last active, in milliseconds; a project's newest agent's.
    pub activity: i64,
    pub exited: bool,
    /// Muted, by the owner or its manager: it ranks after the unmuted.
    pub muted: bool,
    pub is_project: bool,
    /// When this device last showed it, in milliseconds; none if never.
    pub visited: Option<i64>,
    /// It is the one shown now.
    pub current: bool,
}

/// How well `query` matches `name`, higher better; `None` when it does not.
/// Text holding the query ranks first, earlier and at a word start better;
/// otherwise its letters in order, runs and word starts scoring more. Shorter
/// names win ties.
pub fn fuzzy(query: &str, name: &str) -> Option<f64> {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return Some(0.0);
    }
    let name: Vec<char> = name.to_lowercase().chars().collect();
    let length = name.len() as f64 / 100.0;
    let boundary =
        |at: usize| at == 0 || matches!(name[at - 1], ' ' | '\t' | '-' | '_' | '/' | '.');
    let needle: Vec<char> = query.chars().collect();
    if let Some(at) = (0..=name.len().saturating_sub(needle.len()))
        .find(|&at| name.len() >= needle.len() && name[at..at + needle.len()] == needle[..])
    {
        let start = if boundary(at) { 500.0 } else { 0.0 };
        return Some(1000.0 - at as f64 + start - length);
    }
    let (mut score, mut from, mut last) = (0.0, 0, None::<usize>);
    for c in needle.into_iter().filter(|c| *c != ' ') {
        let at = from + name[from..].iter().position(|n| *n == c)?;
        score += if last.is_some_and(|last| at == last + 1) {
            10.0
        } else if boundary(at) {
            8.0
        } else {
            1.0
        };
        last = Some(at);
        from = at + 1;
    }
    Some(score - length)
}

/// The entries shown for `query`, best first, at most `limit`. With nothing
/// typed: those visited on this device, last visited first, but the one shown
/// now second, so the first is the one before it; then the rest, unmuted
/// first, most recently active first, an agent before its project when they
/// tie. With a query, the unmuted before the muted, and within each, by
/// name and when used (owner, 2026-11-25): live before exited; then names
/// holding the query at a word start, holding it elsewhere, projects holding
/// it, and letters in order; within each, the last used first, by this
/// device's visit or the newest activity, whichever is later.
pub fn rank(choices: &[Choice], query: &str, limit: usize) -> Vec<usize> {
    let query = query.trim();
    let mut order: Vec<usize> = if query.is_empty() {
        let mut order: Vec<usize> = (0..choices.len()).collect();
        order.sort_by(|i, j| {
            choices[*j]
                .visited
                .cmp(&choices[*i].visited)
                .then_with(|| {
                    // Visited ones keep their order: the owner opened them here.
                    let unvisited = choices[*i].visited.is_none();
                    (unvisited && choices[*i].muted).cmp(&(unvisited && choices[*j].muted))
                })
                .then(choices[*j].activity.cmp(&choices[*i].activity))
                .then(choices[*i].is_project.cmp(&choices[*j].is_project))
                .then(i.cmp(j))
        });
        if order.len() > 1 && choices[order[0]].current {
            order.swap(0, 1);
        }
        order
    } else {
        let mut scored: Vec<(u8, f64, usize)> = choices
            .iter()
            .enumerate()
            .filter_map(|(index, choice)| {
                let project = choice.project.filter(|project| !project.is_empty());
                let place = choice.place.filter(|place| !place.is_empty());
                let tier = match held(query, choice.title) {
                    Some(true) => 3,
                    Some(false) => 2,
                    None if project
                        .into_iter()
                        .chain(place)
                        .any(|name| held(query, name).is_some()) =>
                    {
                        1
                    }
                    None => 0,
                };
                let by_project = project
                    .and_then(|project| fuzzy(query, &format!("{project} {}", choice.title)));
                let by_place =
                    place.and_then(|place| fuzzy(query, &format!("{place} {}", choice.title)));
                let score = fuzzy(query, choice.title)
                    .into_iter()
                    .chain(by_project)
                    .chain(by_place)
                    .reduce(f64::max)?;
                Some((tier, score, index))
            })
            .collect();
        let used = |choice: &Choice| choice.visited.unwrap_or(i64::MIN).max(choice.activity);
        scored.sort_by(|(tier_a, score_a, i), (tier_b, score_b, j)| {
            let (a, b) = (&choices[*i], &choices[*j]);
            a.muted
                .cmp(&b.muted)
                .then(a.exited.cmp(&b.exited))
                .then(tier_b.cmp(tier_a))
                .then(used(b).cmp(&used(a)))
                .then(score_b.total_cmp(score_a))
                .then(a.is_project.cmp(&b.is_project))
                .then(i.cmp(j))
        });
        scored.into_iter().map(|(_, _, index)| index).collect()
    };
    order.truncate(limit);
    order
}

/// The order of a list with its muted entries after the rest, each keeping
/// its order: History's two sections, and the conversations a search finds.
pub fn unmuted_first(muted: &[bool]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..muted.len()).collect();
    order.sort_by_key(|i| muted[*i]);
    order
}

/// Messages a search found, best first, at most `limit`: those in unmuted
/// chats, then the muted ones', each newest first. `times[i]` is when hit i
/// was sent, `muted[i]` whether its chat is muted.
pub fn rank_hits(times: &[i64], muted: &[bool], limit: usize) -> Vec<usize> {
    let mut order: Vec<usize> = (0..times.len()).collect();
    let muted = |i: usize| muted.get(i).copied().unwrap_or(false);
    order.sort_by(|i, j| {
        muted(*i)
            .cmp(&muted(*j))
            .then(times[*j].cmp(&times[*i]))
            .then(i.cmp(j))
    });
    order.truncate(limit);
    order
}

/// Whether `name` holds `query`, ignoring case: `Some(true)` at a word start.
fn held(query: &str, name: &str) -> Option<bool> {
    let name: Vec<char> = name.to_lowercase().chars().collect();
    let needle: Vec<char> = query.trim().to_lowercase().chars().collect();
    if needle.is_empty() || name.len() < needle.len() {
        return None;
    }
    let boundary =
        |at: usize| at == 0 || matches!(name[at - 1], ' ' | '\t' | '-' | '_' | '/' | '.');
    let starts: Vec<usize> = (0..=name.len() - needle.len())
        .filter(|&at| name[at..at + needle.len()] == needle[..])
        .collect();
    (!starts.is_empty()).then(|| starts.into_iter().any(boundary))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn agent<'a>(title: &'a str, project: &'a str, activity: i64) -> Choice<'a> {
        Choice {
            title,
            project: Some(project),
            activity,
            ..Choice::default()
        }
    }

    #[test]
    fn a_search_finds_agents_by_where_they_run() {
        let on = |title, place| Choice {
            title,
            place: Some(place),
            ..Choice::default()
        };
        let choices = [
            on("fix", "arch"),
            on("docs", "mac"),
            on("api", "arch · sandbox home"),
            on("mac-port", "arch"),
        ];
        // A name holding it ranks before a place holding it.
        assert_eq!(rank(&choices, "mac", 10), [3, 1]);
        assert_eq!(rank(&choices, "sandbox home", 10), [2]);
        assert_eq!(rank(&choices, "arch", 10).len(), 3);
    }

    #[test]
    fn fuzzy_matches_as_the_web_did() {
        assert_eq!(fuzzy("", "anything"), Some(0.0));
        assert!(fuzzy("xyz", "web-shortcuts").is_none());
        assert!(fuzzy("wbsc", "web-shortcuts").unwrap() > 0.0);
        // Held text beats scattered letters; a word start beats the middle.
        assert!(fuzzy("web", "the web app").unwrap() > fuzzy("web", "cobweb").unwrap());
        assert!(fuzzy("web", "cobweb").unwrap() > fuzzy("wbe", "web-b-e").unwrap());
        assert!(fuzzy("Web", "web").unwrap() > fuzzy("web", "webs").unwrap());
    }

    #[test]
    fn nothing_typed_lists_the_newest_first_agents_before_their_projects() {
        let choices = [
            agent("Old", "alpha", 1),
            agent("New", "beta", 9),
            Choice {
                title: "beta",
                activity: 9,
                is_project: true,
                ..Choice::default()
            },
            Choice {
                title: "alpha",
                activity: 1,
                is_project: true,
                ..Choice::default()
            },
        ];
        assert_eq!(rank(&choices, "", 60), [1, 2, 0, 3]);
        assert_eq!(rank(&choices, "  ", 2), [1, 2]);
    }

    #[test]
    fn nothing_typed_lists_the_last_visited_first_the_current_one_second() {
        let visited = |title, activity, at, current| Choice {
            title,
            project: Some("p"),
            activity,
            visited: at,
            current,
            ..Choice::default()
        };
        let choices = [
            visited("Busy, never opened here", 100, None, false),
            visited("Opened before", 1, Some(10), false),
            visited("Open now", 2, Some(20), true),
            visited("Opened long ago", 3, Some(5), false),
            Choice {
                title: "p",
                activity: 100,
                is_project: true,
                visited: Some(15),
                ..Choice::default()
            },
        ];
        // Ctrl+K Enter goes back to the one before; the never opened follow.
        assert_eq!(rank(&choices, "", 60), [4, 2, 1, 3, 0]);
        let mut only = choices;
        only[4].visited = None;
        assert_eq!(rank(&only, "", 60), [1, 2, 3, 0, 4]);
        // Typed, names holding it go by when last used: activity or a visit.
        assert_eq!(rank(&choices, "opened", 60), [0, 1, 3]);
    }

    #[test]
    fn a_query_ranks_names_then_projects_and_exited_below_live() {
        let mut exited = agent("Deploy web", "infra", 9);
        exited.exited = true;
        let choices = [
            agent("Fix login", "web", 5),
            exited,
            agent("Deploy web", "infra", 1),
            Choice {
                title: "web",
                activity: 5,
                is_project: true,
                ..Choice::default()
            },
            agent("Unrelated", "other", 10),
        ];
        // The project named web first, then the live Deploy web, the agent
        // only its project names, and the exited Deploy web last.
        assert_eq!(rank(&choices, "web", 60), [3, 2, 0, 1]);
    }

    #[test]
    fn a_query_puts_the_last_used_first_among_names_holding_it() {
        // The jump dialog of 2026-11-25: "xprint" listed a lead untouched for
        // days above the one used yesterday, and a project above both.
        let lead = |project, activity, visited| Choice {
            visited,
            ..agent("XPrint lead", project, activity)
        };
        let choices = [
            lead("Acme-web Company", 22, Some(23)),
            lead("acme-web-company", 24, None),
            Choice {
                title: "xprintbg.com",
                activity: 20,
                is_project: true,
                ..Choice::default()
            },
            agent(
                "Daily marketing report: XDealer and XPrint",
                "acme-web-company",
                21,
            ),
            agent("Unrelated", "xprint-tools", 30),
            agent("expires print", "other", 40),
        ];
        // Names at a word start by when used; the one holding it only in its
        // project after; letters in order last.
        assert_eq!(rank(&choices, "xprint", 60), [1, 0, 3, 2, 4, 5]);
        assert_eq!(held("print", "expires print"), Some(true));
        assert_eq!(held("pri", "sprint"), Some(false));
        assert_eq!(held("xyz", "sprint"), None);
    }

    #[test]
    fn muted_rank_after_the_unmuted_in_every_search() {
        let mut muted = agent("Deploy web", "infra", 50);
        muted.muted = true;
        let mut exited = agent("Web notes", "docs", 1);
        exited.exited = true;
        let choices = [
            muted,
            agent("Old web", "app", 2),
            exited,
            agent("Other", "x", 40),
        ];
        // Typed: the unmuted, live before exited, then the muted.
        assert_eq!(rank(&choices, "web", 60), [1, 2, 0]);
        // Nothing typed: never visited, the unmuted by activity, then the muted.
        assert_eq!(rank(&choices, "", 60), [3, 1, 2, 0]);
        // A muted one visited here keeps its place among the visited.
        let mut visited = choices;
        visited[0].visited = Some(5);
        assert_eq!(rank(&visited, "", 60), [0, 3, 1, 2]);
    }

    #[test]
    fn muted_go_last_each_keeping_its_order() {
        assert_eq!(unmuted_first(&[true, false, true, false]), [1, 3, 0, 2]);
        assert!(unmuted_first(&[]).is_empty());
        // Hits: unmuted newest first, then muted newest first, cut at the limit.
        assert_eq!(
            rank_hits(&[5, 9, 7, 1], &[false, true, false, false], 10),
            [2, 0, 3, 1]
        );
        assert_eq!(
            rank_hits(&[5, 9, 7, 1], &[false, true, false, false], 2),
            [2, 0]
        );
    }
}
