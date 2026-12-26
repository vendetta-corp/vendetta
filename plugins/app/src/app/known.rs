//! What a device holds, as its hello listed it (`known`), against what a chat shows: it is sent
//! the transcript history it lacks, once. A text alone never says it holds a message, as the
//! same words may have been said again since: the two are laid over each other in order, and
//! each message it listed stands for one of the chat's.
use super::*;

/// The chat's oldest messages looked for among a device's, and how many of what follows each
/// place say which place is meant.
const STARTS: usize = 5;
const RUN: usize = 8;

/// The content keys of the messages a device held as it connected, by conversation, oldest
/// first; `#ID` for a history message that names none.
#[derive(Debug, Default)]
pub(crate) struct Known {
    conversations: HashMap<String, Vec<String>>,
    /// When it said so: nothing recorded later is among them.
    at_ms: i64,
}

impl Known {
    /// From a hello's `known`, each `CONVERSATION/KEY`, the newest first.
    pub(crate) fn new(listed: impl IntoIterator<Item = String>, at_ms: i64) -> Self {
        let mut conversations: HashMap<String, Vec<String>> = HashMap::new();
        for entry in listed {
            if let Some((conversation, key)) = entry.rsplit_once('/') {
                let keys = conversations.entry(conversation.to_owned()).or_default();
                keys.push(key.to_owned());
            }
        }
        for keys in conversations.values_mut() {
            keys.reverse();
        }
        Self {
            conversations,
            at_ms,
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.conversations.is_empty()
    }

    /// The texts it holds of a chat, not which of its messages.
    pub(crate) fn texts(&self, conversation: &str) -> Overlap<'_> {
        let known = self.conversations.get(conversation).into_iter().flatten();
        Overlap {
            texts: known.map(String::as_str).collect(),
            ..Overlap::default()
        }
    }

    /// What it holds of a chat's `messages`, oldest first, that begin where the transcript
    /// `goes_on` before them.
    pub(crate) fn overlap<'a>(
        &'a self,
        conversation: &str,
        messages: impl Iterator<Item = &'a wire::Message>,
        goes_on: bool,
    ) -> Overlap<'a> {
        let Some(known) = self.conversations.get(conversation) else {
            return Overlap::default();
        };
        let mut overlap = self.texts(conversation);
        let messages: Vec<&wire::Message> = messages
            .filter(|message| message.history || !message.same.is_empty())
            .collect();
        let Some(start) = start(known, &messages, goes_on) else {
            return overlap;
        };
        overlap.joined = true;
        let mut left: HashMap<&str, usize> = HashMap::new();
        for key in &known[start..] {
            *left.entry(key).or_default() += 1;
        }
        for message in messages {
            let id = format!("#{}", message.id);
            let listed = |key: &str| left.get(key).is_some_and(|count| *count > 0);
            let holds = listed(&id) || message.same.iter().any(|key| listed(key));
            if !holds || message.ts > self.at_ms {
                continue;
            }
            for key in message.same.iter().chain([&id]) {
                if let Some(count) = left.get_mut(key.as_str()) {
                    *count = count.saturating_sub(1);
                }
            }
            if message.history {
                overlap.held.insert(message.id.as_str());
            }
        }
        overlap
    }
}

/// Where among `known` the chat's `messages` begin: where most of the first of them follow in
/// order, from the oldest of them it holds, the last such place.
fn start(known: &[String], messages: &[&wire::Message], goes_on: bool) -> Option<usize> {
    let is = |key: &str, message: &wire::Message| {
        let id = key.strip_prefix('#');
        message.same.iter().any(|same| same == key)
            || id.is_some_and(|id| message.id == id || message.copy_of.as_deref() == Some(id))
    };
    let mut best: Option<(usize, std::cmp::Reverse<usize>, usize)> = None;
    for at in 0..known.len() {
        let first = messages.iter().take(STARTS);
        let Some(from) = first
            .enumerate()
            .find(|(_, message)| is(&known[at], message))
        else {
            continue;
        };
        let mut place = at;
        let mut run = 0;
        for message in messages[from.0..].iter().take(RUN) {
            let ahead = known[place..].iter().take(2 * RUN);
            if let Some(next) = ahead.enumerate().find(|(_, key)| is(key, message)) {
                place += next.0 + 1;
                run += 1;
            }
        }
        best = best.max(Some((run, std::cmp::Reverse(from.0), at)));
    }
    let (run, _, at) = best?;
    // One text alone says little where more was said before it, or where the device should
    // hold more of what follows.
    let after = known.len() - at;
    let lone = run < 2 && (messages.len() > 1 && goes_on || after > RUN);
    (!lone).then_some(at)
}

/// A chat's messages a device holds.
#[derive(Debug, Default)]
pub(crate) struct Overlap<'a> {
    held: HashSet<&'a str>,
    texts: HashSet<&'a str>,
    /// What it holds reaches into the chat's messages: nothing is missing before them.
    pub(crate) joined: bool,
}

impl Overlap<'_> {
    /// Whether it holds anything of the chat.
    pub(crate) fn any(&self) -> bool {
        !self.texts.is_empty()
    }

    pub(crate) fn holds(&self, message: &wire::Message) -> bool {
        self.has(&message.id)
    }

    pub(crate) fn has(&self, id: &str) -> bool {
        self.held.contains(id)
    }

    /// Whether `message`, which it lacks, says what another it holds says: it is sent without
    /// content keys, or the device would take it for that one.
    pub(crate) fn again(&self, message: &wire::Message) -> bool {
        message.history && self.joined && message.same.iter().any(|key| self.says(key))
    }

    pub(crate) fn says(&self, key: &str) -> bool {
        self.texts.contains(key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(id: u64, text: &str) -> wire::Message {
        let mut message = wire::Message::new(
            id.to_string(),
            None,
            Sender::Owner,
            id as i64,
            Kind::Text,
            text.into(),
        );
        message.same = vec![text.to_owned()];
        message.history = true;
        message
    }

    /// The IDs a device that holds `known`, oldest first, is sent of `chat`, numbered from 1.
    fn lacks(known: &[&str], chat: &[&str], goes_on: bool) -> Vec<u64> {
        let messages: Vec<_> = (1..)
            .zip(chat)
            .map(|(id, text)| message(id, text))
            .collect();
        let listed = known.iter().rev().map(|key| format!("c/{key}"));
        let known = Known::new(listed, i64::MAX);
        let overlap = known.overlap("c", messages.iter(), goes_on);
        let lacking = messages.iter().filter(|message| !overlap.holds(message));
        lacking.map(|message| message.id.parse().unwrap()).collect()
    }

    #[test]
    fn a_device_lacks_what_was_said_again() {
        let chat = ["a", "go", "b", "go", "c", "go"];
        assert_eq!(lacks(&chat, &chat, false), [] as [u64; 0]);
        assert_eq!(lacks(&chat[..4], &chat, false), [5, 6]);
        assert_eq!(lacks(&chat[..3], &chat, true), [4, 5, 6]);
        let long: Vec<String> = (0..30).map(|at| format!("text {at}")).collect();
        let long: Vec<&str> = long.iter().map(String::as_str).collect();
        assert_eq!(lacks(&long[..28], &long, true), [29, 30]);
        // Of a chat's newest alone, an older one of the same words tells nothing.
        assert_eq!(lacks(&long, &long[29..], true), [] as [u64; 0]);
        assert_eq!(lacks(&long, &long[2..3], true), [1]);
        // Older ones it holds past the chat's stand for none of these.
        assert_eq!(
            lacks(&["go", "x", "go", "y", "a", "go", "b"], &chat, true),
            [4, 5, 6]
        );
        // A prompt that waited shows before the reply it came after.
        assert_eq!(lacks(&["a", "go", "go", "b"], &chat, false), [5, 6]);
    }

    #[test]
    fn a_device_far_behind_holds_none_of_what_reads_alike() {
        let chat = ["go", "p", "q", "r"];
        assert_eq!(lacks(&["a", "go"], &chat, true), [1, 2, 3, 4]);
        assert_eq!(lacks(&["a", "b"], &chat, true), [1, 2, 3, 4]);
    }
}
