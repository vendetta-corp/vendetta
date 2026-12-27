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

#[cfg(test)]
mod tests {
    use super::super::tests::{
        REQUEST, answer, client, joined_worker, link_up, refused_with, wait,
    };
    use super::super::{ACCEPTING, HOST, awaiting, wake_awaiting, with_word};
    use super::*;
    use std::{
        io::Write,
        os::unix::net::UnixListener,
        sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        },
    };
    use vendetta_protocol::rpc::ui::{ClaudeSource, ProxyReport};

    /// This computer's own proxy says whether it has a login.
    fn login(present: bool) {
        let source = ClaudeSource {
            present,
            expires_ms: Some(vendetta_protocol::now_ms_i64() as u64 + 3_600_000),
            ..ClaudeSource::default()
        };
        let report = ProxyReport {
            source,
            targets: Vec::new(),
        };
        claude_proxy::report(&report, Some(1)).unwrap();
    }

    /// Its socket for the host's agents: closes the first `busy` connections
    /// untouched, then answers each request with `reserve`. How many it took.
    fn own_proxy(busy: usize) -> Arc<AtomicUsize> {
        login(true);
        keep([HOST.to_owned()].into());
        let path = claude_proxy::reserve_socket(HOST);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let listener = UnixListener::bind(&path).unwrap();
        let took = Arc::new(AtomicUsize::new(0));
        let counted = took.clone();
        vendetta_instance::spawn(move || {
            for (at, control) in listener.incoming().enumerate() {
                let control = control.unwrap();
                if at < busy {
                    continue;
                }
                let mut client = vendetta_handover::take_connection(&control).unwrap();
                counted.fetch_add(1, Ordering::AcqRel);
                let mut request = vec![0; REQUEST.len()];
                client.read_exact(&mut request).unwrap();
                assert_eq!(request, REQUEST);
                client.write_all(b"reserve").unwrap();
            }
        });
        took
    }

    fn away() -> bool {
        ACCEPTING.state.lock().unwrap().away
    }

    fn told_of_claude() {
        with_word(|word| word.sockets.insert((HOST.into(), CLAUDE_SOCKET.into())));
    }

    #[test]
    fn a_request_the_coordinator_leaves_goes_to_this_computers_login_until_it_is_back() {
        joined_worker(&[("PROXY_RESERVE", "300")], |path| {
            let took = own_proxy(0);
            told_of_claude();
            let began = Instant::now();
            assert_eq!(answer(&mut client(path, REQUEST)), "reserve");
            assert!(began.elapsed() >= Duration::from_millis(300));
            // The next ones wait for nothing.
            assert!(away());
            // SAFETY: a test's own process, whose other threads read no
            // environment now.
            unsafe { std::env::set_var("VENDETTA_TEST_PROXY_RESERVE_MS", "600000") };
            assert_eq!(answer(&mut client(path, REQUEST)), "reserve");

            let (link, lines) = link_up();
            assert!(!away());
            link.hear();
            let mut carried = client(path, REQUEST);
            wait("it is not the coordinator's again", || {
                link.hear();
                (lines.try_recv())
                    .is_some_and(|line| String::from_utf8_lossy(&line).contains(CLAUDE_SOCKET))
            });
            link.close();
            assert_eq!(answer(&mut carried), "");
            assert_eq!(took.load(Ordering::Acquire), 2);
        });
    }

    #[test]
    fn a_coordinator_that_hangs_on_an_open_link_is_away_until_it_is_heard() {
        joined_worker(&[("PROXY_RESERVE", "300")], |path| {
            own_proxy(0);
            told_of_claude();
            let (link, lines) = link_up();
            wait("it still counts as heard", || !link.answers(FRESH));
            assert_eq!(answer(&mut client(path, REQUEST)), "reserve");
            assert!(away());
            while let Some(line) = lines.try_recv() {
                let line = String::from_utf8_lossy(&line).into_owned();
                assert!(!line.contains(CLAUDE_SOCKET), "a pipe opened: {line}");
            }
            // Heard, as the link's own pass finds.
            link.hear();
            assert!(link.answered());
            wake_awaiting();
            assert!(!away());
        });
    }

    #[test]
    fn a_login_the_coordinator_does_not_serve_says_nothing_of_whether_it_is_there() {
        use super::super::{CODEX_SOCKET, bind, stop};
        joined_worker(&[("PROXY_RESERVE", "50"), ("PROXY_TOLD", "600")], |path| {
            own_proxy(0);
            told_of_claude();
            let codex = path.with_file_name("x.sock");
            let listening = bind(HOST, CODEX_SOCKET, &codex).unwrap();
            let (link, _lines) = link_up();
            wait("it still counts as heard", || !link.answers(FRESH));
            let asked = std::thread::spawn(move || answer(&mut client(&codex, REQUEST)));
            let mut marked = false;
            while !asked.is_finished() {
                marked |= away();
            }
            assert!(asked.join().unwrap().starts_with("HTTP/1.1 503"));
            assert!(!marked, "a coordinator in reach was marked away");
            stop(listening);
        });
    }

    #[test]
    fn a_connection_its_proxy_never_took_is_tried_again_and_served_once() {
        joined_worker(&[("PROXY_RESERVE", "50")], |path| {
            let took = own_proxy(2);
            assert_eq!(answer(&mut client(path, REQUEST)), "reserve");
            assert_eq!((took.load(Ordering::Acquire), awaiting()), (1, 0));
        });
    }

    #[test]
    fn without_a_login_of_its_own_a_computer_waits_and_says_what_to_do() {
        let timers = [("PROXY_RESERVE", "50"), ("PROXY_TOLD", "400")];
        joined_worker(&timers, |path| {
            let took = own_proxy(0);
            login(false);
            let began = Instant::now();
            refused_with(&mut client(path, REQUEST), "run claude, then /login");
            assert!(began.elapsed() >= Duration::from_millis(400));
            // A login the rules keep to the coordinator never takes this one.
            login(true);
            keep(BTreeSet::new());
            let refused = answer(&mut client(path, REQUEST));
            assert!(refused.contains("unreachable"), "{refused}");
            assert!(!refused.contains("/login"), "{refused}");
            assert_eq!(took.load(Ordering::Acquire), 0);
        });
    }
}
