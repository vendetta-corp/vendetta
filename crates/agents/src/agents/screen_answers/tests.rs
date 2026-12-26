//! The keys an answer is, against a terminal that takes them as Codex does.

use super::*;
use std::sync::Mutex;
use vendetta_harness::native::DialogOption;

/// What a list does with the option picked.
#[derive(Clone, Copy, PartialEq)]
enum Does {
    Close,
    /// It takes the answer and asks the same again.
    Again,
    /// Enter opens a field for the owner's own words; its digit closes.
    Notes,
    /// It is itself the field.
    Other,
    /// It acts, and the list stays.
    Stay,
}

#[derive(Clone)]
struct Codex {
    options: Vec<Does>,
    at: usize,
    /// The field with the keys, by what it holds.
    field: Option<String>,
    /// What its field takes.
    takes: fn(&str) -> bool,
    error: Option<String>,
    open: bool,
    /// Its field asks the same again once it took one.
    again: bool,
    /// Keys no longer reach it.
    stuck: bool,
    /// No paste shows.
    deaf: bool,
    picked: Vec<usize>,
    said: Vec<String>,
    keys: Vec<String>,
}

struct Shared(Mutex<Codex>);

impl Shared {
    fn list(options: &[Does], at: usize) -> Self {
        Self(Mutex::new(Codex {
            options: options.to_vec(),
            at,
            field: None,
            takes: |_| true,
            error: None,
            open: true,
            again: false,
            stuck: false,
            deaf: false,
            picked: Vec::new(),
            said: Vec::new(),
            keys: Vec::new(),
        }))
    }
    fn field(holds: &str, takes: fn(&str) -> bool) -> Self {
        let shared = Self::list(&[], 0);
        shared.0.lock().unwrap().field = Some(holds.into());
        shared.0.lock().unwrap().takes = takes;
        shared
    }
    fn shown(&self, text: &str) -> Holds {
        let codex = self.0.lock().unwrap();
        if !codex.open {
            return Holds::Empty;
        }
        let words = codex
            .options
            .iter()
            .position(|does| *does == Does::Notes || *does == Does::Other);
        Holds::View(match &codex.field {
            Some(holds) => Blocker::Field {
                question: Some(if codex.options.is_empty() {
                    "Which?".into()
                } else {
                    format!("Which?\n› {}", codex.at + 1)
                }),
                text: match holds.as_str() {
                    "" => FieldText::Empty,
                    holds if holds == text => FieldText::Same,
                    _ => FieldText::Other,
                },
                error: codex.error.clone(),
            },
            None => Blocker::Choice {
                question: Some("Which?".into()),
                options: (0..codex.options.len())
                    .filter(|at| codex.options[*at] != Does::Other)
                    .map(|at| DialogOption {
                        label: format!("Option {at}"),
                        description: None,
                    })
                    .collect(),
                cursor: Some(codex.at),
                words,
            },
        })
    }
    fn give(&self, choice: DialogChoice) -> (Given, Codex) {
        self.give_within(Duration::from_millis(200), choice)
    }
    /// The answer has `closes_within` to show as taken: long where it is, as
    /// a wait between two looks can take several times what it asks for.
    fn give_within(&self, closes_within: Duration, choice: DialogChoice) -> (Given, Codex) {
        let Holds::View(open) = self.shown("") else {
            panic!("nothing asks");
        };
        assert!(gives(&open, &choice));
        let answering = Answering {
            read: &|text| Ok(Some(self.shown(text))),
            input: self,
            ended: &|| false,
            closes_within,
            until: Instant::now() + Duration::from_secs(10),
        };
        let given = answering.give(&open, &choice).unwrap();
        (given, self.0.lock().unwrap().clone())
    }
}

impl Input for Shared {
    fn submit(&self, _: &str) -> Result<()> {
        unreachable!()
    }
    fn paste(&self, text: &str) -> Result<()> {
        let mut codex = self.0.lock().unwrap();
        if codex.deaf {
            return Ok(());
        }
        codex.error = None;
        codex
            .field
            .as_mut()
            .expect("pasted into a list")
            .push_str(text);
        Ok(())
    }
    fn key(&self, key: KeyPress) -> Result<()> {
        let codex = &mut *self.0.lock().unwrap();
        codex.keys.push(key.key.clone());
        if codex.stuck {
            return Ok(());
        }
        let count = codex.options.len();
        match key.key.as_str() {
            "down" => codex.at = (codex.at + 1) % count,
            "up" => codex.at = (codex.at + count - 1) % count,
            "u" | "k" if key.ctrl => *codex.field.as_mut().unwrap() = String::new(),
            "enter" => match &codex.field {
                Some(said) if (codex.takes)(said) => {
                    codex.said.push(said.clone());
                    codex.open = codex.again;
                    codex.field = codex.again.then(String::new);
                }
                Some(_) => codex.error = Some("Enter a number.".into()),
                None => match codex.options[codex.at] {
                    Does::Notes => codex.field = Some(String::new()),
                    does => {
                        codex.picked.push(codex.at);
                        codex.open = matches!(does, Does::Stay | Does::Again);
                        if does == Does::Again {
                            codex.at = 0;
                        }
                    }
                },
            },
            digit => {
                assert!(codex.field.is_none(), "a digit typed into a field");
                codex.picked.push(digit.parse::<usize>().unwrap() - 1);
                codex.open = false;
            }
        }
        if codex.options.get(codex.at) == Some(&Does::Other) {
            codex.field.get_or_insert_default();
        }
        Ok(())
    }
}

#[test]
fn an_option_is_entered_once_with_the_cursor_seen_on_it() {
    for (from, to, keys) in [
        (0, 2, vec!["down", "down", "enter"]),
        (2, 1, vec!["up", "enter"]),
        (1, 1, vec!["enter"]),
    ] {
        let (given, codex) = Shared::list(&[Does::Close; 3], from).give(DialogChoice::Option(to));
        assert_eq!((given, codex.picked), (Given::Taken, vec![to]));
        assert_eq!(codex.keys, keys);
    }
    // One that acts and stays is never entered twice.
    let (given, codex) = Shared::list(&[Does::Stay; 2], 0).give(DialogChoice::Option(1));
    assert_eq!((given, codex.picked), (Given::Stayed, vec![1]));
    // Enter at the option for the owner's own words asks for them.
    let list = [Does::Close, Does::Notes];
    let (given, codex) = Shared::list(&list, 0).give(DialogChoice::Option(1));
    assert_eq!((given, codex.picked), (Given::Taken, vec![1]));
}

#[test]
fn the_same_asked_again_is_an_answer_taken() {
    let (given, codex) = Shared::list(&[Does::Again; 3], 0).give(DialogChoice::Option(2));
    assert_eq!((given, codex.picked), (Given::Taken, vec![2]));
    let field = Shared::field("", |_| true);
    field.0.lock().unwrap().again = true;
    let words = DialogChoice::Text("7".into());
    let (given, codex) = field.give_within(Duration::from_secs(10), words);
    assert_eq!((given, codex.said), (Given::Taken, vec!["7".to_owned()]));
}

/// The chat waits only so long for an answer, whatever each key takes to show.
#[test]
fn nothing_is_typed_once_an_answer_took_too_long() {
    let late = |shared: Shared, choice| {
        let Holds::View(open) = shared.shown("") else {
            panic!("nothing asks");
        };
        let answering = Answering {
            read: &|text| Ok(Some(shared.shown(text))),
            input: &shared,
            ended: &|| false,
            closes_within: Duration::from_secs(60),
            until: Instant::now(),
        };
        let given = answering.give(&open, &choice).unwrap();
        let codex = shared.0.lock().unwrap();
        assert!(codex.said.is_empty() && codex.picked.is_empty());
        given
    };
    let field = Shared::field("50", |_| true);
    let words = DialogChoice::Text("7".into());
    assert_eq!(late(field, words), Given::NotShown);
    let list = Shared::list(&[Does::Close; 3], 0);
    list.0.lock().unwrap().stuck = true;
    assert_eq!(late(list, DialogChoice::Option(2)), Given::NotShown);
}

/// What someone had half typed there is gone: that is not "nothing was typed".
#[test]
fn a_field_cleared_of_its_words_is_never_told_as_left_alone() {
    let instance = vendetta_instance::Instance::new("erased");
    instance.set_var("VENDETTA_TEST_DIALOG_STEP_MS", "60");
    let _entered = instance.enter();
    for (held, given) in [("half", Given::Stayed), ("", Given::NotShown)] {
        let field = Shared::field(held, |_| true);
        field.0.lock().unwrap().deaf = true;
        let (told, codex) = field.give(DialogChoice::Text("7".into()));
        assert_eq!(told, given, "{held:?}");
        assert!(codex.said.is_empty(), "{held:?}");
    }
}

/// Nothing it shows says that it took the key, so nothing more is typed.
#[test]
fn a_cursor_that_does_not_move_picks_nothing() {
    let instance = vendetta_instance::Instance::new("cursor");
    instance.set_var("VENDETTA_TEST_DIALOG_STEP_MS", "60");
    let _entered = instance.enter();
    let list = Shared::list(&[Does::Close, Does::Notes], 0);
    list.0.lock().unwrap().stuck = true;
    let (given, codex) = list.give(DialogChoice::Option(1));
    // Its digit alone is typed.
    assert_eq!(
        (given, codex.keys.as_slice()),
        (Given::Stayed, &["2".to_owned()][..])
    );
    let list = Shared::list(&[Does::Close; 3], 0);
    list.0.lock().unwrap().stuck = true;
    let (given, codex) = list.give(DialogChoice::Option(2));
    assert_eq!(
        (given, codex.keys.as_slice()),
        (Given::NotShown, &["down".to_owned()][..])
    );
}

#[test]
fn the_owners_own_words_go_into_the_field_for_them_alone() {
    let own = || DialogChoice::Text("Teal, please".into());
    for own_option in [Does::Notes, Does::Other] {
        let list = Shared::list(&[Does::Close, Does::Close, own_option], 0);
        let (given, codex) = list.give(own());
        assert_eq!(
            (given, codex.said),
            (Given::Taken, vec!["Teal, please".to_owned()])
        );
        assert!(codex.picked.is_empty());
    }
    // In place of what stood there.
    let (given, codex) = Shared::field("50", |_| true).give(own());
    assert_eq!(
        (given, codex.said),
        (Given::Taken, vec!["Teal, please".to_owned()])
    );
    let taken = |text: &str| text.parse::<u32>().is_ok();
    let field = Shared::field("50", taken);
    let (given, codex) = field.give(own());
    assert_eq!((given, codex.said.len()), (Given::Refused, 0));
    // The same field, answered again.
    let (given, codex) = field.give(DialogChoice::Text("7".into()));
    assert_eq!((given, codex.said), (Given::Taken, vec!["7".to_owned()]));
}
