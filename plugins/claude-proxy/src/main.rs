//! `claude-proxy`: this computer's own Claude, Codex and agy logins, for its
//! own sandboxes' sockets, and the reserve for a login of the fleet's.
use vendetta_claude_proxy::run::{Serving, main as serve};

fn main() {
    serve(Serving::Own);
}
