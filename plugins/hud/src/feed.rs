//! A feed of what the worker keeps on one topic: reread on each change on a
//! thread of its own. A lost worker connection ends the feed, and with it
//! the plugin.
use anyhow::{Result, ensure};
use std::{
    sync::mpsc::{self, Receiver},
    thread,
    time::Duration,
};
use vendetta_protocol::{Client, Heartbeat, Topic};
use vendetta_ui_common::plugin::control_socket;

const WAIT: Duration = Duration::from_secs(1);
const WATCHDOG: Duration = Duration::from_secs(120);

/// Reads with `read` once, then again after each event on `topic`; events
/// that came together are read once. `name` names the thread and heartbeat.
pub fn feed_on<T: Send + 'static>(
    topic: Topic,
    name: &str,
    read: fn(&Client) -> Result<T>,
) -> Result<Receiver<Result<T, String>>> {
    let client = Client::connect(&control_socket()?, "hud")?;
    client.subscribe(&[topic, Topic::Resync])?;
    let (sender, receiver) = mpsc::channel();
    let heartbeat = format!("HUD {name}");
    thread::Builder::new()
        .name(format!("hud-{name}"))
        .spawn(move || {
            let heartbeat = Heartbeat::new(heartbeat, WATCHDOG);
            let result = (|| -> Result<()> {
                loop {
                    heartbeat.beat();
                    if sender.send(Ok(read(&client)?)).is_err() {
                        return Ok(());
                    }
                    loop {
                        heartbeat.beat();
                        ensure!(!client.closed(), "Control connection closed");
                        if client.next_event(WAIT)?.is_some() {
                            client.drain_events()?;
                            break;
                        }
                    }
                }
            })();
            if let Err(error) = result {
                let _ = sender.send(Err(format!("{error:#}")));
            }
        })?;
    Ok(receiver)
}
