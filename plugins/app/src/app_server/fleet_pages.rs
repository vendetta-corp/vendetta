//! Pages kept elsewhere (docs/app-protocol.md, "Pages"): another worker's, which
//! a device names by its worker too, and a sandbox's. What a device does with one
//! is done there. What is here is a copy, by that same name.

use super::*;
use crate::app::PageHome;

/// How long a page's worker has to hand it over, past what the coordinator
/// gives that worker: the apps wait 20 s for what opens then, a copy too.
/// `VENDETTA_TEST_PAGE_OPEN_MS` in a test.
const OPEN_TIME: Duration = Duration::from_secs(15);

type Call = Box<dyn FnOnce(&Shared) -> Result<Option<Value>> + Send>;

/// What `request` asks of a page kept elsewhere, to run off the connection's
/// thread; none when this server answers it alone.
pub(super) fn call(shared: &Shared, request: &wire::PageRequest) -> Option<Call> {
    let name = match request.action.as_deref()? {
        "open" => request.args.page.clone()?,
        _ => return None,
    };
    let (at, page, name) = {
        let state = shared.hub.lock();
        match state.page_home(&name) {
            PageHome::On { worker, page } => (Some(worker), page, name),
            PageHome::Here(page) if state.page_elsewhere(&page) => (None, page.clone(), page),
            PageHome::Here(_) => return None,
        }
    };
    Some(Box::new(move |shared| {
        let (copy, silent) = match fetch(shared, at.as_deref(), &page, &name) {
            Ok(copy) => (copy, None),
            // The copy here opens while its worker cannot say how the page is.
            Err(error) if vendetta_protocol_rt::unanswered(&error) => (true, Some(error)),
            Err(answer) => return Err(answer),
        };
        let opened = shared.hub.lock().open_page(&name, copy);
        opened
            .map_err(|missing| silent.unwrap_or(missing))
            .map(Some)
    }))
}

/// Copies the page as the worker `at` has it now, this one for a sandbox's here,
/// as `name`: whether what it has is itself a copy, of a sandbox's it could not
/// ask.
fn fetch(shared: &Shared, at: Option<&str>, page: &str, name: &str) -> Result<bool> {
    let within = vendetta_protocol::deadline("PAGE_OPEN", OPEN_TIME);
    let reply = vendetta_protocol_rt::deadline::by(Instant::now() + within, || {
        let mut args = json!({"page": page});
        if let Some(at) = at {
            args["at"] = json!(at);
        }
        client(shared)?.call("read_page", args)
    })?;
    let pages = shared.hub.lock().pages.clone();
    crate::router::keep_page(&pages, name, &reply)?;
    Ok(reply["copy"] == true)
}
