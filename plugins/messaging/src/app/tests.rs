use super::*;
use std::os::unix::fs::PermissionsExt;

fn hub() -> (tempfile::TempDir, Arc<Hub>, App) {
    let directory = tempfile::tempdir().unwrap();
    fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let hub = Arc::new(Hub::open(directory.path().to_path_buf()).unwrap());
    let app = App::with_hub(hub.clone(), Arc::new(AtomicBool::new(false)));
    (directory, hub, app)
}

fn topic(app: &mut App) -> Destination {
    let group = app.create_group("vendetta").unwrap();
    app.create("▶ vendetta / tests", Some(&group)).unwrap()
}

fn rendered(payload: Value) -> Rendered {
    Rendered { payload }
}

/// A real one-pixel PNG; other dimensions are probe fixtures, never decoded.
fn png(width: u32, height: u32) -> Vec<u8> {
    use base64::Engine as _;
    let mut bytes = base64::engine::general_purpose::STANDARD
        .decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+jRZkAAAAASUVORK5CYII=")
        .unwrap();
    bytes[16..20].copy_from_slice(&width.to_be_bytes());
    bytes[20..24].copy_from_slice(&height.to_be_bytes());
    bytes
}

fn picture(width: u32, height: u32) -> Picture {
    Picture::Image(avatar_image("image/png", png(width, height)).unwrap())
}

/// A page in `pages` and its current blob ID.
fn write_page(pages: &Path, name: &str, html: &str) -> String {
    fs::create_dir_all(pages).unwrap();
    let path = pages.join(format!("{name}.html"));
    fs::write(&path, html).unwrap();
    page_blob_id(&read_page(&path, pages).unwrap())
}

fn last_topic(hub: &Hub) -> Value {
    let state = hub.lock();
    let (_, event) = state.recorded().pop().unwrap();
    let event: Value = serde_json::from_str(&event).unwrap();
    assert_eq!(event["type"], "topic", "{event}");
    event["topic"].clone()
}

/// Applies an event to a client's copy of one message, as the kits do.
fn applied(copy: &mut Value, event: &Value) -> bool {
    match event["type"].as_str() {
        Some("message" | "edit") => *copy = event["message"].clone(),
        Some("progress") => {
            if copy["rev"].as_u64().unwrap_or(0) != event["base"].as_u64().unwrap() {
                return false;
            }
            let from = event["from"].as_u64().unwrap() as usize;
            for key in ["responses", "same"] {
                let mut list = copy[key].as_array().cloned().unwrap_or_default();
                list.truncate(from);
                list.extend(event[key].as_array().unwrap().iter().cloned());
                copy[key] = json!(list);
            }
            for key in ["thinking", "links", "refs"] {
                copy[key] = event.get(key).cloned().unwrap_or(json!([]));
            }
            if event["plan_unchanged"] != true {
                for key in ["plan", "footer"] {
                    copy[key] = event.get(key).cloned().unwrap_or(Value::Null);
                }
            }
            copy["rev"] = event["rev"].clone();
            copy["edited"] = event["edited"].clone();
        }
        _ => {}
    }
    true
}

/// A message as compared: absent lists are empty, absent options null.
fn normalized(message: &Value) -> Value {
    let mut message = message.clone();
    for key in ["responses", "same", "thinking", "links", "refs"] {
        if message.get(key).is_none_or(Value::is_null) {
            message[key] = json!([]);
        }
    }
    for key in ["plan", "footer", "rev"] {
        if message.get(key).is_none() {
            message[key] = Value::Null;
        }
    }
    message
}

mod avatars;
mod media;
mod pins_pages;
mod queue;
mod reads;
mod state;
mod submit;
mod topics;
mod transport;
