//! The recordings of messages that wait, saved, in their agent's worker for their words. That row is
//! all there is of such a message: it says which recordings it lacks, by the names given here, so
//! what a restart cut short goes on from it. The transport keeps the recordings until then.

use super::receipts::Listed;
use super::*;
use crate::spoken::{Clip, Job, Outcome, Said};
use vendetta_media::RemoteVoice;
use vendetta_protocol::rpc::conversation::{Hearing, Recording};

/// How soon what could not be transcribed is tried again, and how seldom at last.
const AGAIN: Duration = Duration::from_secs(15);
const RARELY: Duration = Duration::from_secs(240);
/// How often a recording is looked for before it is gone.
const LOOKS: u8 = 3;

/// Whether `update` has recordings, and no words of them yet.
pub(super) fn has_unheard(update: &Incoming) -> bool {
    let voice = update.voice.is_some() || replied(update).next().is_some();
    voice && update.heard_voice.is_none()
        || (update.marks.as_ref()).is_some_and(crate::marks::Pending::awaiting)
}

/// The recording that is the message itself.
pub(super) fn own_words(update: &Incoming) -> Option<String> {
    let clips = update.marks.iter().flat_map(|marks| &marks.clips);
    let spoken = clips.filter(|clip| clip.mark.is_none()).map(of_mark).next();
    spoken.or_else(|| Some(named(ClipKind::Voice, update.voice.as_ref()?)))
}

pub(super) fn of_mark(clip: &crate::marks::Clip) -> String {
    named(ClipKind::Mark(clip.mark), &clip.voice)
}

/// The voice notes an input, or a member of its album, replies to, by its number.
pub(super) fn replied(update: &Incoming) -> impl Iterator<Item = (usize, String)> + '_ {
    let members = std::iter::once(update).chain(&update.album).enumerate();
    members.filter_map(|(number, member)| {
        let voice = member.reply_voice.as_ref()?;
        Some((number, named(ClipKind::Reply(number), voice)))
    })
}

/// How a row names a recording: what it is to its message, its seconds, and the transport's id of it.
fn named(kind: ClipKind, voice: &RemoteVoice) -> String {
    let kind = match kind {
        ClipKind::Voice => "voice".to_owned(),
        ClipKind::Reply(number) => format!("reply{number}"),
        ClipKind::Mark(None) => "said".to_owned(),
        ClipKind::Mark(Some(mark)) => format!("mark{mark}"),
    };
    format!("{kind}:{}:{}", voice.duration, voice.id)
}

fn read(name: &str) -> Option<(ClipKind, RemoteVoice)> {
    let mut parts = name.splitn(3, ':');
    let (kind, duration, id) = (parts.next()?, parts.next()?, parts.next()?);
    let kind = match kind {
        "voice" => ClipKind::Voice,
        "said" => ClipKind::Mark(None),
        kind => match kind.strip_prefix("mark") {
            Some(mark) => ClipKind::Mark(Some(mark.parse().ok()?)),
            None => ClipKind::Reply(kind.strip_prefix("reply")?.parse().ok()?),
        },
    };
    let voice = RemoteVoice {
        id: id.to_owned(),
        unique_id: id.to_owned(),
        size: None,
        duration: duration.parse().ok()?,
    };
    Some((kind, voice))
}

fn away(cause: &str) -> Outcome {
    Outcome::Unreachable(String::new(), cause.to_owned())
}

fn is_mark(kind: ClipKind) -> bool {
    matches!(kind, ClipKind::Mark(_))
}

/// Of each waiting message, by its worker's id.
#[derive(Default)]
pub(crate) struct Hearings(HashMap<String, Heard>);

pub(crate) struct Heard {
    recordings: Vec<(ClipKind, RemoteVoice)>,
    job: Option<Job>,
    /// What its worker is still to be told, for good.
    came: Option<(Hearing, Vec<Said>)>,
    next: Instant,
    told: Instant,
    tries: u32,
    /// How often one was not found.
    looks: u8,
}

impl Hearings {
    /// What the worker `listed`: which messages lack the words of recordings. Of those `unanswered`
    /// nothing is known.
    pub(super) fn follow<'a>(
        &mut self,
        listed: impl Iterator<Item = &'a Listed>,
        unanswered: &HashSet<String>,
    ) {
        let lacking: HashMap<&str, &[String]> = listed.filter_map(Listed::lacks).collect();
        self.0
            .retain(|prompt, _| unanswered.contains(prompt) || lacking.contains_key(&**prompt));
        for (prompt, recordings) in lacking {
            let now = Instant::now();
            self.0.entry(prompt.to_owned()).or_insert_with(|| Heard {
                recordings: recordings.iter().filter_map(|name| read(name)).collect(),
                job: None,
                came: None,
                next: now,
                told: now,
                tries: 0,
                looks: 0,
            });
        }
    }

    /// Nothing rests any longer before it is tried again.
    #[cfg(test)]
    pub(super) fn try_now(&mut self) {
        for heard in self.0.values_mut() {
            heard.next = Instant::now();
        }
    }

    pub(super) fn has(&self, prompt: &str) -> bool {
        self.0.contains_key(prompt)
    }
}

impl Router {
    /// The transport keeps the recordings of `update` from here on, until [`Self::hear`] lets them go.
    pub(super) fn keep_recordings(&mut self, update: &Incoming, recordings: &[Recording]) {
        let voices = recordings.iter().filter_map(|at| read(&at.id));
        let voices: Vec<String> = voices.map(|(_, voice)| voice.id).collect();
        if let (false, Some(message)) = (voices.is_empty(), &update.message_id) {
            self.transport
                .unrecorded()
                .keep_recordings(message, &voices);
        }
    }

    /// Transcribes what waiting messages lack, brings their workers the words, and lets go of the
    /// recordings nothing waits for any more.
    pub(super) fn hear(&mut self) {
        let mut prompts: Vec<String> = self.hearing.0.keys().cloned().collect();
        prompts.sort_by_key(|prompt| self.receipts.order_of(prompt));
        for prompt in prompts {
            let Some(mut heard) = self.hearing.0.remove(&prompt) else {
                continue;
            };
            let Some((destination, message)) = self.receipts.followed_as(&prompt) else {
                continue;
            };
            if self.hear_one(&prompt, &mut heard, &destination, &message) {
                self.hearing.0.insert(prompt, heard);
            }
        }
        for message in self.transport.unrecorded().kept_recordings() {
            let goes = |update: &Incoming| update.message_id.as_ref() == Some(&message);
            if !self.receipts.follows(&message)
                && !self.sending.iter().any(|send| goes(&send.update))
                && !self.state.owes(&message)
            {
                self.transport.unrecorded().let_go_recordings(&message);
            }
        }
    }

    /// Whether `prompt` still lacks its words.
    fn hear_one(
        &mut self,
        prompt: &str,
        heard: &mut Heard,
        destination: &Destination,
        message: &str,
    ) -> bool {
        let now = Instant::now();
        if heard.came.is_none() {
            let outcome = match &mut heard.job {
                Some(job) => job.poll(now),
                None if now < heard.next => return true,
                None => self.start_hearing(heard),
            };
            let Some(outcome) = outcome else {
                if heard.job.is_some() && now >= heard.told {
                    heard.told = now + vendetta_protocol::rpc::conversation::hearing_holds() / 4;
                    return self.came(prompt, &Hearing::Goes).unwrap_or(true);
                }
                return true;
            };
            heard.job = None;
            let cut = |texts: &[Said]| {
                let mut kinds = heard.recordings.iter().map(|(kind, _)| *kind).zip(texts);
                kinds.any(|(kind, said)| is_mark(kind) && said.cut)
            };
            let why = match outcome {
                Outcome::Heard(texts) if !cut(&texts) => {
                    let words = texts.iter().zip(&heard.recordings);
                    let words = words.map(|(said, (kind, _))| match kind {
                        ClipKind::Mark(None) => said.text.trim().to_owned(),
                        _ => said.text.clone(),
                    });
                    heard.came = Some((Hearing::Words(words.collect()), texts));
                    None
                }
                // It would lose a mark's note.
                Outcome::Heard(_) => Some("The voice in this marked message is longer than Vendetta transcribes in one send. Nothing was sent: record less, then send it again.".to_owned()),
                Outcome::Unreachable(_, cause) => {
                    // It passes by itself, or it is the owner's to set right: the second time says why.
                    if heard.tries == 1 {
                        let _ = self.notice(destination, &format!("Your voice can't be transcribed: {cause}. It waits, and goes once it can."));
                    }
                    let again = crate::timer("HEAR_AGAIN", AGAIN);
                    heard.next = now + (again * (1 << heard.tries.min(4))).min(RARELY);
                    heard.tries += 1;
                    return self.came(prompt, &Hearing::Away).unwrap_or(true);
                }
                Outcome::Failed(why) => Some(why),
            };
            if let Some(why) = why {
                heard.came = Some((Hearing::Failed, Vec::new()));
                let _ = self.notice(destination, &why);
            }
            heard.next = now;
        }
        if now < heard.next {
            return true;
        }
        let Some((came, texts)) = heard.came.take() else {
            return true;
        };
        if self.came(prompt, &came).is_err() {
            // Its worker hears it again, and takes it once.
            heard.came = Some((came, texts));
            heard.next = now + crate::timer("HEAR_AGAIN", AGAIN);
            return true;
        }
        self.receipts.due = true;
        self.transport.unrecorded().let_go_recordings(message);
        if matches!(came, Hearing::Words(_)) {
            self.show_heard(destination, message, &heard.recordings, texts);
        }
        false
    }

    /// Tells the worker of `prompt` what came of it; whether that still waits for words.
    fn came(&mut self, prompt: &str, came: &Hearing) -> Result<bool> {
        let answer = self.call("hear_prompt", json!({"prompt": prompt, "came": came}))?;
        answer["waits"].as_bool().context("Invalid hearing receipt")
    }

    /// Starts on the recordings of `heard`; what came of that already, if it could not.
    fn start_hearing(&mut self, heard: &mut Heard) -> Option<Outcome> {
        let Some(transcriber) = self.transcriber.clone() else {
            return Some(away("no speech service answers"));
        };
        let marked = heard.recordings.iter().any(|(kind, _)| is_mark(*kind));
        let subject = if marked {
            "marked message"
        } else {
            "voice note"
        };
        let mut clips = Vec::with_capacity(heard.recordings.len());
        for (kind, voice) in &heard.recordings {
            self.beat();
            let audio = match self.transport.unrecorded().download_voice(voice) {
                Ok(audio) => audio,
                Err(error) => {
                    eprintln!("A waiting message's recording could not be read: {error}");
                    heard.looks += 1;
                    let why = format!(
                        "The recording of your {subject} could not be read. It was not sent; send it again."
                    );
                    return Some(match heard.looks < LOOKS {
                        true => away("the recording could not be read"),
                        false => Outcome::Failed(why),
                    });
                }
            };
            clips.push(Clip {
                label: match kind {
                    ClipKind::Voice => "your voice note".to_owned(),
                    ClipKind::Reply(_) => "the voice note you replied to".to_owned(),
                    ClipKind::Mark(Some(mark)) => format!("the spoken note of mark {mark}"),
                    ClipKind::Mark(None) => "the spoken message".to_owned(),
                },
                audio,
                max_seconds: match kind {
                    ClipKind::Mark(_) => vendetta_transcription::MAX_AUDIO_SECONDS,
                    ClipKind::Voice | ClipKind::Reply(_) => self.voice_max_seconds,
                },
            });
        }
        let (places, deadline) = (self.spoken_places.clone(), self.spoken_deadline);
        match Job::start(transcriber, &places, subject, clips, deadline) {
            Ok(job) => heard.job = Some(job),
            Err(error) => return Some(away(&error.to_string())),
        }
        heard.told = Instant::now();
        None
    }

    /// Shows on the owner's message what was heard, and what was not.
    fn show_heard(
        &mut self,
        destination: &Destination,
        message: &str,
        recordings: &[(ClipKind, RemoteVoice)],
        texts: Vec<Said>,
    ) {
        let mut spoken = Vec::new();
        for ((kind, voice), said) in recordings.iter().zip(texts) {
            if said.cut {
                let (what, ran) = match kind {
                    ClipKind::Voice => ("Your voice note", Some(voice.duration)),
                    _ => ("The voice note you replied to", None),
                };
                let _ = self.notice(destination, &input::cut_line(what, ran, said.seconds));
            }
            match kind {
                ClipKind::Mark(mark) => spoken.push((*mark, said.text.trim().to_owned())),
                ClipKind::Voice => {
                    if let Some(transport) = self.effect_or_skip() {
                        let _ = transport.show_transcription(destination, message, &said.text);
                    }
                }
                ClipKind::Reply(_) => {}
            }
        }
        if !spoken.is_empty()
            && let Some(transport) = self.effect_or_skip()
        {
            // Its row names it: no key of its words is needed.
            let _ = transport.show_spoken(destination, message, &spoken, "");
        }
    }
}
