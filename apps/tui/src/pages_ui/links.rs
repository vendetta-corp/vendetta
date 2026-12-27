//! What a terminal cannot draw: a pages-folder page a `page_view` names opens in
//! the browser by its web link (what `vendetta page link` gives), and the chat a
//! node names by its `chat_key` opens as its agent's pane.
use super::{Entry, Worker, agent_pid, list};
use serde_json::{Value, json};
use std::process::{Command, Stdio};

/// A page's link: its web link when the app endpoint's address is known, else
/// its file's own, which opens on this host only. The bool says it is the web's.
pub(super) fn page_link(worker: &Worker, page: &str) -> Result<(String, bool), String> {
    let address = worker.call("app_address", json!({})).ok();
    let web = address.as_ref().and_then(|address| {
        vendetta_protocol::WebClient::new(address["url"].as_str()?, address["web_address"].as_str())
    });
    if let Some(web) = web {
        return Ok((web.page(page), true));
    }
    let file = vendetta_protocol_rt::state_directory()
        .join("pages")
        .join(format!("{page}.html"));
    if !file.is_file() {
        return Err(format!(
            "No app endpoint address is known, and {page} is not in this host's pages folder."
        ));
    }
    Ok((
        format!("file://{}", file.display()).replace(' ', "%20"),
        false,
    ))
}

/// Opens a link with the system's opener, when the chooser runs on a desktop
/// that has one; false when it does not (no display), so the link is shown instead.
pub(super) fn open_link(link: &str) -> bool {
    let env = |name: &str| std::env::var_os(name).is_some_and(|value| !value.is_empty());
    let opener = if cfg!(target_os = "macos") {
        "open"
    } else if env("WAYLAND_DISPLAY") || env("DISPLAY") {
        "xdg-open"
    } else {
        return false;
    };
    // Its own session, its output nowhere, so it never draws over the chooser;
    // reaped in the background.
    let spawned = Command::new(opener)
        .arg(link)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    match spawned {
        Ok(mut child) => {
            std::thread::spawn(move || {
                let _ = child.wait();
            });
            true
        }
        Err(_) => false,
    }
}

/// What the chooser says once a page's link is had: opened, or where to open it.
pub(super) fn said(title: &str, link: &str, web: bool, opened: bool, chat: Option<&str>) -> String {
    let then = chat.map_or(String::new(), |key| format!("; {key} opens its chat"));
    match (opened, web) {
        (true, true) => format!("Opened {title} in the browser{then}"),
        (true, false) => format!("Opened {title}'s file in the browser{then}"),
        (false, _) => format!("Open {title} in a browser: {link}{then}"),
    }
}

/// The live agent of a conversation, by its key.
pub(super) fn conversation_agent(worker: &Worker, key: &str) -> Result<Entry, String> {
    let agents = worker.call("list_agents", json!({}))?;
    list(&agents["agents"])
        .iter()
        .find(|agent| agent["conversation_key"] == key)
        .map(|agent: &Value| Entry::Agent {
            pid: agent_pid(agent),
            provider: agent["provider"].as_str().unwrap_or_default().to_owned(),
            pane: agent["pane"].as_str().unwrap_or_default().to_owned(),
            exited: false,
        })
        .ok_or_else(|| "That chat's agent isn't running here.".into())
}
