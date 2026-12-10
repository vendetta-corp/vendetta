//! Places across workers, read one way everywhere: `host` and `SANDBOX` are
//! a worker's own; `WORKER` (its host) and `WORKER/SANDBOX` are another
//! worker's. A worker's name wins over a sandbox of the same name.

use vendetta_protocol::rpc::projects::HOST;

/// A place as one worker reads it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place<'a> {
    /// Another worker's: that worker, and the place as it names it (`host`
    /// for `WORKER` alone).
    Worker { worker: &'a str, place: &'a str },
    /// This worker's own (`host` or a sandbox), or a `WORKER/SANDBOX` whose
    /// worker it does not know: as written.
    Own(&'a str),
}

/// `place`, where `is_worker` says which names are other workers'.
pub fn parse<'a>(place: &'a str, is_worker: impl Fn(&str) -> bool) -> Place<'a> {
    let (head, rest) = split(place);
    if head != HOST && is_worker(head) {
        Place::Worker {
            worker: head,
            place: rest,
        }
    } else {
        Place::Own(place)
    }
}

/// The workers that `places` (other workers' places, `WORKER` or
/// `WORKER/SANDBOX`, as `list_projects` and the projects sync give them) name.
pub fn worker_names<'a>(
    places: impl IntoIterator<Item = &'a str>,
) -> std::collections::HashSet<String> {
    places
        .into_iter()
        .map(|place| split(place).0.to_owned())
        .collect()
}

/// `WORKER/PLACE` as `(WORKER, PLACE)`, and `WORKER` as `(WORKER, host)`.
pub fn split(place: &str) -> (&str, &str) {
    place.split_once('/').unwrap_or((place, HOST))
}

/// Worker `worker`'s `place` as another worker names it: `worker` for its
/// host, `worker/SANDBOX` for one of its sandboxes.
pub fn join(worker: &str, place: &str) -> String {
    if place == HOST {
        worker.to_owned()
    } else {
        format!("{worker}/{place}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_workers_name_wins_and_the_rest_is_its_own() {
        let workers = |name: &str| ["b", "lab"].contains(&name);
        let other = |worker, place| Place::Worker { worker, place };
        assert_eq!(parse("b", workers), other("b", "host"));
        assert_eq!(parse("b/gpu", workers), other("b", "gpu"));
        // A sandbox named as a worker is that worker.
        assert_eq!(parse("lab", workers), other("lab", "host"));
        assert_eq!(parse("host", workers), Place::Own("host"));
        assert_eq!(parse("gpu", workers), Place::Own("gpu"));
        assert_eq!(parse("c/gpu", workers), Place::Own("c/gpu"));
        assert_eq!(split("c/gpu"), ("c", "gpu"));
        assert_eq!(split("c"), ("c", "host"));
        assert_eq!(join("b", "host"), "b");
        assert_eq!(join("b", "gpu"), "b/gpu");
        let named = worker_names(["b", "b/gpu", "c/lab"]);
        assert_eq!(named, ["b".to_owned(), "c".to_owned()].into());
        for place in ["b", "b/gpu"] {
            let Place::Worker {
                worker,
                place: there,
            } = parse(place, workers)
            else {
                panic!("{place}");
            };
            assert_eq!(join(worker, there), place);
        }
    }
}
