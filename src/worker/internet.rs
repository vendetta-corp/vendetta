//! Whether the internet works while the coordinator is out of reach (issue #1620): a computer
//! with internet goes on running its run-once plugins, one without stops them.

use std::net::{SocketAddr, TcpStream};
use std::sync::{Condvar, Mutex, mpsc};
use std::time::Duration;
use vendetta_protocol_rt::boot_now;

/// The public resolvers of Cloudflare, Google and Quad9. A check opens a connection to each and
/// closes it with nothing sent.
const PUBLIC: [&str; 6] = [
    "1.1.1.1:443",
    "8.8.8.8:443",
    "9.9.9.9:443",
    "[2606:4700:4700::1111]:443",
    "[2001:4860:4860::8888]:443",
    "[2620:fe::fe]:443",
];
/// From the start of one check to the start of the next.
const PAUSE: Duration = Duration::from_secs(10);
/// The longest one address is tried.
const CONNECT: Duration = Duration::from_secs(2);
/// The longest a whole check takes.
const WHOLE: Duration = Duration::from_secs(3);

struct Watch {
    state: Mutex<State>,
    told: Condvar,
}

struct State {
    checking: bool,
    /// Rises with every change of `checking`: a thread of an earlier round ends.
    round: u64,
    seen: Option<Duration>,
}

vendetta_instance::instance_local! {
    static WATCH: Watch = Watch {
        state: Mutex::new(State { checking: false, round: 0, seen: None }),
        told: Condvar::new(),
    };
}

/// Checks from now on, on a thread of its own, while `wanted`: the coordinator is out of reach
/// and this worker holds a grant. `checked` hears as each check ends. Never blocks.
pub(crate) fn watch(wanted: bool, checked: fn()) {
    let watch: &'static Watch = &WATCH;
    let mut state = watch.state.lock().unwrap();
    if state.checking == wanted {
        return;
    }
    state.checking = wanted;
    state.round += 1;
    if !wanted {
        watch.told.notify_all();
        return;
    }
    let round = state.round;
    let started = vendetta_instance::Builder::new()
        .name("internet".into())
        .spawn(move || run(watch, round, checked));
    // The next call tries again.
    state.checking = started.is_ok();
}

/// When the last check that succeeded began, by [`boot_now`].
pub(crate) fn seen() -> Option<Duration> {
    WATCH.state.lock().unwrap().seen
}

fn run(watch: &Watch, round: u64, checked: fn()) {
    let addresses = addresses();
    let pause = vendetta_protocol::timer("INTERNET_CHECK", PAUSE);
    let mut state = watch.state.lock().unwrap();
    while state.round == round {
        drop(state);
        let began = boot_now();
        if check(&addresses, connect, WHOLE) {
            let mut state = watch.state.lock().unwrap();
            state.seen = state.seen.max(Some(began));
        }
        checked();
        state = watch.state.lock().unwrap();
        let left = pause.saturating_sub(boot_now().saturating_sub(began));
        let waited = watch
            .told
            .wait_timeout_while(state, left, |state| state.round == round);
        state = waited.unwrap().0;
    }
}

/// [`PUBLIC`], or what `VENDETTA_TEST_INTERNET_ADDRESSES` names, comma separated. A unit test
/// that names none reaches none.
fn addresses() -> Vec<SocketAddr> {
    let list = vendetta_instance::var("VENDETTA_TEST_INTERNET_ADDRESSES").unwrap_or_else(|_| {
        if cfg!(test) {
            String::new()
        } else {
            PUBLIC.join(",")
        }
    });
    list.split(',')
        .filter_map(|address| address.parse().ok())
        .collect()
}

fn connect(address: &SocketAddr) -> bool {
    TcpStream::connect_timeout(address, CONNECT).is_ok()
}

/// Whether any of `addresses` connects within `whole`, all tried at once.
fn check(addresses: &[SocketAddr], connect: fn(&SocketAddr) -> bool, whole: Duration) -> bool {
    let (told, answers) = mpsc::channel();
    for &address in addresses {
        let told = told.clone();
        // One that can't be started is one that didn't answer.
        let _ = vendetta_instance::Builder::new()
            .name("internet-connect".into())
            .spawn(move || {
                if connect(&address) {
                    let _ = told.send(());
                }
            });
    }
    drop(told);
    answers.recv_timeout(whole).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::time::Instant;

    fn listener() -> (TcpListener, SocketAddr) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        (listener, address)
    }

    /// An address of this computer that refuses.
    fn closed() -> SocketAddr {
        listener().1
    }

    #[test]
    fn one_answer_of_three_is_enough() {
        let (_open, address) = listener();
        assert!(check(&[closed(), address, closed()], connect, WHOLE));
    }

    #[test]
    fn no_answer_is_no_internet() {
        assert!(!check(&[closed(), closed(), closed()], connect, WHOLE));
        assert!(!check(&[], connect, WHOLE));
    }

    #[test]
    fn one_that_hangs_delays_nothing() {
        fn second_answers(address: &SocketAddr) -> bool {
            if address.port() == 1 {
                std::thread::park();
            }
            true
        }
        let addresses = ["127.0.0.1:1", "127.0.0.1:2"].map(|a| a.parse().unwrap());
        let began = Instant::now();
        assert!(check(&addresses, second_answers, Duration::from_secs(60)));
        assert!(began.elapsed() < Duration::from_secs(30));
        // With no other answer, the whole check's bound ends it.
        let hanging = &addresses[..1];
        assert!(!check(hanging, second_answers, Duration::from_millis(50)));
    }

    #[test]
    fn it_checks_while_wanted_and_stops_when_linked_again() {
        let (listener, address) = listener();
        let instance = vendetta_instance::Instance::new("internet");
        instance.set_var("VENDETTA_TEST_INTERNET_ADDRESSES", address.to_string());
        instance.set_var("VENDETTA_TEST_INTERNET_CHECK_MS", "20");
        let _entered = instance.enter();
        assert_eq!(seen(), None);
        let began = boot_now();
        watch(true, || {});
        // At once, and again after the pause.
        listener.accept().unwrap();
        listener.accept().unwrap();
        let first = loop {
            if let Some(seen) = seen() {
                break seen;
            }
            std::thread::yield_now();
        };
        assert!(first >= began && first <= boot_now());
        watch(false, || {});
        listener.set_nonblocking(true).unwrap();
        let pause = Duration::from_millis(200);
        // sleep-ok: outlasts INTERNET_CHECK, in which what was under way ends
        std::thread::sleep(pause);
        while listener.accept().is_ok() {}
        // sleep-ok: nothing more comes in ten INTERNET_CHECKs
        std::thread::sleep(pause);
        assert!(listener.accept().is_err());
    }

    #[test]
    fn the_public_addresses_are_addresses() {
        assert!(PUBLIC.iter().all(|a| a.parse::<SocketAddr>().is_ok()));
    }
}
