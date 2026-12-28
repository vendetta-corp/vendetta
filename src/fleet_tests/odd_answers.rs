//! What a worker makes of another's answers of odd shapes: every method that
//! crosses to another worker (`vendetta_protocol::reach`), answered by a made
//! host with values its type (`vendetta_protocol::schema`) does not have. No
//! answer panics, which would end the worker, or hides another worker's
//! entries. A method added to the table is asked here too.

use super::*;
use std::collections::{HashMap, HashSet};
use vendetta_protocol::reach::{Reach, of_agents, reach};

/// Every panic of this process, by where.
static PANICS: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn note_panics() {
    let report = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        PANICS.lock().unwrap().push(info.to_string());
        report(info);
    }));
}

/// No panic yet, or this test ends with those there were.
fn no_panic(during: &str) {
    let panics = std::mem::take(&mut *PANICS.lock().unwrap());
    assert!(panics.is_empty(), "{during}: {}", panics.join("; "));
}

/// The values put where a type has another.
fn odd() -> Vec<Value> {
    let two_bytes_a_mark = "\u{2026}é\u{fdd1}";
    vec![
        json!(null),
        json!(i64::MIN),
        json!(u64::MAX),
        json!(1e300),
        json!(""),
        json!(two_bytes_a_mark),
        json!([1]),
        json!({}),
        json!(true),
    ]
}

/// The control methods' types.
struct Types(Value);

impl Types {
    fn resolved<'a>(&'a self, mut schema: &'a Value) -> &'a Value {
        loop {
            schema = if let Some(path) = schema["$ref"].as_str() {
                let name = path.rsplit('/').next().unwrap();
                &self.0["components"]["schemas"][name]
            } else if let Some(only) = ["anyOf", "oneOf", "allOf"].iter().find_map(|key| {
                (schema[*key].as_array()?.iter()).find(|choice| choice["type"] != "null")
            }) {
                only
            } else {
                return schema;
            };
        }
    }

    fn result(&self, method: &str) -> &Value {
        let methods = self.0["methods"].as_array().unwrap();
        let method = methods.iter().find(|entry| entry["name"] == method);
        self.resolved(&method.unwrap()["result"]["schema"])
    }

    /// A value of `schema`'s, every field given, `keys` for those that name an agent.
    fn example(&self, schema: &Value, field: &str, keys: &Keys, levels: usize) -> Value {
        match field {
            "conversation_key" => return json!(keys.conversation),
            "process_key" => return json!(keys.process),
            "provider" => return json!("claude"),
            _ => {}
        }
        let schema = self.resolved(schema);
        if let Some(value) = schema.get("const") {
            return value.clone();
        }
        if let Some(value) = schema["enum"].as_array().and_then(|values| values.first()) {
            return value.clone();
        }
        let is = |kind: &str| {
            schema["type"] == kind
                || (schema["type"].as_array()).is_some_and(|kinds| kinds.contains(&json!(kind)))
        };
        if let Some(fields) = schema["properties"].as_object() {
            let required = schema["required"].as_array().cloned().unwrap_or_default();
            let given = (fields.iter())
                .filter(|(name, _)| levels > 0 || required.contains(&json!(name)))
                .map(|(name, field)| {
                    let levels = levels.saturating_sub(1);
                    (name.clone(), self.example(field, name, keys, levels))
                });
            return Value::Object(given.collect());
        }
        if is("array") {
            return match levels {
                0 => json!([]),
                _ => json!([self.example(&schema["items"], "", keys, levels - 1)]),
            };
        }
        if is("string") {
            json!("x")
        } else if is("integer") || is("number") {
            json!(1)
        } else if is("boolean") {
            json!(false)
        } else if is("object") {
            json!({})
        } else {
            json!(null)
        }
    }
}

struct Keys {
    process: String,
    conversation: String,
}

/// A stand-in's agent, by its own keys and as `worker`'s.
fn keys(worker: Option<&str>) -> Keys {
    let wrapped = |key: String| match worker {
        Some(worker) => vendetta_protocol::worker_key(worker, &key).unwrap(),
        None => key,
    };
    Keys {
        process: wrapped(vendetta_protocol::process_key("boot", "claude", 7, "11")),
        conversation: wrapped(vendetta_protocol::conversation_key(
            "boot", "claude", 7, "11", "own",
        )),
    }
}

/// `value` with each field at any depth, one at a time, `odd` instead.
fn each_field(value: &Value, odd: &Value) -> Vec<Value> {
    let within = |inner: &Value, put: &dyn Fn(&mut Value, Value)| {
        let mut all = vec![{
            let mut whole = value.clone();
            put(&mut whole, odd.clone());
            whole
        }];
        for inner in each_field(inner, odd) {
            let mut whole = value.clone();
            put(&mut whole, inner);
            all.push(whole);
        }
        all
    };
    match value {
        Value::Object(map) => (map.iter())
            .flat_map(|(name, inner)| within(inner, &|whole, inner| whole[name] = inner))
            .collect(),
        Value::Array(items) => (items.iter().enumerate())
            .flat_map(|(at, inner)| within(inner, &|whole, inner| whole[at] = inner))
            .collect(),
        _ => Vec::new(),
    }
}

/// `good`, an answer, made odd: `true` for one whose lists still hold their
/// good entries.
fn answers(good: &Value) -> Vec<(bool, Value)> {
    let fields = |change: &dyn Fn(&Value) -> Value| {
        let fields = good.as_object().into_iter().flatten();
        Value::Object(fields.map(|(k, v)| (k.clone(), change(v))).collect())
    };
    let mut all = vec![(false, json!({}))];
    for odd in &self::odd() {
        all.push((false, odd.clone()));
        all.push((false, fields(&|_| odd.clone())));
        all.push((
            true,
            fields(
                &|field| match field.as_array().and_then(|list| list.first()) {
                    Some(entry) => [entry.clone()]
                        .into_iter()
                        .chain(self::odd())
                        .chain(each_field(entry, odd))
                        .collect(),
                    None => odd.clone(),
                },
            ),
        ));
    }
    all
}

/// The listings whose entries are of agents, and where they are.
const LISTS: &[(&str, &str)] = &[
    ("list_agents", "agents"),
    ("list_history", "entries"),
    ("overview", "attention"),
    ("alerts", "alerts"),
    ("live", "activities"),
];

#[test]
fn no_answer_of_another_workers_ends_this_one_or_hides_the_rest() {
    timers(&[("COORDINATOR_POLL", "100")]);
    let coordinator = Coordinator::start("");
    let a = Worker::start("a", "");
    a.join(&coordinator, "a");
    note_panics();
    let types = Arc::new(Types(vendetta_protocol::schema::control()));
    let good = {
        let types = types.clone();
        move |method: &str| types.example(types.result(method), "", &keys(None), 5)
    };
    let maker = StandIn::join(&coordinator, "maker");
    let maker_link = maker.link(&coordinator, {
        let good = good.clone();
        Arc::new(move |method, _| Ok(good(method)))
    });
    let lab = contained::made(&coordinator, &maker, &maker_link, "lab");
    // What it answers instead, by method: `None` stands for every method.
    type Says = Box<dyn Fn(&str) -> Option<Value> + Send>;
    let says: Arc<Mutex<Says>> = Arc::new(Mutex::new(Box::new(|_| None)));
    let asked: Arc<Mutex<HashSet<String>>> = Arc::default();
    let lab_link = lab.link(&coordinator, {
        let (says, asked, good) = (says.clone(), asked.clone(), good.clone());
        Arc::new(move |method, _| {
            asked.lock().unwrap().insert(method.to_owned());
            let said = says.lock().unwrap()(method);
            Ok(said.unwrap_or_else(|| good(method)))
        })
    });
    let (of_lab, of_maker) = (keys(Some(&lab.id)), keys(Some(&maker.id)));
    wait(
        || "both stand-ins' agents are listed".into(),
        || {
            let listed = a.owner("list_agents", json!({})).to_string();
            let both = [&of_lab, &of_maker].map(|of| listed.contains(&of.conversation));
            (both == [true, true]).then_some(())
        },
    );

    let odd: Arc<HashMap<String, Vec<(bool, Value)>>> = Arc::new(
        (vendetta_protocol::schema::methods().into_iter())
            .map(|method| {
                let mut answers = answers(&good(method));
                // Projects of its own, each another: one listed already only adds its places.
                for (_, answer) in answers.iter_mut().filter(|_| method == "list_projects") {
                    let projects = answer.get_mut("projects").and_then(Value::as_array_mut);
                    for (at, project) in projects.into_iter().flatten().enumerate() {
                        if project["id"] == "x" {
                            project["id"] = json!(format!("p{at}"));
                        }
                    }
                }
                // One that says it is partial is held back: `starting_lists` has that.
                for (_, answer) in &mut answers {
                    if answer["partial"] == true {
                        answer.as_object_mut().unwrap().remove("partial");
                    }
                }
                (method.to_owned(), answers)
            })
            .collect(),
    );
    let rounds = odd["list_agents"].len();
    // One call at a time each.
    let owners: Vec<_> = (0..8).map(|_| a.0.owner()).collect();
    let all = |calls: &[(&'static str, Value)]| -> HashMap<&'static str, Result<Value>> {
        thread::scope(|scope| {
            let part = calls.len().div_ceil(owners.len());
            let asked: Vec<_> = (calls.chunks(part).zip(&owners))
                .map(|(calls, owner)| {
                    let call = |(method, args): &(&'static str, Value)| {
                        (*method, a.0.as_agent(owner, method, args.clone()))
                    };
                    scope.spawn(move || calls.iter().map(call).collect::<Vec<_>>())
                })
                .collect();
            (asked.into_iter())
                .flat_map(|asked| asked.join().unwrap())
                .collect()
        })
    };

    // Every call that names one of its agents, its own answer odd.
    let calls: Vec<(&str, Value)> = of_agents()
        .map(|(method, names, _)| {
            let names = if names.contains(&"id") {
                &["id"]
            } else {
                names
            };
            let mut args = reach::naming(method, names, &of_lab.conversation);
            if args["agents"].is_array() {
                // Asked of both, whose answers are put together.
                args["agents"] = json!([of_maker.conversation, of_lab.conversation]);
            }
            if args["process_key"].is_string() {
                args["process_key"] = json!(of_lab.process);
            }
            (method, args)
        })
        .collect();
    for round in 0..rounds {
        *says.lock().unwrap() = {
            let odd = odd.clone();
            Box::new(move |method| {
                let of_agents = matches!(reach(method), Some(Reach::Agent(..)));
                of_agents.then(|| odd[method][round].1.clone())
            })
        };
        all(&calls);
        no_panic(&format!("a call answered {round}"));
    }
    for (method, _) in &calls {
        let asked = asked.lock().unwrap();
        assert!(asked.contains(*method), "{method} never reached it");
    }

    // Every call this worker answers for the fleet, all its answers odd.
    let calls: Vec<(&str, Value)> = (vendetta_protocol::schema::methods().into_iter())
        .filter(|method| matches!(reach(method), Some(Reach::Fleet)))
        .map(|method| (method, json!({})))
        .collect();
    for round in 0..rounds {
        let (good, answer) = &odd["list_agents"][round];
        // A list its worker calls partial is not taken: that worker is still starting.
        let whole = *good && answer["partial"] != true;
        *says.lock().unwrap() = {
            let odd = odd.clone();
            Box::new(move |method| Some(odd[method][round].1.clone()))
        };
        lab_link.tells();
        // Its events say its answers changed.
        a.0.run(|| crate::worker::fleet::forget_kept(None));
        let read = all(&calls);
        a.0.run(crate::worker::fleet::take_notes);
        no_panic(&format!("answers {round}"));

        for (method, list) in LISTS {
            let listing = read[method].as_ref().unwrap();
            let lists = |of: &Keys| {
                let entries = listing[*list].as_array().unwrap();
                (entries.iter()).any(|entry| entry["conversation_key"] == of.conversation)
            };
            assert!(lists(&of_maker), "{method} {round}: {listing}");
            assert!(!whole || lists(&of_lab), "{method} {round}: {listing}");
        }
    }
}
