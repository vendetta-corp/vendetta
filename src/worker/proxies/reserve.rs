//! This computer's own Claude login in the coordinator's place: a request the
//! coordinator does not take within a moment goes, its connection whole, to
//! this worker's own `claude-proxy`, which keeps a socket for each target it
//! may stand in for (`claude_proxy::reserve_socket`). Only what no one served
//! yet is handed over, so no request is ever sent twice; a pipe already on the
//! link stays the link's.

use super::{AcceptState, Accepting, Awaiting, CLAUDE_SOCKET, UNREACHABLE};
use std::{
    collections::BTreeSet,
    io::Read,
    os::unix::net::UnixStream,
    sync::Mutex,
    time::{Duration, Instant},
};
use vendetta_people::claude_proxy;
use vendetta_protocol_rt::poller::{Event, PollMode};

/// A coordinator not heard for this long is asked whether it is there before it
/// is given a request the reserve could take.
pub(super) const FRESH: Duration = Duration::from_millis(500);
/// How long the plugin has to take a connection, and how long until it is
/// asked again after it did not.
const TAKES: Duration = Duration::from_secs(2);
const AGAIN: Duration = Duration::from_millis(500);

vendetta_instance::instance_local! {
    /// The targets the reserve may serve, as the sharing rules say now.
    static RESERVES: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());
}

/// How long the coordinator has to take a request first.
pub(super) fn grace() -> Duration {
    vendetta_protocol::timer("PROXY_RESERVE", Duration::from_millis(1500))
}

pub(super) fn keep(targets: BTreeSet<String>) {
    *RESERVES.lock().unwrap() = targets;
}

/// Whether the rules let the reserve serve `target`'s `socket`.
pub(super) fn may(target: &str, socket: &str) -> bool {
    socket == CLAUDE_SOCKET && RESERVES.lock().unwrap().contains(target)
}

/// `why` a request is refused, with what the owner can do here when a login of
/// this computer's own would have served it.
pub(super) fn why(target: &str, socket: &str, why: &str) -> String {
    match claude_proxy::reserve_missing() {
        Some(missing) if why == UNREACHABLE && may(target, socket) => format!("{why} {missing}"),
        _ => why.to_owned(),
    }
}

/// A connection given to this worker's own proxy, until it says it has it.
pub(super) struct Passing {
    control: UnixStream,
    one: Awaiting,
    pub(super) until: Instant,
}

impl AcceptState {
    /// Whether the coordinator answers, as the last request to it found: while
    /// not, the next go to the reserve at once.
    pub(super) fn set_away(&mut self, away: bool) {
        if self.away != away {
            self.away = away;
            claude_proxy::set_away(away);
        }
    }
}

impl Accepting {
    /// Gives a waiting connection to the reserve; back at once when nothing
    /// listens there, to be tried again.
    pub(super) fn pass(&self, state: &mut AcceptState, mut one: Awaiting) -> Option<Awaiting> {
        let now = Instant::now();
        one.reserve_at = now + AGAIN;
        let path = claude_proxy::reserve_socket(&one.target);
        let Ok(Some(control)) = vendetta_protocol_rt::bounded::try_connect(&path) else {
            return Some(one);
        };
        // A few bytes into an empty buffer: it never waits.
        if control.set_nonblocking(false).is_err()
            || vendetta_handover::hand_connection(&control, &one.stream).is_err()
            || control.set_nonblocking(true).is_err()
        {
            return Some(one);
        }
        let key = state.key();
        let event = Event::readable(key as usize);
        // Unwatched, it is settled at its deadline.
        let _ = self.poller.add(&control, event, PollMode::Level);
        let until = now + TAKES;
        (state.passing).insert(
            key,
            Passing {
                control,
                one,
                until,
            },
        );
        None
    }

    /// What became of a passed connection: the plugin's, or, refused before it
    /// was touched, waiting again. One it says nothing of by its deadline may
    /// be served there, so it is not served here too.
    pub(super) fn settle(&self, state: &mut AcceptState, key: u64) {
        let Some(mut passing) = state.passing.remove(&key) else {
            return;
        };
        self.poller.delete(&passing.control);
        let mut said = [0u8; 1];
        let refused = match passing.control.read(&mut said) {
            Ok(1) => said[0] != vendetta_handover::TAKEN,
            Ok(_) => true,
            Err(error) => error.kind() == std::io::ErrorKind::ConnectionReset,
        };
        if refused {
            state.awaiting.push(passing.one);
            state.look = None;
        }
    }
}
