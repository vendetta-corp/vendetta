//! Pages of other workers (docs/app-protocol.md, "Pages"): a device names one by
//! its worker too, and what it does with it is done there. What is here is a
//! copy, by that same name.

use super::*;
use crate::app::PageHome;

/// How long a page's worker has to hand it over, past what the coordinator
/// gives that worker: the apps wait 20 s for what opens then, a copy too.
/// `VENDETTA_TEST_PAGE_OPEN_MS` in a test.
const OPEN_TIME: Duration = Duration::from_secs(15);

type Call = Box<dyn FnOnce(&Shared) -> Result<Option<Value>> + Send>;

/// What `request` asks of a page another worker keeps, to run off the
/// connection's thread; none when this server answers it alone.
pub(super) fn call(shared: &Shared, request: &wire::PageRequest) -> Option<Call> {
    let name = match request.action.as_deref()? {
        "open" => request.args.page.clone()?,
        _ => return None,
    };
    let PageHome::On { worker, page } = shared.hub.lock().page_home(&name) else {
        return None;
    };
    Some(Box::new(move |shared| {
        let (copy, silent) = match fetch(shared, &worker, &page, &name) {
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

/// Copies the page as `worker` has it now, under the fleet's name for it:
/// whether what it has is itself a copy, of a sandbox's it could not ask.
fn fetch(shared: &Shared, worker: &str, page: &str, name: &str) -> Result<bool> {
    let within = vendetta_protocol::deadline("PAGE_OPEN", OPEN_TIME);
    let reply = vendetta_protocol_rt::deadline::by(Instant::now() + within, || {
        client(shared)?.call("read_page", json!({"page": page, "at": worker}))
    })?;
    let pages = shared.hub.lock().pages.clone();
    crate::router::keep_page(&pages, name, &reply)?;
    Ok(reply["copy"] == true)
}
