//! What the owner asks of their groups. Each call is done, and saved, when it is answered; what it
//! asks of members goes on behind it.

use crate::{CALL, Error, Groups, Home, Slot, State, calls, step::lock, taking::JOINING};
use std::{collections::HashSet, time::Instant};
use vendetta_groups::{
    Host, Joining, JoiningPerson, Keeper, MAX_AGENTS, OWNER, PersonIs, Place, Send, Source, Words,
};
use vendetta_message_log::NewFile;
use vendetta_protocol::{
    group_prompt::plain_name,
    rpc::{
        Request,
        group_chats::{GroupAgent, GroupChat, GroupChats, HARNESS, is_group_id},
        group_people::{GroupPerson, GroupPersonIs},
        groups as wire,
    },
};

/// A message of the owner's or of a person.
pub struct Message {
    /// Its app's id of it: 1 to 64 letters, digits, `-` or `_`.
    pub client_id: String,
    pub text: String,
    /// The number of the message it answers.
    pub re: Option<i64>,
    pub files: Vec<NewFile>,
}

type Result<T> = std::result::Result<T, Error>;

impl<H: Home> Groups<H> {
    pub fn list(&self) -> Result<GroupChats> {
        let state = self.state();
        if !state.read {
            return Err(Error::Failed);
        }
        let groups = state.groups.values().map(|slot| slot.shown.clone());
        Ok(GroupChats {
            groups: groups.collect(),
            partial: false,
        })
    }

    /// Makes a group in the place of its first agent, or goes on making the one of this id. Every
    /// agent is asked for first: when one can't be a member, nothing is made.
    pub fn create(&self, id: &str, title: &str, agents: &[GroupAgent]) -> Result<GroupChat> {
        if !is_group_id(id) {
            return Err(Error::Invalid("its id is 16 lowercase hex digits"));
        }
        let title = named(title)?;
        if agents.is_empty() {
            return Err(Error::Invalid("a group needs an agent"));
        }
        if agents.len() > MAX_AGENTS {
            return Err(Error::Full);
        }
        self.can_be_made(id)?;
        let deadline = Instant::now() + CALL;
        let mut joining = Vec::new();
        for agent in agents {
            joining.push(self.describe(agent, deadline)?);
        }
        let place = joining[0].place.clone();
        if joining.iter().any(|one| one.place != place) {
            return Err(Error::OtherPlace);
        }
        let mut seen = HashSet::new();
        if !joining.iter().all(|one| seen.insert(&one.agent)) {
            return Err(Error::AlreadyIn);
        }

        self.act(|it, state| {
            // It may have been deleted while its agents were asked for.
            it.not_deleted(id)?;
            if !state.read {
                return Err(Error::Failed);
            }
            if !state.groups.contains_key(id) {
                let file = it.file(id);
                let mut step = crate::Step::new(it.home.log(), "", &file);
                let keeper = Keeper::create(&mut step, id.to_owned(), place, &title)?;
                let slot = Slot {
                    keeper: Some(keeper),
                    ..Slot::default()
                };
                state.groups.insert(id.to_owned(), slot);
            }
            for one in joining {
                it.on(state, id, |keeper, step| {
                    // One that is in it was added when this was asked before, or left since.
                    let mut members = keeper.group().members.iter();
                    if members.any(|member| member.agent == one.agent) {
                        return Ok(());
                    }
                    keeper.add(step, one).map(drop)
                })?;
            }
            it.shown(state, id)
        })
    }

    /// Whether the log is open and has room, and the group of this id was not deleted.
    fn can_be_made(&self, id: &str) -> Result<()> {
        self.not_deleted(id)?;
        let log = self.home.log().ok_or(Error::Unusable)?;
        let log = lock(&log);
        // A worker brings it just now.
        if log.chat_of(JOINING, id)?.is_some() {
            return Err(Error::Failed);
        }
        if log.has_room()? {
            Ok(())
        } else {
            Err(Error::NoRoom)
        }
    }

    fn not_deleted(&self, id: &str) -> Result<()> {
        let log = self.home.log().ok_or(Error::Unusable)?;
        match lock(&log).was_deleted(HARNESS, id) {
            Ok(false) => Ok(()),
            Ok(true) => Err(Error::Deleted),
            Err(_) => Err(Error::Failed),
        }
    }

    /// Asks an agent's worker whether it can be a member, and as what.
    fn describe(&self, agent: &GroupAgent, deadline: Instant) -> Result<Joining> {
        let key = &agent.agent;
        let line = self.home.line(key);
        let asked = wire::GroupMember {
            agent: key.clone(),
            join: None,
        };
        let limit = deadline.saturating_duration_since(Instant::now());
        let unreachable = || Error::Unreachable(key.clone());
        let params = serde_json::to_value(asked).map_err(|_| unreachable())?;
        let method = wire::GroupMember::METHOD;
        let came = self.ask(&line, None, method, params, limit);
        let came = came.map_err(|said| match said {
            said if said.contains("group_off:") => Error::Off(key.clone()),
            said if said.contains("Unknown method") => Error::Older(key.clone()),
            _ => unreachable(),
        })?;
        let state: wire::MemberState = serde_json::from_value(came).map_err(|_| unreachable())?;
        if let Some(why) = state.reason {
            return Err(Error::NoMember(key.clone(), calls::no_member(why)));
        }
        let place = match state.place.filter(|_| state.ok).ok_or_else(unreachable)? {
            wire::Place::Own {} if self.home.is_made(&line) => Place::Host { worker: line },
            wire::Place::Own {} => Place::Own {},
            wire::Place::Sandbox { name, created_ms } => Place::Sandbox {
                worker: line,
                name,
                created_ms,
            },
        };
        let name = agent.name.as_deref().map(plain_name);
        let conversation = Some(state.conversation).filter(|one| !one.is_empty());
        Ok(Joining {
            agent: conversation.unwrap_or_else(|| key.clone()),
            harness: state.harness,
            name: name.filter(|name| !name.is_empty()).unwrap_or(state.name),
            place,
        })
    }

    pub fn add(&self, id: &str, agent: &GroupAgent) -> Result<GroupChat> {
        // Before its worker is asked: what is wrong with the group is said first.
        self.act(|it, state| it.on(state, id, |_, _| Ok(())))?;
        let joining = self.describe(agent, Instant::now() + CALL)?;
        self.change(id, |keeper, step| keeper.add(step, joining).map(drop))
    }

    /// Adds a person whom the worker `line` knows as `person`: they read from now on, or `all`.
    pub fn add_person(
        &self,
        id: &str,
        (line, person): (&str, &str),
        name: Option<&str>,
        all: bool,
    ) -> Result<GroupChat> {
        self.act(|it, state| it.on(state, id, |_, _| Ok(())))?;
        if !self.home.has_people(line) {
            return Err(Error::NoPerson);
        }
        let asked = GroupPerson {
            person: person.to_owned(),
        };
        let (method, params) = calls::typed(&asked);
        let came = self.ask(line, None, method, params, CALL);
        let unreachable = || Error::Unreachable(person.to_owned());
        let came = came.map_err(|said| match said {
            said if said.contains("group_no_person:") => Error::NoPerson,
            said if said.contains("group_off:") => Error::Off(person.to_owned()),
            said if said.contains("Unknown method") => Error::Older(person.to_owned()),
            _ => unreachable(),
        })?;
        let known: GroupPersonIs = serde_json::from_value(came).map_err(|_| unreachable())?;
        let named = name.map(plain_name).filter(|name| !name.is_empty());
        let joining = JoiningPerson {
            is: PersonIs {
                worker: line.to_owned(),
                name: known.name,
                created_ms: known.created_ms,
            },
            name: named.unwrap_or(known.display_name),
            all,
        };
        self.change(id, |keeper, step| {
            keeper.add_person(step, joining).map(drop)
        })
    }

    pub fn remove(&self, id: &str, no: u32) -> Result<GroupChat> {
        self.change(id, |keeper, step| keeper.remove(step, no, None))
    }

    /// Renames a member, or the group.
    pub fn rename(&self, id: &str, no: Option<u32>, name: &str) -> Result<GroupChat> {
        let name = named(name)?;
        self.act(|it, state| {
            it.on(state, id, |keeper, step| match no {
                Some(no) => keeper.rename(step, no, &name),
                None => keeper.entitle(step, &name),
            })?;
            if no.is_none()
                && let Some(slot) = state.groups.get_mut(id)
            {
                // Its chat in the log takes the title too, now or at the next look.
                slot.chat = None;
                it.is_in_use(state, id);
                state.wrote = true;
            }
            it.shown(state, id)
        })
    }

    /// Mutes the group for the owner, or no more.
    pub fn mute(&self, id: &str, muted: bool) -> Result<GroupChat> {
        self.change(id, |keeper, step| keeper.mute(step, muted))
    }

    /// The number of the message that its app sent as `client_id`, where it is saved already.
    pub fn sent(&self, id: &str, client_id: &str) -> Result<Option<i64>> {
        self.act(|it, state| {
            let found = it.step(state, id, Vec::new(), |_, step| {
                step.find(&Source::send(OWNER, client_id))
            });
            let row = found.ok_or_else(|| missing(state, id))??;
            Ok(row.map(|row| row.n))
        })
    }

    /// Writes a message down and gives its number.
    pub fn send(&self, id: &str, message: Message) -> Result<i64> {
        let send = checked(OWNER, &message)?;
        self.act(|it, state| it.send_in(state, id, &send, message.files))
    }

    pub(crate) fn send_in(
        &self,
        state: &mut State,
        id: &str,
        send: &Send,
        files: Vec<NewFile>,
    ) -> Result<i64> {
        let sent = self.step(state, id, files, |keeper, step| {
            if !step.has_room_for(send.from, &send.id)? {
                return Err(Error::NoRoom);
            }
            Ok(keeper.send(step, send)?)
        });
        sent.ok_or_else(|| missing(state, id))?
    }

    /// Ends what waits and runs, of all or of one member.
    pub fn stop(&self, id: &str, no: Option<u32>) -> Result<GroupChat> {
        self.change(id, |keeper, step| keeper.stop(step, OWNER, no))
    }

    pub fn ask_again(&self, id: &str, row: i64, no: u32) -> Result<GroupChat> {
        self.change(id, |keeper, step| keeper.ask_again(step, OWNER, row, no))
    }

    pub fn cancel_ask(&self, id: &str, row: i64, no: u32) -> Result<GroupChat> {
        self.change(id, |keeper, step| keeper.cancel(step, OWNER, row, no))
    }

    /// Deletes a group, also one that is out of use, with all that was said in it. The members'
    /// workers hear that it is gone, those that are away once they are back.
    pub fn delete(&self, id: &str) -> Result<()> {
        self.act(|it, state| {
            // Its rows may still be in the chat that a worker brought them into.
            it.is_in_use(state, id);
            if !state.groups.contains_key(id) {
                return match it.not_deleted(id) {
                    // Asked again.
                    Err(Error::Deleted) => Ok(()),
                    Ok(()) => Err(Error::None),
                    Err(error) => Err(error),
                };
            }
            // The rows first: from then on the group is deleted, whatever becomes of its file.
            let log = it.home.log().ok_or(Error::Unusable)?;
            let deleted = lock(&log).delete_conversation(HARNESS, id);
            state.wrote = true;
            if deleted.is_err() {
                // It may be deleted for all that, with a file of it left.
                if let Some(slot) = state.groups.get_mut(id) {
                    slot.failed(Instant::now());
                }
                return Err(Error::Failed);
            }
            it.drop_group(state, id);
            Ok(())
        })
    }

    /// Does something under the lock, and what follows from it.
    pub(crate) fn act<T>(&self, act: impl FnOnce(&Self, &mut State) -> Result<T>) -> Result<T> {
        let mut state = self.state();
        let came = act(self, &mut state);
        self.done(state);
        came
    }

    /// One step of a group that is to be there and in use.
    pub(crate) fn on<T>(
        &self,
        state: &mut State,
        id: &str,
        act: impl FnOnce(
            &mut Keeper,
            &mut crate::Step,
        ) -> std::result::Result<T, vendetta_groups::Refused>,
    ) -> Result<T> {
        let came = self.step(state, id, Vec::new(), act);
        Ok(came.ok_or_else(|| missing(state, id))??)
    }

    fn change(
        &self,
        id: &str,
        act: impl FnOnce(
            &mut Keeper,
            &mut crate::Step,
        ) -> std::result::Result<(), vendetta_groups::Refused>,
    ) -> Result<GroupChat> {
        self.act(|it, state| {
            it.on(state, id, act)?;
            it.shown(state, id)
        })
    }

    fn shown(&self, state: &State, id: &str) -> Result<GroupChat> {
        let slot = state.groups.get(id).ok_or(Error::None)?;
        Ok(slot.view(id))
    }
}

/// Why nothing can be done with a group.
fn missing(state: &State, id: &str) -> Error {
    match state.groups.contains_key(id) {
        true => Error::Unusable,
        false if state.read => Error::None,
        false => Error::Failed,
    }
}

/// The message as the engine takes it from `from`.
pub(crate) fn checked(from: u32, message: &Message) -> Result<Send> {
    let known = |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_');
    let client_id = &message.client_id;
    if !(1..=64).contains(&client_id.len()) || !client_id.bytes().all(known) {
        return Err(Error::Invalid(
            "client_id is 1 to 64 letters, digits, - or _",
        ));
    }
    if message.text.trim().is_empty() && message.files.is_empty() {
        return Err(Error::Invalid("a message needs a text or a file"));
    }
    Ok(Send {
        from,
        id: client_id.clone(),
        text: Words(message.text.clone()),
        re: message.re,
        files: message.files.len(),
        bytes: message.files.iter().map(|file| file.bytes.len()).sum(),
    })
}

fn named(name: &str) -> Result<String> {
    let name = plain_name(name);
    if name.is_empty() {
        return Err(Error::Invalid("a name is needed"));
    }
    Ok(name)
}
