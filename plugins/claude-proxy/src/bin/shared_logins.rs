//! `shared-logins`: this computer's Claude, Codex and agy logins, lent to the
//! fleet. One computer runs it, the one the coordinator granted it.
use vendetta_claude_proxy::run::{Serving, main as serve};

fn main() {
    serve(Serving::Fleet);
}
