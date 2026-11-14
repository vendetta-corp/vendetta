//! `[layout]`: which panels the chooser shows, where each goes, and how big.

use anyhow::{Result, bail, ensure};
use ratatui::layout::{Constraint, Direction, Layout as Split, Rect};
use serde::{Deserialize, Deserializer};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Panel {
    /// Every project's agents in one tree.
    Tree,
    /// The projects, one row each.
    Projects,
    /// The selected project's agents, as the tree shows them.
    Agents,
    History,
    Preview,
}

impl Panel {
    const ALL: [Self; 5] = [
        Self::Projects,
        Self::Agents,
        Self::Tree,
        Self::History,
        Self::Preview,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Tree => "tree",
            Self::Projects => "projects",
            Self::Agents => "agents",
            Self::History => "history",
            Self::Preview => "preview",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Arrangement {
    /// Columns left to right, each stacking its panels top to bottom.
    Columns,
    /// Rows top to bottom, each placing its panels side by side.
    Rows,
}

/// A column or row: its share of the chooser, and its panels with theirs, in percent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Group {
    pub size: Option<u16>,
    pub panels: Vec<(Panel, Option<u16>)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Layout {
    pub arrangement: Arrangement,
    pub groups: Vec<Group>,
    /// Why the configured layout was refused; the default stands in for it.
    pub error: Option<String>,
}

/// A stacked panel's least height: its frame and three rows.
const LEAST_HEIGHT: u16 = 5;
/// A panel's least width beside another.
const LEAST_WIDTH: u16 = 20;

impl Default for Layout {
    /// Projects over the selected project's agents; history over the preview.
    fn default() -> Self {
        Self {
            arrangement: Arrangement::Columns,
            groups: vec![
                Group {
                    size: Some(45),
                    panels: vec![(Panel::Projects, Some(40)), (Panel::Agents, None)],
                },
                Group {
                    size: None,
                    panels: vec![(Panel::History, Some(40)), (Panel::Preview, None)],
                },
            ],
            error: None,
        }
    }
}

impl Layout {
    /// Every project's agents in one tree over the history, the preview beside them.
    #[cfg(test)]
    pub fn tree() -> Self {
        Self {
            arrangement: Arrangement::Columns,
            groups: vec![
                Group {
                    size: None,
                    panels: vec![(Panel::Tree, None), (Panel::History, None)],
                },
                Group {
                    size: Some(40),
                    panels: vec![(Panel::Preview, None)],
                },
            ],
            error: None,
        }
    }

    pub fn has(&self, panel: Panel) -> bool {
        self.groups
            .iter()
            .any(|group| group.panels.iter().any(|(listed, _)| *listed == panel))
    }

    /// The projects view: projects, and the selected one's agents in their own list.
    pub fn projects(&self) -> bool {
        self.has(Panel::Projects)
    }

    /// Each shown panel's place in `area`. A hidden panel gives its room to
    /// the others; where they would get too small, those away from `focus`
    /// give way first, the last listed first.
    pub fn place(
        &self,
        area: Rect,
        shown: impl Fn(Panel) -> bool,
        focus: Panel,
    ) -> Vec<(Panel, Rect)> {
        let groups: Vec<(u16, Vec<(u16, Panel)>)> =
            weights(self.groups.iter().map(|group| group.size))
                .into_iter()
                .zip(&self.groups)
                .map(|(weight, group)| {
                    let panels = weights(group.panels.iter().map(|(_, size)| *size))
                        .into_iter()
                        .zip(&group.panels)
                        .filter(|(_, (panel, _))| shown(*panel))
                        .map(|(weight, (panel, _))| (weight, *panel))
                        .collect();
                    (weight, panels)
                })
                .filter(|(_, panels): &(u16, Vec<_>)| !panels.is_empty())
                .collect();
        let (outer, inner) = match self.arrangement {
            Arrangement::Columns => (Direction::Horizontal, Direction::Vertical),
            Arrangement::Rows => (Direction::Vertical, Direction::Horizontal),
        };
        let mut placed = Vec::new();
        for (rect, panels) in fit(area, outer, groups, |panels| {
            panels.iter().any(|(_, panel)| *panel == focus)
        }) {
            for (rect, panel) in fit(rect, inner, panels, |panel| *panel == focus) {
                placed.push((panel, rect));
            }
        }
        placed
    }
}

/// Each listed size as a weight; unsized ones share what is left of 100.
fn weights(sizes: impl Iterator<Item = Option<u16>> + Clone) -> Vec<u16> {
    let given: u16 = sizes.clone().flatten().sum();
    let unsized_count = sizes.clone().filter(Option::is_none).count() as u16;
    let share = 100u16
        .saturating_sub(given)
        .checked_div(unsized_count)
        .unwrap_or(0)
        .max(1);
    sizes.map(|size| size.unwrap_or(share).max(1)).collect()
}

/// `items` split along `direction` by weight, dropping those away from the
/// focus, last first, while the rest would be too small.
fn fit<T>(
    area: Rect,
    direction: Direction,
    mut items: Vec<(u16, T)>,
    focused: impl Fn(&T) -> bool,
) -> Vec<(Rect, T)> {
    let (length, least) = match direction {
        Direction::Vertical => (area.height, LEAST_HEIGHT),
        Direction::Horizontal => (area.width, LEAST_WIDTH),
    };
    while items.len() > 1 && length < least * items.len() as u16 {
        let drop = items
            .iter()
            .rposition(|(_, item)| !focused(item))
            .unwrap_or(items.len() - 1);
        items.remove(drop);
    }
    let rects = Split::default()
        .direction(direction)
        .constraints(items.iter().map(|(weight, _)| Constraint::Fill(*weight)))
        .split(area);
    rects
        .iter()
        .copied()
        .zip(items.into_iter().map(|(_, item)| item))
        .collect()
}

impl<'de> Deserialize<'de> for Layout {
    /// A layout that does not make sense never stops the chooser: the default
    /// stands in, and the chooser says why.
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = toml::Value::deserialize(deserializer)?;
        Ok(parse(&value).unwrap_or_else(|error| Self {
            error: Some(format!("{error:#}")),
            ..Self::default()
        }))
    }
}

fn parse(value: &toml::Value) -> Result<Layout> {
    let Some(table) = value.as_table() else {
        bail!("[layout] must be a table");
    };
    if let Some(key) = table
        .keys()
        .find(|key| !matches!(key.as_str(), "columns" | "rows"))
    {
        bail!("[layout] has no {key:?}; it takes columns or rows");
    }
    let (arrangement, name, size_key, other_key) = match (table.get("columns"), table.get("rows")) {
        (Some(_), Some(_)) => bail!("[layout] takes columns or rows, not both"),
        (None, None) => bail!("[layout] needs columns or rows"),
        (Some(_), None) => (Arrangement::Columns, "columns", "width", "height"),
        (None, Some(_)) => (Arrangement::Rows, "rows", "height", "width"),
    };
    let Some(listed) = table[name].as_array() else {
        bail!("layout.{name} must be a list");
    };
    ensure!(
        (1..=4).contains(&listed.len()),
        "layout.{name} lists 1 to 4 {name}"
    );
    let mut groups = Vec::new();
    for (index, group) in listed.iter().enumerate() {
        let at = format!("layout.{name}[{index}]");
        let Some(group) = group.as_table() else {
            bail!("{at} must be a table, such as {{ {size_key} = 50, panels = [\"tree\"] }}");
        };
        if group.contains_key(other_key) {
            bail!("{at}: {name} take {size_key}, not {other_key}");
        }
        if let Some(key) = group
            .keys()
            .find(|key| !matches!(key.as_str(), "panels") && *key != size_key)
        {
            bail!("{at} has no {key:?}; it takes {size_key} and panels");
        }
        let size = group
            .get(size_key)
            .map(|size| percent(size, &format!("{at}.{size_key}")))
            .transpose()?;
        let Some(panels) = group.get("panels").and_then(toml::Value::as_array) else {
            bail!("{at} needs panels, a list such as [\"history 40%\", \"preview\"]");
        };
        ensure!(!panels.is_empty(), "{at}.panels lists no panel");
        let panels = panels
            .iter()
            .enumerate()
            .map(|(position, panel)| panel_size(panel, &format!("{at}.panels[{position}]")))
            .collect::<Result<Vec<_>>>()?;
        sizes_fit(
            panels.iter().map(|(_, size)| *size),
            &format!("{at}.panels"),
        )?;
        groups.push(Group { size, panels });
    }
    sizes_fit(
        groups.iter().map(|group| group.size),
        &format!("layout.{name}"),
    )?;
    let layout = Layout {
        arrangement,
        groups,
        error: None,
    };
    for panel in Panel::ALL {
        let count = layout
            .groups
            .iter()
            .flat_map(|group| &group.panels)
            .filter(|(listed, _)| *listed == panel)
            .count();
        ensure!(count <= 1, "[layout] lists {} twice", panel.name());
    }
    match (
        layout.has(Panel::Tree),
        layout.has(Panel::Projects),
        layout.has(Panel::Agents),
    ) {
        (true, false, false) | (false, true, true) => {}
        (true, _, _) => bail!(
            "[layout] lists tree with projects or agents; the tree shows them already, so list one or the other"
        ),
        (false, false, false) => bail!("[layout] needs tree, or projects and agents"),
        (false, true, false) => bail!("[layout] lists projects without agents"),
        (false, false, true) => bail!("[layout] lists agents without projects"),
    }
    Ok(layout)
}

/// A panel and its size: `"agents"` or `"agents 60%"`.
fn panel_size(value: &toml::Value, at: &str) -> Result<(Panel, Option<u16>)> {
    let Some(text) = value.as_str() else {
        bail!("{at} must be a panel's name, such as \"agents\" or \"agents 60%\"");
    };
    let mut words = text.split_whitespace();
    let name = words.next().unwrap_or_default();
    let Some(panel) = Panel::ALL.into_iter().find(|panel| panel.name() == name) else {
        bail!(
            "{at}: no panel is called {name:?}; the panels are projects, agents, tree, history, and preview"
        );
    };
    let size = words
        .next()
        .map(|size| {
            size.strip_suffix('%')
                .unwrap_or(size)
                .parse::<i64>()
                .map_err(|_| anyhow::anyhow!("{at}: write {text:?} as \"{name} 40%\""))
                .and_then(|size| percent(&toml::Value::Integer(size), at))
        })
        .transpose()?;
    ensure!(
        words.next().is_none(),
        "{at}: write {text:?} as \"{name} 40%\""
    );
    Ok((panel, size))
}

fn percent(value: &toml::Value, at: &str) -> Result<u16> {
    match value.as_integer() {
        Some(size @ 5..=95) => Ok(size as u16),
        _ => bail!("{at} is a percent, 5 to 95"),
    }
}

/// Sizes that leave room for the unsized, and make 100 when all are given.
fn sizes_fit(sizes: impl Iterator<Item = Option<u16>> + Clone, at: &str) -> Result<()> {
    let total: u16 = sizes.clone().flatten().sum();
    let unsized_count = sizes.clone().filter(Option::is_none).count() as u16;
    if unsized_count == 0 {
        ensure!(
            total == 100,
            "{at}: sizes total {total}%; make them 100%, or leave one without a size"
        );
    } else {
        ensure!(
            total + 5 * unsized_count <= 100,
            "{at}: sizes total {total}%, leaving too little for those without one"
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layout(source: &str) -> Layout {
        #[derive(Deserialize)]
        struct Config {
            layout: Layout,
        }
        toml::from_str::<Config>(source).unwrap().layout
    }

    fn error(source: &str) -> String {
        let layout = layout(source);
        assert_eq!(layout.groups, Layout::default().groups, "{source}");
        layout.error.unwrap_or_else(|| panic!("accepted: {source}"))
    }

    #[test]
    fn columns_rows_and_sizes_read_as_written() {
        let read = layout(
            "[layout]\ncolumns = [{ width = 45, panels = ['projects 40%', 'agents'] }, { panels = ['history 40', 'preview'] }]",
        );
        assert_eq!(read, Layout::default());
        let read = layout(
            "[layout]\nrows = [{ panels = ['tree', 'history'] }, { height = 30, panels = ['preview'] }]",
        );
        assert_eq!(read.arrangement, Arrangement::Rows);
        assert_eq!(read.groups[1].size, Some(30));
        assert!(!read.projects() && read.has(Panel::Tree) && read.error.is_none());
    }

    #[test]
    fn nonsense_falls_back_to_the_default_and_says_why() {
        for (source, says) in [
            ("[layout]\ncolumns = []", "lists 1 to 4"),
            ("[layout]\ncolumns = 3", "must be a list"),
            ("[layout]\ncolumn = []", "no \"column\""),
            ("[layout]", "needs columns or rows"),
            (
                "[layout]\ncolumns = [{ panels = ['tree'] }]\nrows = [{ panels = ['tree'] }]",
                "not both",
            ),
            (
                "[layout]\ncolumns = [{ height = 50, panels = ['tree'] }]",
                "take width",
            ),
            (
                "[layout]\ncolumns = [{ wide = 50, panels = ['tree'] }]",
                "no \"wide\"",
            ),
            ("[layout]\ncolumns = [{ width = 50 }]", "needs panels"),
            ("[layout]\ncolumns = [{ panels = [] }]", "lists no panel"),
            (
                "[layout]\ncolumns = [{ panels = ['agent', 'projects'] }]",
                "no panel is called \"agent\"",
            ),
            (
                "[layout]\ncolumns = [{ panels = ['tree big'] }]",
                "\"tree 40%\"",
            ),
            (
                "[layout]\ncolumns = [{ panels = ['tree 40% now'] }]",
                "\"tree 40%\"",
            ),
            ("[layout]\ncolumns = [{ panels = ['tree 0%'] }]", "5 to 95"),
            (
                "[layout]\ncolumns = [{ width = 120, panels = ['tree'] }]",
                "5 to 95",
            ),
            (
                "[layout]\ncolumns = [{ panels = ['tree 40%', 'history 40%'] }]",
                "make them 100%",
            ),
            (
                "[layout]\ncolumns = [{ width = 70, panels = ['tree'] }, { width = 40, panels = ['history'] }]",
                "make them 100%",
            ),
            (
                "[layout]\ncolumns = [{ panels = ['tree 92%', 'history', 'preview'] }]",
                "too little",
            ),
            (
                "[layout]\ncolumns = [{ panels = ['tree', 'tree'] }]",
                "lists tree twice",
            ),
            (
                "[layout]\ncolumns = [{ panels = ['tree', 'agents', 'projects'] }]",
                "one or the other",
            ),
            (
                "[layout]\ncolumns = [{ panels = ['history'] }]",
                "needs tree",
            ),
            (
                "[layout]\ncolumns = [{ panels = ['projects'] }]",
                "without agents",
            ),
            (
                "[layout]\ncolumns = [{ panels = ['agents'] }]",
                "without projects",
            ),
            ("[layout]\ncolumns = [{ panels = [3] }]", "panel's name"),
        ] {
            let error = error(source);
            assert!(error.contains(says), "{source}: {error}");
        }
    }

    #[test]
    fn panels_take_their_share_and_hidden_ones_give_it_away() {
        let area = Rect::new(0, 0, 200, 50);
        let all = |_| true;
        let placed = Layout::default().place(area, all, Panel::Projects);
        let rect = |placed: &[(Panel, Rect)], panel| {
            placed
                .iter()
                .find(|(listed, _)| *listed == panel)
                .map(|(_, rect)| *rect)
        };
        let projects = rect(&placed, Panel::Projects).unwrap();
        let agents = rect(&placed, Panel::Agents).unwrap();
        let history = rect(&placed, Panel::History).unwrap();
        let preview = rect(&placed, Panel::Preview).unwrap();
        assert_eq!((projects.x, projects.width), (0, 90));
        assert_eq!((projects.height, agents.y, agents.height), (20, 20, 30));
        assert_eq!((history.x, history.width, history.height), (90, 110, 20));
        assert_eq!((preview.y, preview.height), (20, 30));
        // Without the preview, the history takes its column.
        let placed =
            Layout::default().place(area, |panel| panel != Panel::Preview, Panel::Projects);
        assert_eq!(rect(&placed, Panel::History).unwrap().height, 50);
        // Without both, the lists take the width.
        let placed = Layout::default().place(
            area,
            |panel| !matches!(panel, Panel::Preview | Panel::History),
            Panel::Projects,
        );
        assert_eq!(rect(&placed, Panel::Agents).unwrap().width, 200);
        // Too short to stack, the focused panel stays.
        let short = Rect::new(0, 0, 200, 8);
        let placed = Layout::tree().place(short, all, Panel::History);
        assert_eq!(rect(&placed, Panel::History).unwrap().height, 8);
        assert_eq!(rect(&placed, Panel::Tree), None);
        let placed = Layout::tree().place(short, all, Panel::Tree);
        assert_eq!(rect(&placed, Panel::Tree).unwrap().height, 8);
        assert_eq!(rect(&placed, Panel::History), None);
        // Rows run top to bottom and place their panels side by side.
        let rows = layout(
            "[layout]\nrows = [{ panels = ['tree', 'history 30%'] }, { height = 40, panels = ['preview'] }]",
        );
        let placed = rows.place(area, all, Panel::Tree);
        let tree = rect(&placed, Panel::Tree).unwrap();
        let history = rect(&placed, Panel::History).unwrap();
        let preview = rect(&placed, Panel::Preview).unwrap();
        assert_eq!(
            (tree.height, tree.width, history.x, history.width),
            (30, 140, 140, 60)
        );
        assert_eq!((preview.y, preview.width, preview.height), (30, 200, 20));
    }
}
