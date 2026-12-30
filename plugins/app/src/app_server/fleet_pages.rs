//! Pages kept elsewhere (docs/app-protocol.md, "Pages"): another worker's,
//! which a device names by its worker too, and a sandbox's. What a device does
//! with one is done there, off the connection's thread. What is here is a
//! copy, by that same name.

use super::handle::Lane;
use super::page_state::{self, Read};
use super::*;
use crate::app::PageHome;
use std::collections::HashMap;
use vendetta_protocol_rt::deadline;

/// How long one request of a device may ask a page's home, all it asks there
/// together, past what the coordinator gives that worker: the apps wait 20 s,
/// for the copy that shows then too. `VENDETTA_TEST_PAGE_HOME_MS` in a test.
const HOME_TIME: Duration = Duration::from_secs(15);

type Call = Box<dyn FnOnce(&Arc<Shared>) -> Result<Option<Value>> + Send>;

/// Does `work`, asked for at `since`, within [`HOME_TIME`] of that.
pub(super) fn in_time<T>(since: Instant, work: impl FnOnce() -> T) -> T {
    let time = vendetta_protocol::deadline("PAGE_HOME", HOME_TIME);
    deadline::by(since + time, work)
}

/// Whether that time is over: what failed since says nothing of the home.
fn late() -> bool {
    deadline::left().is_some_and(|left| left.is_zero())
}

/// How long a read waits for a save of its page that is on its way.
const SAVE_WAIT: Duration = Duration::from_secs(5);

/// Where the worker is asked for a page's state: by its name there, `at`
/// another worker or none for a sandbox of this one.
#[derive(Clone)]
pub(super) struct Home {
    at: Option<String>,
    page: String,
}

/// Where pages are asked for one after another: a worker, or a sandbox of it.
pub(super) type Place = (Option<String>, Option<String>);

impl Home {
    pub(super) fn place(&self) -> Place {
        let sandbox = self.page.split_once("--").map(|(name, _)| name.to_owned());
        (self.at.clone(), sandbox)
    }
}

/// Where the state of the page `name` is, when that may not be this worker's
/// pages folder. A name with `--` may be a sandbox's: the worker knows.
fn home(shared: &Shared, name: &str) -> Option<Home> {
    match shared.hub.lock().page_home(name) {
        PageHome::On { worker, page } => Some(Home {
            at: Some(worker),
            page,
        }),
        PageHome::Here(page) => page.contains("--").then_some(Home { at: None, page }),
    }
}

/// What `request` asks of a page kept elsewhere, to run off the connection's
/// thread; none when this server answers it alone.
pub(super) fn call(
    shared: &Shared,
    connection: u64,
    request: &wire::PageRequest,
) -> Result<Option<Call>> {
    let named = |blob: &Option<String>| {
        let page = crate::app::page_name(blob.as_deref()?)?.to_owned();
        Some((home(shared, &page)?, page))
    };
    let call: Call = match request.action.as_deref() {
        Some("open") => {
            let Some(name) = request.args.page.clone() else {
                return Ok(None);
            };
            let from = request.args.topic.clone();
            let (at, page, name) = {
                let state = shared.hub.lock();
                // Before its home is asked.
                state.check_shown(from.as_deref(), &name)?;
                match state.page_home(&name) {
                    PageHome::On { worker, page } => (Some(worker), page, name),
                    PageHome::Here(page) if state.page_elsewhere(&page) => {
                        (None, page.clone(), page)
                    }
                    PageHome::Here(_) => return Ok(None),
                }
            };
            Box::new(move |shared| {
                let from = from.as_deref();
                let (copy, silent) = match fetch(shared, from, at.as_deref(), &page, &name) {
                    Ok(copy) => (copy, None),
                    // The copy here opens while its worker cannot say how the page is.
                    Err(error) if vendetta_protocol_rt::unanswered(&error) => (true, Some(error)),
                    Err(answer) => return Err(answer),
                };
                let opened = shared.hub.lock().open_page(from, &name, copy);
                opened
                    .map_err(|missing| silent.unwrap_or(missing))
                    .map(Some)
            })
        }
        Some("load") => {
            let Some((home, page)) = named(&request.args.blob) else {
                return Ok(None);
            };
            Box::new(move |shared| {
                page_state::wait_sent(shared, &page, SAVE_WAIT);
                let turn = page_state::turn(shared);
                let read = read(shared, &home, &page)?;
                page_state::keep_read(shared, &page, &read, turn);
                Ok(Some(read.state))
            })
        }
        Some("watch") => {
            let Some((home, page)) = named(&request.args.blob) else {
                return Ok(None);
            };
            // Here, in the order the device asks: its `unwatch` may come first.
            let ask = page_state::ask(shared, connection, &page)?;
            Box::new(move |shared| {
                let state = watch(shared, &home, (connection, &page, ask));
                if state.is_err() {
                    page_state::unask(shared, connection, &page, ask);
                }
                Ok(Some(json!({"page": page, "state": state?})))
            })
        }
        _ => return Ok(None),
    };
    let since = Instant::now();
    Ok(Some(Box::new(move |shared| {
        in_time(since, || call(shared))
    })))
}

/// Copies the page as the worker `at` has it now, this one for a sandbox's here,
/// as `name`, for the chat `from`: whether what it has is itself a copy, of a sandbox's it could not
/// ask.
fn fetch(
    shared: &Shared,
    from: Option<&str>,
    at: Option<&str>,
    page: &str,
    name: &str,
) -> Result<bool> {
    let mut args = json!({"page": page});
    if let Some(at) = at {
        args["at"] = json!(at);
    }
    let reply = client(shared)?.call("read_page", args)?;
    let pages = {
        let state = shared.hub.lock();
        state.check_takes(from, &reply)?;
        state.pages.clone()
    };
    crate::router::keep_page(&pages, name, &reply)?;
    Ok(reply["copy"] == true)
}

/// A page's state as its home has it now; none when it is still `etag`'s.
pub(super) fn read_there(
    client: &vendetta_protocol_rt::Client,
    home: &Home,
    etag: Option<String>,
) -> Result<Option<Read>> {
    let reply = client.request(&vendetta_protocol::rpc::people::ReadPageState {
        page: home.page.clone(),
        at: home.at.clone(),
        etag: etag.filter(|etag| !etag.is_empty()),
    })?;
    Ok((!reply.unchanged).then(|| Read {
        away: home.at.is_some() || reply.sandbox.is_some(),
        state: reply.state,
        etag: reply.etag,
        copy: false,
    }))
}

/// [`read_there`], or the copy here while its home cannot say.
fn read(shared: &Shared, home: &Home, name: &str) -> Result<Read> {
    let there = client(shared).and_then(|client| read_there(&client, home, None));
    let error = match there {
        Ok(read) => return read.context("The page's worker sent no state"),
        Err(error) => error,
    };
    if !late() && !vendetta_protocol_rt::unanswered(&error) {
        return Err(error);
    }
    let pages = shared.hub.lock().pages.clone();
    match vendetta_protocol_rt::page_state::load(&pages, name) {
        // `null` would say that nothing was saved, which is not known.
        Ok(state) if !state.is_null() => Ok(Read {
            state,
            etag: String::new(),
            away: true,
            copy: true,
        }),
        _ => Err(error),
    }
}

fn watch(shared: &Arc<Shared>, home: &Home, asked: (u64, &str, u64)) -> Result<Value> {
    page_state::wait_sent(shared, asked.1, SAVE_WAIT);
    // A save meanwhile makes what was read old: it is read again.
    for last in [false, false, true] {
        let turn = page_state::turn(shared);
        let read = read(shared, home, asked.1)?;
        if let Some(state) = page_state::follow(shared, asked, home, &read, turn, last) {
            return Ok(state);
        }
    }
    bail!("The page's state cannot be read")
}

/// By connection and page, the requests that wait, what each saves and when it
/// was asked.
type Waiting = HashMap<(u64, String), Vec<(String, Value, Instant)>>;

/// Saves by one connection of one page kept elsewhere, in its order: one is on
/// its way at a time, and those that came meanwhile wait. Another connection's,
/// as of a device that connected again, go after them: a page is a lane.
#[derive(Default)]
pub(super) struct Saves(Mutex<Waiting>);

impl Saves {
    fn lock(&self) -> std::sync::MutexGuard<'_, Waiting> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }
}

/// The call that sends them, whoever still listens: dropped unrun only when refused.
struct Sending {
    shared: Arc<Shared>,
    key: (u64, String),
    ended: bool,
}

impl Sending {
    /// The saves that wait now; none ends this.
    fn next(&mut self) -> Vec<(String, Value, Instant)> {
        let mut saves = self.shared.page_saves.lock();
        let waiting = saves.get_mut(&self.key).map(std::mem::take);
        let waiting = waiting.unwrap_or_default();
        if waiting.is_empty() {
            saves.remove(&self.key);
            self.ended = true;
        }
        waiting
    }
}

impl Drop for Sending {
    fn drop(&mut self) {
        if !self.ended {
            self.shared.page_saves.lock().remove(&self.key);
        }
        page_state::sent(&self.shared, &self.key.1);
    }
}

/// A `save` of a page kept elsewhere: taken, and answered once its home has
/// it. False when this server saves it alone.
pub(super) fn save(
    shared: &Arc<Shared>,
    connection: u64,
    request: &str,
    asked: &wire::PageRequest,
) -> Result<bool> {
    let args = &asked.args;
    let (Some("save"), Some(blob), Some(data)) = (
        asked.action.as_deref(),
        args.blob.as_deref(),
        args.data.as_ref(),
    ) else {
        return Ok(false);
    };
    let Some(page) = crate::app::page_name(blob).map(str::to_owned) else {
        return Ok(false);
    };
    let Some(home) = home(shared, &page) else {
        return Ok(false);
    };
    let key = (connection, page);
    let save = (request.to_owned(), data.clone(), Instant::now());
    {
        let mut saves = shared.page_saves.lock();
        if let Some(waiting) = saves.get_mut(&key) {
            if waiting.len() >= MAX_WAITING_PER_CONNECTION {
                return Err(handle::Busy.into());
            }
            waiting.push(save);
            return Ok(true);
        }
        saves.insert(key.clone(), vec![save]);
    }
    page_state::sending(shared, &key.1);
    let mut sending = Sending {
        shared: shared.clone(),
        key,
        ended: false,
    };
    let lane = Lane::of(format!("page {}", sending.key.1));
    handle::spawn_in(shared, connection, Some(lane), true, move |shared| {
        loop {
            let mut waiting = sending.next();
            // Each replaces the whole state: the newest is what all leave.
            let Some((_, data, asked)) = waiting.last_mut() else {
                return Value::Null;
            };
            let data = std::mem::take(data);
            let page = &sending.key.1;
            let saved = in_time(*asked, || save_there(shared, connection, page, &home, data));
            let mut reply = handle::page_reply(String::new(), saved.map(|()| None));
            for (request, ..) in waiting {
                reply["request"] = json!(request);
                shared.hub.lock().reply(connection, reply.clone());
            }
            shared.hub.changed.notify_all();
        }
    })?;
    Ok(true)
}

fn save_there(
    shared: &Shared,
    connection: u64,
    name: &str,
    home: &Home,
    state: Value,
) -> Result<()> {
    let asked = vendetta_protocol::rpc::people::SavePageState {
        page: home.page.clone(),
        state,
        at: home.at.clone(),
    };
    let reply = client(shared).and_then(|client| client.request(&asked));
    let error = match reply {
        Ok(reply) => {
            let read = Read {
                state: asked.state,
                etag: String::new(),
                away: home.at.is_some() || reply.sandbox.is_some(),
                copy: false,
            };
            page_state::saved(shared, connection, name, &read);
            return Ok(());
        }
        Err(error) => error,
    };
    if late()
        || vendetta_protocol_rt::uncertain(&error)
        || error.to_string().starts_with("worker_uncertain")
    {
        let place = home.at.as_deref().unwrap_or("the page's sandbox");
        bail!("No answer from {place}: the change may not be saved");
    }
    Err(error)
}
