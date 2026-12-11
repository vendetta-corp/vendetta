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
use vendetta_kit::live::{self as kit, Content};

/// The status activity's id among the worker's.
pub(crate) const STATUS: &str = "status";
/// The status activity's updates, at most one per this.
/// How often the activities are planned and pushed.
#[cfg(not(test))]
const TICK: Duration = Duration::from_secs(1);
#[cfg(test)]
const TICK: Duration = Duration::from_millis(50);
const STATUS_GAP_MS: i64 = 20 * 1000;
/// An agent's updates, at most one per this.
const AGENT_GAP_MS: i64 = 5 * 1000;
/// After a notice, status changes go without their gap this long, so the
/// activity agrees with the notice as it lands (the overview is reread within 2 s).
const PROMPT_MS: i64 = 10 * 1000;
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
/// The `info` keys the app's `live` frame may carry, logged as given.
const INFO_KEYS: &[&str] = &[
    "os",
    "enabled",
    "frequent",
    "push_to_start",
    "start_token",
    "start_token_seen",
    "request",
];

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
#[cfg(test)]
pub(crate) fn plan(
    now_ms: i64,
    wanted: &[Wanted],
    tokens: &LiveTokens,
    sent: &HashMap<String, Sent>,
) -> (Vec<Push>, LiveTokens) {
    plan_prompt(now_ms, wanted, tokens, sent, false)
}

/// [`plan`], and with `prompt` a status change goes without waiting out its
/// gap: a notice just went out, and the activity should agree with it as it lands.
pub(crate) fn plan_prompt(
    now_ms: i64,
    wanted: &[Wanted],
    tokens: &LiveTokens,
    sent: &HashMap<String, Sent>,
    prompt: bool,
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
                if last.is_some_and(|last| {
                    last.content == want.content
                        || want.id == STATUS && only_usage_moved(&last.content, &want.content)
                }) {
                    continue;
                }
                let gap = if want.id == STATUS {
                    STATUS_GAP_MS
                } else {
                    AGENT_GAP_MS
                };
                let urgent =
                    want.id == STATUS && newly_asks(last.map(|l| &l.content), &want.content);
                let prompt = prompt && want.id == STATUS;
                if !urgent && !prompt && last.is_some_and(|last| now_ms - last.at_ms < gap) {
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

/// Only usage changed, and no window crossed the low or critical mark:
/// usage alone never pushes, so the phone keeps the last figures until
/// something else changes.
fn only_usage_moved(last: &Content, now: &Content) -> bool {
    let band = |content: &Content, shown: &kit::Usage| {
        content
            .usage
            .iter()
            .find(|usage| usage.name == shown.name && usage.window == shown.window)
            .map_or(0, |usage| kit::usage_band(usage.left))
    };
    let same_bands = last
        .usage
        .iter()
        .chain(&now.usage)
        .all(|shown| band(last, shown) == band(now, shown));
    same_bands
        && Content {
            usage: Vec::new(),
            ..last.clone()
        } == Content {
            usage: Vec::new(),
            ..now.clone()
        }
}

/// The status activity newly needs the owner: more chats ask, or another
/// chat asks first.
fn newly_asks(last: Option<&Content>, now: &Content) -> bool {
    let needs = |content: &Content| content.summary.map_or(0, |summary| summary.needs);
    needs(now) > 0 && last.is_none_or(|last| needs(now) > needs(last) || now.topic != last.topic)
}

/// The status activity: always on, "All quiet" when nothing happens, for
/// every device that has not turned it off.
pub(crate) fn status_wanted(status: crate::app::live::StatusLive) -> Wanted {
    Wanted {
        id: STATUS.into(),
        content: status.content,
        active: true,
        dismiss_ms: None,
    }
}

/// What one device should show: a device that turned the status activity
/// off gets only agents', and its status activity ends.
pub(crate) fn for_device(wanted: &[Wanted], tokens: &LiveTokens) -> Vec<Wanted> {
    wanted
        .iter()
        .filter(|want| tokens.status || want.id != STATUS)
        .cloned()
        .collect()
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
    /// The device's switch for the status activity; on unless it says off.
    status: bool,
    /// What the app says of iOS's state, for the log: known keys only.
    info: Vec<(String, String)>,
}

fn hex_token(value: Option<&str>) -> Result<Option<String>> {
    match value {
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
    pub(crate) fn read(value: &crate::app_wire::Live) -> Result<Self> {
        let start = hex_token(value.start.as_deref())?;
        let listed = value.activities.as_deref().unwrap_or_default();
        ensure!(listed.len() <= MAX_REPORTED, "Too many Live Activities");
        let activities = listed
            .iter()
            .map(|activity| {
                let key = activity.key.as_deref().unwrap_or_default();
                ensure!(
                    !key.is_empty()
                        && key.len() <= 256
                        && key.contains('@')
                        && !key.contains(char::is_control),
                    "Invalid Live Activity key"
                );
                Ok((key.to_owned(), hex_token(activity.token.as_deref())?))
            })
            .collect::<Result<_>>()?;
        let status = value.status.unwrap_or(true);
        let info = INFO_KEYS
            .iter()
            .filter_map(|key| {
                let shown = match value.info.as_ref()?.get(*key)? {
                    Value::Bool(flag) => flag.to_string(),
                    Value::String(text) => {
                        text.chars().filter(|c| !c.is_control()).take(64).collect()
                    }
                    _ => return None,
                };
                Some(((*key).to_owned(), shown))
            })
            .collect();
        Ok(Self {
            start,
            activities,
            status,
            info,
        })
    }

    /// One log line for this report, without a token: what the device has
    /// and what it says of iOS, so a log shows which step fails.
    pub(crate) fn describe(&self) -> String {
        let tokens = self
            .activities
            .iter()
            .filter(|(_, token)| token.is_some())
            .count();
        let mut line = format!(
            "start token {}, {} activities ({} with update tokens), status {}",
            if self.start.is_some() {
                "present"
            } else {
                "absent"
            },
            self.activities.len(),
            tokens,
            if self.status { "on" } else { "off" },
        );
        for (key, value) in &self.info {
            line.push_str(&format!(", {key} {value}"));
        }
        line
    }

    /// The reply: what the server now holds for the device.
    pub(crate) fn registered(&self) -> crate::app_wire::LiveRegistered {
        crate::app_wire::LiveRegistered {
            start: self.start.is_some(),
            activities: self.activities.len(),
            status: self.status,
        }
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
            status: self.status,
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
    // Until when a status change skips its gap, after a notice went out.
    let mut prompt_until = 0;
    while !stop.load(Ordering::Acquire) {
        thread::sleep(TICK);
        let now = crate::app_devices::now_ms();
        if std::mem::take(&mut hub.lock().notice_sent) {
            prompt_until = now + PROMPT_MS;
        }
        let wanted = {
            let state = hub.lock();
            // Linked to a coordinator, whose own app shows them.
            if state.quiet {
                continue;
            }
            // Until the router has read the overview, nothing is planned:
            // a status activity already showing is neither changed nor ended.
            let Some(status) = state.live_status(settings.preview) else {
                continue;
            };
            let mut wanted = vec![status_wanted(status)];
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
            let (pushes, next) = plan_prompt(
                now,
                &for_device(&wanted, &tokens),
                &tokens,
                device_sent,
                now < prompt_until,
            );
            if pushes.is_empty() && next == tokens {
                continue;
            }
            // Until the key loads (its loader says why not), the next pass tries again.
            let Ok(jwt) = signer.lock().unwrap().token(&settings) else {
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
                    stand_in: settings.stand_in.as_deref(),
                    priority: push.priority,
                    payload: &payload(push, now),
                });
                match delivered {
                    Ok(crate::apns::Delivery::Sent) => {
                        if push.event != Event::Update {
                            eprintln!(
                                "Live Activity {:?} of {} sent to device {}",
                                push.event,
                                push.key
                                    .rsplit_once('@')
                                    .map_or(push.key.as_str(), |(id, _)| id),
                                device.id
                            );
                        }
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
                        eprintln!(
                            "Live Activity {:?} for device {}: APNs no longer knows the token; it is dropped",
                            push.event, device.id
                        );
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
                        eprintln!(
                            "Live Activity {:?} for device {} rejected by APNs (HTTP {status})",
                            push.event, device.id
                        );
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
