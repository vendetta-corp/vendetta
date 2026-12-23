//! Tests for the voice brain conversation state and action handling.

use super::*;
use crate::context::{Asked, Item as QuestionItem};
use std::sync::Mutex;

const CALL: &str = "0123456789abcdef0123456789abcdef";

/// A stand-in worker, hub, and provider: what the brain asked, scripted answers.
#[derive(Default)]
struct Stand {
    agents: Mutex<Vec<Agent>>,
    views: Mutex<HashMap<String, View>>,
    question: Mutex<Option<Asked>>,
    activity: Mutex<Vec<Value>>,
    /// `say` answers, in turn; `{}` once used up.
    says: Mutex<Vec<Value>>,
    refuse_prompt: Mutex<Option<String>>,
    calls: Mutex<Vec<(String, Value)>>,
}

impl Stand {
    fn record(&self, what: &str, args: Value) {
        self.calls.lock().unwrap().push((what.into(), args));
    }

    fn called(&self, what: &str) -> Vec<Value> {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(name, _)| name == what)
            .map(|(_, args)| args.clone())
            .collect()
    }
}

impl Link for Stand {
    fn agents(&self) -> Result<Vec<Agent>> {
        Ok(self.agents.lock().unwrap().clone())
    }
    fn read(&self, agent: &Agent) -> Result<View> {
        self.record("read", json!({"conversation_key": agent.conversation_key}));
        let mut view = self
            .views
            .lock()
            .unwrap()
            .get(&agent.conversation_key)
            .cloned()
            .unwrap_or_default();
        view.conversation_key = agent.conversation_key.clone();
        view.name = agent.name();
        view.project = agent.project.clone();
        view.master = agent.master;
        view.state = agent.state.clone();
        view.question = self.question.lock().unwrap().clone();
        Ok(view)
    }
    fn prompt(&self, agent: &Agent, text: &str) -> Result<()> {
        self.record("prompt", json!({"id": agent.id, "text": text}));
        match self.refuse_prompt.lock().unwrap().clone() {
            Some(why) => Err(anyhow!(why)),
            None => Ok(()),
        }
    }
    fn interrupt(&self, id: &str) -> Result<()> {
        self.record("interrupt", json!({"id": id}));
        Ok(())
    }
    fn question(&self, _id: &str) -> Result<Option<Asked>> {
        Ok(self.question.lock().unwrap().clone())
    }
    fn answer(&self, agent: &Agent, question: &str, answers: Value) -> Result<()> {
        self.record(
            "answer",
            json!({"id": agent.id, "question": question, "answers": answers}),
        );
        Ok(())
    }
    fn activity(&self, after: u64) -> Result<(Vec<Value>, u64)> {
        let events = self.activity.lock().unwrap();
        let seq = events.len() as u64;
        let after = after.min(seq);
        Ok((events[after as usize..].to_vec(), seq))
    }
    fn service(&self, service: &str, method: &str, args: Value, _: Duration) -> Result<Value> {
        self.record(&format!("{service}.{method}"), args.clone());
        match (service, method) {
            ("prov", "say") => {
                let mut says = self.says.lock().unwrap();
                Ok(if says.is_empty() {
                    json!({})
                } else {
                    says.remove(0)
                })
            }
            (HUB, "focus") if args["conversation_key"] == "nochat" => Err(anyhow!("no_chat")),
            _ => Ok(json!({})),
        }
    }
    fn server_of(&self, service: &str) -> Result<Option<String>> {
        Ok(match service {
            HUB => Some("app".into()),
            "prov" => Some("voice-elevenlabs".into()),
            _ => None,
        })
    }
    fn talk_command(&self, harness: &str, params: Value) -> Result<Command> {
        self.record(
            "talk_command",
            json!({"harness": harness, "params": params}),
        );
        Ok((vec!["talk".into()], Vec::new()))
    }
}

/// The model process's turns, and the line callback the brain gave it.
type Lines = Arc<Mutex<Option<Box<dyn Fn(Line) + Send + Sync>>>>;

struct Recorded(Arc<Mutex<Vec<(u64, String)>>>);

impl Turns for Recorded {
    fn turn(&self, id: u64, text: &str) {
        self.0.lock().unwrap().push((id, text.into()));
    }
}

struct Test {
    brain: Arc<Brain>,
    stand: Arc<Stand>,
    turns: Arc<Mutex<Vec<(u64, String)>>>,
    lines: Lines,
}

fn agent(key: &str, title: &str, master: bool, state: &str) -> Agent {
    Agent {
        id: format!("id-{key}"),
        conversation_key: key.into(),
        process_key: format!("p-{key}"),
        title: title.into(),
        project: "webshop".into(),
        master,
        state: state.into(),
        activity_ms: 0,
    }
}

impl Test {
    fn new() -> Self {
        let stand = Arc::new(Stand::default());
        *stand.agents.lock().unwrap() = vec![
            agent("k1", "auth-refactor", false, "running"),
            agent("km", "Master", true, "idle"),
            agent("k2", "docs-site", false, "idle"),
        ];
        stand.views.lock().unwrap().insert(
            "k1".into(),
            View {
                history: vec![crate::context::Message {
                    owner: true,
                    text: "Fix the refresh path".into(),
                    key: 1,
                }],
                turn: Some("t1".into()),
                progress: "Reading refresh.rs".into(),
                ..View::default()
            },
        );
        let turns = Arc::new(Mutex::new(Vec::new()));
        let lines: Lines = Arc::default();
        let (recorded, slot) = (turns.clone(), lines.clone());
        let brain = Brain::new(
            stand.clone(),
            Settings {
                harness: "claude".into(),
                model: Some("sonnet".into()),
                effort: Some("low".into()),
                progress: Duration::from_secs(15),
            },
            "PROMPT".into(),
            Box::new(move |_, each| {
                *slot.lock().unwrap() = Some(each);
                Ok(Box::new(Recorded(recorded.clone())) as Box<dyn Turns>)
            }),
        );
        let test = Self {
            brain,
            stand,
            turns,
            lines,
        };
        test.handle(
            "open",
            json!({"call": CALL, "provider": "prov", "conversation_key": "k1"}),
            "app",
        )
        .unwrap();
        test
    }

    fn handle(&self, method: &str, args: Value, caller: &str) -> Result<Value> {
        self.brain.handle(method, &args, Some(caller))
    }

    fn owner(&self, turn: u64, text: &str) {
        self.handle(
            "turn",
            json!({"call": CALL, "turn": turn, "kind": "owner", "text": text}),
            "voice-elevenlabs",
        )
        .unwrap();
    }

    fn floor(&self, turn: u64) {
        self.handle(
            "turn",
            json!({"call": CALL, "turn": turn, "kind": "floor", "text": ""}),
            "voice-elevenlabs",
        )
        .unwrap();
    }

    fn line(&self, line: Line) {
        (self.lines.lock().unwrap().as_ref().unwrap())(line);
    }

    /// The model turn last written, its id and text.
    fn last_turn(&self) -> (u64, String) {
        self.turns.lock().unwrap().last().cloned().unwrap()
    }

    /// The model answers turn `id` with `pieces`, then ends it.
    fn answer(&self, id: u64, pieces: &[&str]) {
        for piece in pieces {
            self.line(Line::Text(id, (*piece).into()));
        }
        self.line(Line::End(id));
    }

    /// The `say` calls for `turn`, waiting for its final one.
    fn said(&self, turn: u64) -> (String, Vec<Value>) {
        wait(|| {
            self.stand
                .called("prov.say")
                .iter()
                .any(|say| say["turn"] == turn && say["final"] == true)
        });
        let says: Vec<Value> = self
            .stand
            .called("prov.say")
            .into_iter()
            .filter(|say| say["turn"] == turn)
            .collect();
        let text = says
            .iter()
            .map(|say| say["text"].as_str().unwrap().to_owned())
            .collect();
        (text, says)
    }
}

fn wait(mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(3);
    while !done() {
        assert!(Instant::now() < deadline, "timed out");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn open_asks_the_harness_and_primes_the_model_with_the_whole_context() {
    let test = Test::new();
    let command = &test.stand.called("talk_command")[0];
    assert_eq!(command["harness"], "claude");
    assert_eq!(
        command["params"],
        json!({"system": "PROMPT", "model": "sonnet", "effort": "low"})
    );
    let (id, prime) = test.last_turn();
    assert_eq!(id, 1);
    assert!(prime.starts_with("[context]\n[agent] auth-refactor, in project webshop, running\n"));
    assert!(prime.contains("[prompt] Fix the refresh path\n"));
    assert!(prime.ends_with(QUIET));
    // Its answer is never spoken, and its tags never act.
    test.answer(1, &["<send>x</send><skip/>"]);
    assert!(test.stand.called("prompt").is_empty());
    assert!(test.stand.called("prov.say").is_empty());
}

#[test]
fn only_the_hub_opens_and_only_the_calls_provider_takes_turns() {
    let test = Test::new();
    let open = json!({"call": CALL, "provider": "prov", "conversation_key": null});
    assert_eq!(
        test.handle("open", open, "intruder")
            .unwrap_err()
            .to_string(),
        "refused"
    );
    let turn = json!({"call": CALL, "turn": 1, "kind": "owner", "text": "hi"});
    assert_eq!(
        test.handle("turn", turn, "app").unwrap_err().to_string(),
        "refused"
    );
    let other = json!({"call": "f".repeat(32), "turn": 1, "kind": "owner", "text": "hi"});
    assert_eq!(
        test.handle("turn", other, "voice-elevenlabs")
            .unwrap_err()
            .to_string(),
        "unknown_call"
    );
    let bad = json!({"call": "nothex", "turn": 1, "kind": "owner", "text": "hi"});
    assert_eq!(
        test.handle("turn", bad, "voice-elevenlabs")
            .unwrap_err()
            .to_string(),
        "invalid_call"
    );
}

#[test]
fn an_owner_turn_streams_its_words_and_runs_its_tags_once_closed() {
    let test = Test::new();
    test.answer(1, &[]);
    test.owner(1, "Tell it to add a logout test");
    let (id, message) = test.last_turn();
    assert_eq!(message, "[owner] Tell it to add a logout test");
    test.answer(
        id,
        &[
            "Sending that. <se",
            "nd>Add a test for refresh after logout.</s",
            "end> Sent",
            ".",
        ],
    );
    let (text, says) = test.said(1);
    assert_eq!(text, "Sending that.  Sent.");
    assert!(says.iter().all(|say| say["call"] == CALL));
    wait(|| !test.stand.called("prompt").is_empty());
    assert_eq!(
        test.stand.called("prompt"),
        [json!({"id": "id-k1", "text": "Add a test for refresh after logout."})]
    );
}

#[test]
fn a_newer_turn_drops_the_last_ones_words_and_the_digest_tells_only_changes() {
    let test = Test::new();
    test.answer(1, &[]);
    test.owner(1, "What is it doing?");
    let (first, _) = test.last_turn();
    test.line(Line::Text(first, "It is read".into()));
    test.owner(2, "Wait, stop it.");
    // The first turn's words after the barge-in go nowhere.
    test.line(Line::Text(first, "ing a file.".into()));
    test.line(Line::End(first));
    let (second, message) = test.last_turn();
    assert_eq!(message, "[owner] Wait, stop it.");
    test.answer(second, &["Stopping it.<stop/>"]);
    let (text, _) = test.said(2);
    assert_eq!(text, "Stopping it.");
    assert!(
        test.stand
            .called("prov.say")
            .iter()
            .all(|say| !say["text"].as_str().unwrap().contains("ing a file"))
    );
    wait(|| !test.stand.called("interrupt").is_empty());
    // The agent finished meanwhile: the next turn starts with what changed.
    test.stand.agents.lock().unwrap()[0].state = "idle".into();
    test.brain.changed(Some("p-k1"), false);
    // Read again once READ_EVERY has passed since the last read.
    let reads = test.stand.called("read").len();
    wait(|| {
        test.brain.tick();
        test.stand.called("read").len() > reads
    });
    test.owner(3, "And now?");
    assert_eq!(test.last_turn().1, "[update] state: idle\n[owner] And now?");
}

#[test]
fn a_turn_meanwhile_carries_the_context_the_model_may_not_have_read() {
    let test = Test::new();
    // The prime is still unanswered when the owner speaks.
    test.owner(1, "Hi");
    let (_, message) = test.last_turn();
    assert!(message.starts_with("[context]\n"), "{message}");
    assert!(message.ends_with("[progress] Reading refresh.rs\n[question] none open\n[owner] Hi"));
}

#[test]
fn finishing_asks_for_the_floor_and_a_skipped_floor_ends_unspoken() {
    let test = Test::new();
    test.answer(1, &[]);
    test.stand
        .activity
        .lock()
        .unwrap()
        .push(json!({"kind": "finished", "conversation_key": "k1"}));
    test.brain.changed(None, true);
    test.brain.tick();
    assert_eq!(
        test.stand.called("prov.speak"),
        [json!({"call": CALL, "continue": false})]
    );
    // Asked once while it is pending.
    test.brain.tick();
    assert_eq!(test.stand.called("prov.speak").len(), 1);
    // A cut answer's rest joins it: asked again, as a continuation, once.
    test.brain
        .lock()
        .as_mut()
        .unwrap()
        .floor
        .push(Item::Continue("The rest.".into()));
    test.brain.tick();
    test.brain.tick();
    assert_eq!(
        test.stand.called("prov.speak")[1..],
        [json!({"call": CALL, "continue": true})]
    );
    test.brain
        .lock()
        .as_mut()
        .unwrap()
        .floor
        .take(None, Instant::now());
    test.floor(1);
    let (id, message) = test.last_turn();
    assert!(message.ends_with("[floor] finished"), "{message}");
    test.answer(id, &["Nothing much. <skip/>more"]);
    let (_, says) = test.said(1);
    assert_eq!(says.last().unwrap()["text"], "");
    // A floor turn with nothing left ends at once, without the model.
    test.floor(2);
    let (text, _) = test.said(2);
    assert_eq!(text, "");
    assert_eq!(test.last_turn().0, id);
}

#[test]
fn a_cut_answer_keeps_its_rest_for_a_continue_floor() {
    let test = Test::new();
    test.answer(1, &[]);
    *test.stand.says.lock().unwrap() = vec![json!({"cut": true})];
    test.owner(1, "Read me the reply.");
    let (id, _) = test.last_turn();
    test.line(Line::Text(id, "First part. ".into()));
    wait(|| !test.stand.called("prov.say").is_empty());
    test.answer(id, &["Second part."]);
    wait(|| {
        !test.stand.called("prov.speak").is_empty() || {
            test.brain.tick();
            false
        }
    });
    test.floor(2);
    let (text, _) = test.said(2);
    assert_eq!(text, "First part. Second part.");
    // Spoken as it was written: the model wrote no turn for it.
    assert_eq!(test.last_turn().0, id);
}

#[test]
fn near_the_providers_bound_a_turn_ends_at_a_sentence_and_its_rest_continues() {
    let test = Test::new();
    test.answer(1, &[]);
    let args = json!({"call": CALL, "turn": 1, "kind": "owner", "text": "Read it all.",
                      "max_ms": 2000});
    test.handle("turn", args, "voice-elevenlabs").unwrap();
    let (id, _) = test.last_turn();
    // Far from the bound, words go as they are written.
    test.line(Line::Text(id, "One, half".into()));
    wait(|| {
        test.stand
            .called("prov.say")
            .iter()
            .any(|say| say["text"] == "One, half")
    });
    // Near it, only whole sentences, and the turn ends at the last.
    // sleep-ok: into the turn's last stretch (1-1.5 s into its 2 s), which nothing signals
    std::thread::sleep(Duration::from_millis(1100));
    test.line(Line::Text(id, " done. Two".into()));
    let (text, _) = test.said(1);
    assert_eq!(text, "One, half done.");
    test.answer(id, &[" more."]);
    wait(|| {
        !test.stand.called("prov.speak").is_empty() || {
            test.brain.tick();
            false
        }
    });
    // The rest of a cut answer: asked to follow the piece before it at once.
    assert_eq!(
        test.stand.called("prov.speak"),
        [json!({"call": CALL, "continue": true})]
    );
    test.floor(2);
    assert_eq!(test.said(2).0, "Two more.");
    assert!(
        test.handle(
            "turn",
            json!({"call": CALL, "turn": 3, "kind": "owner", "text": "Hi", "max_ms": 0}),
            "voice-elevenlabs",
        )
        .is_err()
    );
}

#[test]
fn a_failed_action_waits_for_the_floor() {
    let test = Test::new();
    test.answer(1, &[]);
    *test.stand.refuse_prompt.lock().unwrap() = Some("agent_busy".into());
    test.owner(1, "Go ahead.");
    let (id, _) = test.last_turn();
    test.answer(id, &["<send>Do it.</send>Sent."]);
    wait(|| !test.stand.called("prov.speak").is_empty());
    test.floor(2);
    assert!(
        test.last_turn()
            .1
            .ends_with("[floor] failed send: agent_busy")
    );
}

#[test]
fn answers_pick_a_single_choice_or_type_where_the_card_takes_it() {
    let asked = |multi: bool, custom: bool, items: usize| Asked {
        id: "q".into(),
        items: (0..items)
            .map(|index| QuestionItem {
                id: format!("i{index}"),
                question: "Which window?".into(),
                options: vec!["30 s".into(), "2 min".into()],
                multi,
                custom,
            })
            .collect(),
    };
    let one = asked(false, true, 1);
    assert_eq!(
        actions::answers(&one, &crate::tags::Reply::Option(2)).unwrap(),
        json!([{"id": "i0", "selected_options": ["2 min"]}])
    );
    assert_eq!(
        actions::answers(&one, &crate::tags::Reply::Text("2 MIN".into())).unwrap(),
        json!([{"id": "i0", "selected_options": ["2 min"]}])
    );
    assert_eq!(
        actions::answers(&one, &crate::tags::Reply::Text("ten seconds".into())).unwrap(),
        json!([{"id": "i0", "selected_options": [], "custom_input": "ten seconds"}])
    );
    let refused = |asked: &Asked, reply: crate::tags::Reply| {
        actions::answers(asked, &reply).unwrap_err().to_string()
    };
    assert!(refused(&one, crate::tags::Reply::Option(3)).contains("no option 3"));
    assert!(refused(&asked(true, true, 1), crate::tags::Reply::Option(1)).contains("several may"));
    assert!(
        refused(&asked(false, true, 2), crate::tags::Reply::Option(1))
            .contains("several questions")
    );
    assert!(
        refused(
            &asked(false, false, 1),
            crate::tags::Reply::Text("x".into())
        )
        .contains("no typed answer")
    );
}

#[test]
fn an_answer_tag_answers_the_open_question_and_never_an_approval() {
    let test = Test::new();
    test.answer(1, &[]);
    *test.stand.question.lock().unwrap() = Some(Asked {
        id: "q".into(),
        items: vec![QuestionItem {
            id: "i".into(),
            question: "Which?".into(),
            options: vec!["A".into(), "B".into()],
            multi: false,
            custom: true,
        }],
    });
    test.owner(1, "Option two.");
    let (id, _) = test.last_turn();
    test.answer(id, &["Done.<answer option=\"2\"/>"]);
    wait(|| !test.stand.called("answer").is_empty());
    assert_eq!(
        test.stand.called("answer")[0],
        json!({"id": "id-k1", "question": "q", "answers": [{"id": "i", "selected_options": ["B"]}]})
    );
    test.stand.agents.lock().unwrap()[0].state = "approval".into();
    test.owner(2, "Approve it.");
    let (id, _) = test.last_turn();
    test.answer(id, &["<answer>yes</answer>"]);
    wait(|| !test.stand.called("prov.speak").is_empty());
    test.floor(3);
    assert!(
        test.last_turn()
            .1
            .contains("[floor] failed answer: approvals are given on screen")
    );
    assert_eq!(test.stand.called("answer").len(), 1);
}

#[test]
fn a_focus_tag_moves_the_hub_then_tells_the_model_once_it_stops_speaking() {
    let test = Test::new();
    test.answer(1, &[]);
    test.owner(1, "Switch to the docs one.");
    let (id, _) = test.last_turn();
    test.line(Line::Text(id, "<focus>docs</focus>Switching".into()));
    wait(|| !test.stand.called("voice.focus").is_empty());
    assert_eq!(
        test.stand.called("voice.focus")[0],
        json!({"call": CALL, "conversation_key": "k2"})
    );
    // The model's words go on; the new context waits for their end.
    // sleep-ok: a window in which no new turn may start
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(test.last_turn().0, id);
    test.answer(id, &[" now."]);
    wait(|| test.last_turn().0 > id);
    let (_, prime) = test.last_turn();
    assert!(
        prime.starts_with("[focus] docs-site, in project webshop\n[context]\n"),
        "{prime}"
    );
    // The hub's own focus back for it changes nothing more.
    test.handle(
        "focus",
        json!({"call": CALL, "conversation_key": "k2"}),
        "app",
    )
    .unwrap();
    // sleep-ok: a window in which no new turn may start
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(test.turns.lock().unwrap().len(), 3);
    // It says one short line about the switch on the next floor.
    test.answer(test.last_turn().0, &["<skip/>"]);
    test.brain.tick();
    wait(|| !test.stand.called("prov.speak").is_empty());
    test.floor(2);
    let (id, message) = test.last_turn();
    assert!(message.ends_with("[floor] focus"), "{message}");
    test.answer(id, &["Now on docs-site; it is idle."]);
    assert_eq!(test.said(2).0, "Now on docs-site; it is idle.");
    // "Master" names the Master, whose key goes to the hub as null.
    test.owner(3, "Now the Master.");
    let (id, _) = test.last_turn();
    test.answer(id, &["<focus>the Master</focus>"]);
    wait(|| test.stand.called("voice.focus").len() == 2);
    assert_eq!(
        test.stand.called("voice.focus")[1],
        json!({"call": CALL, "conversation_key": null})
    );
}

#[test]
fn a_hangup_ends_the_call_after_its_words() {
    let test = Test::new();
    test.answer(1, &[]);
    test.owner(1, "Bye.");
    let (id, _) = test.last_turn();
    test.answer(id, &["Bye.<hangup/>never said"]);
    let (text, _) = test.said(1);
    assert_eq!(text, "Bye.");
    let deadline = Instant::now() + Duration::from_secs(4);
    while test.stand.called("voice.ended").is_empty() {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(
        test.stand.called("voice.ended"),
        [json!({"call": CALL, "reason": "hangup"})]
    );
}

#[test]
fn the_model_ending_ends_the_call_as_failed() {
    let test = Test::new();
    test.line(Line::Gone);
    assert_eq!(
        test.stand.called("voice.ended"),
        [json!({"call": CALL, "reason": "failed"})]
    );
    let turn = json!({"call": CALL, "turn": 1, "kind": "owner", "text": "hi"});
    assert_eq!(
        test.handle("turn", turn, "voice-elevenlabs")
            .unwrap_err()
            .to_string(),
        "unknown_call"
    );
}

#[test]
fn find_names_the_master_or_ranks_titles_and_projects() {
    let agents = vec![
        agent("k1", "auth-refactor", false, "idle"),
        agent("km", "Master", true, "idle"),
        agent("k2", "docs-site", false, "idle"),
    ];
    assert_eq!(
        actions::find(&agents, "The Master")
            .unwrap()
            .conversation_key,
        "km"
    );
    assert_eq!(
        actions::find(&agents, "docs").unwrap().conversation_key,
        "k2"
    );
    assert_eq!(
        actions::find(&agents, "auth").unwrap().conversation_key,
        "k1"
    );
    assert!(actions::find(&agents, "zzz").is_none());
}
