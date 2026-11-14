//! Live Activities on paired iPhones, pushed through APNs: the status
//! activity (`app::live`) while any agent works or needs the owner, and each
//! agent's or plugin's own. One thread, ticking each second, compares what
//! should show with what each device shows and sends what differs: a
//! push-to-start for a new one, coalesced updates (priority 5 unless
//! something newly needs the owner), and an end. Tokens live on the device
//! record; what was last sent stays in memory, so a restart sends each once
//! more.

use crate::app_devices::{LiveInstance, LiveTokens};
use anyhow::{Result, ensure};
use muxscope_kit::live::{self as kit, Content};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};

/// The status activity's id among the worker's.
pub(crate) const STATUS: &str = "status";
/// How long all must stay quiet before the status activity ends.
const QUIET_MS: i64 = 2 * 60 * 1000;
/// How long the ended status activity stays on the lock screen.
const STATUS_DISMISS_MS: i64 = 15 * 60 * 1000;
/// The status activity's updates, at most one per this.
const STATUS_GAP_MS: i64 = 20 * 1000;
/// An agent's updates, at most one per this.
const AGENT_GAP_MS: i64 = 5 * 1000;
/// A status update this long unsent marks the activity stale on the phone.
const STALE_MS: i64 = 30 * 60 * 1000;
/// Apple ends an activity after 8 hours; this one restarts first.
const ROTATE_MS: i64 = 7 * 60 * 60 * 1000 + 45 * 60 * 1000;
/// A start the phone has not reported yet is kept this long.
const UNREPORTED_MS: i64 = 2 * 60 * 1000;
/// How long a wanted activity waits for its token before it starts again.
const TOKEN_WAIT_MS: i64 = 10 * 60 * 1000;
/// The soonest one activity id starts again on a device.
const RESTART_MS: i64 = 60 * 1000;
const MAX_REPORTED: usize = 16;

/// One activity that should show, or just ended.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Wanted {
    pub id: String,
    pub content: Content,
    pub active: bool,
    /// An ended one leaves the lock screen then; absent: at once.
    pub dismiss_ms: Option<i64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Event {
    Start,
    Update,
    End,
}

/// A push to send to one device.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Push {
    pub event: Event,
    /// The activity's key; for a start, the new one.
    pub key: String,
    /// The push-to-start token for a start, else the activity's.
    pub token: String,
    pub priority: u8,
    pub content: Content,
    pub dismiss_ms: Option<i64>,
}

/// What a device was last sent for one activity key.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Sent {
    pub content: Content,
    pub at_ms: i64,
}

/// The pushes one device needs now, and its tokens after them: new starts
/// recorded, ended activities removed.
pub(crate) fn plan(
    now_ms: i64,
    wanted: &[Wanted],
    tokens: &LiveTokens,
    sent: &HashMap<String, Sent>,
) -> (Vec<Push>, LiveTokens) {
    let mut pushes = Vec::new();
    let mut next = tokens.clone();
    let mut kept = Vec::new();
    for instance in &tokens.activities {
        let want = wanted.iter().find(|want| want.id == instance.id());
        let Some(token) = instance.token.clone() else {
            // Without its token nothing reaches it yet: a start the phone has
            // yet to report is kept a while, longer while still wanted, then
            // started again.
            let wait = if want.is_some_and(|want| want.active) {
                TOKEN_WAIT_MS
            } else {
                UNREPORTED_MS
            };
            if now_ms - instance.started_ms < wait {
                kept.push(instance.clone());
            }
            continue;
        };
        let last = sent.get(&instance.key);
        match want {
            Some(want) if want.active && now_ms - instance.started_ms < ROTATE_MS => {
                kept.push(instance.clone());
                if last.is_some_and(|last| last.content == want.content) {
                    continue;
                }
                let gap = if want.id == STATUS {
                    STATUS_GAP_MS
                } else {
                    AGENT_GAP_MS
                };
                let urgent =
                    want.id == STATUS && newly_asks(last.map(|l| &l.content), &want.content);
                if !urgent && last.is_some_and(|last| now_ms - last.at_ms < gap) {
                    continue;
                }
                pushes.push(Push {
                    event: Event::Update,
                    key: instance.key.clone(),
                    token,
                    priority: if urgent || want.id != STATUS { 10 } else { 5 },
                    content: want.content.clone(),
                    dismiss_ms: None,
                });
            }
            // Past its age it ends now and starts again below.
            Some(want) if want.active => pushes.push(Push {
                event: Event::End,
                key: instance.key.clone(),
                token,
                priority: 10,
                content: want.content.clone(),
                dismiss_ms: Some(now_ms),
            }),
            Some(want) => pushes.push(Push {
                event: Event::End,
                key: instance.key.clone(),
                token,
                priority: 10,
                content: want.content.clone(),
                dismiss_ms: Some(want.dismiss_ms.unwrap_or(now_ms)),
            }),
            None => pushes.push(Push {
                event: Event::End,
                key: instance.key.clone(),
                token,
                priority: 5,
                content: last.map_or_else(Content::default, |last| last.content.clone()),
                dismiss_ms: Some(now_ms),
            }),
        }
    }
    if let Some(start) = &tokens.start {
        for want in wanted.iter().filter(|want| want.active) {
            let showing = kept.iter().any(|instance| instance.id() == want.id);
            let recent = tokens.activities.iter().any(|instance| {
                instance.id() == want.id && now_ms - instance.started_ms < RESTART_MS
            });
            if showing || recent {
                continue;
            }
            let key = format!("{}@{now_ms}", want.id);
            pushes.push(Push {
                event: Event::Start,
                key: key.clone(),
                token: start.clone(),
                priority: 10,
                content: want.content.clone(),
                dismiss_ms: None,
            });
            kept.push(LiveInstance {
                key,
                started_ms: now_ms,
                token: None,
            });
        }
    }
    next.activities = kept;
    (pushes, next)
}

/// The status activity newly needs the owner: more chats ask, or another
/// chat asks first.
fn newly_asks(last: Option<&Content>, now: &Content) -> bool {
    let needs = |content: &Content| content.summary.map_or(0, |summary| summary.needs);
    needs(now) > 0 && last.is_none_or(|last| needs(now) > needs(last) || now.topic != last.topic)
}

/// The status activity: while anything works or needs the owner, and for
/// [`QUIET_MS`] after, then ended for [`STATUS_DISMISS_MS`]. `quiet_since`
/// is when all went quiet, `None` while something works.
pub(crate) fn status_wanted(
    status: crate::app::live::StatusLive,
    quiet_since: &mut Option<i64>,
    now_ms: i64,
) -> Wanted {
    if status.active {
        *quiet_since = None;
    } else if quiet_since.is_none() {
        *quiet_since = Some(now_ms);
    }
    let active = quiet_since.is_none_or(|since| now_ms - since < QUIET_MS);
    Wanted {
        id: STATUS.into(),
        content: status.content,
        active,
        dismiss_ms: Some(now_ms + STATUS_DISMISS_MS),
    }
}

/// The APNs payload for a push.
pub(crate) fn payload(push: &Push, now_ms: i64) -> String {
    let status = push.key.starts_with("status@");
    let mut aps = json!({
        "timestamp": now_ms / 1000,
        "event": match push.event {
            Event::Start => "start",
            Event::Update => "update",
            Event::End => "end",
        },
        "content-state": push.content,
        "relevance-score": if status { 50 } else { 100 },
    });
    if status && push.event != Event::End {
        aps["stale-date"] = json!((now_ms + STALE_MS) / 1000);
    }
    if let Some(dismiss) = push.dismiss_ms {
        aps["dismissal-date"] = json!(dismiss / 1000);
    }
    if push.event == Event::Start {
        aps["attributes-type"] = json!(kit::ATTRIBUTES_TYPE);
        aps["attributes"] = json!(kit::Attributes {
            kind: if status {
                kit::Kind::Status
            } else {
                kit::Kind::Agent
            },
            key: push.key.clone(),
        });
        aps["input-push-token"] = json!(1);
        // Required to start; it carries no sound, as the question's own
        // notice sounds.
        aps["alert"] = json!({
            "title": push.content.title,
            "body": push.content.subtitle.clone().unwrap_or_default(),
        });
    }
    json!({"aps": aps}).to_string()
}

/// What the app's `live` frame reports.
pub(crate) struct Report {
    start: Option<String>,
    activities: Vec<(String, Option<String>)>,
}

fn hex_token(value: &Value) -> Result<Option<String>> {
    match value.as_str() {
        None => Ok(None),
        Some(token) => {
            let token = token.to_ascii_lowercase();
            ensure!(
                crate::app_devices::valid_push_token(&token),
                "Invalid Live Activity token"
            );
            Ok(Some(token))
        }
    }
}

impl Report {
    pub(crate) fn read(value: &Value) -> Result<Self> {
        let start = hex_token(&value["start"])?;
        let listed = value["activities"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        ensure!(listed.len() <= MAX_REPORTED, "Too many Live Activities");
        let activities = listed
            .iter()
            .map(|activity| {
                let key = activity["key"].as_str().unwrap_or_default();
                ensure!(
                    !key.is_empty()
                        && key.len() <= 256
                        && key.contains('@')
                        && !key.contains(char::is_control),
                    "Invalid Live Activity key"
                );
                Ok((key.to_owned(), hex_token(&activity["token"])?))
            })
            .collect::<Result<_>>()?;
        Ok(Self { start, activities })
    }

    /// The device's tokens after this report: what the phone lists, with
    /// its tokens, and the server's fresh starts it has yet to list.
    pub(crate) fn merge(self, held: LiveTokens, now_ms: i64) -> LiveTokens {
        let mut activities: Vec<LiveInstance> = self
            .activities
            .into_iter()
            .map(|(key, token)| {
                let started_ms = held
                    .activities
                    .iter()
                    .find(|instance| instance.key == key)
                    .map(|instance| instance.started_ms)
                    .or_else(|| key.rsplit_once('@').and_then(|(_, ms)| ms.parse().ok()))
                    .unwrap_or(now_ms);
                LiveInstance {
                    key,
                    started_ms,
                    token,
                }
            })
            .collect();
        for instance in held.activities {
            if instance.token.is_none()
                && now_ms - instance.started_ms < UNREPORTED_MS
                && !activities.iter().any(|listed| listed.key == instance.key)
            {
                activities.push(instance);
            }
        }
        LiveTokens {
            start: self.start,
            activities,
        }
    }
}

pub(crate) fn start(
    settings: crate::apns::ApnsSettings,
    store: crate::app_devices::Store,
    signer: crate::apns::SharedSigner,
    hub: Arc<crate::app::Hub>,
    stop: Arc<AtomicBool>,
) -> Result<()> {
    thread::Builder::new()
        .name("app-live".into())
        .spawn(move || run(settings, store, signer, hub, stop))?;
    Ok(())
}

fn run(
    settings: crate::apns::ApnsSettings,
    store: crate::app_devices::Store,
    signer: crate::apns::SharedSigner,
    hub: Arc<crate::app::Hub>,
    stop: Arc<AtomicBool>,
) {
    let mut sent: HashMap<String, HashMap<String, Sent>> = HashMap::new();
    // Quiet since long ago: nothing shows until something works.
    let mut quiet_since = Some(0);
    while !stop.load(Ordering::Acquire) {
        thread::sleep(Duration::from_secs(1));
        let now = crate::app_devices::now_ms();
        let wanted = {
            let state = hub.lock();
            let mut wanted = vec![status_wanted(
                state.live_status(settings.preview),
                &mut quiet_since,
                now,
            )];
            wanted.extend(state.live.iter().map(|agent| Wanted {
                id: agent.id.clone(),
                content: agent.content.clone(),
                active: agent.active,
                dismiss_ms: agent.dismiss_ms,
            }));
            wanted
        };
        let Ok(devices) = store.read() else {
            continue;
        };
        for device in devices.devices {
            let (Some(push), Some(tokens)) = (device.push.clone(), device.live.clone()) else {
                continue;
            };
            let Some(topic) = crate::apns::topic_for(&settings, &push) else {
                continue;
            };
            let device_sent = sent.entry(device.id.clone()).or_default();
            let (pushes, next) = plan(now, &wanted, &tokens, device_sent);
            if pushes.is_empty() && next == tokens {
                continue;
            }
            let Ok(jwt) = signer.lock().unwrap().token(&settings, &stop) else {
                eprintln!(
                    "Live Activity push unavailable: the APNs provider key could not be loaded"
                );
                break;
            };
            let topic = format!("{topic}.push-type.liveactivity");
            let mut next = next;
            for push in &pushes {
                let delivered = crate::apns::deliver(&crate::apns::Request {
                    topic: &topic,
                    jwt: &jwt,
                    token: &push.token,
                    sandbox: device.push.as_ref().is_some_and(|p| p.sandbox),
                    push_type: "liveactivity",
                    priority: push.priority,
                    payload: &payload(push, now),
                });
                match delivered {
                    Ok(crate::apns::Delivery::Sent) => {
                        if push.event == Event::End {
                            device_sent.remove(&push.key);
                        } else {
                            device_sent.insert(
                                push.key.clone(),
                                Sent {
                                    content: push.content.clone(),
                                    at_ms: now,
                                },
                            );
                        }
                    }
                    Ok(crate::apns::Delivery::Unregistered) => {
                        // A gone start token, or an activity that ended.
                        if push.event == Event::Start {
                            next.start = None;
                        }
                        next.activities.retain(|instance| instance.key != push.key);
                    }
                    Ok(crate::apns::Delivery::Rejected(status)) => {
                        if status == 403 {
                            signer.lock().unwrap().forget();
                        }
                        eprintln!("Live Activity push rejected by APNs (HTTP {status})");
                        if push.event == Event::Start {
                            next.activities.retain(|instance| instance.key != push.key);
                        }
                    }
                    Err(_) => eprintln!("Live Activity push failed; it is sent again when due"),
                }
            }
            let _ = store.update(|devices| {
                if let Some(record) = devices.devices.iter_mut().find(|d| d.id == device.id)
                    && record.live.as_ref() == Some(&tokens)
                {
                    record.live = Some(next.clone());
                }
                Ok(())
            });
        }
    }
}

#[cfg(test)]
mod tests;
