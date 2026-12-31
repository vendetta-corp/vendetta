//! A worker that joins a coordinator brings its group along: stopped at each step, on each side.

use crate::world::{ID, Life, key};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    time::{Duration, Instant},
};
use vendetta_group_host::{Bringer, Error, Joined, Message};
use vendetta_message_log::{NewFile, Row};
use vendetta_protocol::{
    rpc::{
        group_chats::{AskIs, OutOfUse},
        group_joining::{GROUP_BRING, GROUP_HAND_OVER},
    },
    worker_key,
};

/// The id by which the coordinator knows the worker.
const WORKER: &str = "00000000000000b1";

/// Where the link ends: at the step of this number, before that is done or after.
#[derive(Clone, Copy, Debug)]
struct Stop {
    step: usize,
    done: bool,
}

struct Pair {
    worker: Life,
    coordinator: Life,
}

/// The link between them.
struct Road<'a> {
    pair: &'a Pair,
    stop: Option<Stop>,
    steps: RefCell<Vec<&'static str>>,
    cut: Cell<bool>,
    files: RefCell<HashMap<String, Vec<u8>>>,
    /// The group's file is of a later version than the coordinator.
    is_newer: bool,
    /// What the coordinator answers instead.
    refuses: Option<&'static str>,
}

impl Road<'_> {
    fn step<T>(
        &self,
        name: &'static str,
        act: impl FnOnce() -> Result<T, String>,
    ) -> Result<T, String> {
        let away = || Err("group_away: no link".to_owned());
        if self.cut.get() {
            return away();
        }
        let step = self.steps.borrow().len();
        self.steps.borrow_mut().push(name);
        match self.stop.filter(|stop| stop.step == step) {
            None => act(),
            Some(stop) => {
                self.cut.set(true);
                if stop.done {
                    act().unwrap_or_else(|error| panic!("{name}: {error}"));
                }
                away()
            }
        }
    }

    fn answer(&self, method: &str, mut params: Value) -> Result<Value, String> {
        if let Some(refuses) = self.refuses {
            return Err(refuses.into());
        }
        if method == "group_attach" {
            let file = &params["file"];
            let mut files = self.files.borrow_mut();
            let path = match file["upload"].as_str() {
                Some(path) => path.to_owned(),
                None => format!("/staged/{}", files.len()),
            };
            let bytes = files.entry(path.clone()).or_default();
            assert_eq!(file["offset"], bytes.len());
            bytes.extend(STANDARD.decode(file["data"].as_str().unwrap()).unwrap());
            let whole = file["size"] == bytes.len();
            return Ok(json!({"id": "", "upload": path, "path": whole.then_some(path.clone())}));
        }
        if self.is_newer && params["file"].is_object() {
            params["file"]["later"] = json!(1);
        }
        let to = &self.pair.coordinator;
        let came = to.ask(|groups| match method {
            GROUP_BRING => {
                let asked = serde_json::from_value(params).unwrap();
                let brought = groups.bring(&asked, |row| {
                    let files = self.files.borrow();
                    let file =
                        |file: &vendetta_protocol::rpc::group_joining::BroughtFile| NewFile {
                            bytes: files[&file.path].clone(),
                            media_type: file.media_type.clone(),
                        };
                    Ok(row.files.iter().map(file).collect())
                });
                brought.map(|brought| json!(brought))
            }
            GROUP_HAND_OVER => {
                let asked = serde_json::from_value(params).unwrap();
                groups.take(&asked).map(|taken| json!(taken))
            }
            _ => panic!("{method}"),
        });
        came.map_err(|error| error.to_string())
    }
}

impl Joined for &Road<'_> {
    fn reached(&self) -> Option<String> {
        (!self.cut.get()).then(|| WORKER.to_owned())
    }

    fn ask(&self, method: &'static str, params: Value) -> Result<Value, String> {
        self.step(method, || self.answer(method, params))
    }

    fn hand_members(&self, _: &str, worker: &str) -> Result<(), String> {
        self.step("members", || {
            self.pair.worker.shared.0.lock().unwrap().keeper = Some(worker.into());
            Ok(())
        })
    }

    fn end_members(&self, _: &str) -> Result<(), String> {
        self.step("end", || {
            let mut world = self.pair.worker.shared.0.lock().unwrap();
            world
                .agents
                .values_mut()
                .for_each(|agent| agent.member = None);
            Ok(())
        })
    }
}

impl Pair {
    /// A worker that joined with a group in which Api answered, Web works and a file was sent.
    fn new() -> Self {
        let worker = Life::group_of(&["Api", "Web"]);
        let message = Message {
            client_id: "one".into(),
            text: "@Api go".into(),
            re: None,
            files: vec![NewFile {
                bytes: b"a file".to_vec(),
                media_type: "text/plain".into(),
            }],
        };
        worker.ask(|groups| groups.send(ID, message)).unwrap();
        worker.asked("Api", 1);
        worker.replies("Api", "Done.");
        worker.until_group(|group| group.asks[0].state == AskIs::Answered);
        worker.try_send("two", "@Web look").unwrap();
        worker.asked("Web", 1);
        worker.until_group(|group| {
            let mut asks = group.asks.iter();
            asks.any(|ask| ask.state == AskIs::Given)
        });
        worker.shared.0.lock().unwrap().elsewhere = true;
        let coordinator = Life::of(&[]);
        coordinator.shared.0.lock().unwrap().worker =
            Some((worker.shared.clone(), worker.folder.path().join("groups")));
        Self {
            worker,
            coordinator,
        }
    }

    fn road(&self, stop: Option<Stop>) -> Road<'_> {
        Road {
            pair: self,
            stop,
            steps: RefCell::default(),
            cut: Cell::new(false),
            files: RefCell::default(),
            is_newer: false,
            refuses: None,
        }
    }

    /// One link until it ends or nothing is left: the steps it made, and whether it was cut.
    fn links(&self, stop: Option<Stop>) -> (Vec<&'static str>, bool) {
        let road = self.road(stop);
        self.worker.instance.run(|| {
            let mut bringer = Bringer::new(&road);
            let limit = Instant::now() + Duration::from_secs(20);
            while let Some(rest) = bringer.pass(&self.worker.groups) {
                assert!(
                    Instant::now() < limit,
                    "never over: {:?}",
                    road.steps.borrow()
                );
                assert!(rest < Duration::from_secs(60), "it rests");
                std::thread::sleep(rest);
            }
        });
        let cut = road.cut.get();
        (road.steps.into_inner(), cut)
    }

    /// Every stop there is, on the way of a group that goes over whole.
    fn stops() -> Vec<Stop> {
        let (steps, _) = Self::new().links(None);
        let expected = [
            GROUP_BRING,
            "group_attach",
            GROUP_BRING,
            GROUP_BRING,
            "members",
            GROUP_HAND_OVER,
        ];
        assert_eq!(steps, expected);
        let steps = 0..steps.len();
        steps
            .flat_map(|step| [false, true].map(|done| Stop { step, done }))
            .collect()
    }

    /// The coordinator tells the worker which groups there are, and that took it in.
    fn lists_its_groups(&self) {
        let lists = || self.coordinator.calls().get("group_kept").copied();
        let before = lists().unwrap_or(0);
        self.coordinator.groups.connected(WORKER);
        let is_over = |world: &crate::world::World| world.count("group_kept") > before;
        self.coordinator.until(is_over);
    }

    fn members(&self) -> Vec<Option<u64>> {
        let world = self.worker.shared.0.lock().unwrap();
        world.agents.values().map(|agent| agent.member).collect()
    }

    fn turns(&self, agent: &str) -> usize {
        let world = self.worker.shared.0.lock().unwrap();
        world.agents[&key(agent)].turns.len()
    }

    fn has_left(&self) {
        self.coordinator
            .shared
            .0
            .lock()
            .unwrap()
            .left
            .insert(WORKER.into());
        self.coordinator.groups.workers_left();
        // As `follow_keeper` does.
        let kept = self.worker.file().exists();
        {
            let mut world = self.worker.shared.0.lock().unwrap();
            world.elsewhere = false;
            if !kept && world.keeper.is_some() {
                world
                    .agents
                    .values_mut()
                    .for_each(|agent| agent.member = None);
            }
            world.keeper = None;
        }
        self.worker.groups.connected("");
    }

    fn files(&self) -> Vec<String> {
        let folder = std::fs::read_dir(self.worker.folder.path().join("groups")).unwrap();
        let names = folder.map(|entry| entry.unwrap().file_name().into_string().unwrap());
        names.collect()
    }
}

/// What a row is, but for the keys of agents in it.
type Plain = (Option<i64>, String, String, Vec<String>, Option<i64>);

fn plain(rows: Vec<Row>) -> Vec<Plain> {
    let numbers: HashMap<_, _> = rows.iter().map(|row| (row.key, row.n)).collect();
    let rows = rows.into_iter().map(|row| {
        let mut data = row.data.unwrap_or_default();
        for agent in ["Api", "Web"].map(key) {
            let there = worker_key(WORKER, &agent).unwrap();
            data = data.replace(&json!(there).to_string(), &json!(agent).to_string());
        }
        let source = row.source.unwrap().id;
        let files = row.files.into_iter().map(|file| file.hash).collect();
        (
            row.n,
            source,
            format!("{:?} {} {data}", row.kind, row.text),
            files,
            row.about.and_then(|about| numbers[&about]),
        )
    });
    rows.collect()
}

#[test]
fn a_group_goes_over_whole_whatever_stops_it_on_either_side() {
    for stop in Pair::stops() {
        for restarts in ["none", "worker", "coordinator"] {
            let at = format!("{stop:?}, {restarts} restarts");
            let mut pair = Pair::new();
            let before = plain(pair.worker.rows());
            assert!(before.iter().any(|row| row.4.is_some()), "one answers");
            pair.worker.ask(|groups| groups.mute(ID, true)).unwrap();
            assert!(pair.links(Some(stop)).1, "{at}");
            match restarts {
                "worker" => pair.worker.restarts(),
                "coordinator" => pair.coordinator.restarts(),
                _ => {}
            }
            // A list that lacks the group, or has it, ends no membership.
            pair.lists_its_groups();
            assert_eq!(pair.members(), [Some(1), Some(2)], "{at}");
            // Until it is over it is shown here, as on its way.
            let is_over = pair.worker.rows().is_empty();
            let here = pair.worker.groups.on_their_way(WORKER).unwrap();
            assert_eq!(here.len(), usize::from(!is_over), "{at}");
            for group in here {
                assert_eq!(group.title, "Release", "{at}");
                assert!(
                    matches!(group.out_of_use, Some(OutOfUse::Joining | OutOfUse::Log)),
                    "{at}"
                );
            }
            assert!(!pair.links(None).1);
            pair.lists_its_groups();
            assert_eq!(pair.members(), [Some(1), Some(2)], "{at}");

            assert_eq!(plain(pair.coordinator.rows()), before, "{at}");
            assert!(pair.worker.rows().is_empty(), "{at}");
            assert!(pair.files().is_empty(), "{at}: {:?}", pair.files());
            assert!(pair.worker.groups.list().unwrap().groups.is_empty());
            assert!(pair.coordinator.group().muted, "{at}");
            // One sent before, asked for again by the device that holds it, is the same row.
            let again = pair.coordinator.try_send("two", "@Web look").unwrap();
            assert_eq!(Some(again), before.last().unwrap().0, "{at}");

            pair.worker.with_turn("Web", |turn| {
                turn.state = "over";
                turn.reply = Some("Looked.".into());
            });
            pair.coordinator.groups.connected(WORKER);
            pair.coordinator
                .until_group(|group| group.asks.iter().all(|ask| ask.state == AskIs::Answered));
            assert_eq!(
                pair.coordinator.words(),
                ["@Api go", "Done.", "@Web look", "Looked."]
            );
            pair.coordinator.try_send("three", "@Api more").unwrap();
            pair.worker.asked("Api", 2);
            assert_eq!(pair.turns("Web"), 1, "{at}");
            assert!(
                pair.worker
                    .alerts()
                    .iter()
                    .all(|alert| !alert.contains("coordinator"))
            );
        }
    }
}

#[test]
fn a_worker_that_leaves_halfway_has_its_group_back_or_only_to_read() {
    for stop in Pair::stops() {
        for restarts in [false, true] {
            let at = format!("{stop:?}, restarts: {restarts}");
            let mut pair = Pair::new();
            let before = plain(pair.worker.rows());
            pair.links(Some(stop));
            pair.has_left();
            if restarts {
                pair.worker.restarts();
                pair.coordinator.restarts();
            }
            assert_eq!(plain(pair.worker.rows()), before, "{at}");
            let there = pair.coordinator.groups.list().unwrap().groups;
            let group = pair
                .worker
                .until_group(|group| group.out_of_use != Some(OutOfUse::Log));
            assert_eq!(group.title, "Release");
            let is_handed_over = stop.step == 5;
            if is_handed_over {
                assert_eq!(group.out_of_use, Some(OutOfUse::HandedOver), "{at}");
                assert_eq!(there.len(), usize::from(stop.done), "{at}");
                assert_eq!(pair.worker.try_send("three", "x"), Err(Error::Unusable));
                assert_eq!(pair.members(), [None, None], "{at}");
            } else {
                assert_eq!(group.out_of_use, None, "{at}");
                assert!(there.is_empty(), "{at}");
                pair.worker.replies("Web", "Looked.");
                pair.worker
                    .until_group(|group| group.asks.iter().all(|ask| ask.state == AskIs::Answered));
                assert_eq!(pair.turns("Web"), 1, "{at}");
            }
            if there.is_empty() {
                // Nothing of its rows stays there.
                let log = pair.coordinator.shared.0.lock().unwrap().log.clone();
                let limit = Instant::now() + Duration::from_secs(20);
                while !log
                    .as_ref()
                    .unwrap()
                    .lock()
                    .unwrap()
                    .chats()
                    .unwrap()
                    .is_empty()
                {
                    assert!(Instant::now() < limit, "{at}");
                    std::thread::sleep(Duration::from_millis(1));
                }
            } else {
                assert!(there[0].members.iter().all(|member| member.left), "{at}");
            }
            pair.worker.ask(|groups| groups.delete(ID)).unwrap();
            assert!(pair.files().is_empty(), "{at}");
        }
    }
}

/// They are the joining worker's still, and nobody else's of the same name.
#[test]
fn people_go_along_with_all_they_may_read_and_all_they_asked() {
    for stop in Pair::stops().into_iter().map(Some).chain([None]) {
        let pair = Pair::new();
        let here = {
            let mut world = pair.worker.shared.0.lock().unwrap();
            world.elsewhere = false;
            world.people.insert("ana".into(), 5_000);
            drop(world);
            pair.worker.person("", "ana", 5_000)
        };
        pair.worker
            .ask(|groups| groups.add_person(ID, ("", "ana"), None, false))
            .unwrap();
        let asks = |life: &Life, who| {
            life.ask(|groups| groups.person_send(who, ID, life.message("hers", "@Api and me?")))
        };
        let n = asks(&pair.worker, &here).unwrap();
        pair.worker.asked("Api", 2);
        pair.worker.until_group(|group| {
            let mut asks = group.asks.iter();
            asks.any(|ask| ask.row == n && ask.state == AskIs::Given)
        });
        let before = pair.worker.ask(|groups| groups.person_groups(&here));
        pair.worker.shared.0.lock().unwrap().elsewhere = true;
        pair.links(stop);
        pair.links(None);

        let there = pair.coordinator.person(WORKER, "ana", 5_000);
        let after = pair.coordinator.ask(|groups| groups.person_groups(&there));
        assert_eq!(after, before, "{stop:?}");
        assert_eq!(after.unwrap().groups[0].asks.len(), 1);
        assert_eq!(asks(&pair.coordinator, &there), Ok(n), "sent again");
        for other in [
            here,
            pair.coordinator.person("00000000000000b2", "ana", 5_000),
            pair.coordinator.person(WORKER, "ana", 9_000),
        ] {
            let groups = pair.coordinator.ask(|groups| groups.person_groups(&other));
            assert!(groups.unwrap().groups.is_empty(), "{other:?}");
        }
        let person = pair.coordinator.group().people[0].clone();
        assert_eq!((&*person.worker, &*person.person), (WORKER, "ana"));
        // The worker goes, and its people with it.
        pair.has_left();
        pair.coordinator.until_group(|group| group.people[0].left);
    }
}

#[test]
fn a_group_that_was_deleted_there_meanwhile_stays_deleted() {
    for lists in [false, true] {
        let pair = Pair::new();
        let (step, done) = (5, true);
        assert!(pair.links(Some(Stop { step, done })).1);
        pair.coordinator.ask(|groups| groups.delete(ID)).unwrap();
        if lists {
            pair.lists_its_groups();
        }
        let (steps, _) = pair.links(None);
        assert_eq!(steps.last(), Some(&"end"), "{steps:?}");
        assert_eq!(pair.members(), [None, None]);
        assert!(pair.files().is_empty() && pair.worker.rows().is_empty());
        assert!(pair.coordinator.groups.list().unwrap().groups.is_empty());
    }
}

#[test]
fn what_does_not_go_rests_whole_and_the_owner_is_told_once() {
    for (refuses, why) in [
        (
            "group_off: Group chats are switched off on the coordinator",
            "group chats are switched off on the coordinator",
        ),
        (
            "group_off: The coordinator needs an update to keep group chats",
            "the coordinator needs an update",
        ),
        ("no_room", "the coordinator's disk is almost full"),
        ("newer", "the coordinator can't read it"),
    ] {
        let mut pair = Pair::new();
        let (rows, file) = (
            plain(pair.worker.rows()),
            std::fs::read(pair.worker.file()).unwrap(),
        );
        let told = format!("It can't go to the coordinator: {why}. It rests on this computer.");
        if refuses == "no_room" {
            pair.coordinator.opens_log(u64::MAX / 4);
        }
        for _ in 0..2 {
            for _ in 0..2 {
                let mut road = pair.road(None);
                road.is_newer = refuses == "newer";
                road.refuses = Some(refuses).filter(|refuses| refuses.contains(':'));
                let rest = pair
                    .worker
                    .instance
                    .run(|| Bringer::new(&road).pass(&pair.worker.groups));
                assert_eq!(rest, Some(Duration::from_secs(600)));
                assert_eq!(*road.steps.borrow(), [GROUP_BRING], "no file was sent");
            }
            let shown = pair.worker.groups.on_their_way(WORKER).unwrap();
            assert_eq!(shown[0].out_of_use, Some(OutOfUse::Joining));
            assert_eq!(shown[0].rests.as_ref(), Some(&told));
            pair.worker.restarts();
        }
        let alerts = pair.worker.alerts();
        let about = alerts.iter().filter(|alert| alert.contains("coordinator"));
        assert_eq!(about.collect::<Vec<_>>(), [&told]);
        assert_eq!(plain(pair.worker.rows()), rows);
        assert_eq!(std::fs::read(pair.worker.file()).unwrap(), file);
        assert_eq!(pair.members(), [Some(1), Some(2)]);

        pair.coordinator.opens_log(0);
        // Its first call is answered, the next one not: it goes on, and says so no more.
        let mut road = pair.road(Some(Stop {
            step: 1,
            done: true,
        }));
        road.is_newer = false;
        (pair.worker.instance).run(|| Bringer::new(&road).pass(&pair.worker.groups));
        drop(road);
        let shown = pair.worker.groups.on_their_way(WORKER).unwrap();
        assert_eq!((shown.len(), shown[0].rests.as_ref()), (1, None), "{why}");
        pair.links(None);
        assert!(pair.files().is_empty());
        assert_eq!(plain(pair.coordinator.rows()), rows);
    }
}

/// As on a computer set up from a copy of another's disk.
#[test]
fn a_copy_of_a_group_the_coordinator_has_stays_and_the_owner_is_told_once() {
    let first = Pair::new();
    first.links(None);
    let Pair { worker, .. } = Pair::new();
    worker.try_send("own", "Said since").unwrap();
    let there = plain(first.coordinator.rows());
    let (rows, file) = (plain(worker.rows()), std::fs::read(worker.file()).unwrap());
    let mut copy = Pair {
        worker,
        coordinator: first.coordinator,
    };
    for _ in 0..2 {
        let road = copy.road(None);
        let pass = || Bringer::new(&road).pass(&copy.worker.groups);
        let rest = copy.worker.instance.run(pass);
        assert_eq!(rest, Some(Duration::from_secs(600)));
        assert_eq!(*road.steps.borrow(), [GROUP_BRING]);
        // The one of that id is the coordinator's.
        assert!(copy.worker.groups.on_their_way(WORKER).unwrap().is_empty());
        copy.worker.restarts();
    }
    assert_eq!(plain(copy.worker.rows()), rows);
    assert_eq!(std::fs::read(copy.worker.file()).unwrap(), file);
    assert_eq!(plain(copy.coordinator.rows()), there);
    let told = "It can't go to the coordinator: the coordinator has this group already. \
                It rests on this computer.";
    let alerts = copy.worker.alerts();
    let about = alerts.iter().filter(|alert| alert.contains("coordinator"));
    assert_eq!(about.collect::<Vec<_>>(), [told]);
}

#[test]
fn a_copy_that_cannot_be_read_keeps_no_call_from_the_coordinators_group() {
    let first = Pair::new();
    first.links(None);
    let Pair { worker, .. } = Pair::new();
    let there = plain(first.coordinator.rows());
    let mut copy = Pair {
        worker,
        coordinator: first.coordinator,
    };
    let whole = std::fs::read(copy.worker.file()).unwrap();
    let on_its_way = |pair: &Pair| pair.worker.groups.on_their_way(WORKER).unwrap().len();
    for unread in ["damaged", "newer", "rows missing"] {
        copy.worker.dies();
        let file = match unread {
            "damaged" => b"{".to_vec(),
            "newer" => br#"{"version": 99}"#.to_vec(),
            _ => whole.clone(),
        };
        std::fs::write(copy.worker.file(), &file).unwrap();
        if unread == "rows missing" {
            let folder = copy.worker.folder.path();
            std::fs::rename(folder.join("log"), folder.join("lost")).unwrap();
        }
        copy.worker.lives();
        let pass = |refuses| {
            let mut road = copy.road(None);
            road.refuses = refuses;
            let pass = || Bringer::new(&road).pass(&copy.worker.groups);
            let rest = copy.worker.instance.run(pass);
            (rest, road.steps.into_inner())
        };
        assert_eq!(on_its_way(&copy), 1, "{unread}: nobody knows yet");
        let rests = (Some(Duration::from_secs(600)), vec![GROUP_BRING]);
        assert_eq!(pass(None), rests, "{unread}");
        assert_eq!(on_its_way(&copy), 0, "{unread}");
        // One link that fails makes it no news.
        assert_ne!(pass(Some("group_failed: Not now")).0, rests.0, "{unread}");
        assert_eq!(on_its_way(&copy), 0, "{unread}");
        assert_eq!(std::fs::read(copy.worker.file()).unwrap(), file, "{unread}");
        assert_eq!(plain(copy.coordinator.rows()), there, "{unread}");
    }
}

/// The disk can only be read, say.
#[test]
fn a_group_that_cannot_be_noted_stays_whole_and_pauses_between_tries() {
    let pair = Pair::new();
    let note = pair.worker.file();
    let note = note.with_file_name(format!("{ID}.{WORKER}.over"));
    std::fs::create_dir(&note).unwrap();
    let changes = || pair.worker.shared.0.lock().unwrap().changes;
    let road = pair.road(None);
    pair.worker.instance.run(|| {
        let mut bringer = Bringer::new(&road);
        let mut last = Duration::ZERO;
        for _ in 0..4 {
            let before = changes();
            let rest = bringer
                .pass(&pair.worker.groups)
                .expect("it is tried again");
            assert!(rest > last, "{rest:?} after {last:?}");
            assert_eq!(changes(), before, "a change has it tried at once");
            last = rest;
        }
    });
    assert!(!road.steps.borrow().contains(&GROUP_HAND_OVER));
    let here = pair.worker.groups.on_their_way(WORKER).unwrap();
    assert_eq!(here[0].out_of_use, Some(OutOfUse::Joining));
    assert_eq!(here[0].members.len(), 2);
    std::fs::remove_dir(&note).unwrap();
    let before = plain(pair.worker.rows());
    pair.links(None);
    assert_eq!(plain(pair.coordinator.rows()), before);
    assert!(pair.files().is_empty());
}

#[test]
fn one_that_is_damaged_keeps_no_other_back() {
    let mut pair = Pair::new();
    pair.worker.dies();
    let other = "0000000000000001";
    let damaged = pair.worker.file().with_file_name(format!("{other}.json"));
    std::fs::write(&damaged, "{").unwrap();
    pair.worker.lives();
    let road = pair.road(None);
    pair.worker.instance.run(|| {
        let mut bringer = Bringer::new(&road);
        // The group's own stands behind it, and is over all the same.
        while bringer.pass(&pair.worker.groups) != Some(Duration::from_secs(600)) {}
    });
    assert!(!pair.worker.file().exists() && damaged.exists());
    assert_eq!(pair.coordinator.group().members.len(), 2);
    let alerts = pair.worker.alerts();
    assert!(
        alerts
            .iter()
            .any(|alert| alert.contains("its file is damaged"))
    );
    // Asked for, it left nothing there.
    let log = pair.coordinator.shared.0.lock().unwrap().log.clone();
    let joining = log.unwrap().lock().unwrap().chat_of("group-joining", other);
    assert!(joining.unwrap().is_none());
}
