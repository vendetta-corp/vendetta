//! What an app says of the chats read from the message log (`log.rs`): the list and its search, a
//! chat's name and place, and what stands above or in place of its messages. The words are here
//! once; each app writes the times itself.

use crate::{
    log::{Kept, LogBook},
    place,
};
use serde::Serialize;
use vendetta_app_wire as wire;

/// A chat of the list.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Listed {
    pub worker: String,
    pub id: String,
    pub title: String,
    /// Where it ran.
    pub place: Vec<place::Part>,
    pub harness: String,
    /// When it was last active.
    pub ts: i64,
    /// Its computer can't be reached: the chat is as it was then.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub as_of: Option<i64>,
    /// Its conversation's name, which its app chat has too while there is one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fleet_key: Option<String>,
}

impl From<Kept> for Listed {
    fn from(kept: Kept) -> Self {
        Self {
            place: place::line(&place::Facts {
                host: kept.computer,
                away: kept.as_of.is_some(),
                project: kept.chat.project,
                ..Default::default()
            }),
            title: titled(kept.chat.title),
            worker: kept.worker,
            id: kept.chat.id,
            harness: kept.chat.harness,
            ts: kept.chat.ts,
            as_of: kept.as_of,
            fleet_key: kept.chat.fleet_key,
        }
    }
}

/// Something said to the reader.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct LogNotice {
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
    /// It is under way.
    pub loading: bool,
    /// The reader can have it tried again.
    pub again: bool,
}

/// How a touch app's notice says it can be tried again.
const TAP: &str = " · tap to retry";

impl LogNotice {
    /// Its title for an app where nothing is tapped, which says itself how it is tried again.
    pub fn untapped(&self) -> &str {
        self.title.strip_suffix(TAP).unwrap_or(&self.title)
    }

    fn new(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            ..Self::default()
        }
    }

    fn hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = Some(hint.into());
        self
    }

    fn loading(mut self) -> Self {
        self.loading = true;
        self
    }

    fn again(mut self) -> Self {
        self.again = true;
        self
    }
}

/// The list of all computers' chats, or those a search finds.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct List {
    pub chats: Vec<Listed>,
    /// Shown where no chat is.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub instead: Option<LogNotice>,
    /// Shown above them.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub above: Option<LogNotice>,
}

/// What stands above a chat's messages, and in their place.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Says {
    /// Its name.
    pub title: String,
    /// The chat as the list has it, once it is there.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chat: Option<Listed>,
    pub above: Vec<LogNotice>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub instead: Option<LogNotice>,
}

impl LogBook {
    /// Every kept chat whose title, project or computer has `query` in it, the last active first.
    pub fn list(&self, query: &str, online: bool) -> List {
        let words = query.trim().to_lowercase();
        let kept = self.kept();
        let any = !kept.is_empty();
        let chats: Vec<_> = (kept.into_iter())
            .filter(|kept| {
                let said = [&kept.chat.title, &kept.chat.project, &kept.computer];
                let mut said = said.into_iter().flatten();
                words.is_empty() || said.any(|said| said.to_lowercase().contains(&words))
            })
            .map(Listed::from)
            .collect();
        let unread = match self.unreadable().as_slice() {
            [] => None,
            [one] => Some((*one).to_owned()),
            [more @ .., last] => Some(format!("{} and {last}", more.join(", "))),
        }
        .map(|names| format!("The chats on {names} can't be read right now."));
        let instead = match unread.as_ref().or(self.unlisted.as_ref()) {
            _ if !chats.is_empty() => None,
            _ if any => Some(LogNotice::new("No matches").hint(format!(
                "No chat's title, project or computer matches \"{}\".",
                query.trim()
            ))),
            Some(why) => Some(LogNotice::new("Chats unavailable").hint(why).again()),
            None if self.whole => {
                Some(LogNotice::new("No chats yet").hint(
                    "Every chat with an agent appears here, and stays after the agent is gone.",
                ))
            }
            None if online => Some(LogNotice::new("Loading chats").loading()),
            None => Some(
                LogNotice::new("No chats on this device").hint("They show once you're connected."),
            ),
        };
        let above = if unread.is_some() {
            unread.map(|unread| format!("{unread} Newer ones may be missing here."))
        } else {
            let why = self.unlisted.as_ref();
            why.map(|why| format!("Some chats couldn't be listed: {why}"))
        };
        List {
            above: (above.filter(|_| any)).map(|above| LogNotice::new(above).again()),
            chats,
            instead,
        }
    }

    /// What a chat says beside its messages; `empty`: it draws none. `moment`: its `as_of`, as the
    /// app writes a time.
    pub fn says(&self, worker: &str, chat: &str, online: bool, empty: bool, moment: &str) -> Says {
        let stand = self.stand(worker, chat);
        let mut above = Vec::new();
        if stand.as_of.is_some() {
            let name = self.computer(worker).unwrap_or("Its computer");
            above.push(LogNotice::new(format!(
                "{name} can't be reached. This is the chat as of {moment}."
            )));
        }
        if stand.failed && stand.read {
            let text = format!("The newest messages couldn't be read{TAP}");
            above.push(LogNotice::new(text).again());
        } else if online && stand.catching_up && !empty {
            above.push(LogNotice::new("Catching up").loading());
        }
        if stand.jumped > 0 {
            let text = "So much is new here that the chat moved to its newest messages.";
            above.push(LogNotice::new(text));
        }
        if self.lacks(worker, chat) {
            let text = "Some messages are missing here: the saved history doesn't have them.";
            above.push(LogNotice::new(text));
        }
        let instead = if stand.gone && wire::shared_by(worker).is_some() {
            Some(LogNotice::new("This chat is no longer shared with you"))
        } else if stand.gone && wire::group_of_host(worker).is_some() {
            Some(LogNotice::new("You aren't in this group any more"))
        } else if stand.gone {
            Some(LogNotice::new("This chat was deleted").hint("Pick another from the list."))
        } else if stand.read {
            (empty && !stand.more).then(|| LogNotice::new("No messages"))
        } else if online && self.is_group_away(worker) {
            // It is read by itself then.
            let hint = "Its messages show once it can be reached again.";
            Some(LogNotice::new("The group can't be reached").hint(hint))
        } else if stand.failed {
            Some(LogNotice::new("This chat couldn't be read").again())
        } else if online {
            Some(LogNotice::new("Loading the chat").loading())
        } else {
            let hint = "It shows once you're connected.";
            Some(LogNotice::new("This chat isn't on this device").hint(hint))
        };
        let chat = self.chat(worker, chat).map(Listed::from);
        Says {
            title: chat
                .as_ref()
                .map_or_else(|| titled(None), |chat| chat.title.clone()),
            chat,
            above,
            instead,
        }
    }
}

/// A chat's name.
pub fn titled(title: Option<String>) -> String {
    let title = title.filter(|title| !title.is_empty());
    title.unwrap_or_else(|| "Untitled chat".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    /// Answers what the book asks of `action`.
    fn answer(book: &mut LogBook, action: &str, value: &Value) {
        for ask in book.asks() {
            if ask.action == action {
                book.answered(&ask.id, &value.to_string());
            } else {
                book.failed(&ask.id, None);
            }
        }
    }

    fn place(epoch: &str) -> Value {
        json!({ "epoch": epoch, "rev": 1, "seen": 1 })
    }

    fn chat(id: &str, ts: i64, title: Option<&str>, project: &str) -> Value {
        json!({ "id": id, "harness": "claude", "project": project, "title": title, "created": 1,
            "n": 1, "ts": ts, "read_n": 0 })
    }

    fn listed() -> LogBook {
        let mut book = LogBook::default();
        let desk = json!({ "worker": "w1", "name": "desk", "at": place("one") });
        let attic = json!({ "worker": "w2", "name": "attic", "at": place("two"), "as_of": 9 });
        answer(
            &mut book,
            "computers",
            &json!({ "computers": [desk, attic] }),
        );
        for ask in book.asks() {
            let chats = match ask.args.worker.as_deref() {
                Some("w1") => json!([chat("a", 5, None, "billing")]),
                _ => json!([chat("b", 7, Some("Ünder the roof"), "house")]),
            };
            book.answered(&ask.id, &json!({ "chats": chats }).to_string());
        }
        for ask in book.asks() {
            let epoch = match ask.args.worker.as_deref() {
                Some("w1") => "one",
                _ => "two",
            };
            book.answered(&ask.id, &json!({ "at": place(epoch) }).to_string());
        }
        book
    }

    #[test]
    fn a_list_names_each_chat_and_a_search_looks_at_its_title_project_and_computer() {
        let book = listed();
        let names = |query: &str| -> Vec<String> {
            let found = book.list(query, true).chats.into_iter();
            found.map(|chat| chat.title).collect()
        };
        assert_eq!(names(""), ["Ünder the roof", "Untitled chat"]);
        assert_eq!(names(" ünder "), ["Ünder the roof"]);
        assert_eq!(names("BILL"), ["Untitled chat"]);
        assert_eq!(names("attic"), ["Ünder the roof"]);
        let list = book.list("cellar", true);
        assert_eq!(list.instead.unwrap().title, "No matches");
        let away = &book.list("", true).chats[0];
        let place: Vec<_> = away.place.iter().map(|part| part.text.as_str()).collect();
        assert_eq!(
            (place, away.as_of),
            (vec!["attic offline", "house"], Some(9))
        );
    }

    #[test]
    fn an_empty_list_says_why() {
        let mut book = LogBook::default();
        let says = |book: &LogBook, online| book.list("", online).instead.unwrap();
        assert!(says(&book, true).loading);
        assert_eq!(says(&book, false).title, "No chats on this device");
        let ask = book.asks().remove(0);
        assert!(book.failed(&ask.id, Some("The log is away")).list);
        let why = says(&book, true);
        assert_eq!(why.hint.as_deref(), Some("The log is away"));
        assert!(why.again);
        book.refresh();
        assert!(says(&book, true).loading);
        answer(&mut book, "computers", &json!({ "computers": [] }));
        assert_eq!(says(&book, true).title, "No chats yet");
    }

    #[test]
    fn a_refused_listing_is_said_above_the_chats_until_all_are_listed() {
        let mut book = listed();
        assert_eq!(book.list("", true).above, None);
        book.refresh();
        let ask = book.asks().remove(0);
        book.failed(&ask.id, Some("Busy"));
        let above = book.list("", true).above.unwrap();
        assert_eq!(above.title, "Some chats couldn't be listed: Busy");
        book.again();
        answer(&mut book, "computers", &json!({ "computers": [] }));
        assert_eq!(book.list("", true).above, None);
    }

    #[test]
    fn computers_whose_chats_cannot_be_read_are_named() {
        let refuse = |book: &mut LogBook, names: &[&str]| {
            book.refresh();
            let ask = book.asks().remove(0);
            let of = |name| json!({ "worker": name, "name": name, "failed": true });
            let computers: Vec<_> = names.iter().map(of).collect();
            book.answered(&ask.id, &json!({ "computers": computers }).to_string());
        };
        let mut book = listed();
        refuse(&mut book, &["shed", "porch", "yard"]);
        let above = book.list("", true).above.unwrap();
        assert_eq!(
            above.title,
            "The chats on porch, shed and yard can't be read right now. Newer ones may be missing here."
        );
        let mut book = LogBook::default();
        refuse(&mut book, &["shed"]);
        let list = book.list("", true);
        let instead = list.instead.unwrap();
        assert_eq!(list.above, None);
        assert_eq!(instead.title, "Chats unavailable");
        let why = "The chats on shed can't be read right now.";
        assert_eq!(instead.hint.as_deref(), Some(why));
    }

    #[test]
    fn a_chat_says_what_it_lacks_and_as_of_when_it_is() {
        let mut book = listed();
        let titles = |says: Says| -> (Vec<String>, Option<String>) {
            let above = says.above.into_iter().map(|notice| notice.title);
            (above.collect(), says.instead.map(|notice| notice.title))
        };
        book.open("w2", "b");
        let as_of = "attic can't be reached. This is the chat as of noon.".to_owned();
        let says =
            |book: &LogBook, online, empty| titles(book.says("w2", "b", online, empty, "noon"));
        let loading = Some("Loading the chat".to_owned());
        assert_eq!(says(&book, true, true), (vec![as_of.clone()], loading));
        let here = Some("This chat isn't on this device".to_owned());
        assert_eq!(says(&book, false, true).1, here);
        let ask = book.asks().remove(0);
        assert_eq!(ask.action, "page");
        book.failed(&ask.id, Some("No"));
        let refused = Some("This chat couldn't be read".to_owned());
        assert_eq!(says(&book, true, true).1, refused);
        book.open("w2", "b");
        answer(
            &mut book,
            "page",
            &json!({ "rows": [], "at": place("two") }),
        );
        assert_eq!(says(&book, true, true).1, Some("No messages".to_owned()));
        assert_eq!(says(&book, true, false), (vec![as_of], None));
        assert_eq!(book.says("w2", "b", true, true, "").title, "Ünder the roof");
        // One that no computer has.
        let gone = titles(book.says("w1", "nowhere", true, true, ""));
        assert_eq!(gone, (vec![], Some("This chat was deleted".to_owned())));
    }
}
