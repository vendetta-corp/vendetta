//! Who a group's keeper is, where its members work, and what stands between a
//! call and another group's agent, without an agent or a worker.

use super::*;
use vendetta_agents::agents::prompts;
use vendetta_people::people::sandboxes::projects::{self, Entry, Origin};

const A: &str = "00112233aabbccdd";
const B: &str = "ddccbbaa33221100";

fn stamp(made: bool) -> Stamp {
    Stamp {
        caller: A.into(),
        worker: B.into(),
        made,
    }
}

fn own_keeper() -> Keeper {
    Keeper {
        id: None,
        stamp: None,
    }
}

fn keeper_on_a(made: bool) -> Keeper {
    Keeper {
        id: Some(A.into()),
        stamp: Some(stamp(made)),
    }
}

fn member(place: Place) -> Member {
    Member {
        group: "g".into(),
        no: 1,
        place,
    }
}

fn sandbox(worker: Option<&str>, created_ms: i64) -> Place {
    Place::Sandbox {
        worker: worker.map(str::to_owned),
        name: "shop".into(),
        created_ms,
    }
}

fn project(origin: Origin) -> Entry {
    Entry {
        repo: "/srv/shop".into(),
        memory: None,
        origin,
        created_ms: 5,
        url: None,
        creating: false,
        on_host: None,
        tags: Vec::new(),
        clone: None,
        runtime: None,
        cpus: None,
        disk: None,
    }
}

/// Runs `test` with a state folder of its own, sandbox `shop` made at 5 in it
/// and `lent` another host's.
fn with_sandboxes(name: &str, test: impl FnOnce(&std::path::Path)) {
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let instance = vendetta_instance::Instance::new(name);
    instance.set_var("XDG_STATE_HOME", dir.path());
    instance.run(|| {
        let state = vendetta_protocol_rt::state_directory();
        projects::update(&state, |projects| {
            for (name, origin) in [("shop", Origin::Clone), ("lent", Origin::Attached)] {
                projects.insert(name.into(), project(origin));
            }
            Ok(())
        })
        .unwrap();
        test(&state);
    });
}

/// Rows 30 and 34: only the owner's own workers ask, whichever way a call came.
#[test]
fn a_keeper_is_this_worker_a_sandboxes_host_or_whom_the_coordinator_says() {
    vendetta_layers_testing::serve();
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let host =
        vendetta_agents::terminals::terminal::open(Some(dir.path().join("no-tmux"))).unwrap();
    let control = || Control::new(host.clone());
    let link = |owner, stamp| {
        control()
            .peer(1)
            .coordinator_link(true)
            .linked_owner(owner)
            .group_stamp(stamp)
    };
    let mut person = control();
    let of = prompts::Origin::of(prompts::OriginKind::Person, Some("Ada".into()));
    person.speak_for(Some(of));
    for (who, control, keeper) in [
        ("the worker itself", control(), Some(own_keeper())),
        (
            "a sandbox's host",
            control().peer(1).sandbox_link(true),
            Some(own_keeper()),
        ),
        (
            "the owner's worker",
            link(true, Some(stamp(false))),
            Some(keeper_on_a(false)),
        ),
        (
            "a coordinator that does not say who",
            link(true, None),
            None,
        ),
        ("a made host", link(false, Some(stamp(false))), None),
        ("a program on the socket", control().peer(1), None),
        ("a plugin", control().peer(1).supervised(|| true), None),
        ("a person's link", control().without_peers(), None),
        ("a link to the sandboxes", control().sandboxes_only(), None),
        ("a call for a person", person, None),
    ] {
        let asked = control.keeper("group_leave");
        if let Err(error) = &asked {
            assert!(error.to_string().starts_with("owner_only:"), "{error}");
        }
        assert_eq!(asked.ok(), keeper, "{who}");
    }
}

/// Rows 26, 38 and 39: one place a group, by the host's word.
#[test]
fn an_agent_works_in_one_place_and_no_call_for_another_reaches_it() {
    with_sandboxes("group-places", |state| {
        let agent = "claude:conversation";
        let inside = vendetta_protocol::sandbox_key(
            "shop",
            &vendetta_protocol::conversation_key("boot", "claude", 7, "11", "s1"),
        )
        .unwrap();
        let of = |keeper: &Keeper, key: &str| keeper.place_of(key).unwrap();
        assert_eq!(of(&own_keeper(), agent), Ok(Place::Own {}));
        assert_eq!(of(&keeper_on_a(false), agent), Ok(Place::Own {}));
        // The coordinator's word alone makes it a host Vendetta made.
        assert_eq!(
            of(&keeper_on_a(true), agent),
            Ok(Place::Host { worker: None })
        );
        assert_eq!(of(&own_keeper(), &inside), Ok(sandbox(None, 5)));

        // As each keeper names it: this worker's sandbox is `B`'s to `A`.
        let here = |keeper: &Keeper, key: &str, place: Place| {
            let within = keeper.within(key, &member(place)).unwrap();
            within.map(|sandboxed| sandboxed.map(|(name, _)| name.to_owned()))
        };
        let shop = Some("shop".to_owned());
        assert_eq!(
            here(&own_keeper(), &inside, sandbox(None, 5)),
            Ok(shop.clone())
        );
        let remote = keeper_on_a(false);
        assert_eq!(here(&remote, &inside, sandbox(Some(B), 5)), Ok(shop));
        assert_eq!(here(&remote, agent, Place::Own {}), Ok(None));
        for (key, place) in [
            // `A`'s own sandbox of that name, and one made before this one.
            (inside.as_str(), sandbox(None, 5)),
            (&inside, sandbox(Some(B), 4)),
            (&inside, Place::Own {}),
            (agent, sandbox(Some(B), 5)),
            (agent, Place::Host { worker: None }),
        ] {
            assert_eq!(here(&remote, key, place), Err(Why::Place), "{key}");
        }

        // Removed it is gone, and another host's says nothing of its place.
        for (name, why) in [("gone", Why::Gone), ("lent", Why::Place)] {
            let key = vendetta_protocol::sandbox_key(name, sandbox_identity(&inside).unwrap().1);
            let key = key.unwrap();
            assert_eq!(here(&own_keeper(), &key, sandbox(None, 5)), Err(why));
        }
        // What cannot be read refuses nothing.
        std::fs::write(state.join("sandboxes/projects.json"), "{").unwrap();
        own_keeper().place_of(&inside).unwrap_err();
    });
}

/// Rows 23 and 32: a number stands for one membership of one keeper's group.
#[test]
fn a_call_finds_its_own_groups_member_and_no_other() {
    let joined = Membership {
        group: "g".into(),
        no: 1,
        keeper: Some(A.into()),
        place: Place::Own {},
        sandbox: None,
        conversation: "c1".into(),
        process: String::new(),
        before: Vec::new(),
    };
    let inside = Membership {
        no: 2,
        place: sandbox(None, 5),
        sandbox: Some("shop".into()),
        ..joined.clone()
    };
    let mut groups = Groups::default();
    groups.join(joined).unwrap();
    groups.join(inside).unwrap();
    let keeper = keeper_on_a(false);
    let number = |no, place| Member {
        no,
        ..member(place)
    };
    let finds = |keeper: &Keeper, member: &Member, sandbox| {
        keeper
            .member(&groups, member, sandbox)
            .map(|found| found.no)
    };
    assert_eq!(finds(&keeper, &number(1, Place::Own {}), None), Some(1));
    let within = number(2, sandbox(Some(B), 5));
    assert_eq!(finds(&keeper, &within, Some("shop")), Some(2));
    // Another keeper's group of that name.
    assert_eq!(finds(&own_keeper(), &number(1, Place::Own {}), None), None);
    // A sandbox's member by its number, as this worker's own agent, or in
    // another sandbox or an older one of that name.
    assert_eq!(finds(&keeper, &number(2, Place::Own {}), None), None);
    assert_eq!(finds(&keeper, &within, None), None);
    assert_eq!(finds(&keeper, &within, Some("other")), None);
    let older = number(2, sandbox(Some(B), 4));
    assert_eq!(finds(&keeper, &older, Some("shop")), None);
    assert_eq!(finds(&keeper, &number(3, Place::Own {}), None), None);
}

/// Row 32: a call for a turn, or an agent, waits for the one before it.
#[test]
fn a_lane_holds_one_call_at_a_time() {
    vendetta_instance::Instance::new("group-lanes").run(|| {
        let lanes = LANES.instance_value();
        let first = lanes.enter("turn a".into()).unwrap();
        assert!(lanes.busy("turn a") && !lanes.busy("turn b"));
        let other = lanes.enter("turn b".into()).unwrap();
        let waits = vendetta_instance::spawn(move || {
            LANES.instance_value().enter("turn a".into()).map(drop)
        });
        assert!(lanes.busy("turn a"));
        drop(first);
        waits.join().unwrap().unwrap();
        drop(other);
        assert!(!lanes.busy("turn a") && !lanes.busy("turn b"));
    });
}

/// Row 19: a restarted agent is given its turn's prompt again, quiet as the
/// first time, whether or not that can be saved; a stopped turn's never.
#[test]
fn a_turns_prompt_goes_again_unless_it_was_stopped() {
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let instance = vendetta_instance::Instance::new("group-again");
    instance.set_var("XDG_STATE_HOME", dir.path());
    instance.run(|| {
        let (goes, stopped) = ("00000000000000aa", "00000000000000bb");
        let turn = |id: &str, conversation: &str, stopped| Turn {
            stopped,
            conversation: conversation.into(),
            ..Turn::new(id, &member(Place::Own {}), State::Taken)
        };
        group_members::update(|groups| {
            groups.claim(turn(goes, "c1", false))?;
            groups.claim(turn(stopped, "c2", true))
        })
        .unwrap();
        // Nothing can be saved from here on.
        let lock = vendetta_protocol_rt::state_directory().join("group-members.lock");
        std::fs::rename(&lock, lock.with_extension("old")).unwrap();
        std::fs::create_dir(&lock).unwrap();
        group_members::update(|_| Ok(())).unwrap_err();
        let prompt = |id: &str| format!("Vendetta group \"Plan\" (turn {id}).\n[{id} end]");
        sent_again(&prompt(goes)).unwrap();
        assert_eq!(relay::standing("c1", goes), relay::Standing::Runs);
        sent_again(&prompt(stopped)).unwrap_err();
        assert_eq!(relay::standing("c2", stopped), relay::Standing::Over);
        // One no record knows, and what is no group's prompt.
        sent_again(&prompt("00000000000000cc")).unwrap_err();
        sent_again("Go on").unwrap_err();
    });
}
