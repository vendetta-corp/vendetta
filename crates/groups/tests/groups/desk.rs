//! A group with its log, its file, and its members at work.

use crate::workers::{Agent, Is};
use std::collections::VecDeque;
use vendetta_groups::*;

/// The log and the file of a group, and the calls that left.
#[derive(Default)]
pub struct Disk {
    pub rows: Vec<Row>,
    pub sources: Vec<Source>,
    /// Rows that can't be read any more.
    pub gone: Vec<i64>,
    pub file: Vec<u8>,
    pub saves: usize,
    pub calls: VecDeque<Call>,
    pub ms: i64,
    ids: u64,
    /// How many reads and writes go well until one fails, and whether that one was written.
    pub fails: Option<(u32, bool)>,
    /// One did since the host last looked for that.
    pub failed: bool,
}

impl Disk {
    /// Whether this one goes well, and if not whether it is done all the same.
    fn goes(&mut self) -> Result<(), bool> {
        match &mut self.fails {
            None => Ok(()),
            Some((0, written)) => {
                let written = *written;
                self.fails = None;
                self.failed = true;
                Err(written)
            }
            Some((left, _)) => {
                *left -= 1;
                Ok(())
            }
        }
    }
}

impl Host for Disk {
    fn append(&mut self, row: &Draft) -> Result<i64, Failed> {
        let goes = self.goes();
        if goes == Err(false) {
            return Err(Failed);
        }
        let at = self.sources.iter().position(|source| *source == row.source);
        let n = at.unwrap_or(self.rows.len()) as i64 + 1;
        if at.is_none() {
            self.sources.push(row.source.clone());
            self.rows.push(Row {
                n,
                at_ms: row.at_ms,
                text: row.text.clone(),
                // As it is read back.
                data: serde_json::from_str(&serde_json::to_string(&row.data).unwrap()).unwrap(),
            });
        }
        goes.map(|()| n).map_err(|_| Failed)
    }

    fn find(&mut self, source: &Source) -> Result<Option<Row>, Failed> {
        self.goes().map_err(|_| Failed)?;
        let at = self.sources.iter().position(|one| one == source);
        Ok(at.map(|at| self.rows[at].clone()))
    }

    fn rows(&mut self, after: i64, upto: i64) -> Result<Vec<Row>, Failed> {
        self.goes().map_err(|_| Failed)?;
        let rows = self
            .rows
            .iter()
            .filter(|row| row.n > after && row.n <= upto && !self.gone.contains(&row.n));
        Ok(rows.cloned().collect())
    }

    fn save(&mut self, file: &[u8]) -> Result<(), Failed> {
        let goes = self.goes();
        if goes != Err(false) {
            file.clone_into(&mut self.file);
            self.saves += 1;
        }
        goes.map_err(|_| Failed)
    }

    fn call(&mut self, call: Call) {
        self.calls.push_back(call);
    }

    fn changed(&mut self, group: &Group, since: i64) {
        assert!(since <= group.taken);
        assert_eq!(
            Group::read(&self.file).as_ref(),
            Ok(group),
            "saved before it is told"
        );
    }

    fn now_ms(&self) -> i64 {
        self.ms
    }

    fn new_id(&mut self) -> String {
        self.ids += 1;
        format!("{:016x}", self.ids)
    }

    fn time(&self, at_ms: i64) -> String {
        format!("{:02}:{:02}", at_ms / 60_000 / 60 % 24, at_ms / 60_000 % 60)
    }
}

pub struct Desk {
    pub disk: Disk,
    pub keeper: Keeper,
    pub agents: Vec<Agent>,
    sends: usize,
}

impl Desk {
    pub fn empty() -> Self {
        let mut disk = Disk {
            ms: 14 * 3_600_000,
            ..Disk::default()
        };
        let keeper = Keeper::create(&mut disk, "g".into(), Place::Own {}, "The release").unwrap();
        Self {
            disk,
            keeper,
            agents: Vec::new(),
            sends: 0,
        }
    }

    /// A group of agents of these names, the first of them number 1 and at 0, and so on.
    pub fn of(names: &[&str]) -> Self {
        let mut desk = Self::empty();
        for name in names {
            desk.agents.push(Agent::new(desk.agents.len()));
            desk.add(desk.agents.len() - 1, name).unwrap();
        }
        desk.settle();
        desk
    }

    pub fn joining(&self, at: usize, name: &str) -> Joining {
        Joining {
            agent: self.agents[at].key(),
            harness: "codex".into(),
            name: name.into(),
            place: Place::Own {},
        }
    }

    pub fn add(&mut self, at: usize, name: &str) -> Result<No, Refused> {
        let joining = self.joining(at, name);
        self.keeper.add(&mut self.disk, joining)
    }

    /// The owner's message, as it leaves their app.
    pub fn message(&mut self, text: &str) -> Send {
        self.sends += 1;
        self.disk.ms += 60_000;
        Send {
            from: OWNER,
            id: format!("app-{}", self.sends),
            text: Words(text.into()),
            re: None,
            files: 0,
            bytes: 0,
        }
    }

    /// Adds a person of this name, who reads from now on, or `all`.
    pub fn person(&mut self, name: &str, all: bool) -> No {
        let joining = JoiningPerson {
            is: PersonIs {
                worker: "home".into(),
                name: name.to_lowercase(),
                created_ms: 7,
            },
            name: name.into(),
            all,
        };
        self.keeper.add_person(&mut self.disk, joining).unwrap()
    }

    /// The message of a person, and all that follows.
    pub fn writes(&mut self, from: No, text: &str) -> Result<i64, Refused> {
        let send = Send {
            from,
            ..self.message(text)
        };
        let n = self.keeper.send(&mut self.disk, &send);
        self.settle();
        n
    }

    /// Sends one, and does all that follows at once.
    pub fn send(&mut self, text: &str) -> i64 {
        let n = self.send_only(text);
        self.settle();
        n
    }

    pub fn send_only(&mut self, text: &str) -> i64 {
        let send = self.message(text);
        self.keeper.send(&mut self.disk, &send).unwrap()
    }

    /// Makes a call that left, and gives what came of it to nobody yet.
    pub fn carry(&mut self) -> Option<(u64, Answer)> {
        let call = self.disk.calls.pop_front()?;
        Some((call.id, self.agents[Agent::of(&call.agent)].call(&call)))
    }

    pub fn hear(&mut self, (call, answer): (u64, Answer)) {
        self.keeper.answered(&mut self.disk, call, answer).unwrap();
    }

    /// Makes every call that left, and those that follow.
    pub fn settle(&mut self) {
        for _ in 0..1_000 {
            let Some(answer) = self.carry() else { return };
            self.hear(answer);
        }
        panic!("the calls never end");
    }

    /// Something happened at agent `at`, and the keeper hears of it.
    pub fn at(&mut self, at: usize, happens: impl FnOnce(&mut Agent)) {
        happens(&mut self.agents[at]);
        self.agents[at].goes_on();
        self.look();
    }

    pub fn look(&mut self) {
        self.keeper.look(&mut self.disk, None).unwrap();
        self.settle();
    }

    /// Agent `at` answers what it was asked, and its turn is over.
    pub fn reply(&mut self, at: usize, text: &str) {
        self.disk.ms += 60_000;
        let ms = self.disk.ms;
        self.at(at, |agent| {
            agent.says(ms, text);
            agent.ends(None);
        });
    }

    pub fn is(&mut self, at: usize, is: Is) {
        self.at(at, |agent| agent.is = is);
    }

    /// The process ends, and another opens the group. What it called may still arrive.
    pub fn restart(&mut self) {
        self.disk.fails = None;
        self.keeper = Keeper::open(&self.disk.file).unwrap();
        self.disk.calls.clear();
        self.look();
    }

    pub fn group(&self) -> &Group {
        self.keeper.group()
    }

    /// The prompts that agent `at` was given.
    pub fn prompts(&self, at: usize) -> Vec<&str> {
        let given = self.agents[at].given.iter();
        given.map(|got| got.text.as_str()).collect()
    }

    pub fn last_prompt(&self, at: usize) -> &str {
        self.prompts(at).last().expect("a prompt")
    }

    /// What the log says, one text for each row of somebody's words.
    pub fn said(&self) -> Vec<&str> {
        let said = self.disk.rows.iter().filter(|row| row.data.what.is_none());
        said.map(|row| row.text.0.as_str()).collect()
    }

    /// What it tells that happened.
    pub fn told(&self) -> Vec<(Was, No)> {
        let rows = self.disk.rows.iter();
        rows.filter_map(|row| {
            Some((
                row.data.what?,
                row.data.who.as_ref().map_or(0, |who| who.no),
            ))
        })
        .filter(|(was, _)| *was != Was::Joined)
        .collect()
    }

    pub fn ask(&self, row: i64, no: No) -> AskState {
        self.group().ask(row, no).expect("an ask").state
    }

    /// The turn that message `row` asks `no` in.
    pub fn turn(&self, row: i64, no: No) -> &Turn {
        let ask = self.group().ask(row, no).expect("an ask");
        self.group()
            .turn(ask.turn.as_ref().expect("a turn"))
            .unwrap()
    }
}
