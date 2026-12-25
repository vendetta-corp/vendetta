//! Pages of other workers (docs/app-protocol.md, "Pages"): a device names one by
//! its worker too, and what it does with it is done there. What is here is a
//! copy, by that same name.

use super::*;
use crate::app::PageHome;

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
        let copied = copy(shared, &worker, &page, &name);
        // The copy here still opens while its worker cannot be asked.
        let opened = shared.hub.lock().open_page(&name);
        opened
            .map_err(|missing| copied.err().unwrap_or(missing))
            .map(Some)
    }))
}

/// Copies the page as `worker` has it now, under the fleet's name for it.
fn copy(shared: &Shared, worker: &str, page: &str, name: &str) -> Result<()> {
    let reply = client(shared)?.call_timeout(
        "read_page",
        json!({"page": page, "at": worker}),
        CALL_TIMEOUT,
    )?;
    let pages = shared.hub.lock().pages.clone();
    crate::router::keep_page(&pages, name, &reply).map(drop)
}
