//! The pages (docs/dev/plans/marketplace.md, "Pages it publishes"): Apps,
//! with what is in use, the marketplace, and the sources; and an app's own
//! page, built on request.

use crate::instances::Instance;
use crate::manifest::App;
use crate::previews::Previews;
use crate::store::{Catalog, Store, Trust, digest};
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;

/// The Apps page, and the nav contribution's id.
pub const APPS: &str = "apps";
/// An app's page: `app-SOURCE_ID` (page ids are lowercase words).
pub const APP_PREFIX: &str = "app-";

pub fn app_page(full: &str) -> String {
    format!("{APP_PREFIX}{}", full.replacen('/', "_", 1))
}

/// The app an app page names.
pub fn app_of(page: &str) -> Option<String> {
    let rest = page.strip_prefix(APP_PREFIX)?;
    let (source, id) = rest.split_once('_')?;
    Some(format!("{source}/{id}"))
}

/// A chat as the pages name it.
#[derive(Clone, Debug, Default)]
pub struct Who {
    pub title: String,
    pub project: String,
}

pub fn draft(full: &str, name: &str) -> String {
    format!(
        "Use the Vendetta app {full} (\"{name}\") for this: run \"vendetta apps use {full}\" and follow its notes."
    )
}

fn icon(app: Option<&App>) -> Value {
    json!({"symbol": app.and_then(|a| a.icon.clone()).unwrap_or_else(|| "grid".into())})
}

fn source_title(catalog: &Catalog) -> String {
    match catalog.trust {
        Trust::Official => "Vendetta".into(),
        Trust::Local => "Yours".into(),
        Trust::Added => catalog.name.clone(),
    }
}

/// The nav entry.
pub fn contributions(in_use: usize) -> Value {
    json!([{"id": APPS, "slot": "nav", "label": "Apps", "icon": {"symbol": "box"},
        "order": 5, "badge": in_use, "on": {"page": APPS}}])
}

/// The Apps page.
/// A tile's preview: the app's page, the top of it in a box wider than tall.
pub const TILE_ASPECT: f64 = 4.0 / 3.0;

pub fn apps(
    store: &Store,
    active: &[(Instance, i64)],
    who: &BTreeMap<String, Who>,
    previews: &Previews,
) -> Value {
    let mut nodes = Map::new();
    let listed: usize = store
        .sources()
        .iter()
        .filter_map(|c| c.index.as_ref())
        .map(|i| i.apps.len())
        .sum();
    nodes.insert(
        "head".into(),
        json!({"kind": "header", "title": "Apps",
            "subtitle": format!("{} in use · {listed} in the marketplace", active.len()),
            "search": true, "search_label": "Search apps"}),
    );
    nodes.insert(
        "filters".into(),
        json!({"kind": "filter_bar", "facets": [{"id": "source", "label": "Source", "style": "chips",
            "options": store.sources().iter().filter(|c| c.index.as_ref().is_some_and(|i| !i.apps.is_empty()))
                .map(|c| json!({"value": c.name, "label": source_title(c)})).collect::<Vec<_>>()}]}),
    );

    // In use.
    let mut used = Vec::new();
    for (instance, last) in active {
        let key = format!("u:{}", instance.page);
        let listed = store.listed(&instance.app).ok().map(|(_, app)| app);
        let chat = who.get(&instance.chat).cloned().unwrap_or_default();
        // The app's name, and under it the page's title (when it says more), the agent,
        // and its project; the age alone at the end of the line.
        let name = listed.map_or(instance.app.as_str(), |a| a.name.as_str());
        let mut under = Vec::new();
        if instance.title != name {
            under.push(instance.title.as_str());
        }
        for part in [chat.title.as_str(), chat.project.as_str()] {
            if !part.is_empty() {
                under.push(part);
            }
        }
        let spans = vec![json!({"time": last, "style": "age"})];
        let mut actions = vec![json!({"label": "Open chat",
            "on": {"navigate": {"chat": {}}}, "aria": format!("Open {}'s chat", instance.title)})];
        let newer = store
            .runnable(&instance.app)
            .is_ok_and(|app| digest(&app) != instance.digest)
            || store.update_waits(&instance.app);
        if newer {
            actions.push(json!({"label": "Update",
                "on": {"action": "update", "args": {"page": instance.page}},
                "aria": format!("Update {}", instance.title)}));
        }
        actions.push(json!({"label": "Close",
            "on": {"action": "close", "args": {"page": instance.page}},
            "aria": format!("Close {}", instance.title)}));
        let mut row = json!({"kind": "row", "title": name, "icon": icon(listed),
            "spans": spans, "chat_key": instance.chat,
            "on": {"navigate": {"page_view": {"page": instance.page}}},
            "actions": actions,
            "search": [instance.title, instance.app, chat.title, listed.map_or("", |a| a.name.as_str())]});
        if !under.is_empty() {
            row["text"] = json!(under.join(" · "));
        }
        if newer {
            row["kicker"] = json!("Update available");
            row["tone"] = json!("accent");
        }
        nodes.insert(key.clone(), row);
        used.push(key);
    }
    nodes.insert(
        "used".into(),
        json!({"kind": "list", "children": used, "empty": "No app in use yet: send one to an agent"}),
    );
    nodes.insert(
        "in-use".into(),
        json!({"kind": "section", "title": "In use", "children": ["used"]}),
    );

    // The marketplace by source: Yours, then Vendetta, then each added source by name,
    // each heading going with its grid when the source filter leaves it nothing.
    let mut catalogs = store.sources().to_vec();
    catalogs.sort_by_key(|c| {
        let rank = match c.trust {
            Trust::Local => 0,
            Trust::Official => 1,
            Trust::Added => 2,
        };
        (rank, c.name.clone())
    });
    let mut market = Vec::new();
    for catalog in catalogs {
        let Some(index) = catalog.index.as_ref().filter(|i| !i.apps.is_empty()) else {
            continue;
        };
        let mut cells = Vec::new();
        for app in &index.apps {
            let full = format!("{}/{}", catalog.name, app.id);
            let key = format!("a:{full}");
            // The version on the name's line; the summary under it (`text`).
            let mut spans = vec![json!({"text": app.version, "faint": true})];
            if store.waits(&full) {
                spans.push(json!({"text": "Waiting for you", "tone": "muted"}));
            }
            let mut search = vec![app.name.clone(), app.summary.clone(), full.clone()];
            search.extend(app.tags.iter().cloned());
            let mut tile = json!({"kind": "row", "title": app.name, "icon": icon(Some(app)), "spans": spans,
                    "text": app.summary, "on": {"page": app_page(&full)}, "facets": {"source": [catalog.name]}, "search": search});
            // An app that may run shows itself above its name; a reviewed source's app
            // waiting for the owner keeps its icon alone.
            if store.runnable(&full).is_ok()
                && let Some(page) = previews.current(store, &full)
            {
                let media = format!("p:{full}");
                nodes.insert(
                    media.clone(),
                    json!({"kind": "page_preview", "page": page, "aspect": TILE_ASPECT,
                        "label": format!("{} preview", app.name)}),
                );
                tile["media"] = json!(media);
            }
            nodes.insert(key.clone(), tile);
            cells.push(key);
        }
        let (title, grid) = (
            format!("title:{}", catalog.name),
            format!("grid:{}", catalog.name),
        );
        nodes.insert(
            title.clone(),
            json!({"kind": "text", "text": source_title(catalog), "style": "kicker", "facets": {"source": [catalog.name]}}),
        );
        nodes.insert(
            grid.clone(),
            json!({"kind": "grid", "min_width": 36, "children": cells}),
        );
        market.extend([title, grid]);
    }
    if listed == 0 {
        nodes.insert(
            "market-empty".into(),
            json!({"kind": "empty", "title": "No apps listed", "text": "Your sources list no apps yet."}),
        );
        market = vec!["market-empty".into()];
    }
    nodes.insert(
        "marketplace".into(),
        json!({"kind": "section", "title": "Marketplace", "children": market}),
    );

    // Sources.
    let mut rows = Vec::new();
    for catalog in store.sources() {
        let key = format!("s:{}", catalog.name);
        let count = catalog.index.as_ref().map_or(0, |i| i.apps.len());
        let mut spans =
            vec![json!({"text": format!("{count} {}", if count == 1 { "app" } else { "apps" })})];
        if let Some(url) = &catalog.url {
            spans.push(json!({"text": url, "faint": true}));
        }
        if catalog.review {
            spans.push(json!({"text": "Reviews each app", "tone": "accent"}));
        }
        match (&catalog.error, catalog.fetched_ms) {
            (Some(error), _) => spans.push(json!({"text": error, "tone": "alarm"})),
            (None, Some(at)) => spans.push(json!({"time": at, "style": "age"})),
            _ => {}
        }
        let mut row = json!({"kind": "row", "title": source_title(catalog), "spans": spans,
            "on": {"filter": {"source": [catalog.name]}}});
        if catalog.trust == Trust::Added {
            let mut actions = vec![json!({"label": "Refresh",
                "on": {"action": "source_refresh", "args": {"name": catalog.name}},
                "aria": format!("Refresh {}", catalog.name)})];
            if !catalog.configured {
                let review = if catalog.review {
                    json!({"label": "Stop reviewing",
                        "on": {"action": "source_review", "args": {"name": catalog.name, "review": false}},
                        "aria": format!("Stop reviewing {}'s apps", catalog.name),
                        "ask": {"title": format!("Stop reviewing {}?", catalog.name),
                            "text": "Agents can use every app of this source at its current version, and its updates at once.",
                            "choices": [{"label": "Stop reviewing", "style": "primary",
                                "on": {"action": "source_review", "args": {"name": catalog.name, "review": false}}}]}})
                } else {
                    json!({"label": "Review each app",
                        "on": {"action": "source_review", "args": {"name": catalog.name, "review": true}},
                        "aria": format!("Review each of {}'s apps", catalog.name),
                        "ask": {"title": format!("Review {}'s apps?", catalog.name),
                            "text": "Each app waits for your Allow before agents use it, and so does each update. Apps in use stay allowed at their current version.",
                            "choices": [{"label": "Review each app", "style": "primary",
                                "on": {"action": "source_review", "args": {"name": catalog.name, "review": true}}}]}})
                };
                actions.push(review);
                actions.push(json!({"label": "Remove",
                    "on": {"action": "source_remove", "args": {"name": catalog.name}},
                    "aria": format!("Remove {}", catalog.name),
                    "ask": {"title": format!("Remove {}?", catalog.name),
                        "text": "Its apps leave the marketplace and stop running for agents. Pages in use keep their files.",
                        "choices": [{"label": "Remove", "style": "destructive",
                            "on": {"action": "source_remove", "args": {"name": catalog.name}}}]}}));
            }
            row["actions"] = json!(actions);
        }
        nodes.insert(key.clone(), row);
        rows.push(key);
    }
    nodes.insert(
        "source-list".into(),
        json!({"kind": "list", "children": rows}),
    );
    nodes.insert(
        "add-source".into(),
        json!({"kind": "button", "label": "Add source", "icon": {"symbol": "plus"}, "style": "secondary",
            "on": {"action": "source_add"},
            "ask": {"title": "Add a source",
                "text": "Agents will follow the notes of this source's apps.",
                "fields": [{"id": "name", "label": "Name", "placeholder": "ana"},
                    {"id": "url", "label": "Index URL", "placeholder": "https://example.com/apps/index.json"},
                    {"id": "review", "label": "Review each app before agents use it", "kind": "toggle"}],
                "choices": [{"label": "Add", "style": "primary", "on": {"action": "source_add"}}]}}),
    );
    nodes.insert(
        "sources".into(),
        json!({"kind": "section", "title": "Sources", "children": ["source-list", "add-source"]}),
    );
    nodes.insert(
        "body".into(),
        json!({"kind": "sections", "children": ["in-use", "marketplace", "sources"]}),
    );
    nodes.insert(
        "top".into(),
        json!({"kind": "stack", "axis": "column", "children": ["head", "filters", "body"]}),
    );
    json!({"page": APPS, "title": "Apps", "root": "top", "nodes": nodes})
}

/// The agent notes as plain text nodes `n:I`, one a paragraph or list item: a heading
/// as a kicker, a code block's lines mono; at most 80, the rest left out.
fn note_lines(notes: &str, nodes: &mut Map<String, Value>) -> Vec<String> {
    let mut parts: Vec<(&str, String)> = Vec::new();
    let mut fenced = false;
    let mut open = false;
    for line in notes.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("```") {
            fenced = !fenced;
            open = false;
            continue;
        }
        if fenced {
            parts.push(("mono", line.to_owned()));
            continue;
        }
        if trimmed.is_empty() {
            open = false;
        } else if let Some(heading) = trimmed.strip_prefix('#') {
            parts.push(("kicker", heading.trim_start_matches('#').trim().to_owned()));
            open = false;
        } else if open && !trimmed.starts_with("- ") {
            if let Some((_, text)) = parts.last_mut() {
                text.push(' ');
                text.push_str(trimmed);
            }
        } else {
            parts.push(("body", trimmed.to_owned()));
            open = true;
        }
    }
    parts
        .into_iter()
        .take(80)
        .enumerate()
        .map(|(i, (style, text))| {
            let key = format!("n:{i}");
            nodes.insert(
                key.clone(),
                json!({"kind": "text", "style": style, "text": text}),
            );
            key
        })
        .collect()
}

/// An app's page.
pub fn app(
    store: &Store,
    full: &str,
    notes: Option<&str>,
    who: &BTreeMap<String, Who>,
    preview: Option<&str>,
) -> Option<Value> {
    let (catalog, app) = store.listed(full).ok()?;
    let page = app_page(full);
    let mut nodes = Map::new();
    nodes.insert("head".into(), json!({"kind": "header", "title": app.name}));
    let mut facts = vec![
        json!({"text": format!("Version {}", app.version)}),
        json!({"text": source_title(catalog), "faint": true}),
    ];
    for tag in &app.tags {
        facts.push(json!({"text": tag, "tone": "muted"}));
    }
    nodes.insert(
        "facts".into(),
        json!({"kind": "row", "title": full, "icon": icon(Some(app)), "spans": facts}),
    );
    let mut top = vec!["head".to_owned(), "facts".to_owned()];

    let runs = store.runnable(full).is_ok();
    let allowed = store.allowed.get(full);
    if catalog.review {
        let (kicker, text, tone) = match allowed {
            None => (
                "Waiting for you",
                format!(
                    "From {}, a source whose apps you review. Agents can use it once you allow it.",
                    catalog.name
                ),
                "ask",
            ),
            Some(_) if store.update_waits(full) => (
                "Update to review",
                format!(
                    "{} lists a version other than the one you allowed; agents keep using yours until you review it.",
                    catalog.name
                ),
                "accent",
            ),
            Some(allowed) => (
                "Allowed",
                format!("Version {} from {}.", allowed.app.version, catalog.name),
                "ok",
            ),
        };
        nodes.insert(
            "trust".into(),
            json!({"kind": "notice", "kicker": kicker, "text": text, "tone": tone}),
        );
        top.push("trust".into());
    }

    if catalog.trust == Trust::Local
        && let Some(local) = store.locals.get(&app.id)
    {
        let chat = match &local.by {
            crate::store::Adder::Chat(key) => Some(key.as_str()),
            crate::store::Adder::Owner => None,
        };
        let title = match chat {
            Some(key) => who
                .get(key)
                .map(|w| w.title.clone())
                .filter(|t| !t.is_empty())
                .unwrap_or_else(|| "An agent whose chat ended".into()),
            None => "You".into(),
        };
        let mut row = json!({"kind": "row", "kicker": "Added by", "title": title,
            "spans": [{"time": local.added_ms, "style": "age"}]});
        if let Some(key) = chat {
            // Messaging gives it the chat's topic while that chat exists.
            row["chat_key"] = json!(key);
            row["on"] = json!({"navigate": {"chat": {}}});
        }
        nodes.insert("added".into(), row);
        top.push("added".into());
    }

    let mut buttons = Vec::new();
    let text = draft(full, &app.name);
    nodes.insert(
        "send".into(),
        json!({"kind": "button", "label": "Send to an agent", "style": "primary",
            "on": {"navigate": {"forward": {"draft": text}}}}),
    );
    nodes.insert(
        "new".into(),
        json!({"kind": "button", "label": "New agent with it", "icon": {"symbol": "plus"}, "style": "secondary",
            "on": {"navigate": {"new_agent": {"draft": text}}}}),
    );
    if runs {
        buttons.extend(["send".to_owned(), "new".to_owned()]);
    }
    if catalog.review && (allowed.is_none() || store.update_waits(full)) {
        let hashes: Vec<String> = app
            .files
            .iter()
            .map(|f| format!("{} {}", f.path, &f.sha256[..12]))
            .collect();
        let label = if allowed.is_none() {
            "Allow"
        } else {
            "Review update"
        };
        nodes.insert(
            "allow".into(),
            json!({"kind": "button", "label": label,
                "style": if runs { "secondary" } else { "primary" },
                "on": {"action": "allow", "args": {"app": full, "digest": digest(app)}},
                "confirm": format!("Let agents use {} {} from {} ({}) and follow its notes? Its files: {}.",
                    app.name, app.version, catalog.name, catalog.url.as_deref().unwrap_or_default(), hashes.join(", "))}),
        );
        buttons.push("allow".into());
    }
    if runs || preview.is_some() {
        nodes.insert(
            "preview".into(),
            json!({"kind": "button", "label": "Preview", "style": "ghost",
                "on": {"action": "preview", "args": {"app": full}}}),
        );
        buttons.push("preview".into());
    }
    if catalog.trust == Trust::Local {
        nodes.insert(
            "remove".into(),
            json!({"kind": "button", "label": "Remove", "style": "ghost",
                "on": {"action": "local_remove", "args": {"id": app.id}},
                "confirm": format!("Remove {} from your apps? Pages in use keep working; agents can no longer start it.", app.name)}),
        );
        buttons.push("remove".into());
    }
    nodes.insert(
        "buttons".into(),
        json!({"kind": "stack", "axis": "row", "children": buttons}),
    );
    top.push("buttons".into());

    // The owner reads the summary; the notes speak to the agent, so they wait, closed.
    nodes.insert(
        "about-text".into(),
        json!({"kind": "text", "text": app.summary, "style": "body"}),
    );
    nodes.insert(
        "about".into(),
        json!({"kind": "section", "title": "What it does", "children": ["about-text"]}),
    );
    // The app itself, phone-shaped: beside the summary on wide, above it on a phone.
    match preview {
        Some(page) => {
            nodes.insert(
                "shot".into(),
                json!({"kind": "page_preview", "page": page, "label": format!("{} preview", app.name)}),
            );
            nodes.insert(
                "overview".into(),
                json!({"kind": "stack", "axis": "row", "style": "media", "children": ["shot", "about"]}),
            );
            top.push("overview".into());
        }
        None => top.push("about".into()),
    }
    let lines = notes.map(|n| note_lines(n, &mut nodes)).unwrap_or_default();
    if !lines.is_empty() {
        nodes.insert(
            "notes".into(),
            json!({"kind": "section", "title": "Notes for the agent", "collapsed": true, "children": lines}),
        );
        top.push("notes".into());
    }
    let mut files = Vec::new();
    for (i, file) in app.files.iter().enumerate() {
        let key = format!("f:{i}");
        nodes.insert(
            key.clone(),
            json!({"kind": "row", "title": file.path, "spans": [
                {"text": size(file.size), "faint": true},
                {"text": &file.sha256[..12], "mono": true, "faint": true}]}),
        );
        files.push(key);
    }
    nodes.insert(
        "file-list".into(),
        json!({"kind": "list", "children": files}),
    );
    nodes.insert(
        "files".into(),
        json!({"kind": "section", "title": "Files", "collapsed": true, "children": ["file-list"]}),
    );
    top.push("files".into());
    nodes.insert(
        "top".into(),
        json!({"kind": "stack", "axis": "column", "children": top}),
    );
    Some(json!({"page": page, "title": app.name, "root": "top", "nodes": nodes}))
}

fn size(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else {
        format!("{:.1} KiB", bytes as f64 / 1024.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::instances::Instances;
    use crate::store::tests::{Fake, sources};

    #[test]
    fn page_ids_read_back() {
        assert_eq!(app_page("vendetta/gym-log"), "app-vendetta_gym-log");
        assert_eq!(
            app_of("app-vendetta_gym-log").as_deref(),
            Some("vendetta/gym-log")
        );
        assert_eq!(app_of("apps"), None);
    }

    #[test]
    fn the_apps_page_lists_what_is_in_use_the_marketplace_and_sources() {
        let root = tempfile::tempdir().unwrap();
        let fake = Fake::default();
        let mut store = sources(root.path(), &fake);
        store
            .add_source("ana", "https://ana.example/apps/index.json", true)
            .unwrap();
        store
            .add_source("bo", "https://ana.example/apps/index.json", false)
            .unwrap();
        let mut instances = Instances::default();
        let used = instances
            .start(&store, "vendetta/gym", None, "chat-a")
            .unwrap();
        let who = BTreeMap::from([(
            "chat-a".to_owned(),
            Who {
                title: "Coach".into(),
                project: "gym".into(),
            },
        )]);
        let mut previews = Previews::load(&store).unwrap();
        previews.sync(&store).unwrap();
        let page = apps(
            &store,
            &instances.active(&store.paths.pages),
            &who,
            &previews,
        );
        let nodes = &page["nodes"];
        let row = &nodes[format!("u:{}", used.instance.page)];
        assert_eq!(
            row["on"],
            json!({"navigate": {"page_view": {"page": used.instance.page}}})
        );
        assert_eq!(row["chat_key"], "chat-a");
        assert_eq!(row["text"], "Fixture · Coach · gym");
        assert_eq!(row["spans"].as_array().unwrap().len(), 1);
        let labels: Vec<&str> = row["actions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|a| a["label"].as_str().unwrap())
            .collect();
        assert_eq!(labels, ["Open chat", "Close"]);
        assert_eq!(
            nodes["a:vendetta/gym"]["on"],
            json!({"page": "app-vendetta_gym"})
        );
        // An app that runs shows itself on its tile, an unreviewed source's too; a
        // reviewed source's app waiting keeps its icon, and no preview is ever in use.
        assert_eq!(nodes["a:vendetta/gym"]["media"], "p:vendetta/gym");
        assert_eq!(
            nodes["p:vendetta/gym"],
            json!({"kind": "page_preview", "page": "preview-vendetta-gym", "aspect": TILE_ASPECT,
                "label": "Fixture gym preview"})
        );
        assert!(nodes["a:ana/timer"].get("media").is_none());
        assert_eq!(nodes["a:bo/timer"]["media"], "p:bo/timer");
        assert!(!nodes["a:bo/timer"].to_string().contains("Waiting for you"));
        assert_eq!(
            nodes["used"]["children"],
            json!([format!("u:{}", used.instance.page)])
        );
        assert_eq!(nodes["a:ana/timer"]["facets"]["source"], json!(["ana"]));
        assert!(nodes["a:ana/timer"].to_string().contains("Waiting for you"));
        assert_eq!(
            nodes["source-list"]["children"],
            json!(["s:local", "s:vendetta", "s:ana", "s:bo"])
        );
        let labels = |key: &str| -> Vec<String> {
            nodes[key]["actions"]
                .as_array()
                .unwrap()
                .iter()
                .map(|a| a["label"].as_str().unwrap().to_owned())
                .collect()
        };
        assert_eq!(labels("s:ana"), ["Refresh", "Stop reviewing", "Remove"]);
        assert_eq!(labels("s:bo"), ["Refresh", "Review each app", "Remove"]);
        assert!(
            nodes["s:ana"]["spans"]
                .to_string()
                .contains("Reviews each app")
        );
        let ask = &nodes["add-source"]["ask"];
        assert_eq!(
            ask["text"],
            "Agents will follow the notes of this source's apps."
        );
        assert_eq!(
            ask["fields"][2],
            json!({"id": "review",
            "label": "Review each app before agents use it", "kind": "toggle"})
        );
    }

    #[test]
    fn an_app_of_the_owner_s_own_says_who_added_it_and_can_be_removed() {
        let root = tempfile::tempdir().unwrap();
        let mut store = sources(root.path(), &Fake::default());
        let made = root.path().join("made");
        crate::store::tests::with_assets(&made, "mine");
        let folder = crate::manifest::Folder::read(&made.join("mine")).unwrap();
        store
            .add_local(&folder, crate::store::Adder::Chat("chat-a".into()))
            .unwrap();
        let who = BTreeMap::from([(
            "chat-a".to_owned(),
            Who {
                title: "Coach".into(),
                project: String::new(),
            },
        )]);
        let page = app(&store, "local/mine", None, &who, None).unwrap();
        let added = &page["nodes"]["added"];
        assert_eq!(
            (added["title"].as_str(), added["chat_key"].as_str()),
            (Some("Coach"), Some("chat-a"))
        );
        assert_eq!(added["on"], json!({"navigate": {"chat": {}}}));
        assert_eq!(page["nodes"]["remove"]["on"]["action"], "local_remove");
        let listing = apps(&store, &[], &who, &Previews::load(&store).unwrap());
        assert_eq!(
            listing["nodes"]["grid:local"]["children"],
            json!(["a:local/mine"])
        );
        // Yours, then Vendetta.
        assert_eq!(
            listing["nodes"]["marketplace"]["children"],
            json!([
                "title:local",
                "grid:local",
                "title:vendetta",
                "grid:vendetta"
            ])
        );
        assert_eq!(listing["nodes"]["title:vendetta"]["text"], "Vendetta");
    }

    #[test]
    fn an_app_page_offers_what_its_trust_allows() {
        let root = tempfile::tempdir().unwrap();
        let fake = Fake::default();
        let mut store = sources(root.path(), &fake);
        store
            .add_source("ana", "https://ana.example/apps/index.json", true)
            .unwrap();
        store
            .add_source("bo", "https://ana.example/apps/index.json", false)
            .unwrap();
        let official = app(
            &store,
            "vendetta/gym",
            Some("# Gym\n\nLogs a session."),
            &BTreeMap::new(),
            Some("preview-vendetta-gym"),
        )
        .unwrap();
        assert_eq!(official["page"], "app-vendetta_gym");
        let nodes = &official["nodes"];
        assert_eq!(
            nodes["buttons"]["children"],
            json!(["send", "new", "preview"])
        );
        assert_eq!(
            nodes["send"]["on"]["navigate"]["forward"]["draft"],
            "Use the Vendetta app vendetta/gym (\"Fixture gym\") for this: run \"vendetta apps use vendetta/gym\" and follow its notes."
        );
        // The owner reads the summary; the agent's notes wait, closed, as do the files.
        assert_eq!(nodes["about-text"]["text"], "A fixture app.");
        // The app itself, phone-shaped, beside the summary.
        assert_eq!(nodes["shot"]["page"], "preview-vendetta-gym");
        assert_eq!(nodes["overview"]["children"], json!(["shot", "about"]));
        assert!(
            nodes["top"]["children"]
                .as_array()
                .unwrap()
                .contains(&json!("overview"))
        );
        assert_eq!(nodes["notes"]["collapsed"], true);
        assert_eq!(
            nodes["n:0"],
            json!({"kind": "text", "style": "kicker", "text": "Gym"})
        );
        assert_eq!(nodes["n:1"]["text"], "Logs a session.");
        assert_eq!(nodes["files"]["collapsed"], true);

        let added = app(&store, "ana/timer", None, &BTreeMap::new(), None).unwrap();
        let nodes = &added["nodes"];
        assert_eq!(nodes["buttons"]["children"], json!(["allow"]));
        assert_eq!(nodes["allow"]["label"], "Allow");
        assert_eq!(nodes["trust"]["kicker"], "Waiting for you");
        assert!(
            nodes.get("shot").is_none(),
            "no preview until it was fetched"
        );
        let shown = app(
            &store,
            "ana/timer",
            None,
            &BTreeMap::new(),
            Some("preview-ana-timer"),
        )
        .unwrap();
        assert_eq!(
            shown["nodes"]["buttons"]["children"],
            json!(["allow", "preview"])
        );
        assert!(
            nodes["allow"]["confirm"]
                .as_str()
                .unwrap()
                .contains("from ana (https://ana.example/apps/index.json)")
        );
        let seen = nodes["allow"]["on"]["args"]["digest"]
            .as_str()
            .unwrap()
            .to_owned();
        store.allow("ana/timer", &seen).unwrap();
        let allowed = app(&store, "ana/timer", None, &BTreeMap::new(), None).unwrap();
        assert_eq!(
            allowed["nodes"]["buttons"]["children"],
            json!(["send", "new", "preview"])
        );
        assert_eq!(allowed["nodes"]["trust"]["kicker"], "Allowed");
        // An unreviewed source's app runs as listed: no notice, no Allow.
        let open = app(
            &store,
            "bo/timer",
            None,
            &BTreeMap::new(),
            Some("preview-bo-timer"),
        )
        .unwrap();
        assert_eq!(
            open["nodes"]["buttons"]["children"],
            json!(["send", "new", "preview"])
        );
        assert!(open["nodes"].get("trust").is_none());
        assert!(app(&store, "ana/none", None, &BTreeMap::new(), None).is_none());
    }
}
