//! The lists' exports both apps call alike (`exports.rs`'s pattern): project
//! and manager colours, the accent taken from them, and the order states count in.
use crate::colors::{self, Rgb};
#[cfg(feature = "wasm")]
use wasm_bindgen::prelude::wasm_bindgen;

fn unpacked(rgb: u32) -> Rgb {
    Rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
}

/// A project colour in the light or dark theme, `0xrrggbb`.
#[cfg_attr(feature = "wasm", wasm_bindgen(js_name = projectColorRgb))]
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn project_color_rgb(color: u32, dark: bool) -> u32 {
    colors::project_rgb(color, dark).packed()
}

/// Board colour `index` as the app's accent in the light or dark theme, `0xrrggbb`.
#[cfg_attr(feature = "wasm", wasm_bindgen(js_name = contextAccentRgb))]
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn context_accent_rgb(index: u32, dark: bool) -> u32 {
    colors::context_accent(index, dark).packed()
}

/// White or black, whichever reads better on `rgb` (`0xrrggbb`).
#[cfg_attr(feature = "wasm", wasm_bindgen(js_name = accentForegroundRgb))]
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn accent_foreground_rgb(rgb: u32) -> u32 {
    colors::accent_foreground(unpacked(rgb)).packed()
}

/// A manager's colour index, from its chat id, apart from its project's colour.
#[cfg_attr(feature = "wasm", wasm_bindgen(js_name = managerColor))]
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn manager_color(chat: &str, project: Option<u32>) -> u32 {
    colors::manager_color(chat, project)
}

/// The order states are counted in, by wire name: what needs the owner first, exited last.
#[cfg_attr(feature = "wasm", wasm_bindgen(js_name = countedStates))]
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn counted_states() -> Vec<String> {
    crate::chat_row::COUNTED
        .iter()
        .map(|s| s.name().to_string())
        .collect()
}

/// The list in sections (`list_state`), camelCase both ways except `list`,
/// the server's chat list as it was sent (`listView`'s own input and output):
/// `{view: "state"|"project", list, chats: [{topic, state?, unread?, sinceMs?,
/// snoozedUntilMs?, settled?, group?}], nowMs}` in, `{master?, sections: [{id,
/// kind, title, folded, count, mark?, rows: [{topic, depth, band, managedBy?,
/// elsewhere?, project?, projectName?}]}]}` out; empty on input it cannot
/// read. Give it the list after `listView`.
#[cfg_attr(feature = "wasm", wasm_bindgen(js_name = listSections))]
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn list_sections(json: String) -> String {
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Input {
        view: String,
        list: vendetta_app_wire::ChatList,
        #[serde(default)]
        chats: Vec<crate::list_state::StateChat>,
        now_ms: f64,
    }
    let Ok(input) = serde_json::from_str::<Input>(&json) else {
        return String::new();
    };
    let now = input.now_ms as i64;
    let sections = match input.view.as_str() {
        "state" => crate::list_state::by_state(&input.list, &input.chats, now),
        _ => crate::list_state::by_project(&input.list, &input.chats, now),
    };
    serde_json::to_string(&sections).unwrap_or_default()
}

/// What Snooze offers (`snooze::choices`): `{nowMs, offsetMin}` in, `[{id,
/// title, untilMs?}]` out; `offsetMin` the owner's minutes east of UTC.
#[cfg_attr(feature = "wasm", wasm_bindgen(js_name = snoozeChoices))]
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn snooze_choices(json: String) -> String {
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Input {
        now_ms: f64,
        offset_min: i32,
    }
    #[derive(serde::Serialize)]
    #[serde(rename_all = "camelCase")]
    struct Choice {
        id: &'static str,
        title: String,
        until_ms: Option<i64>,
    }
    let Ok(input) = serde_json::from_str::<Input>(&json) else {
        return "[]".into();
    };
    let choices: Vec<Choice> = crate::snooze::choices(input.now_ms as i64, input.offset_min)
        .into_iter()
        .map(|c| Choice {
            id: c.id,
            title: c.title,
            until_ms: c.until_ms,
        })
        .collect();
    serde_json::to_string(&choices).unwrap_or_else(|_| "[]".into())
}

/// A row's right column (`chat_row::right`): `{sinceMs?, nowMs, git?}` in,
/// `git` the topic's wire `git`; `{waited?, git?, pull?}` out.
#[cfg_attr(feature = "wasm", wasm_bindgen(js_name = rowRight))]
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn row_right(json: String) -> String {
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Input {
        since_ms: Option<f64>,
        now_ms: f64,
        git: Option<vendetta_app_wire::TopicGit>,
    }
    let Ok(input) = serde_json::from_str::<Input>(&json) else {
        return String::new();
    };
    let right = crate::chat_row::right(
        input.since_ms.map(|ms| ms as i64),
        input.now_ms as i64,
        input.git.as_ref(),
    );
    serde_json::to_string(&right).unwrap_or_default()
}

/// What a chat's row says in words beneath its title (`chat_row::words`):
/// `chat_row::WordFacts` in, `{ask?, team?: {text, tone}, subagents?, last?, rests?}` out.
#[cfg_attr(feature = "wasm", wasm_bindgen(js_name = rowWords))]
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn row_words(json: String) -> String {
    let facts: crate::chat_row::WordFacts = serde_json::from_str(&json).unwrap_or_default();
    serde_json::to_string(&crate::chat_row::words(&facts)).unwrap_or_default()
}

/// Where an agent runs and on what, for a row, a chat's title or a card, from
/// `place::Facts` as JSON: `place::Part`s as JSON.
#[cfg_attr(feature = "wasm", wasm_bindgen(js_name = placeLine))]
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn place_line(json: String) -> String {
    let facts: crate::place::Facts = serde_json::from_str(&json).unwrap_or_default();
    serde_json::to_string(&crate::place::line(&facts)).unwrap_or_default()
}

/// That line cut to the room it has, from `place_fit::Fit` as JSON:
/// `place::Part`s as JSON.
#[cfg_attr(feature = "wasm", wasm_bindgen(js_name = placeFit))]
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn place_fit(json: String) -> String {
    let ask: crate::place_fit::Fit = serde_json::from_str(&json).unwrap_or_default();
    serde_json::to_string(&crate::place_fit::fit(&ask)).unwrap_or_default()
}

/// The word for a sandbox in `state` that does not run (`place::sandbox_word`).
#[cfg_attr(feature = "wasm", wasm_bindgen(js_name = sandboxWord))]
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn sandbox_word(state: String) -> Option<String> {
    crate::place::sandbox_word(crate::place::sandbox_state(&state)).map(str::to_owned)
}

/// Whether that is on its way without anyone's help (`place::on_its_way`).
#[cfg_attr(feature = "wasm", wasm_bindgen(js_name = sandboxOnItsWay))]
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn sandbox_on_its_way(state: String) -> bool {
    crate::place::on_its_way(crate::place::sandbox_state(&state))
}

/// Whether it keeps a chat read-only (`place::holds`).
#[cfg_attr(feature = "wasm", wasm_bindgen(js_name = sandboxHolds))]
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn sandbox_holds(state: String, exited: bool, fresh: bool) -> bool {
    crate::place::holds(crate::place::sandbox_state(&state), exited, fresh)
}

/// The line on a message box's top edge, from `chat_row::StripFacts` as JSON:
/// a `chat_row::Strip` as JSON; none for an agent that is simply ready.
#[cfg_attr(feature = "wasm", wasm_bindgen(js_name = stripLine))]
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn strip_line(json: String) -> Option<String> {
    let facts: crate::chat_row::StripFacts = serde_json::from_str(&json).unwrap_or_default();
    serde_json::to_string(&crate::chat_row::strip(&facts)?).ok()
}

/// Percent used from which a limit or a context window is drawn amber, then red.
#[cfg_attr(feature = "wasm", wasm_bindgen(js_name = usageBands))]
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn usage_bands() -> Vec<u32> {
    crate::live::USAGE_BANDS.to_vec()
}

/// How full an agent's context window is, in words (`live::context_words`).
#[cfg(feature = "ffi")]
#[uniffi::export]
pub fn context_words(percent: u32) -> Option<String> {
    crate::live::context_words(percent)
}

/// What waits to be sent, in words (`queued::summary`): `items` in the queue, `dropped` that a
/// restart lost.
#[cfg_attr(feature = "wasm", wasm_bindgen(js_name = queueSummary))]
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn queue_summary(items: u32, paused: bool, dropped: u32) -> String {
    crate::queued::summary(items, paused, dropped)
}

/// A team as its manager's window lists it (`team::order`): the places of its members, given
/// their states and names.
#[cfg_attr(feature = "wasm", wasm_bindgen(js_name = teamOrder))]
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn team_order(states: Vec<String>, names: Vec<String>) -> Vec<u32> {
    let members: Vec<_> = states
        .iter()
        .map(|state| crate::models::AgentState::parse(state))
        .zip(names)
        .collect();
    crate::team::order(&members)
}
